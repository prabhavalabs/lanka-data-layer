//! Monitoring: the cached `/v2/status` health summary, and `public_incidents`
//! (the `incident` issues of the GitHub repository, also served alone at
//! `/v2/status/outages`).
//!
//! Both sit behind small in-process caches: the status body for 30 s (so a
//! probe, a status page and a curious crowd cost one set of queries per
//! half-minute), the incident list for 10 min (unauthenticated GitHub API:
//! 60 requests/hour per address). The incident list refreshes in the
//! background and never makes a status request wait; GitHub trouble keeps the
//! last good list and marks it `source: "unavailable"`. Neither cache can fail
//! a request.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use lanka_core::health::{self, Measurements};
use lanka_core::status;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::types::chrono::{DateTime, Utc};
use tokio::sync::Mutex;

use super::AppState;

const STATUS_TTL: Duration = Duration::from_secs(30);
const OUTAGES_TTL: Duration = Duration::from_secs(600);
/// After a failed GitHub fetch, retry no sooner than this.
const OUTAGES_RETRY: Duration = Duration::from_secs(60);
const DEFAULT_REPO: &str = "prabhavalabs/lanka-data-layer";

static STATUS_CACHE: Mutex<Option<(Instant, Value)>> = Mutex::const_new(None);
static OUTAGES_CACHE: Mutex<Option<OutagesCache>> = Mutex::const_new(None);
static HTTP: OnceLock<reqwest::Client> = OnceLock::new();

/// Free share of the filesystem holding `dir`, in percent (the same basis as the worker's `store_pct`).
fn free_pct(dir: &std::path::Path) -> Option<f64> {
    let st = nix::sys::statvfs::statvfs(dir).ok()?;
    #[allow(clippy::cast_precision_loss, clippy::useless_conversion)]
    let (blocks, free, avail) = (
        u64::from(st.blocks()) as f64,
        u64::from(st.blocks_free()) as f64,
        u64::from(st.blocks_available()) as f64,
    );
    let used = blocks - free;
    (used + avail > 0.0).then(|| avail / (used + avail) * 100.0)
}

/// The `/v2/status` payload: the evaluated health, the older ops rollup's fields
/// (`worker`, `release`, `sources`, `incidents_open`, `disk`, `backups`) and `public_incidents`.
pub async fn status_payload(st: &AppState) -> Value {
    let cached = {
        let mut cache = STATUS_CACHE.lock().await;
        match cache.as_ref() {
            Some((at, v)) if at.elapsed() < STATUS_TTL => v.clone(),
            _ => {
                let v = build_status(st).await;
                *cache = Some((Instant::now(), v.clone()));
                v
            }
        }
    };
    let mut v = cached;
    v["public_incidents"] = public_incidents(false).await;
    v
}

async fn build_status(st: &AppState) -> Value {
    let mut m = Measurements {
        uptime_s: st.started.elapsed().as_secs(),
        db_latency_ms: status::db_latency_ms(&st.pool).await,
        data_version: st.catalog().data_version.clone(),
        ..Measurements::default()
    };
    if let Some(dir) = &st.store_dir {
        m.store_configured = true;
        m.store_reachable = dir.is_dir();
        m.store_free_pct = free_pct(dir);
    }
    let mut summary = None;
    if m.db_latency_ms.is_some() {
        health::measure_db_with_collections(&st.pool, &mut m, &st.archived_collections).await;
        match status::summary_with_backups(&st.pool, st.backups_enabled).await {
            Ok(s) => {
                m.sources = Some(s.sources.clone());
                m.backups = Some(s.backups.clone());
                summary = Some(s);
            }
            Err(e) => tracing::warn!(error = %e, "ops summary failed"),
        }
    }
    let report = health::evaluate(&m, Utc::now(), &lanka_core::git_rev());
    let mut v = serde_json::to_value(&report).unwrap_or(Value::Null);
    // the older fields stay (additively); its own overall/reasons are superseded
    if let (Some(obj), Some(s)) = (v.as_object_mut(), summary)
        && let Ok(Value::Object(legacy)) = serde_json::to_value(s)
    {
        for (k, val) in legacy {
            if !matches!(k.as_str(), "overall" | "reasons" | "generated_at") {
                obj.entry(k).or_insert(val);
            }
        }
    }
    v
}

struct OutagesCache {
    /// When the cached list was fetched from GitHub; `None` = never succeeded.
    synced: Option<(Instant, DateTime<Utc>)>,
    /// When the last attempt (successful or not) started.
    tried: Instant,
    /// Whether the last attempt succeeded.
    ok: bool,
    items: Vec<Outage>,
}

impl OutagesCache {
    fn fresh(&self) -> bool {
        self.ok
            && self
                .synced
                .is_some_and(|(at, _)| at.elapsed() < OUTAGES_TTL)
    }
}

/// One `incident` issue, as plain text.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct Outage {
    pub number: i64,
    pub title: String,
    /// open | resolved
    pub state: String,
    pub opened_at: String,
    pub resolved_at: Option<String>,
    /// Labels of the form `component:<id>`.
    pub components: Vec<String>,
    /// First paragraph, markdown marks removed, at most 280 characters.
    pub summary: String,
    pub url: String,
}

/// The first paragraph of an issue body as plain text, at most 280 characters.
fn first_paragraph(body: &str) -> String {
    let para = body
        .split("\n\n")
        .map(str::trim)
        .find(|p| !p.is_empty())
        .unwrap_or_default();
    let plain: String = para
        .chars()
        .filter(|c| !matches!(c, '*' | '`' | '#' | '>' | '_'))
        .collect();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.chars().count() > 280 {
        let cut: String = plain.chars().take(279).collect();
        format!("{cut}…")
    } else {
        plain
    }
}

/// Parses the GitHub issues list (pull requests are skipped).
fn parse_issues(v: &Value) -> Vec<Outage> {
    let s = |i: &Value, k: &str| i.get(k).and_then(Value::as_str).map(str::to_owned);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|i| i.get("pull_request").is_none())
                .filter_map(|i| {
                    let state = if s(i, "state")? == "closed" {
                        "resolved"
                    } else {
                        "open"
                    };
                    Some(Outage {
                        number: i.get("number")?.as_i64()?,
                        title: s(i, "title")?,
                        state: state.to_owned(),
                        opened_at: s(i, "created_at")?,
                        resolved_at: s(i, "closed_at"),
                        components: i
                            .get("labels")
                            .and_then(Value::as_array)
                            .map(|l| {
                                l.iter()
                                    .filter_map(|x| x.get("name").and_then(Value::as_str))
                                    .filter_map(|n| n.strip_prefix("component:"))
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                        summary: first_paragraph(&s(i, "body").unwrap_or_default()),
                        url: s(i, "html_url")?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn fetch_outages(repo: &str) -> Result<Vec<Outage>, reqwest::Error> {
    let client = HTTP.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("lanka-data-layer-status")
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .tls_backend_rustls()
            .build()
            .unwrap_or_default()
    });
    let url = format!(
        "https://api.github.com/repos/{repo}/issues?labels=incident&state=all&per_page=30&sort=created&direction=desc"
    );
    let v: Value = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse_issues(&v))
}

async fn refresh_outages(repo: String) {
    let r = fetch_outages(&repo).await;
    let mut cache = OUTAGES_CACHE.lock().await;
    let prev = cache.take();
    *cache = Some(match r {
        Ok(items) => OutagesCache {
            synced: Some((Instant::now(), Utc::now())),
            tried: Instant::now(),
            ok: true,
            items,
        },
        Err(e) => {
            tracing::warn!(error = %e, "incident list not fetched from GitHub");
            OutagesCache {
                synced: prev.as_ref().and_then(|p| p.synced),
                tried: Instant::now(),
                ok: false,
                items: prev.map(|p| p.items).unwrap_or_default(),
            }
        }
    });
}

/// `public_incidents`: recent `incident` issues, newest first. The list refreshes in the
/// background when older than 10 min; with `wait` the very first call waits for GitHub
/// (up to 10 s). On any GitHub error the last good list is served with
/// `source: "unavailable"`; `LANKA_INCIDENTS_REPO=""` turns the fetch off.
pub async fn public_incidents(wait: bool) -> Value {
    let repo = std::env::var("LANKA_INCIDENTS_REPO").unwrap_or_else(|_| DEFAULT_REPO.to_owned());
    let (task, first) = {
        let mut g = OUTAGES_CACHE.lock().await;
        let due = !repo.is_empty()
            && g.as_ref()
                .is_none_or(|c| !c.fresh() && c.tried.elapsed() >= OUTAGES_RETRY);
        let first = g.is_none();
        if due {
            match g.as_mut() {
                Some(c) => c.tried = Instant::now(),
                None => {
                    *g = Some(OutagesCache {
                        synced: None,
                        tried: Instant::now(),
                        ok: false,
                        items: Vec::new(),
                    });
                }
            }
        }
        (
            due.then(|| tokio::spawn(refresh_outages(repo.clone()))),
            first,
        )
    };
    if let (true, true, Some(t)) = (wait, first, task) {
        let _ = t.await;
    }
    let g = OUTAGES_CACHE.lock().await;
    let url = format!("https://github.com/{repo}/issues?q=label%3Aincident");
    g.as_ref().map_or_else(
        || json!({"synced_at": null, "source": "unavailable", "url": url, "items": []}),
        |c| {
            json!({
                "synced_at": c.synced.map(|(_, t)| t),
                "source": if c.ok { "github" } else { "unavailable" },
                "url": url,
                "items": c.items,
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_issues_and_skips_pull_requests() {
        let body = format!(
            "**Hello** `x`\nsecond line\n\nsecond paragraph {}",
            "x".repeat(400)
        );
        let v = json!([
            {"number": 7, "title": "Incident: archive failing", "state": "closed",
             "created_at": "2026-12-01T10:00:00Z", "closed_at": "2026-12-01T11:00:00Z",
             "html_url": "https://github.com/o/r/issues/7", "body": body,
             "labels": [{"name": "incident"}, {"name": "component:archive"}]},
            {"number": 8, "title": "a PR", "state": "open", "created_at": "t",
             "html_url": "u", "pull_request": {}},
            {"number": 9, "title": "open one", "state": "open", "created_at": "t2",
             "html_url": "u9", "body": null, "labels": []},
            {"number": 10, "title": "bad: no url", "state": "open", "created_at": "t"},
        ]);
        let o = parse_issues(&v);
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].number, 7);
        assert_eq!(o[0].state, "resolved");
        assert_eq!(o[0].components, ["archive"]);
        assert_eq!(o[0].summary, "Hello x second line");
        assert_eq!(o[0].resolved_at.as_deref(), Some("2026-12-01T11:00:00Z"));
        assert_eq!(o[1].state, "open");
        assert_eq!(o[1].summary, "");
        assert!(parse_issues(&json!({"message": "rate limited"})).is_empty());
    }

    #[test]
    fn summary_is_one_short_plain_paragraph() {
        assert_eq!(first_paragraph(""), "");
        assert_eq!(first_paragraph("\n\n# Title\n\nbody"), "Title");
        let s = first_paragraph(&"word ".repeat(200));
        assert_eq!(s.chars().count(), 280);
        assert!(s.ends_with('…'));
    }
}

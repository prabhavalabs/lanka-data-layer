//! The public health summary behind `GET /v2/status` (07 §10).
//!
//! `measure_db` reads raw numbers (database, store volume, worker, the daily
//! archive job, gazette freshness, source freshness, backups) into
//! [`Measurements`]; [`evaluate`] is a pure function that turns them into one
//! [`Component`] per row of the status page (a stable `code` plus `params`, so
//! the UI owns the words and can translate them) and the `overall` states.
//! Every threshold is unit-tested without a database. Nothing here carries a
//! secret, a path, a host name or an error text.
//!
//! States: `ok`, `degraded`, `failing`, `unknown` (not measurable here, for
//! example no blob store mounted; `unknown` never changes an overall state).
//!
//! `overall` (the operator and probe view):
//! - `failing` — `database`, `store` or `worker` is failing;
//! - `degraded` — any of those, or `archive`, is degraded or failing;
//! - `ok` otherwise.
//!
//! `public_overall` (what a visitor would notice): `failing` only when
//! `database` or `store` is failing; `degraded` when anything else, source
//! freshness included, is not ok; else `ok`.
//!
//! `freshness` (source staleness) and `backups` are shown as components but
//! never change `overall`: overdue sources are normal upstream noise, and
//! backups are monitored elsewhere.

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::archive_licence::{Licence, classify};
use crate::status::{Backups, SourceCounts};

/// Database `SELECT 1` slower than this is `degraded` (unreachable is `failing`).
pub const DB_SLOW_MS: f64 = 500.0;
/// Free space on the store volume: below this is `degraded`, below the next `failing`.
pub const STORE_FREE_DEGRADED_PCT: f64 = 10.0;
pub const STORE_FREE_FAILING_PCT: f64 = 5.0;
/// The worker ticks every 60 s: a heartbeat older than this is `degraded`, older than the next `failing`.
pub const TICK_DEGRADED_S: f64 = 180.0;
pub const TICK_FAILING_S: f64 = 300.0;
/// Jobs that ended `failed` in the last 24 h: `degraded` from the first, `failing` from the second.
pub const FAILED_24H_DEGRADED: i64 = 5;
pub const FAILED_24H_FAILING: i64 = 25;
/// Oldest runnable queued job: older than this is `degraded`, older than the next `failing`.
pub const QUEUE_DEGRADED_S: f64 = 6.0 * 3600.0;
pub const QUEUE_FAILING_S: f64 = 24.0 * 3600.0;
/// The daily archive job: no success within this long is `degraded`.
pub const ARCHIVE_STALE_H: f64 = 36.0;
/// Unarchived staging files fetched after the last successful mirror run and older
/// than this degrade the `archive` component.
pub const ARCHIVE_STAGING_STALE_H: f64 = 36.0;
/// Default primary collection mirrored by the daily archive job.
pub const DEFAULT_ARCHIVE_COLLECTION: &str = "lk-gazette-extraordinary";
/// A run claimed longer ago than this and still running is `degraded` (stuck).
pub const ARCHIVE_RUNNING_MAX_H: f64 = 6.0;
/// Newest gazette issued longer ago than this is `degraded`.
pub const GAZETTE_STALE_DAYS: i64 = 21;
/// Last successful incremental harvest older than this is `degraded`.
pub const HARVEST_STALE_H: f64 = 48.0;
/// A backup older than this is `degraded` (shown only; see the module docs).
pub const BACKUP_STALE_H: f64 = 36.0;

/// Component or overall state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Degraded,
    Failing,
    Unknown,
}

impl State {
    fn rank(self) -> u8 {
        match self {
            Self::Unknown | Self::Ok => 0,
            Self::Degraded => 1,
            Self::Failing => 2,
        }
    }

    /// Worst of two (`unknown` loses to everything).
    #[must_use]
    pub fn worse(self, o: Self) -> Self {
        if o.rank() > self.rank() { o } else { self }
    }
}

/// The last run of the archive maintenance job.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveRun {
    /// queued | running | succeeded | failed | cancelled
    pub state: String,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// The job's `result` (counts); null unless it succeeded.
    pub result: Option<Value>,
}

/// Parses `LANKA_ARCHIVE_EXTRA` (`collection=owner/name,…`) into
/// `(collection, owner/name, repo_name)` tuples. Entries without a valid
/// `collection=owner/name` or with a duplicate collection or repository are
/// logged and skipped, matching the worker's archive config.
#[must_use]
pub fn parse_archive_extra(spec: &str) -> Vec<(String, String, String)> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((collection, repo)) = part.split_once('=') else {
            tracing::warn!(
                entry = part,
                "LANKA_ARCHIVE_EXTRA: expected collection=owner/name"
            );
            continue;
        };
        let (collection, repo) = (collection.trim(), repo.trim());
        let name = repo
            .split_once('/')
            .filter(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'))
            .map(|(_, name)| name);
        let (Some(name), false) = (name, collection.is_empty()) else {
            tracing::warn!(
                entry = part,
                "LANKA_ARCHIVE_EXTRA: expected collection=owner/name"
            );
            continue;
        };
        if out.iter().any(|(c, r, _)| c == collection || r == repo) {
            tracing::warn!(
                entry = part,
                "LANKA_ARCHIVE_EXTRA: a collection or repository listed twice"
            );
            continue;
        }
        out.push((collection.to_owned(), repo.to_owned(), name.to_owned()));
    }
    out
}

/// The document collections mirrored by the daily archive job: the primary
/// collection (`LANKA_ARCHIVE_COLLECTION`, default [`DEFAULT_ARCHIVE_COLLECTION`])
/// plus every valid collection in `LANKA_ARCHIVE_EXTRA`, deduplicated.
#[must_use]
pub fn archived_collections_value(collection: Option<&str>, extra: Option<&str>) -> Vec<String> {
    let primary = collection
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_ARCHIVE_COLLECTION);
    let mut out = vec![primary.to_owned()];
    if let Some(spec) = extra {
        for (c, _, _) in parse_archive_extra(spec) {
            if !out.iter().any(|existing| existing == &c) {
                out.push(c);
            }
        }
    }
    out
}

/// Reads the mirrored document collections from `LANKA_ARCHIVE_COLLECTION` and
/// `LANKA_ARCHIVE_EXTRA` (the same variables the worker uses).
#[must_use]
pub fn archived_collections_from_env() -> Vec<String> {
    archived_collections_value(
        std::env::var("LANKA_ARCHIVE_COLLECTION").ok().as_deref(),
        std::env::var("LANKA_ARCHIVE_EXTRA").ok().as_deref(),
    )
}

/// Totals of the gazette archive and store storage classes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArchiveTotals {
    pub documents: i64,
    pub files: i64,
    pub files_mirrored: i64,
    pub files_pending: i64,
    pub files_failed: i64,
    /// `ok` files (PDFs of archived collections and allowlisted source artifacts)
    /// not yet verified on GitHub.
    pub staging_files: i64,
    /// Bytes of those unverified `ok` files.
    pub staging_bytes: i64,
    /// `fetched_at` of the oldest staging file fetched after the mirror's last
    /// successful run, for the 36 h staleness check.
    pub oldest_staging_at: Option<DateTime<Utc>>,
    /// Verified blobs still marked local in the store (evictable cache).
    pub cache_bytes: i64,
    /// Source artifacts whose licence the public allowlist refuses and no archive holds yet.
    pub unarchivable_bytes: i64,
}

/// One of the last 30 days of the archive job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ArchiveDay {
    pub date: NaiveDate,
    /// added | no_change | failed | not_run
    pub status: &'static str,
    pub added: i64,
}

/// Everything `evaluate` needs. `None` means "could not be measured".
#[derive(Debug, Clone, Default)]
pub struct Measurements {
    pub uptime_s: u64,
    pub db_latency_ms: Option<f64>,
    /// Whether the queries below ran (false when the database is down).
    pub queries_ok: bool,
    pub store_configured: bool,
    pub store_reachable: bool,
    pub store_free_pct: Option<f64>,
    pub worker_tick_age_s: Option<f64>,
    pub jobs_failed_24h: i64,
    pub jobs_queued: i64,
    pub oldest_queued_age_s: Option<f64>,
    pub archive_last: Option<ArchiveRun>,
    pub archive_last_ok_at: Option<DateTime<Utc>>,
    /// Last `docs_archive` run that succeeded with the GitHub mirror enabled
    /// (`mirror` present and not `skipped`).
    pub archive_mirror_last_ok_at: Option<DateTime<Utc>>,
    pub archive_totals: Option<ArchiveTotals>,
    pub archive_days: Vec<ArchiveDay>,
    pub gazette: Option<Gazette>,
    pub last_harvest_ok_at: Option<DateTime<Utc>>,
    pub sources: Option<SourceCounts>,
    /// (source id, seconds since its last success) of the longest-overdue source.
    pub oldest_overdue: Option<(String, f64)>,
    pub backups: Option<Backups>,
    pub data_version: Option<String>,
}

/// The newest gazette in the archive.
#[derive(Debug, Clone, Serialize, ToSchema, PartialEq, Eq)]
pub struct Gazette {
    pub doc_id: String,
    pub number: Option<String>,
    pub issued_on: NaiveDate,
    /// When the harvester first saw it.
    pub first_seen_at: DateTime<Utc>,
}

/// One row of the status page.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Component {
    /// api | database | store | worker | archive | freshness | backups
    pub id: &'static str,
    pub state: State,
    /// When the component entered this state, where that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<DateTime<Utc>>,
    /// Stable code of the sentence the UI shows (`worker_tick_old`, …).
    pub code: &'static str,
    #[schema(value_type = Object)]
    pub params: Value,
}

/// One rule that fired.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Reason {
    pub component: &'static str,
    pub code: &'static str,
    #[schema(value_type = Object)]
    pub params: Value,
    /// English sentence, for a reader without the UI's message files.
    pub text: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiSection {
    pub uptime_s: u64,
    pub engine_version: String,
    pub git_rev: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DatabaseSection {
    pub ok: bool,
    pub latency_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct StoreSection {
    pub ok: bool,
    pub free_pct: Option<f64>,
}

/// The daily gazette archive run and the archive's size.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ArchiveSection {
    pub collection: &'static str,
    pub last_run_at: Option<DateTime<Utc>>,
    /// succeeded | no_change | failed | running; null if it never ran
    pub last_run_status: Option<&'static str>,
    pub last_success_at: Option<DateTime<Utc>>,
    pub last_success_age_h: Option<f64>,
    pub added_last_run: Option<i64>,
    /// Counts of the last successful run (`harvest_new`, `mirror_uploaded`, …).
    #[schema(value_type = Object)]
    pub counts: Value,
    pub documents: Option<i64>,
    pub latest_gazette: Option<Gazette>,
    pub newest_issued_on: Option<NaiveDate>,
    /// Days since the newest gazette was issued.
    pub latest_gazette_age_days: Option<i64>,
    /// Hours since the newest document was first harvested.
    pub newest_document_age_h: Option<f64>,
    pub last_harvest_ok_at: Option<DateTime<Utc>>,
    pub last_harvest_age_h: Option<f64>,
    pub files: Option<i64>,
    pub files_mirrored: Option<i64>,
    pub files_pending: Option<i64>,
    pub files_failed: Option<i64>,
    /// `ok` files (PDFs and allowlisted source artifacts) not yet verified on GitHub.
    pub staging_files: Option<i64>,
    /// Bytes of those unverified `ok` files.
    pub staging_bytes: Option<i64>,
    /// Verified blobs still marked local in the store (evictable cache).
    pub cache_bytes: Option<i64>,
    /// Source artifacts whose licence the public allowlist refuses and no archive holds yet.
    pub unarchivable_bytes: Option<i64>,
    /// `off` when the last run skipped the GitHub mirror (no token on this
    /// deployment: harvest still runs, so the archive is judged on harvest);
    /// `on` when it mirrored; null when there is no run to tell from. While
    /// `off`, `files_mirrored` stays low by design and is not a fault.
    pub mirror: Option<&'static str>,
    /// The last 30 days, oldest first.
    pub days: Vec<ArchiveDay>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FreshnessSection {
    pub oldest_overdue_source: Option<String>,
    pub oldest_overdue_age_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Version {
    pub git_rev: String,
    pub data_version: Option<String>,
    pub engine_version: String,
}

/// The evaluated summary.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HealthReport {
    /// ok | degraded | failing (the operator and probe view)
    pub overall: State,
    /// ok | degraded | failing (what a visitor would notice)
    pub public_overall: State,
    /// One entry per rule that fired, worst first.
    pub reasons: Vec<Reason>,
    pub generated_at: DateTime<Utc>,
    /// In the order of the status page rows.
    pub components: Vec<Component>,
    pub api: ApiSection,
    pub database: DatabaseSection,
    pub store: StoreSection,
    pub archive: ArchiveSection,
    pub freshness: FreshnessSection,
    pub version: Version,
}

#[allow(clippy::cast_precision_loss)]
fn secs(now: DateTime<Utc>, t: DateTime<Utc>) -> f64 {
    (now - t).num_milliseconds() as f64 / 1000.0
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// A rule that fired: state, component code, params and an English sentence.
struct Fired {
    state: State,
    code: &'static str,
    params: Value,
    text: String,
}

fn fired(state: State, code: &'static str, params: Value, text: impl Into<String>) -> Fired {
    Fired {
        state,
        code,
        params,
        text: text.into(),
    }
}

/// Picks the component's state and code from the rules that fired (first worst wins)
/// and records them as reasons; `ok_code` supplies the code when nothing fired.
fn settle(
    id: &'static str,
    rules: Vec<Fired>,
    ok_code: &'static str,
    ok_params: Value,
    reasons: &mut Vec<Reason>,
) -> (State, &'static str, Value) {
    let mut best: Option<usize> = None;
    for (i, r) in rules.iter().enumerate() {
        if best.is_none_or(|b| r.state.rank() > rules[b].state.rank()) {
            best = Some(i);
        }
    }
    let out = best.map_or((State::Ok, ok_code, ok_params), |b| {
        (rules[b].state, rules[b].code, rules[b].params.clone())
    });
    for r in rules {
        reasons.push(Reason {
            component: id,
            code: r.code,
            params: r.params,
            text: r.text,
        });
    }
    out
}

/// `off` when the run recorded `mirror.skipped`, `on` when it recorded a
/// mirror report, null when there is no successful run to tell from.
fn mirror_state(last: Option<&ArchiveRun>) -> Option<&'static str> {
    let mirror = last?.result.as_ref()?.get("mirror")?;
    Some(if mirror.get("skipped").is_some() {
        "off"
    } else {
        "on"
    })
}

fn archive_counts(r: &Value) -> Value {
    let n = |path: &[&str]| -> Option<i64> {
        let mut v = r;
        for p in path {
            v = v.get(p)?;
        }
        v.as_i64()
    };
    let s = |path: &[&str]| -> Option<&str> {
        let mut v = r;
        for p in path {
            v = v.get(p)?;
        }
        v.as_str()
    };
    let mut counts = json!({
        "harvest_new": n(&["harvest", "new"]),
        "harvest_changed": n(&["harvest", "changed"]),
        "harvest_files_failed": n(&["harvest", "files_failed"]),
        "text_done": n(&["text", "text_done"]),
        "mirror_uploaded": n(&["mirror", "uploaded"]),
        "mirror_failed": n(&["mirror", "failed"]),
        "sources_uploaded": n(&["sources", "uploaded"]),
        "sources_failed": n(&["sources", "failed"]),
        "sweep_pruned": n(&["sweep", "pruned"]),
    });
    if let Some(reason) = s(&["sweep", "skipped"]) {
        counts["sweep_skipped"] = json!(reason);
    }
    counts
}

/// Pure: measurements in, states out.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn evaluate(m: &Measurements, now: DateTime<Utc>, git_rev: &str) -> HealthReport {
    let mut reasons: Vec<Reason> = Vec::new();
    let mut components: Vec<Component> = Vec::new();

    // ── api: it answered, so it is ok ──
    components.push(Component {
        id: "api",
        state: State::Ok,
        since: None,
        code: "api_ok",
        params: json!({ "uptime_s": m.uptime_s }),
    });

    // ── database ──
    let db_rules = match m.db_latency_ms {
        None => vec![fired(
            State::Failing,
            "db_down",
            json!({}),
            "database unreachable",
        )],
        Some(l) if l > DB_SLOW_MS => vec![fired(
            State::Degraded,
            "db_slow",
            json!({ "latency_ms": l }),
            format!("database slow ({l:.0} ms)"),
        )],
        Some(_) => vec![],
    };
    let (db_state, db_code, db_params) = settle(
        "database",
        db_rules,
        "db_ok",
        json!({ "latency_ms": m.db_latency_ms }),
        &mut reasons,
    );
    components.push(Component {
        id: "database",
        state: db_state,
        since: None,
        code: db_code,
        params: db_params,
    });

    // ── store ──
    let free = m.store_free_pct.map(round1);
    let (store_state, store_code, store_params) = if !m.store_configured {
        (State::Unknown, "store_not_configured", json!({}))
    } else if !m.store_reachable {
        settle(
            "store",
            vec![fired(
                State::Failing,
                "store_unreadable",
                json!({}),
                "blob store not reachable",
            )],
            "store_ok",
            json!({}),
            &mut reasons,
        )
    } else {
        let rules = match m.store_free_pct {
            Some(f) if f < STORE_FREE_FAILING_PCT => vec![fired(
                State::Failing,
                "store_disk_high",
                json!({ "free_pct": free }),
                format!("store volume {f:.0} % free"),
            )],
            Some(f) if f < STORE_FREE_DEGRADED_PCT => vec![fired(
                State::Degraded,
                "store_disk_high",
                json!({ "free_pct": free }),
                format!("store volume {f:.0} % free"),
            )],
            _ => vec![],
        };
        settle(
            "store",
            rules,
            "store_ok",
            json!({ "free_pct": free, "used_pct": free.map(|f| round1(100.0 - f)) }),
            &mut reasons,
        )
    };
    components.push(Component {
        id: "store",
        state: store_state,
        since: None,
        code: store_code,
        params: store_params,
    });

    // ── worker ──
    let (worker_state, worker_code, worker_params, worker_since) = if m.queries_ok {
        let mut rules = Vec::new();
        match m.worker_tick_age_s {
            None => rules.push(fired(
                State::Failing,
                "worker_no_leader",
                json!({}),
                "worker has never ticked",
            )),
            Some(a) if a > TICK_FAILING_S => rules.push(fired(
                State::Failing,
                "worker_tick_old",
                json!({ "age_s": a.round() }),
                format!("worker heartbeat {a:.0} s old"),
            )),
            Some(a) if a > TICK_DEGRADED_S => rules.push(fired(
                State::Degraded,
                "worker_tick_old",
                json!({ "age_s": a.round() }),
                format!("worker heartbeat {a:.0} s old"),
            )),
            Some(_) => {}
        }
        if let Some(a) = m.oldest_queued_age_s {
            let p = json!({ "queued": m.jobs_queued, "oldest_age_s": a.round() });
            let text = format!("oldest queued job waits {:.1} h", a / 3600.0);
            if a > QUEUE_FAILING_S {
                rules.push(fired(State::Failing, "worker_queue_waiting", p, text));
            } else if a > QUEUE_DEGRADED_S {
                rules.push(fired(State::Degraded, "worker_queue_waiting", p, text));
            }
        }
        let fp = json!({ "failed_24h": m.jobs_failed_24h });
        let ft = format!("{} jobs failed in 24 h", m.jobs_failed_24h);
        if m.jobs_failed_24h >= FAILED_24H_FAILING {
            rules.push(fired(State::Failing, "worker_jobs_failed", fp, ft));
        } else if m.jobs_failed_24h >= FAILED_24H_DEGRADED {
            rules.push(fired(State::Degraded, "worker_jobs_failed", fp, ft));
        }
        let (s, c, p) = settle(
            "worker",
            rules,
            "worker_ok",
            json!({
                "queued": m.jobs_queued,
                "oldest_age_s": m.oldest_queued_age_s.map(f64::round),
                "failed_24h": m.jobs_failed_24h,
                "heartbeat_age_s": m.worker_tick_age_s.map(round1),
            }),
            &mut reasons,
        );
        #[allow(clippy::cast_possible_truncation)]
        let since = m
            .worker_tick_age_s
            .map(|a| now - chrono::Duration::milliseconds((a * 1000.0) as i64))
            .filter(|_| s != State::Ok);
        (s, c, p, since)
    } else {
        (State::Unknown, "worker_unknown", json!({}), None)
    };
    components.push(Component {
        id: "worker",
        state: worker_state,
        since: worker_since,
        code: worker_code,
        params: worker_params,
    });

    // ── archive: the daily job, and whether gazettes keep arriving ──
    let archive_age_h = m.archive_last_ok_at.map(|t| secs(now, t) / 3600.0);
    let harvest_age_h = m.last_harvest_ok_at.map(|t| secs(now, t) / 3600.0);
    let gazette_age_days = m
        .gazette
        .as_ref()
        .map(|g| (now.date_naive() - g.issued_on).num_days());
    let added_last = m
        .archive_last
        .as_ref()
        .and_then(|l| l.result.as_ref())
        .and_then(|r| r.pointer("/harvest/new"))
        .and_then(Value::as_i64);
    let last_status: Option<&'static str> =
        m.archive_last
            .as_ref()
            .and_then(|l| match l.state.as_str() {
                "running" | "queued" => Some("running"),
                "failed" | "cancelled" => Some("failed"),
                "succeeded" => Some(if added_last.unwrap_or(0) > 0 {
                    "succeeded"
                } else {
                    "no_change"
                }),
                _ => None,
            });
    let last_run_at = m
        .archive_last
        .as_ref()
        .and_then(|l| l.finished_at.or(l.started_at));
    let mirror = mirror_state(m.archive_last.as_ref());
    let (archive_state, archive_code, archive_params) = if !m.queries_ok || m.archive_last.is_none()
    {
        // database down, or never scheduled on this deployment
        (State::Unknown, "archive_unknown", json!({}))
    } else {
        let mut rules = Vec::new();
        if last_status == Some("failed") {
            rules.push(fired(
                State::Degraded,
                "archive_failed",
                json!({ "last_run_at": last_run_at }),
                "last archive run failed",
            ));
        }
        if m.archive_last.as_ref().is_some_and(|l| {
            l.state == "running"
                && l.started_at
                    .is_some_and(|t| secs(now, t) / 3600.0 > ARCHIVE_RUNNING_MAX_H)
        }) {
            rules.push(fired(
                State::Degraded,
                "archive_behind",
                json!({ "age_h": archive_age_h.map(round1) }),
                format!("archive run stuck for over {ARCHIVE_RUNNING_MAX_H} h"),
            ));
        }
        if archive_age_h.is_none_or(|h| h > ARCHIVE_STALE_H) {
            rules.push(fired(
                State::Degraded,
                "archive_behind",
                json!({ "age_h": archive_age_h.map(round1) }),
                format!("no successful archive run in {ARCHIVE_STALE_H} h"),
            ));
        }
        if mirror != Some("off")
            && let Some(mirror_ok_at) = m.archive_mirror_last_ok_at
            && let Some(t) = m.archive_totals
            && t.staging_files > 0
            && let Some(oldest) = t.oldest_staging_at
            && oldest > mirror_ok_at
        {
            let age_h = secs(now, oldest) / 3600.0;
            if age_h > ARCHIVE_STAGING_STALE_H {
                rules.push(fired(
                    State::Degraded,
                    "archive_behind",
                    json!({
                        "staging_files": t.staging_files,
                        "staging_age_h": round1(age_h),
                    }),
                    format!(
                        "{} files unarchived for over {ARCHIVE_STAGING_STALE_H} h",
                        t.staging_files
                    ),
                ));
            }
        }
        if m.gazette.is_some() {
            if let Some(d) = gazette_age_days.filter(|d| *d > GAZETTE_STALE_DAYS) {
                rules.push(fired(
                    State::Degraded,
                    "archive_behind",
                    json!({ "newest_age_days": d }),
                    format!("newest gazette issued {d} days ago"),
                ));
            }
            if harvest_age_h.is_none_or(|h| h > HARVEST_STALE_H) {
                rules.push(fired(
                    State::Degraded,
                    "archive_behind",
                    json!({ "harvest_age_h": harvest_age_h.map(round1) }),
                    format!("no successful harvest in {HARVEST_STALE_H} h"),
                ));
            }
        }
        let ok_code = if last_status == Some("no_change") {
            "archive_no_change"
        } else {
            "archive_ok"
        };
        settle(
            "archive",
            rules,
            ok_code,
            json!({
                "last_run_at": last_run_at,
                "added": added_last,
                "newest_issued_on": m.gazette.as_ref().map(|g| g.issued_on),
            }),
            &mut reasons,
        )
    };
    components.push(Component {
        id: "archive",
        state: archive_state,
        since: last_run_at.filter(|_| archive_state != State::Unknown),
        code: archive_code,
        params: archive_params,
    });

    // ── freshness of sources (shown; never part of `overall`) ──
    let (fresh_state, fresh_code, fresh_params) = match &m.sources {
        None => (State::Unknown, "freshness_unknown", json!({})),
        Some(s) => {
            let p = json!({
                "fresh": s.fresh, "due": s.due, "overdue": s.overdue,
                "failing": s.failing, "schedulable": s.schedulable,
            });
            if s.failing > 0 {
                (State::Degraded, "freshness_failing", p)
            } else if s.overdue > 0 {
                (State::Degraded, "freshness_overdue", p)
            } else {
                (State::Ok, "freshness_ok", p)
            }
        }
    };
    components.push(Component {
        id: "freshness",
        state: fresh_state,
        since: None,
        code: fresh_code,
        params: fresh_params,
    });

    // ── backups (shown; never part of `overall`) ──
    let (bk_state, bk_code, bk_params) = match &m.backups {
        Some(b) if !b.enabled => (State::Unknown, "backups_off", json!({})),
        Some(b) if b.configured => {
            let old =
                |t: Option<DateTime<Utc>>| t.is_none_or(|t| secs(now, t) / 3600.0 > BACKUP_STALE_H);
            let p =
                json!({ "pg_last_ok_at": b.pg_last_ok_at, "store_last_ok_at": b.store_last_ok_at });
            if old(b.pg_last_ok_at) || old(b.store_last_ok_at) {
                (State::Degraded, "backups_old", p)
            } else {
                (State::Ok, "backups_ok", p)
            }
        }
        Some(_) => (State::Unknown, "backups_not_configured", json!({})),
        None => (State::Unknown, "backups_unknown", json!({})),
    };
    components.push(Component {
        id: "backups",
        state: bk_state,
        since: None,
        code: bk_code,
        params: bk_params,
    });

    // ── overall ──
    let operator = [db_state, store_state, worker_state];
    let overall = if operator.contains(&State::Failing) {
        State::Failing
    } else if operator
        .iter()
        .chain([&archive_state])
        .any(|s| *s == State::Degraded)
    {
        State::Degraded
    } else {
        State::Ok
    };
    let public_overall = if db_state == State::Failing || store_state == State::Failing {
        State::Failing
    } else if components.iter().any(|c| c.state.rank() > 0) {
        State::Degraded
    } else {
        State::Ok
    };
    // worst first (stable among equals)
    let rank_of = |r: &Reason| {
        components
            .iter()
            .find(|c| c.id == r.component)
            .map_or(0, |c| c.state.rank())
    };
    reasons.sort_by_key(|r| std::cmp::Reverse(rank_of(r)));

    HealthReport {
        overall,
        public_overall,
        reasons,
        generated_at: now,
        components,
        api: ApiSection {
            uptime_s: m.uptime_s,
            engine_version: crate::ENGINE_VERSION.to_owned(),
            git_rev: git_rev.to_owned(),
        },
        database: DatabaseSection {
            ok: m.db_latency_ms.is_some(),
            latency_ms: m.db_latency_ms,
        },
        store: StoreSection {
            ok: m.store_configured && m.store_reachable,
            free_pct: free,
        },
        archive: ArchiveSection {
            collection: "lk-gazette-extraordinary",
            last_run_at,
            last_run_status: last_status,
            last_success_at: m.archive_last_ok_at,
            last_success_age_h: archive_age_h.map(round1),
            added_last_run: added_last,
            counts: m
                .archive_last
                .as_ref()
                .and_then(|l| l.result.as_ref())
                .map_or(Value::Null, archive_counts),
            documents: m.archive_totals.map(|t| t.documents),
            latest_gazette: m.gazette.clone(),
            newest_issued_on: m.gazette.as_ref().map(|g| g.issued_on),
            latest_gazette_age_days: gazette_age_days,
            newest_document_age_h: m
                .gazette
                .as_ref()
                .map(|g| round1(secs(now, g.first_seen_at) / 3600.0)),
            last_harvest_ok_at: m.last_harvest_ok_at,
            last_harvest_age_h: harvest_age_h.map(round1),
            files: m.archive_totals.map(|t| t.files),
            files_mirrored: m.archive_totals.map(|t| t.files_mirrored),
            files_pending: m.archive_totals.map(|t| t.files_pending),
            files_failed: m.archive_totals.map(|t| t.files_failed),
            staging_files: m.archive_totals.map(|t| t.staging_files),
            staging_bytes: m.archive_totals.map(|t| t.staging_bytes),
            cache_bytes: m.archive_totals.map(|t| t.cache_bytes),
            unarchivable_bytes: m.archive_totals.map(|t| t.unarchivable_bytes),
            mirror,
            days: m.archive_days.clone(),
        },
        freshness: FreshnessSection {
            oldest_overdue_source: m.oldest_overdue.as_ref().map(|(s, _)| s.clone()),
            oldest_overdue_age_s: m.oldest_overdue.as_ref().map(|(_, a)| a.round()),
        },
        version: Version {
            git_rev: git_rev.to_owned(),
            data_version: m.data_version.clone(),
            engine_version: crate::ENGINE_VERSION.to_owned(),
        },
    }
}

type TickRow = (Option<DateTime<Utc>>, i64, i64, Option<f64>);
type ArchiveRow = (
    String,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<Value>,
);
type GazetteRow = (String, Option<String>, NaiveDate, DateTime<Utc>);
type DayRow = (NaiveDate, i64, i64, i64);

#[derive(sqlx::FromRow)]
struct DocTotalsRow {
    documents: i64,
    files: i64,
    files_mirrored: i64,
    files_pending: i64,
    files_failed: i64,
    staging_files: i64,
    staging_bytes: i64,
    oldest_staging_at: Option<DateTime<Utc>>,
    cache_bytes: i64,
}

#[derive(sqlx::FromRow)]
struct SourceStorageRow {
    licence_id: String,
    licence_status: String,
    redistribution: String,
    non_commercial: bool,
    unverified_files: i64,
    unverified_bytes: i64,
    oldest_unverified_at: Option<DateTime<Utc>>,
    verified_local_bytes: i64,
}

/// Fills the database-backed measurements (`queries_ok` stays false when a core query
/// fails; each is bounded by 3 s), counting staging files for the default primary
/// collection only. `uptime_s`, `db_latency_ms`, the store fields, `sources`, `backups`
/// and `data_version` are the caller's.
pub async fn measure_db(pool: &PgPool, m: &mut Measurements) {
    let default = [DEFAULT_ARCHIVE_COLLECTION.to_owned()];
    measure_db_with_collections(pool, m, &default).await;
}

/// Like [`measure_db`], scoping `staging_files`, `staging_bytes` and the 36 h
/// staleness watermark to `archived_collections` (the collections the worker mirrors:
/// `LANKA_ARCHIVE_COLLECTION` plus `LANKA_ARCHIVE_EXTRA`).
#[allow(clippy::too_many_lines)]
pub async fn measure_db_with_collections(
    pool: &PgPool,
    m: &mut Measurements,
    archived_collections: &[String],
) {
    let t = std::time::Duration::from_secs(3);
    let worker = tokio::time::timeout(
        t,
        sqlx::query_as::<_, TickRow>(
            "SELECT (SELECT max(last_tick_at) FROM ops.workers WHERE lane = 'batch'),
                    (SELECT count(*) FROM ops.jobs
                      WHERE state = 'failed' AND finished_at > now() - interval '24 hours'),
                    (SELECT count(*) FROM ops.jobs WHERE state = 'queued' AND run_after <= now()),
                    (SELECT extract(epoch FROM now() - min(run_after))::float8 FROM ops.jobs
                      WHERE state = 'queued' AND run_after <= now())",
        )
        .fetch_one(pool),
    );
    let archive = tokio::time::timeout(
        t,
        sqlx::query_as::<_, ArchiveRow>(
            "SELECT state, started_at, finished_at, result FROM ops.jobs
             WHERE kind = 'maintenance' AND payload ->> 'task' = 'docs_archive'
             ORDER BY id DESC LIMIT 1",
        )
        .fetch_optional(pool),
    );
    let archive_ok = tokio::time::timeout(
        t,
        sqlx::query_as::<_, (Option<DateTime<Utc>>, Option<DateTime<Utc>>)>(
            "SELECT max(finished_at),
                    max(finished_at) FILTER (WHERE result -> 'mirror' IS NOT NULL
                                               AND result -> 'mirror' -> 'skipped' IS NULL)
               FROM ops.jobs
              WHERE kind = 'maintenance' AND payload ->> 'task' = 'docs_archive' AND state = 'succeeded'",
        )
        .fetch_one(pool),
    );
    let gazette = tokio::time::timeout(
        t,
        sqlx::query_as::<_, GazetteRow>(
            "SELECT doc_id, number, issued_on, first_seen_at FROM docs.documents
             WHERE withdrawn_at IS NULL ORDER BY issued_on DESC, first_seen_at DESC LIMIT 1",
        )
        .fetch_optional(pool),
    );
    let harvest = tokio::time::timeout(
        t,
        sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
            "SELECT max(finished_at) FROM docs.harvests
             WHERE error IS NULL AND finished_at IS NOT NULL AND mode = 'incremental'",
        )
        .fetch_one(pool),
    );
    let totals = tokio::time::timeout(
        t,
        sqlx::query_as::<_, DocTotalsRow>(
            "WITH last_mirror_ok AS (
                 SELECT max(finished_at) AS at
                   FROM ops.jobs
                  WHERE kind = 'maintenance'
                    AND payload ->> 'task' = 'docs_archive'
                    AND state = 'succeeded'
                    AND result -> 'mirror' IS NOT NULL
                    AND result -> 'mirror' -> 'skipped' IS NULL
             )
             SELECT (SELECT count(*) FROM docs.documents WHERE withdrawn_at IS NULL) AS documents,
                    count(*) AS files,
                    count(*) FILTER (WHERE f.mirror_verified_at IS NOT NULL) AS files_mirrored,
                    count(*) FILTER (WHERE f.status = 'pending') AS files_pending,
                    count(*) FILTER (WHERE f.status IN ('failed', 'corrupt')) AS files_failed,
                    count(*) FILTER (WHERE d.collection = ANY($1)
                                       AND f.status = 'ok'
                                       AND (f.mirror_verified_at IS NULL
                                            OR f.mirror_sha256 IS DISTINCT FROM f.sha256)) AS staging_files,
                    coalesce(sum(f.bytes) FILTER (WHERE d.collection = ANY($1)
                                                    AND f.status = 'ok'
                                                    AND (f.mirror_verified_at IS NULL
                                                         OR f.mirror_sha256 IS DISTINCT FROM f.sha256)), 0)::bigint AS staging_bytes,
                    min(f.fetched_at) FILTER (WHERE d.collection = ANY($1)
                                                AND f.status = 'ok'
                                                AND (f.mirror_verified_at IS NULL
                                                     OR f.mirror_sha256 IS DISTINCT FROM f.sha256)
                                                AND f.fetched_at > lm.at) AS oldest_staging_at,
                    (SELECT coalesce(sum(b), 0)::bigint
                       FROM (SELECT max(f2.bytes) AS b
                               FROM docs.files f2
                              WHERE f2.status = 'ok'
                                AND f2.mirror_verified_at IS NOT NULL
                                AND f2.sha256 IS NOT NULL
                                AND f2.mirror_sha256 = f2.sha256
                                AND f2.local
                              GROUP BY f2.sha256) dedup) AS cache_bytes
               FROM docs.files f
               JOIN docs.documents d USING (doc_id)
               CROSS JOIN last_mirror_ok lm",
        )
        .bind(archived_collections)
        .fetch_one(pool),
    );
    let source_storage = tokio::time::timeout(
        t,
        sqlx::query_as::<_, SourceStorageRow>(
            "WITH last_mirror_ok AS (
                 SELECT max(finished_at) AS at
                   FROM ops.jobs
                  WHERE kind = 'maintenance'
                    AND payload ->> 'task' = 'docs_archive'
                    AND state = 'succeeded'
                    AND result -> 'mirror' IS NOT NULL
                    AND result -> 'mirror' -> 'skipped' IS NULL
             ),
             portrait_shas AS (
                 SELECT sha256 FROM civic.person_media
                 UNION
                 SELECT d.value AS sha256
                   FROM civic.person_media m
                   CROSS JOIN LATERAL jsonb_each_text(m.derivatives) d
                  WHERE d.value IS NOT NULL
             ),
             active_artifacts AS MATERIALIZED (
                 SELECT a.source_id,
                        encode(a.sha256, 'hex') AS sha_hex,
                        a.bytes,
                        a.fetched_at,
                        a.mirror_verified_at,
                        a.mirror_sha256,
                        a.local
                   FROM ops.artifacts a
                  WHERE a.purged_at IS NULL
             ),
             doc_shared AS (
                 SELECT f.sha256
                   FROM docs.files f
                  WHERE f.sha256 IS NOT NULL
                    AND EXISTS (SELECT 1 FROM active_artifacts a WHERE a.sha_hex = f.sha256)
                  GROUP BY f.sha256
             )
             SELECT s.licence_id,
                    l.status::text AS licence_status,
                    l.redistribution,
                    l.non_commercial,
                    count(*) FILTER (WHERE s.status <> 'retired'
                                       AND (a.mirror_verified_at IS NULL
                                            OR a.mirror_sha256 IS DISTINCT FROM a.sha_hex)) AS unverified_files,
                    coalesce(sum(a.bytes) FILTER (WHERE s.status <> 'retired'
                                                    AND (a.mirror_verified_at IS NULL
                                                         OR a.mirror_sha256 IS DISTINCT FROM a.sha_hex)), 0)::bigint AS unverified_bytes,
                    min(a.fetched_at) FILTER (WHERE s.status <> 'retired'
                                                AND (a.mirror_verified_at IS NULL
                                                     OR a.mirror_sha256 IS DISTINCT FROM a.sha_hex)
                                                AND a.fetched_at > lm.at) AS oldest_unverified_at,
                    coalesce(sum(a.bytes) FILTER (WHERE a.mirror_verified_at IS NOT NULL
                                                    AND a.mirror_sha256 = a.sha_hex
                                                    AND a.local), 0)::bigint AS verified_local_bytes
               FROM active_artifacts a
               CROSS JOIN last_mirror_ok lm
               JOIN catalog.sources s ON s.id = a.source_id
               JOIN catalog.licences l ON l.id = s.licence_id
               LEFT JOIN portrait_shas pm ON pm.sha256 = a.sha_hex
               LEFT JOIN doc_shared ds ON ds.sha256 = a.sha_hex
              WHERE pm.sha256 IS NULL
                AND ds.sha256 IS NULL
              GROUP BY s.licence_id, l.status, l.redistribution, l.non_commercial",
        )
        .fetch_all(pool),
    );
    let days = tokio::time::timeout(
        t,
        sqlx::query_as::<_, DayRow>(
            "SELECT d::date,
                    count(j.id) FILTER (WHERE j.state = 'succeeded'),
                    count(j.id) FILTER (WHERE j.state = 'failed'),
                    coalesce(sum((j.result -> 'harvest' ->> 'new')::bigint) FILTER (WHERE j.state = 'succeeded'), 0)::bigint
             FROM generate_series(current_date - 29, current_date, interval '1 day') d
             LEFT JOIN ops.jobs j ON j.kind = 'maintenance' AND j.payload ->> 'task' = 'docs_archive'
                                 AND j.finished_at >= d AND j.finished_at < d + interval '1 day'
             GROUP BY d ORDER BY d",
        )
        .fetch_all(pool),
    );
    let overdue = tokio::time::timeout(
        t,
        sqlx::query_as::<_, (String, Option<f64>)>(
            "SELECT source_id, extract(epoch FROM now() - last_success_at)::float8
             FROM ops.source_freshness WHERE state = 'overdue'
             ORDER BY last_success_at NULLS LAST LIMIT 1",
        )
        .fetch_optional(pool),
    );
    let (worker, archive, archive_ok, gazette, harvest, totals, source_storage, days, overdue) = tokio::join!(
        worker,
        archive,
        archive_ok,
        gazette,
        harvest,
        totals,
        source_storage,
        days,
        overdue
    );
    let now = Utc::now();
    let (Ok(Ok(w)), Ok(Ok(a)), Ok(Ok(ao)), Ok(Ok(g)), Ok(Ok(h))) =
        (worker, archive, archive_ok, gazette, harvest)
    else {
        tracing::warn!("health queries failed");
        return;
    };
    m.queries_ok = true;
    m.worker_tick_age_s = w.0.map(|t| secs(now, t));
    m.jobs_failed_24h = w.1;
    m.jobs_queued = w.2;
    m.oldest_queued_age_s = w.3;
    m.archive_last = a.map(|(state, started_at, finished_at, result)| ArchiveRun {
        state,
        started_at,
        finished_at,
        result,
    });
    m.archive_last_ok_at = ao.0;
    m.archive_mirror_last_ok_at = ao.1;
    m.gazette = g.map(|(doc_id, number, issued_on, first_seen_at)| Gazette {
        doc_id,
        number,
        issued_on,
        first_seen_at,
    });
    m.last_harvest_ok_at = h;
    // the extras are best-effort: a failure leaves them out, it does not fail the summary
    m.archive_totals = totals.ok().and_then(Result::ok).map(|d| {
        let mut t = ArchiveTotals {
            documents: d.documents,
            files: d.files,
            files_mirrored: d.files_mirrored,
            files_pending: d.files_pending,
            files_failed: d.files_failed,
            staging_files: d.staging_files,
            staging_bytes: d.staging_bytes,
            oldest_staging_at: d.oldest_staging_at,
            cache_bytes: d.cache_bytes,
            unarchivable_bytes: 0,
        };
        if let Some(rows) = source_storage.ok().and_then(Result::ok) {
            for r in rows {
                t.cache_bytes += r.verified_local_bytes;
                let lic = Licence {
                    id: r.licence_id,
                    status: r.licence_status,
                    redistribution: r.redistribution,
                    non_commercial: r.non_commercial,
                };
                if classify(&lic).allowed() {
                    t.staging_files += r.unverified_files;
                    t.staging_bytes += r.unverified_bytes;
                    t.oldest_staging_at = match (t.oldest_staging_at, r.oldest_unverified_at) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                } else {
                    t.unarchivable_bytes += r.unverified_bytes;
                }
            }
        }
        t
    });
    m.archive_days = days
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default()
        .into_iter()
        .map(|(date, ok, failed, added)| ArchiveDay {
            date,
            status: if ok > 0 && added > 0 {
                "added"
            } else if ok > 0 {
                "no_change"
            } else if failed > 0 {
                "failed"
            } else {
                "not_run"
            },
            added,
        })
        .collect();
    m.oldest_overdue = overdue
        .ok()
        .and_then(Result::ok)
        .flatten()
        .and_then(|(s, a)| a.map(|a| (s, a)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn now() -> DateTime<Utc> {
        "2026-12-04T12:00:00Z".parse().expect("ts")
    }

    /// A fully healthy snapshot; each test breaks one thing.
    fn healthy() -> Measurements {
        let n = now();
        Measurements {
            uptime_s: 3600,
            db_latency_ms: Some(2.0),
            queries_ok: true,
            store_configured: true,
            store_reachable: true,
            store_free_pct: Some(60.0),
            worker_tick_age_s: Some(20.0),
            jobs_failed_24h: 0,
            jobs_queued: 0,
            oldest_queued_age_s: None,
            archive_last: Some(ArchiveRun {
                state: "succeeded".into(),
                started_at: Some(n - Duration::hours(10)),
                finished_at: Some(n - Duration::hours(9)),
                result: Some(json!({
                    "harvest": {"new": 3, "changed": 1, "files_failed": 0},
                    "mirror": {"uploaded": 3, "failed": 0},
                })),
            }),
            archive_last_ok_at: Some(n - Duration::hours(9)),
            archive_mirror_last_ok_at: Some(n - Duration::hours(9)),
            archive_totals: Some(ArchiveTotals {
                documents: 10,
                files: 20,
                files_mirrored: 5,
                files_pending: 0,
                files_failed: 1,
                ..ArchiveTotals::default()
            }),
            archive_days: vec![ArchiveDay {
                date: n.date_naive(),
                status: "added",
                added: 3,
            }],
            gazette: Some(Gazette {
                doc_id: "gze-2515-04".into(),
                number: Some("2515".into()),
                issued_on: n.date_naive() - Duration::days(1),
                first_seen_at: n - Duration::hours(9),
            }),
            last_harvest_ok_at: Some(n - Duration::hours(9)),
            sources: Some(SourceCounts {
                fresh: 3,
                due: 18,
                schedulable: 26,
                ..SourceCounts::default()
            }),
            oldest_overdue: None,
            backups: Some(Backups {
                pg_last_ok_at: Some(n - Duration::hours(5)),
                store_last_ok_at: Some(n - Duration::hours(20)),
                drill_last_ok_at: None,
                configured: true,
                enabled: true,
            }),
            data_version: Some("dv1".into()),
        }
    }

    fn run(m: &Measurements) -> HealthReport {
        evaluate(m, now(), "abc123")
    }

    fn comp<'a>(r: &'a HealthReport, id: &str) -> &'a Component {
        r.components.iter().find(|c| c.id == id).expect(id)
    }

    #[test]
    fn healthy_is_ok_and_components_follow_the_page_order() {
        let r = run(&healthy());
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Ok);
        assert!(r.reasons.is_empty(), "{:?}", r.reasons);
        let ids: Vec<_> = r.components.iter().map(|c| c.id).collect();
        assert_eq!(
            ids,
            [
                "api",
                "database",
                "store",
                "worker",
                "archive",
                "freshness",
                "backups"
            ]
        );
        assert!(r.components.iter().all(|c| c.state == State::Ok));
        assert_eq!(comp(&r, "archive").code, "archive_ok");
        assert_eq!(r.archive.counts["harvest_new"], 3);
        assert_eq!(r.archive.added_last_run, Some(3));
        assert_eq!(r.archive.latest_gazette_age_days, Some(1));
        assert_eq!(r.archive.files_mirrored, Some(5));
        assert_eq!(r.version.git_rev, "abc123");
    }

    #[test]
    fn db_thresholds() {
        let mut m = healthy();
        m.db_latency_ms = Some(DB_SLOW_MS + 1.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "database").code, "db_slow");
        m.db_latency_ms = None;
        m.queries_ok = false;
        let r = run(&m);
        assert_eq!(r.overall, State::Failing);
        assert_eq!(r.public_overall, State::Failing);
        assert_eq!(comp(&r, "database").code, "db_down");
        assert_eq!(comp(&r, "worker").state, State::Unknown);
    }

    #[test]
    fn store_thresholds() {
        let mut m = healthy();
        m.store_free_pct = Some(9.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "store").code, "store_disk_high");
        m.store_free_pct = Some(4.0);
        assert_eq!(run(&m).overall, State::Failing);
        m.store_free_pct = Some(10.0);
        assert_eq!(run(&m).overall, State::Ok);
        m.store_reachable = false;
        let r = run(&m);
        assert_eq!(r.overall, State::Failing);
        assert_eq!(comp(&r, "store").code, "store_unreadable");
        m.store_configured = false;
        let r = run(&m);
        assert_eq!(comp(&r, "store").state, State::Unknown);
        assert_eq!(r.overall, State::Ok);
    }

    #[test]
    fn worker_heartbeat_thresholds() {
        let mut m = healthy();
        m.worker_tick_age_s = Some(TICK_DEGRADED_S + 1.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "worker").code, "worker_tick_old");
        assert!(comp(&r, "worker").since.is_some());
        m.worker_tick_age_s = Some(TICK_FAILING_S + 1.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Failing);
        // a stale worker alone is not something a visitor sees
        assert_eq!(r.public_overall, State::Degraded);
        m.worker_tick_age_s = None;
        let r = run(&m);
        assert_eq!(r.overall, State::Failing);
        assert_eq!(comp(&r, "worker").code, "worker_no_leader");
        assert!(r.reasons[0].text.contains("never ticked"));
    }

    #[test]
    fn worker_failed_jobs_and_queue() {
        let mut m = healthy();
        m.jobs_failed_24h = FAILED_24H_DEGRADED - 1;
        assert_eq!(run(&m).overall, State::Ok);
        m.jobs_failed_24h = FAILED_24H_DEGRADED;
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "worker").code, "worker_jobs_failed");
        m.jobs_failed_24h = FAILED_24H_FAILING;
        assert_eq!(run(&m).overall, State::Failing);
        m.jobs_failed_24h = 0;
        m.jobs_queued = 7;
        m.oldest_queued_age_s = Some(QUEUE_DEGRADED_S + 1.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "worker").code, "worker_queue_waiting");
        assert_eq!(comp(&r, "worker").params["queued"], 7);
        m.oldest_queued_age_s = Some(QUEUE_FAILING_S + 1.0);
        assert_eq!(run(&m).overall, State::Failing);
        // a short queue is fine and reported as ok
        m.oldest_queued_age_s = Some(600.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(comp(&r, "worker").params["oldest_age_s"], 600.0);
    }

    #[test]
    fn archive_job_rules() {
        let n = now();
        let mut m = healthy();
        m.archive_last_ok_at = Some(n - Duration::hours(37));
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "archive").code, "archive_behind");
        assert_eq!(r.archive.last_success_age_h, Some(37.0));

        let mut m = healthy();
        if let Some(l) = m.archive_last.as_mut() {
            l.state = "failed".into();
            l.result = None;
        }
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "archive").code, "archive_failed");
        assert_eq!(r.archive.last_run_status, Some("failed"));
        assert!(r.archive.counts.is_null());

        let mut m = healthy();
        if let Some(l) = m.archive_last.as_mut() {
            l.state = "running".into();
            l.started_at = Some(n - Duration::hours(7));
        }
        assert_eq!(run(&m).overall, State::Degraded);
        if let Some(l) = m.archive_last.as_mut() {
            l.started_at = Some(n - Duration::hours(1));
        }
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.archive.last_run_status, Some("running"));

        // succeeded with nothing new
        let mut m = healthy();
        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({"harvest": {"new": 0}}));
        }
        let r = run(&m);
        assert_eq!(comp(&r, "archive").code, "archive_no_change");
        assert_eq!(r.archive.last_run_status, Some("no_change"));

        // the GitHub mirror is off (no token): judged on harvest, never degraded for it
        let mut m = healthy();
        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({
                "harvest": {"new": 2, "changed": 0, "files_failed": 0},
                "mirror": {"skipped": "no_token"},
            }));
        }
        m.archive_totals = Some(ArchiveTotals {
            documents: 10,
            files: 20,
            files_mirrored: 0,
            files_pending: 0,
            files_failed: 0,
            ..ArchiveTotals::default()
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(comp(&r, "archive").state, State::Ok);
        assert_eq!(comp(&r, "archive").code, "archive_ok");
        assert_eq!(r.archive.mirror, Some("off"));
        assert_eq!(r.archive.added_last_run, Some(2));
        assert_eq!(r.archive.files_mirrored, Some(0));
        assert_eq!(run(&healthy()).archive.mirror, Some("on"));
        // ... and with nothing new it is a quiet day, still not a fault
        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({"harvest": {"new": 0}, "mirror": {"skipped": "no_token"}}));
        }
        let r = run(&m);
        assert_eq!(comp(&r, "archive").code, "archive_no_change");
        assert_eq!(r.archive.mirror, Some("off"));

        // never ran on this deployment: unknown, not a failure
        let mut m = healthy();
        m.archive_last = None;
        m.archive_last_ok_at = None;
        let r = run(&m);
        assert_eq!(comp(&r, "archive").state, State::Unknown);
        assert_eq!(r.overall, State::Ok);
    }

    #[test]
    fn gazette_freshness_belongs_to_the_archive() {
        let n = now();
        let mut m = healthy();
        if let Some(g) = m.gazette.as_mut() {
            g.issued_on = n.date_naive() - Duration::days(GAZETTE_STALE_DAYS + 1);
        }
        assert_eq!(run(&m).overall, State::Degraded);

        let mut m = healthy();
        m.last_harvest_ok_at = Some(n - Duration::hours(49));
        assert_eq!(run(&m).overall, State::Degraded);
        m.last_harvest_ok_at = None;
        assert_eq!(run(&m).overall, State::Degraded);

        // no documents at all: nothing to be stale
        let mut m = healthy();
        m.gazette = None;
        assert_eq!(run(&m).overall, State::Ok);
    }

    #[test]
    fn source_freshness_and_backups_are_shown_but_not_alerting() {
        let mut m = healthy();
        m.sources = Some(SourceCounts {
            fresh: 3,
            due: 18,
            overdue: 5,
            schedulable: 26,
            ..SourceCounts::default()
        });
        m.oldest_overdue = Some(("cbsl-exchange-rates".into(), 950_000.4));
        m.backups = Some(Backups {
            pg_last_ok_at: None,
            store_last_ok_at: None,
            drill_last_ok_at: None,
            configured: true,
            enabled: true,
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Degraded);
        assert_eq!(comp(&r, "freshness").code, "freshness_overdue");
        assert_eq!(comp(&r, "freshness").params["overdue"], 5);
        assert_eq!(comp(&r, "backups").code, "backups_old");
        assert_eq!(
            r.freshness.oldest_overdue_source.as_deref(),
            Some("cbsl-exchange-rates")
        );
        assert_eq!(r.freshness.oldest_overdue_age_s, Some(950_000.0));

        m.sources = Some(SourceCounts {
            failing: 1,
            ..SourceCounts::default()
        });
        assert_eq!(comp(&run(&m), "freshness").code, "freshness_failing");
        m.sources = None;
        m.backups = None;
        let r = run(&m);
        assert_eq!(comp(&r, "freshness").state, State::Unknown);
        assert_eq!(comp(&r, "backups").state, State::Unknown);
    }

    #[test]
    fn backups_switched_off_does_not_degrade_overall_or_public_overall() {
        let mut m = healthy();
        m.backups = Some(Backups::switched_off());
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Ok);
        assert!(r.reasons.is_empty(), "{:?}", r.reasons);
        let bk = comp(&r, "backups");
        assert_eq!(bk.state, State::Unknown);
        assert_eq!(bk.code, "backups_off");
        assert_eq!(bk.params, json!({}));

        // Even if stale timestamps or configured: true were present alongside
        // enabled: false, it still reports backups_off and never degrades status.
        m.backups = Some(Backups {
            pg_last_ok_at: Some(now() - Duration::days(30)),
            store_last_ok_at: Some(now() - Duration::days(30)),
            drill_last_ok_at: Some(now() - Duration::days(30)),
            configured: true,
            enabled: false,
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Ok);
        assert_eq!(comp(&r, "backups").state, State::Unknown);
        assert_eq!(comp(&r, "backups").code, "backups_off");
    }

    #[test]
    fn backups_never_configured_reports_not_configured() {
        let mut m = healthy();
        m.backups = Some(Backups::not_configured());
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Ok);
        assert!(r.reasons.is_empty(), "{:?}", r.reasons);
        let bk = comp(&r, "backups");
        assert_eq!(bk.state, State::Unknown);
        assert_eq!(bk.code, "backups_not_configured");
        assert_eq!(bk.params, json!({}));

        // Even if stale timestamps were present alongside configured: false
        // with enabled: true, it still reports not configured and never degrades status.
        m.backups = Some(Backups {
            pg_last_ok_at: Some(now() - Duration::days(30)),
            store_last_ok_at: Some(now() - Duration::days(30)),
            drill_last_ok_at: Some(now() - Duration::days(30)),
            configured: false,
            enabled: true,
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Ok);
        assert_eq!(comp(&r, "backups").state, State::Unknown);
        assert_eq!(comp(&r, "backups").code, "backups_not_configured");
    }

    #[test]
    fn backups_default_stale_rows_remain_degraded() {
        let mut m = healthy();
        m.backups = Some(Backups {
            pg_last_ok_at: Some(now() - Duration::days(10)),
            store_last_ok_at: Some(now() - Duration::days(10)),
            drill_last_ok_at: Some(now() - Duration::days(15)),
            configured: true,
            enabled: true,
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok);
        assert_eq!(r.public_overall, State::Degraded);
        assert_eq!(comp(&r, "backups").state, State::Degraded);
        assert_eq!(comp(&r, "backups").code, "backups_old");
    }

    #[test]
    fn failing_outranks_degraded_and_lists_worst_first() {
        let mut m = healthy();
        m.last_harvest_ok_at = None;
        m.worker_tick_age_s = Some(1000.0);
        let r = run(&m);
        assert_eq!(r.overall, State::Failing);
        assert_eq!(r.reasons[0].component, "worker");
        assert!(r.reasons[0].text.contains("heartbeat"));
        assert!(r.reasons.len() >= 2);
    }

    #[test]
    fn archived_collections_config_matches_worker_rules() {
        assert_eq!(
            archived_collections_value(None, None),
            vec![DEFAULT_ARCHIVE_COLLECTION]
        );
        assert_eq!(
            archived_collections_value(
                Some(" lk-gazette-extraordinary "),
                Some(
                    "lk-gazette-weekly=lanka-data-layer/archive-gazettes-weekly, lk-acts=lanka-data-layer/archive-acts"
                ),
            ),
            vec!["lk-gazette-extraordinary", "lk-gazette-weekly", "lk-acts",]
        );
        // Malformed entries and duplicates are ignored.
        assert_eq!(
            archived_collections_value(
                Some("lk-gazette-extraordinary"),
                Some(
                    "bad, =a/b, c=/b, d=a/, e=a/b/c, lk-acts=o/r1, lk-bills=o/r1, lk-gazette-extraordinary=o/r2"
                ),
            ),
            vec!["lk-gazette-extraordinary", "lk-acts"]
        );
    }

    #[test]
    fn production_like_old_backlog_with_recent_mirror_success_does_not_degrade() {
        let n = now();
        let mut m = healthy();
        m.archive_last = Some(ArchiveRun {
            state: "succeeded".into(),
            started_at: Some(n - Duration::hours(2)),
            finished_at: Some(n - Duration::hours(1)),
            result: Some(json!({
                "harvest": {"new": 4, "changed": 0, "files_failed": 0},
                "mirror": {"uploaded": 4, "failed": 0},
            })),
        });
        m.archive_last_ok_at = Some(n - Duration::hours(1));
        m.archive_mirror_last_ok_at = Some(n - Duration::hours(1));
        // Large pre-existing backlog (7,731 files from 90 days ago); nothing new stuck after
        // the last successful mirror run.
        m.archive_totals = Some(ArchiveTotals {
            documents: 39_576,
            files: 108_128,
            files_mirrored: 100_397,
            files_pending: 0,
            files_failed: 0,
            staging_files: 7_731,
            staging_bytes: 4_662_000_000,
            oldest_staging_at: None,
            cache_bytes: 500_000,
            unarchivable_bytes: 650_000_000,
        });
        let r = run(&m);
        assert_eq!(r.overall, State::Ok, "{:?}", r.reasons);
        assert_eq!(comp(&r, "archive").state, State::Ok);
        assert_eq!(r.archive.staging_files, Some(7_731));
        assert_eq!(r.archive.staging_bytes, Some(4_662_000_000));

        // Even if an older timestamp predating the mirror's last success is passed in,
        // evaluate ignores it.
        m.archive_totals.as_mut().expect("totals").oldest_staging_at = Some(n - Duration::days(90));
        let r = run(&m);
        assert_eq!(r.overall, State::Ok, "{:?}", r.reasons);
        assert_eq!(comp(&r, "archive").state, State::Ok);
    }

    #[test]
    fn storage_classes_reported_and_old_staging_after_mirror_failure_degrades_archive() {
        let n = now();
        let mut m = healthy();
        m.archive_mirror_last_ok_at = Some(n - Duration::hours(50));
        m.archive_totals = Some(ArchiveTotals {
            documents: 10,
            files: 20,
            files_mirrored: 18,
            files_pending: 0,
            files_failed: 0,
            staging_files: 2,
            staging_bytes: 40_000,
            oldest_staging_at: Some(n - Duration::hours(12)),
            cache_bytes: 500_000,
            unarchivable_bytes: 650_000_000,
        });
        let r = run(&m);
        // Fresh staging (< 36 h) and unarchivable bytes do not degrade archive.
        assert_eq!(r.overall, State::Ok, "{:?}", r.reasons);
        assert_eq!(comp(&r, "archive").state, State::Ok);
        assert_eq!(r.archive.staging_files, Some(2));
        assert_eq!(r.archive.staging_bytes, Some(40_000));
        assert_eq!(r.archive.cache_bytes, Some(500_000));
        assert_eq!(r.archive.unarchivable_bytes, Some(650_000_000));

        // Exactly 36 h is still within the threshold.
        m.archive_totals.as_mut().expect("totals").oldest_staging_at =
            Some(n - Duration::hours(36));
        assert_eq!(run(&m).overall, State::Ok);

        // Mirror failed for > 36 h while new files piled up after last successful mirror run:
        // must degrade archive (and overall) with the staging staleness reason.
        m.archive_last = Some(ArchiveRun {
            state: "failed".into(),
            started_at: Some(n - Duration::hours(2)),
            finished_at: Some(n - Duration::hours(1)),
            result: None,
        });
        m.archive_last_ok_at = Some(n - Duration::hours(50));
        m.archive_mirror_last_ok_at = Some(n - Duration::hours(50));
        m.archive_totals.as_mut().expect("totals").oldest_staging_at =
            Some(n - Duration::hours(40));
        let r = run(&m);
        assert_eq!(r.overall, State::Degraded);
        assert_eq!(comp(&r, "archive").state, State::Degraded);
        assert!(
            r.reasons
                .iter()
                .any(|x| x.code == "archive_behind" && x.text.contains("unarchived")),
            "expected staging staleness reason in {:?}",
            r.reasons
        );

        // If the mirror has never succeeded yet, staging staleness does not fire.
        let mut m_never = healthy();
        m_never.archive_mirror_last_ok_at = None;
        m_never.archive_totals = Some(ArchiveTotals {
            staging_files: 2,
            staging_bytes: 40_000,
            oldest_staging_at: Some(n - Duration::hours(40)),
            ..ArchiveTotals::default()
        });
        assert_eq!(run(&m_never).overall, State::Ok);

        // With the GitHub mirror switched off (no token), old staging does not degrade.
        let mut m_off = healthy();
        m_off.archive_mirror_last_ok_at = Some(n - Duration::hours(50));
        m_off.archive_totals = Some(ArchiveTotals {
            staging_files: 2,
            staging_bytes: 40_000,
            oldest_staging_at: Some(n - Duration::hours(40)),
            unarchivable_bytes: 650_000_000,
            ..ArchiveTotals::default()
        });
        if let Some(l) = m_off.archive_last.as_mut() {
            l.result = Some(json!({
                "harvest": {"new": 2},
                "mirror": {"skipped": "no_token"},
            }));
        }
        let r = run(&m_off);
        assert_eq!(r.overall, State::Ok, "{:?}", r.reasons);
        assert_eq!(comp(&r, "archive").state, State::Ok);
        assert_eq!(r.archive.staging_files, Some(2));
        assert_eq!(r.archive.unarchivable_bytes, Some(650_000_000));
    }

    #[test]
    fn serialises_lowercase_without_internals() {
        let v = serde_json::to_value(run(&healthy())).expect("json");
        assert_eq!(v["overall"], "ok");
        assert_eq!(v["components"][1]["id"], "database");
        assert_eq!(v["components"][1]["state"], "ok");
        assert_eq!(v["components"][1]["code"], "db_ok");
        assert_eq!(v["database"]["ok"], true);
        assert_eq!(v["archive"]["days"][0]["status"], "added");
        assert_eq!(v["archive"]["staging_files"], 0);
        assert_eq!(v["archive"]["staging_bytes"], 0);
        assert_eq!(v["archive"]["cache_bytes"], 0);
        assert_eq!(v["archive"]["unarchivable_bytes"], 0);
        assert!(v.get("leader").is_none());
    }

    #[test]
    fn archive_counts_surfaces_skipped_sweep_reason() {
        let mut m = healthy();
        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({
                "harvest": {"new": 1, "changed": 0, "files_failed": 0},
                "mirror": {"uploaded": 1, "failed": 0},
                "sweep": {"skipped": "store_not_ready"},
            }));
        }
        let r = run(&m);
        assert_eq!(r.archive.counts["sweep_skipped"], "store_not_ready");

        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({
                "harvest": {"new": 0},
                "mirror": {"skipped": "no_token"},
                "sweep": {"skipped": "no_token"},
            }));
        }
        let r_no_tok = run(&m);
        assert_eq!(r_no_tok.archive.counts["sweep_skipped"], "no_token");

        if let Some(l) = m.archive_last.as_mut() {
            l.result = Some(json!({
                "harvest": {"new": 1},
                "mirror": {"uploaded": 1, "failed": 0},
                "sweep": {"pruned": 7},
            }));
        }
        let r_ran = run(&m);
        assert!(r_ran.archive.counts.get("sweep_skipped").is_none());
        assert_eq!(r_ran.archive.counts["sweep_pruned"], 7);
    }
}

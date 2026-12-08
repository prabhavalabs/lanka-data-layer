//! The GitHub side of the archive mirror (13 §1.4, ADR 0028): releases,
//! release assets, pacing and rate-limit handling.
//!
//! [`Gh`] is the small interface the mirror needs; [`GhCli`] implements it by
//! running `gh api` (so the owner's login or `GH_TOKEN` is used and no HTTP
//! client for GitHub lives here). The tests use an in-memory implementation.
//!
//! Rate handling, designed for the worst case (GitHub documents 80
//! content-creating requests a minute and 500 an hour as secondary limits, and
//! does not say whether asset uploads count):
//!
//! - [`Windows`] paces every content-creating request below both budgets;
//! - a 403 or 429 that reads as a rate limit sets a shared "blocked until"
//!   time (the `Retry-After` header, else `x-ratelimit-reset`, else an
//!   exponential back-off from one minute up to fifteen) that stops every
//!   worker, then the request is retried;
//! - everything else (4xx other than 429, 5xx after a few tries) is an error
//!   of that one request.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// GitHub REST API base URL.
pub const API_BASE: &str = "https://api.github.com";

/// GitHub allows at most this many assets on one release; we stay below.
pub const MAX_ASSETS_PER_RELEASE: usize = 950;

/// One release asset, as the API reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    /// `sha256:<hex>`, computed by GitHub; `None` for very old assets.
    #[serde(default)]
    pub digest: Option<String>,
    /// `uploaded` once complete; `starter` or `open` for a broken upload.
    #[serde(default)]
    pub state: String,
}

impl Asset {
    /// Complete, and GitHub's own digest and size are exactly these.
    #[must_use]
    pub fn matches(&self, sha256_hex: &str, bytes: u64) -> bool {
        self.state == "uploaded"
            && self.size == bytes
            && self
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
                .is_some_and(|d| d.eq_ignore_ascii_case(sha256_hex))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub id: u64,
    pub tag_name: String,
}

/// Why a request failed.
#[derive(Debug, thiserror::Error)]
pub enum GhError {
    #[error("GitHub rate limit: {0}")]
    RateLimited(String, Option<Duration>),
    #[error("not found")]
    NotFound,
    /// 422 on an upload: an asset of that name exists.
    #[error("already exists")]
    AlreadyExists,
    #[error("GitHub answered {status}: {message}")]
    Http { status: u16, message: String },
    #[error("{0:#}")]
    Other(anyhow::Error),
}

impl From<anyhow::Error> for GhError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

/// What the mirror needs from GitHub.
// async_trait marks the boxed futures #[must_use]; clippy then flags that.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Gh: Send + Sync {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError>;
    async fn create_release(&self, tag: &str, title: &str, notes: &str)
    -> Result<Release, GhError>;
    /// Every asset of the release (all pages).
    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError>;
    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError>;
    /// Uploads `path` as an asset called `name`. [`GhError::AlreadyExists`]
    /// when the name is taken.
    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError>;
    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError>;
    /// Renames asset `asset_id` to `name` (`PATCH /repos/{repo}/releases/assets/{id}`).
    /// The asset keeps its id, bytes and digest. [`GhError::AlreadyExists`]
    /// when the release has an asset of that name.
    async fn rename_asset(&self, asset_id: u64, name: &str) -> Result<Asset, GhError>;
    /// Deletes a release and its tag.
    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError>;
    /// Whether GitHub reports this repository as private (`GET /repos/{repo}`).
    async fn repo_is_private(&self) -> Result<bool, GhError>;
    /// Downloads release asset `asset_id` (authenticated via the GitHub API
    /// with `Accept: application/octet-stream`), streaming to `dest`.
    async fn download_asset(&self, asset_id: u64, dest: &Path) -> Result<(), GhError>;
    /// Every release of the repository (all pages), newest first as GitHub
    /// lists them. Used by the state snapshot's retention (T6).
    async fn list_releases(&self) -> Result<Vec<Release>, GhError> {
        Err(GhError::Other(anyhow!(
            "listing releases is not supported by this GitHub client"
        )))
    }
    /// Counters for the run report.
    fn stats(&self) -> GhStats {
        GhStats::default()
    }
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct GhStats {
    /// Requests that counted against the content-creation budgets.
    pub content_requests: u64,
    /// 403/429 answers that read as a rate limit.
    pub rate_limit_hits: u64,
    /// Seconds spent waiting because of those answers.
    pub backoff_secs: u64,
    /// Seconds spent waiting for our own pacing budget.
    pub paced_secs: u64,
}

// ── pacing ─────────────────────────────────────────────────────────────────

/// Sliding per-minute and per-hour budgets (0 = unlimited), on a clock the
/// caller supplies so the arithmetic is testable.
#[derive(Debug, Default)]
pub struct Windows {
    per_minute: u32,
    per_hour: u32,
    stamps: VecDeque<u64>,
}

const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 3_600_000;

impl Windows {
    #[must_use]
    pub fn new(per_minute: u32, per_hour: u32) -> Self {
        Self {
            per_minute,
            per_hour,
            stamps: VecDeque::new(),
        }
    }

    /// Takes a slot at `now_ms`, or says how many ms to wait before trying again.
    pub fn try_take(&mut self, now_ms: u64) -> Result<(), u64> {
        while self
            .stamps
            .front()
            .is_some_and(|t| now_ms.saturating_sub(*t) >= HOUR_MS)
        {
            self.stamps.pop_front();
        }
        let mut wait = 0u64;
        if self.per_hour > 0 && self.stamps.len() >= self.per_hour as usize {
            let oldest = self.stamps[self.stamps.len() - self.per_hour as usize];
            wait = wait.max((oldest + HOUR_MS).saturating_sub(now_ms));
        }
        if self.per_minute > 0 {
            let in_minute: Vec<u64> = self
                .stamps
                .iter()
                .copied()
                .filter(|t| now_ms.saturating_sub(*t) < MINUTE_MS)
                .collect();
            if in_minute.len() >= self.per_minute as usize {
                let oldest = in_minute[in_minute.len() - self.per_minute as usize];
                wait = wait.max((oldest + MINUTE_MS).saturating_sub(now_ms));
            }
        }
        if wait > 0 {
            return Err(wait.max(1));
        }
        self.stamps.push_back(now_ms);
        Ok(())
    }
}

/// The wait after the `attempt`-th consecutive rate-limit answer without a
/// usable `Retry-After`: 60 s, 120 s, 240 s … capped at 15 minutes.
#[must_use]
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((60u64 << attempt.min(4)).min(900))
}

/// Does this answer mean "slow down"? `retry_after` carries the wait the
/// server asked for, when it did.
#[must_use]
pub fn classify_rate_limit(
    status: u16,
    body: &str,
    retry_after: Option<Duration>,
    remaining_zero_resets_in: Option<Duration>,
) -> Option<Option<Duration>> {
    let lower = body.to_ascii_lowercase();
    let says =
        lower.contains("rate limit") || lower.contains("abuse") || lower.contains("secondary");
    let limited = status == 429 || (status == 403 && (says || retry_after.is_some()));
    limited.then(|| retry_after.or(remaining_zero_resets_in))
}

/// Shared pacing and back-off state.
#[derive(Debug)]
pub struct Gate {
    start: Instant,
    windows: Mutex<Windows>,
    blocked_until_ms: AtomicU64,
    consecutive: AtomicU64,
    content_requests: AtomicU64,
    rate_limit_hits: AtomicU64,
    backoff_ms: AtomicU64,
    paced_ms: AtomicU64,
}

impl Gate {
    #[must_use]
    pub fn new(per_minute: u32, per_hour: u32) -> Self {
        Self {
            start: Instant::now(),
            windows: Mutex::new(Windows::new(per_minute, per_hour)),
            blocked_until_ms: AtomicU64::new(0),
            consecutive: AtomicU64::new(0),
            content_requests: AtomicU64::new(0),
            rate_limit_hits: AtomicU64::new(0),
            backoff_ms: AtomicU64::new(0),
            paced_ms: AtomicU64::new(0),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Waits until a request may be sent. `content` requests also take a slot
    /// of the pacing budget.
    pub async fn acquire(&self, content: bool) {
        loop {
            let now = self.now_ms();
            let blocked = self.blocked_until_ms.load(Ordering::Relaxed);
            if blocked > now {
                tokio::time::sleep(Duration::from_millis(blocked - now)).await;
                continue;
            }
            if !content {
                return;
            }
            let r = self.windows.lock().map_or(Ok(()), |mut w| w.try_take(now));
            match r {
                Ok(()) => {
                    self.content_requests.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                Err(ms) => {
                    self.paced_ms.fetch_add(ms, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
            }
        }
    }

    /// A rate-limit answer: every worker pauses for `asked` (or the
    /// exponential default). Returns the pause.
    pub fn limited(&self, asked: Option<Duration>) -> Duration {
        let n = self.consecutive.fetch_add(1, Ordering::Relaxed);
        self.rate_limit_hits.fetch_add(1, Ordering::Relaxed);
        let wait = asked
            .map_or_else(
                || backoff(u32::try_from(n).unwrap_or(u32::MAX)),
                |a| a + Duration::from_secs(1),
            )
            .min(Duration::from_secs(3600));
        let ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        self.blocked_until_ms
            .fetch_max(self.now_ms().saturating_add(ms), Ordering::Relaxed);
        self.backoff_ms.fetch_add(ms, Ordering::Relaxed);
        wait
    }

    pub fn succeeded(&self) {
        self.consecutive.store(0, Ordering::Relaxed);
    }

    #[must_use]
    pub fn stats(&self) -> GhStats {
        GhStats {
            content_requests: self.content_requests.load(Ordering::Relaxed),
            rate_limit_hits: self.rate_limit_hits.load(Ordering::Relaxed),
            backoff_secs: self.backoff_ms.load(Ordering::Relaxed) / 1000,
            paced_secs: self.paced_ms.load(Ordering::Relaxed) / 1000,
        }
    }
}

/// Runs `op` through the gate: waits for a slot, and on a rate-limit answer
/// pauses everyone and tries again (up to `tries` times). 5xx answers are
/// retried a few times with a short pause.
pub async fn through_gate<T, F, Fut>(
    gate: &Gate,
    content: bool,
    tries: u32,
    short_pause: Duration,
    mut op: F,
) -> Result<T, GhError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, GhError>>,
{
    let mut server_errors = 0u32;
    let mut attempt = 0u32;
    loop {
        gate.acquire(content).await;
        match op().await {
            Ok(v) => {
                gate.succeeded();
                return Ok(v);
            }
            Err(GhError::RateLimited(msg, asked)) => {
                attempt += 1;
                let wait = gate.limited(asked);
                tracing::warn!(attempt, wait_s = wait.as_secs(), %msg, "GitHub rate limit; pausing");
                eprintln!(
                    "mirror: GitHub rate limit ({msg}); pausing {}s (hit {attempt})",
                    wait.as_secs()
                );
                if attempt >= tries {
                    return Err(GhError::RateLimited(msg, asked));
                }
            }
            Err(GhError::Http { status, message }) if status >= 500 && server_errors < 3 => {
                server_errors += 1;
                tracing::warn!(status, %message, "GitHub server error; retrying");
                tokio::time::sleep(short_pause * server_errors).await;
            }
            Err(e) => return Err(e),
        }
    }
}

// ── the gh CLI ─────────────────────────────────────────────────────────────

/// [`Gh`] over `gh api`.
pub struct GhCli {
    pub bin: String,
    pub repo: String,
    pub token: Option<String>,
    /// GitHub REST API base URL used by authenticated asset downloads.
    pub api_base: String,
    pub gate: Gate,
    /// Most rate-limit answers one request survives.
    pub tries: u32,
}

/// A parsed `gh api -i` answer.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Reply {
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Splits the stdout of `gh api -i`: status line, headers, blank line, body.
#[must_use]
pub fn parse_reply(out: &str) -> Option<Reply> {
    let (head, body) = out
        .split_once("\r\n\r\n")
        .or_else(|| out.split_once("\n\n"))?;
    let mut lines = head.lines();
    let status = lines
        .next()?
        .split_whitespace()
        .nth(1)?
        .parse::<u16>()
        .ok()?;
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    Some(Reply {
        status,
        headers,
        body: body.to_owned(),
    })
}

impl GhCli {
    #[must_use]
    pub fn new(
        bin: &str,
        repo: &str,
        token: Option<String>,
        per_minute: u32,
        per_hour: u32,
    ) -> Self {
        Self {
            bin: bin.to_owned(),
            repo: repo.to_owned(),
            token,
            api_base: API_BASE.to_owned(),
            gate: Gate::new(per_minute, per_hour),
            tries: 8,
        }
    }

    async fn once(
        &self,
        method: &str,
        endpoint: &str,
        input: Option<&Path>,
        form: &[(&str, &str)],
    ) -> Result<Reply, GhError> {
        let mut cmd = Command::new(&self.bin);
        cmd.args(["api", "-i", "-X", method]);
        if input.is_some() {
            cmd.args(["-H", "Content-Type: application/octet-stream"]);
        }
        for (k, v) in form {
            cmd.args(["-f", &format!("{k}={v}")]);
        }
        if let Some(p) = input {
            cmd.arg("--input").arg(p);
        }
        cmd.arg(endpoint);
        if let Some(t) = &self.token {
            cmd.env("GH_TOKEN", t);
        }
        cmd.stdin(Stdio::null());
        let o = cmd
            .output()
            .await
            .with_context(|| format!("running {} (is the GitHub CLI installed?)", self.bin))?;
        let stdout = String::from_utf8_lossy(&o.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
        let Some(reply) = parse_reply(&stdout) else {
            return Err(GhError::Other(anyhow!(
                "gh api {method} {endpoint} gave no HTTP answer: {}",
                stderr.trim()
            )));
        };
        if (200..300).contains(&reply.status) {
            return Ok(reply);
        }
        let message = serde_json::from_str::<Value>(&reply.body)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| stderr.trim().to_owned());
        let retry_after = reply
            .header("retry-after")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let reset_in = (reply.header("x-ratelimit-remaining") == Some("0"))
            .then(|| reply.header("x-ratelimit-reset"))
            .flatten()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .and_then(|t| {
                let now = chrono::Utc::now().timestamp();
                u64::try_from(t - now).ok().map(Duration::from_secs)
            });
        if let Some(asked) = classify_rate_limit(reply.status, &message, retry_after, reset_in) {
            return Err(GhError::RateLimited(message, asked));
        }
        Err(match reply.status {
            404 => GhError::NotFound,
            422 if message.to_ascii_lowercase().contains("already_exists")
                || reply.body.contains("already_exists") =>
            {
                GhError::AlreadyExists
            }
            s => GhError::Http { status: s, message },
        })
    }

    async fn call(
        &self,
        method: &str,
        endpoint: &str,
        content: bool,
        input: Option<&Path>,
        form: &[(&str, &str)],
    ) -> Result<Reply, GhError> {
        through_gate(
            &self.gate,
            content,
            self.tries,
            Duration::from_secs(5),
            || self.once(method, endpoint, input, form),
        )
        .await
    }
}

fn json<T: serde::de::DeserializeOwned>(r: &Reply) -> Result<T, GhError> {
    serde_json::from_str(&r.body)
        .map_err(|e| GhError::Other(anyhow!("unexpected GitHub JSON: {e}")))
}

/// Resolves a GitHub token from an explicit value, `LANKA_ARCHIVE_GITHUB_TOKEN`,
/// `GH_TOKEN`, or `gh auth token`. Never logs the token value.
pub async fn resolve_token(explicit: Option<&str>, gh_bin: &str) -> Result<String, GhError> {
    let env_lanka = std::env::var("LANKA_ARCHIVE_GITHUB_TOKEN").ok();
    let env_gh = std::env::var("GH_TOKEN").ok();
    resolve_token_from(explicit, env_lanka.as_deref(), env_gh.as_deref(), gh_bin).await
}

pub(crate) async fn resolve_token_from(
    explicit: Option<&str>,
    env_lanka: Option<&str>,
    env_gh: Option<&str>,
    gh_bin: &str,
) -> Result<String, GhError> {
    for candidate in [explicit, env_lanka, env_gh] {
        if let Some(t) = candidate.map(str::trim).filter(|t| !t.is_empty()) {
            return Ok(t.to_owned());
        }
    }
    let out = Command::new(gh_bin)
        .args(["auth", "token"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| {
            GhError::Other(anyhow!(
                "no GitHub token configured (set LANKA_ARCHIVE_GITHUB_TOKEN or log in with `{gh_bin} auth login`): {e}"
            ))
        })?;
    if !out.status.success() {
        return Err(GhError::Other(anyhow!(
            "no GitHub token configured (set LANKA_ARCHIVE_GITHUB_TOKEN or log in with `{gh_bin} auth login`)"
        )));
    }
    let tok = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if tok.is_empty() {
        return Err(GhError::Other(anyhow!(
            "no GitHub token configured (`{gh_bin} auth token` returned empty)"
        )));
    }
    Ok(tok)
}

/// Builds a pair of HTTP clients for authenticated GitHub release-asset
/// downloads: `(no_redirect, plain)`. The first sends `Authorization` to the
/// GitHub API and stops at the `302` redirect; the second streams the signed
/// object URL without forwarding `Authorization`.
pub fn asset_download_clients(timeout: Duration) -> Result<(reqwest::Client, reqwest::Client)> {
    let no_redirect = reqwest::Client::builder()
        .user_agent(super::USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .timeout(timeout)
        .tls_backend_rustls()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let plain = super::client(timeout)?;
    Ok((no_redirect, plain))
}

fn rate_limit_from_headers(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> Option<Option<Duration>> {
    let retry_after = headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    let reset_in = (headers
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        == Some("0"))
    .then(|| {
        headers
            .get("x-ratelimit-reset")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok())
            .and_then(|t| {
                let now = chrono::Utc::now().timestamp();
                u64::try_from(t - now).ok().map(Duration::from_secs)
            })
    })
    .flatten();
    classify_rate_limit(status, body, retry_after, reset_in)
}

fn map_http_error(status: u16, headers: &reqwest::header::HeaderMap, body: &str) -> GhError {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_owned))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| body.trim().to_owned());
    if let Some(asked) = rate_limit_from_headers(status, headers, &message) {
        return GhError::RateLimited(message, asked);
    }
    match status {
        404 => GhError::NotFound,
        s => GhError::Http { status: s, message },
    }
}

/// Streams a private (or public) release asset through the GitHub REST API:
/// `GET {api_base}/repos/{repo}/releases/assets/{asset_id}` with
/// `Accept: application/octet-stream` and `Authorization: Bearer {token}`.
///
/// A `3xx` redirect to signed object storage is followed with `http_plain`
/// **without** forwarding `Authorization`. Returns `(sha256, byte_len)`.
pub async fn download_asset_api(
    http_no_redirect: &reqwest::Client,
    http_plain: &reqwest::Client,
    api_base: &str,
    repo: &str,
    asset_id: u64,
    token: &str,
    dest: &Path,
) -> Result<([u8; 32], u64), GhError> {
    let url = format!(
        "{}/repos/{repo}/releases/assets/{asset_id}",
        api_base.trim_end_matches('/')
    );
    let resp = http_no_redirect
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/octet-stream")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|e| GhError::Other(anyhow!(e).context(format!("GET {url}"))))?;

    let status = resp.status();
    let stream_resp = if status.is_redirection() {
        let loc = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                GhError::Other(anyhow!(
                    "GitHub answered HTTP {status} for {url} without a Location header"
                ))
            })?;
        let target = resp
            .url()
            .join(loc)
            .map_err(|e| GhError::Other(anyhow!("invalid redirect location for {url}: {e}")))?;
        let r2 = http_plain.get(target).send().await.map_err(|e| {
            GhError::Other(anyhow!(e.without_url()).context("fetching redirected asset"))
        })?;
        let s2 = r2.status();
        if !s2.is_success() {
            // The storage error body can echo the signed query string
            // (`SignatureDoesNotMatch` carries the string to sign), so only
            // the status is reported.
            return Err(GhError::Http {
                status: s2.as_u16(),
                message: format!("signed asset storage refused asset {asset_id} of {repo}"),
            });
        }
        r2
    } else if status.is_success() {
        resp
    } else {
        let h = resp.headers().clone();
        let b = resp.text().await.unwrap_or_default();
        return Err(map_http_error(status.as_u16(), &h, &b));
    };

    let streamed = async {
        let mut file = tokio::fs::File::create(dest)
            .await
            .with_context(|| format!("creating {}", dest.display()))?;
        let mut stream = stream_resp.bytes_stream();
        let mut h = Sha256::new();
        let mut len = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk
                .map_err(reqwest::Error::without_url)
                .context("reading asset body")?;
            h.update(&chunk);
            len += chunk.len() as u64;
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        anyhow::Ok((<[u8; 32]>::from(h.finalize()), len))
    }
    .await;

    match streamed {
        Ok(res) => Ok(res),
        Err(e) => {
            let _ = tokio::fs::remove_file(dest).await;
            Err(GhError::Other(e))
        }
    }
}

#[async_trait]
impl Gh for GhCli {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError> {
        let ep = format!("repos/{}/releases/tags/{tag}", self.repo);
        match self.call("GET", &ep, false, None, &[]).await {
            Ok(r) => json(&r).map(Some),
            Err(GhError::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn create_release(
        &self,
        tag: &str,
        title: &str,
        notes: &str,
    ) -> Result<Release, GhError> {
        let ep = format!("repos/{}/releases", self.repo);
        let r = self
            .call(
                "POST",
                &ep,
                true,
                None,
                &[
                    ("tag_name", tag),
                    ("name", title),
                    ("body", notes),
                    ("make_latest", "false"),
                ],
            )
            .await?;
        json(&r)
    }

    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError> {
        let mut all = Vec::new();
        for page in 1.. {
            let ep = format!(
                "repos/{}/releases/{release_id}/assets?per_page=100&page={page}",
                self.repo
            );
            let r = self.call("GET", &ep, false, None, &[]).await?;
            let got: Vec<Asset> = json(&r)?;
            let n = got.len();
            all.extend(got);
            if n < 100 {
                break;
            }
        }
        Ok(all)
    }

    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError> {
        let ep = format!("repos/{}/releases/assets/{asset_id}", self.repo);
        json(&self.call("GET", &ep, false, None, &[]).await?)
    }

    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError> {
        let ep = format!(
            "https://uploads.github.com/repos/{}/releases/{release_id}/assets?name={}",
            self.repo,
            super::percent_encode(name)
        );
        json(&self.call("POST", &ep, true, Some(path), &[]).await?)
    }

    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError> {
        let ep = format!("repos/{}/releases/assets/{asset_id}", self.repo);
        match self.call("DELETE", &ep, true, None, &[]).await {
            Ok(_) | Err(GhError::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn rename_asset(&self, asset_id: u64, name: &str) -> Result<Asset, GhError> {
        let ep = format!("repos/{}/releases/assets/{asset_id}", self.repo);
        json(
            &self
                .call("PATCH", &ep, true, None, &[("name", name)])
                .await?,
        )
    }

    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError> {
        let ep = format!("repos/{}/releases/{release_id}", self.repo);
        match self.call("DELETE", &ep, true, None, &[]).await {
            Ok(_) | Err(GhError::NotFound) => {}
            Err(e) => return Err(e),
        }
        let ep = format!("repos/{}/git/refs/tags/{tag}", self.repo);
        match self.call("DELETE", &ep, true, None, &[]).await {
            Ok(_) | Err(GhError::NotFound | GhError::Http { status: 422, .. }) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn repo_is_private(&self) -> Result<bool, GhError> {
        #[derive(Deserialize)]
        struct RepoVisibility {
            private: bool,
        }
        let ep = format!("repos/{}", self.repo);
        let info: RepoVisibility = json(&self.call("GET", &ep, false, None, &[]).await?)?;
        Ok(info.private)
    }

    async fn download_asset(&self, asset_id: u64, dest: &Path) -> Result<(), GhError> {
        let token = resolve_token(self.token.as_deref(), &self.bin).await?;
        let (http_no_redirect, http_plain) =
            asset_download_clients(Duration::from_secs(1800)).map_err(GhError::Other)?;
        through_gate(
            &self.gate,
            false,
            self.tries,
            Duration::from_secs(5),
            || async {
                download_asset_api(
                    &http_no_redirect,
                    &http_plain,
                    &self.api_base,
                    &self.repo,
                    asset_id,
                    &token,
                    dest,
                )
                .await
                .map(|_| ())
            },
        )
        .await
    }

    async fn list_releases(&self) -> Result<Vec<Release>, GhError> {
        let mut all = Vec::new();
        for page in 1.. {
            let ep = format!("repos/{}/releases?per_page=100&page={page}", self.repo);
            let r = self.call("GET", &ep, false, None, &[]).await?;
            let got: Vec<Release> = json(&r)?;
            let n = got.len();
            all.extend(got);
            if n < 100 {
                break;
            }
        }
        Ok(all)
    }

    fn stats(&self) -> GhStats {
        self.gate.stats()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn windows_pace_below_both_budgets() {
        let mut w = Windows::new(3, 5);
        for t in [0, 1, 2] {
            assert!(w.try_take(t).is_ok());
        }
        // the minute budget is spent: wait until the first slot leaves the window
        assert_eq!(w.try_take(10), Err(59_990));
        assert!(w.try_take(60_000).is_ok());
        assert!(w.try_take(60_001).is_ok());
        // five in the hour: the sixth waits for the first to age out
        let wait = w.try_take(120_000).unwrap_err();
        assert_eq!(wait, HOUR_MS - 120_000);
        assert!(w.try_take(HOUR_MS).is_ok());
        // unlimited budgets never wait
        let mut u = Windows::new(0, 0);
        assert!((0..1000).all(|i| u.try_take(i).is_ok()));
    }

    #[test]
    fn backoff_doubles_and_is_capped() {
        let secs: Vec<u64> = (0..7).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(secs, [60, 120, 240, 480, 900, 900, 900]);
    }

    #[test]
    fn rate_limits_are_told_from_other_403s() {
        let ra = Some(Duration::from_secs(30));
        assert_eq!(classify_rate_limit(429, "", None, None), Some(None));
        assert_eq!(
            classify_rate_limit(403, "You have exceeded a secondary rate limit.", ra, None),
            Some(ra)
        );
        assert_eq!(
            classify_rate_limit(403, "API rate limit exceeded", None, ra),
            Some(ra)
        );
        assert_eq!(
            classify_rate_limit(403, "Resource not accessible", None, None),
            None
        );
        assert_eq!(classify_rate_limit(422, "rate limit", None, None), None);
    }

    #[test]
    fn replies_are_split_into_status_headers_body() {
        let r = parse_reply(
            "HTTP/2.0 403 Forbidden\r\nRetry-After: 42\r\nX-RateLimit-Remaining: 0\r\n\r\n{\"message\":\"x\"}",
        )
        .unwrap();
        assert_eq!(r.status, 403);
        assert_eq!(r.header("retry-after"), Some("42"));
        assert_eq!(r.body, "{\"message\":\"x\"}");
        assert!(parse_reply("nothing").is_none());
    }

    #[test]
    fn assets_match_on_digest_size_and_state() {
        let a = Asset {
            id: 1,
            name: "a.pdf".into(),
            size: 10,
            digest: Some("sha256:ABCD".into()),
            state: "uploaded".into(),
        };
        assert!(a.matches("abcd", 10));
        assert!(!a.matches("abcd", 11));
        assert!(!a.matches("abce", 10));
        assert!(
            !Asset {
                state: "starter".into(),
                ..a.clone()
            }
            .matches("abcd", 10)
        );
        assert!(!Asset { digest: None, ..a }.matches("abcd", 10));
    }

    #[tokio::test]
    async fn a_rate_limit_pauses_and_the_request_is_retried() {
        let gate = Gate::new(0, 0);
        let calls = std::sync::atomic::AtomicU32::new(0);
        let started = Instant::now();
        let r: Result<u32, GhError> =
            through_gate(&gate, true, 5, Duration::from_millis(1), || {
                let n = calls.fetch_add(1, Ordering::Relaxed);
                async move {
                    if n < 2 {
                        // the server asked for no wait at all (rounded up to 1 s)
                        Err(GhError::RateLimited(
                            "slow down".into(),
                            Some(Duration::ZERO),
                        ))
                    } else {
                        Ok(7)
                    }
                }
            })
            .await;
        assert_eq!(r.unwrap(), 7);
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        let s = gate.stats();
        assert_eq!(s.rate_limit_hits, 2);
        assert!(started.elapsed() >= Duration::from_secs(2));
        assert_eq!(s.content_requests, 3);
    }

    #[tokio::test]
    async fn a_request_gives_up_after_its_tries() {
        let gate = Gate::new(0, 0);
        let r: Result<(), GhError> =
            through_gate(&gate, false, 1, Duration::from_millis(1), || async {
                Err(GhError::RateLimited("no".into(), Some(Duration::ZERO)))
            })
            .await;
        assert!(matches!(r, Err(GhError::RateLimited(..))));
        let r: Result<(), GhError> =
            through_gate(&gate, false, 3, Duration::from_millis(1), || async {
                Err(GhError::Http {
                    status: 422,
                    message: "bad".into(),
                })
            })
            .await;
        assert!(matches!(r, Err(GhError::Http { status: 422, .. })));
    }

    #[tokio::test]
    async fn download_asset_api_sends_auth_and_strips_it_on_redirect() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let seen_srv = Arc::clone(&seen);
        let body: &'static [u8] = b"private asset payload bytes";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                let seen_srv = Arc::clone(&seen_srv);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    seen_srv.lock().unwrap().push(req.clone());
                    let lower = req.to_ascii_lowercase();
                    let resp = if req.starts_with("GET /repos/org/priv/releases/assets/42 ") {
                        if !lower.contains("accept: application/octet-stream")
                            || !lower.contains("authorization: bearer test-secret-tok")
                        {
                            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"message\":\"bad token\"}".to_vec()
                        } else {
                            b"HTTP/1.1 302 Found\r\nLocation: /signed/42\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                        }
                    } else if req.starts_with("GET /signed/42 ") {
                        if lower.contains("authorization:") {
                            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 16\r\nConnection: close\r\n\r\nauth leaked here".to_vec()
                        } else {
                            let mut r = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                            .into_bytes();
                            r.extend_from_slice(body);
                            r
                        }
                    } else {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    };
                    let _ = s.write_all(&resp).await;
                });
            }
        });

        let (no_redir, plain) = asset_download_clients(Duration::from_secs(30)).unwrap();
        let dest = std::env::temp_dir().join(format!("lanka-gh-dl-{}.bin", std::process::id()));
        let base = format!("http://{addr}");
        let (sha, len) = download_asset_api(
            &no_redir,
            &plain,
            &base,
            "org/priv",
            42,
            "test-secret-tok",
            &dest,
        )
        .await
        .unwrap();
        assert_eq!(len, body.len() as u64);
        assert_eq!(sha.as_slice(), Sha256::digest(body).as_slice());
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        let _ = std::fs::remove_file(&dest);

        // wrong token -> 401
        let err = download_asset_api(&no_redir, &plain, &base, "org/priv", 42, "wrong", &dest)
            .await
            .unwrap_err();
        assert!(matches!(err, GhError::Http { status: 401, .. }), "{err:?}");

        // missing asset -> 404 NotFound
        let err = download_asset_api(
            &no_redir,
            &plain,
            &base,
            "org/priv",
            999,
            "test-secret-tok",
            &dest,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, GhError::NotFound), "{err:?}");
    }

    #[tokio::test]
    async fn download_asset_api_keeps_storage_error_bodies_out_of_errors() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let secret_sig = "SUPERSECRET_STRING_TO_SIGN_123";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let resp = if req.starts_with("GET /objects/") {
                        let body = format!(
                            "<Error><Code>SignatureDoesNotMatch</Code><StringToSign>X-Amz-Signature={secret_sig}</StringToSign></Error>"
                        );
                        format!(
                            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    } else {
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: http://{addr}/objects/7?X-Amz-Signature={secret_sig}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let (no_redir, plain) = asset_download_clients(Duration::from_secs(10)).unwrap();
        let dest = std::env::temp_dir().join(format!(
            "lanka-gh-dl-storage-err-{}.bin",
            std::process::id()
        ));
        let err = download_asset_api(
            &no_redir,
            &plain,
            &format!("http://{addr}"),
            "org/priv",
            7,
            "test-secret-tok",
            &dest,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, GhError::Http { status: 403, .. }), "{err:?}");
        for text in [format!("{err:#}"), format!("{err:?}")] {
            assert!(
                !text.contains(secret_sig)
                    && !text.contains("X-Amz-Signature")
                    && !text.contains("test-secret-tok"),
                "signed URL or token leaked into error: {text}"
            );
        }
        assert!(!dest.exists());
    }

    #[tokio::test]
    async fn download_asset_api_strips_signed_redirect_url_from_errors() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // Bind then drop a port so the redirected fetch fails deterministically with connection refused.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let secret_sig = "SUPERSECRET_AMZ_SIG_987654321";
        let redirect_loc = format!(
            "http://{dead_addr}/objects/42?X-Amz-Signature={secret_sig}&X-Amz-Credential=SECRET"
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    return;
                };
                let loc = redirect_loc.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = s.read(&mut buf).await;
                    let resp = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let (no_redir, plain) = asset_download_clients(Duration::from_secs(10)).unwrap();
        let dest =
            std::env::temp_dir().join(format!("lanka-gh-dl-noleak-{}.bin", std::process::id()));
        let base = format!("http://{addr}");
        let err = download_asset_api(
            &no_redir,
            &plain,
            &base,
            "org/priv",
            42,
            "test-secret-tok",
            &dest,
        )
        .await
        .unwrap_err();
        let display = format!("{err:#}");
        let debug = format!("{err:?}");
        assert!(
            !display.contains(secret_sig)
                && !debug.contains(secret_sig)
                && !display.contains("X-Amz-Signature")
                && !debug.contains("X-Amz-Signature"),
            "signed URL leaked into error:\ndisplay={display}\ndebug={debug}"
        );
        assert!(!dest.exists());
    }
}

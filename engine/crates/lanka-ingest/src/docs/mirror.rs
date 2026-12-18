//! `lanka docs mirror`: GitHub as the only home of the public gazette PDFs
//! (13 §1.4, ADR 0028).
//!
//! **Layout.** Every archived PDF is one asset of a GitHub release, so every
//! file has one stable public URL. Releases are per month and language,
//! `gazettes-YYYY-MM-<lang>` (a release that would pass 950 assets continues
//! in `…-2`, `…-3`, see [`assign_tags`]); the asset is `<doc_id>_<lang>.pdf`.
//! The month's text (`text-YYYY-MM.tar.gz`) and manifest
//! (`manifest-YYYY-MM.jsonl`) go in the release `text-YYYY-MM`. The
//! repository's git keeps `metadata/documents/<year>.jsonl` (each file with
//! its `url`, `release` and `asset`), `metadata/revisions/<year>.jsonl`,
//! `months/<YYYY-MM>.json`, the README and the weekly `verify` workflow.
//!
//! **Per file** (idempotent and resumable; a few at a time):
//!
//! 1. an asset of that name that already has GitHub's digest and size equal
//!    to ours is *adopted*, not uploaded again;
//! 2. one with a wrong digest (or a broken upload) is deleted;
//! 3. otherwise the local blob is re-hashed against the database, uploaded
//!    and the asset's `digest` and size compared with our SHA-256 and byte
//!    count;
//! 4. only then is the row marked (`docs.files.mirror_verified_at`), so a
//!    file counts as archived on GitHub exactly when GitHub's own checksum
//!    matched. Nothing is ever pruned from the store before that.
//!
//! **Per month**, after its files: the month's text and manifest are
//! published when the manifest changed, and the metadata of the year, the
//! month file, the README and the verify workflow are committed and pushed.
//! A large backfill therefore leaves a trail of one commit per month and can
//! be stopped and restarted at any point.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Datelike, NaiveDate, SecondsFormat, Utc};
use flate2::Compression;
use flate2::write::GzEncoder;
use futures::StreamExt;
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::Mutex;

use super::files::blob_ref;
use super::gh::{Asset, Gh, GhCli, GhError, GhStats, MAX_ASSETS_PER_RELEASE, Release};
use super::harvest::{Collection, load_collection};
use super::percent_encode;

/// The public repository the archive is mirrored to.
pub const DEFAULT_REPO: &str = "lanka-data-layer/archive-gazettes";

/// Default waits between database retries on connection-class errors (total ~8 minutes).
pub const DEFAULT_DB_RETRY_WAITS: &[Duration] = &[
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
];

/// Why title-only text is held when no private archive is configured.
pub const PRIVATE_NOT_CONFIGURED: &str = "private archive not configured";

/// Why title-only text of a collection other than the default one is held.
pub const PRIVATE_DEFAULT_COLLECTION_ONLY: &str =
    "the private text archive takes only the default collection (text archives are keyed by month)";

/// GitHub allows under 2 GiB per asset.
const ASSET_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

const STATS_START: &str = "<!-- stats:start -->";
const STATS_END: &str = "<!-- stats:end -->";

const README_TEMPLATE: &str = include_str!("../../assets/archive/README.md");
const VERIFY_WORKFLOW: &str = include_str!("../../assets/archive/verify.yml");
const VERIFY_SCRIPT: &str = include_str!("../../assets/archive/verify.py");

#[derive(Debug, Clone)]
pub struct MirrorOptions {
    /// Local clone of the archive repository (cloned when missing).
    pub repo_dir: PathBuf,
    /// Months to mirror (`YYYY-MM`); empty = every month with files to mirror.
    pub months: Vec<String>,
    /// Plan and check against GitHub (read-only); upload, write and commit nothing.
    pub dry_run: bool,
    /// At most this many files in the run (oldest first).
    pub limit: Option<usize>,
    /// `owner/name` of the GitHub repository.
    pub github_repo: String,
    /// The `gh` binary.
    pub gh_bin: String,
    /// Token for `gh` (`GH_TOKEN`) and git pushes; `None` = the machine's login.
    pub token: Option<String>,
    /// Files in flight (2–4).
    pub concurrency: usize,
    /// Content-creating requests allowed per minute and per hour (0 = no pacing).
    pub per_minute: u32,
    pub per_hour: u32,
    /// Where to clone the archive repository from when `repo_dir` is missing.
    pub clone_url: Option<String>,
    /// Delete the old tar release of a month (tag `YYYY-MM`) once the month
    /// is fully verified in the new layout.
    pub retire_legacy: bool,
    /// Assets per release before the next chunk starts.
    pub max_assets: usize,
    /// Where the temporary text and manifest files are built.
    pub work_dir: Option<PathBuf>,
    /// Waits between database retries when the database is unavailable.
    pub db_retry_waits: Vec<Duration>,
    /// `owner/name` of the private archive that holds the text of the
    /// title-only kinds. `None`: [`run`] reads `LANKA_ARCHIVE_PRIVATE_REPO`;
    /// empty or unset there, that text is held in the store, not published.
    pub private_repo: Option<String>,
}

impl MirrorOptions {
    #[must_use]
    pub fn new(repo_dir: impl Into<PathBuf>) -> Self {
        Self {
            repo_dir: repo_dir.into(),
            months: Vec::new(),
            dry_run: false,
            limit: None,
            github_repo: DEFAULT_REPO.to_owned(),
            gh_bin: "gh".to_owned(),
            token: None,
            concurrency: 3,
            per_minute: 80,
            per_hour: 500,
            clone_url: None,
            retire_legacy: true,
            max_assets: MAX_ASSETS_PER_RELEASE,
            work_dir: None,
            db_retry_waits: DEFAULT_DB_RETRY_WAITS.to_vec(),
            private_repo: None,
        }
    }
}

// ── records ────────────────────────────────────────────────────────────────

/// One file of a document, as published in `metadata/documents`.
#[derive(Debug, Clone, Serialize)]
pub struct FileRec {
    pub lang: String,
    pub status: String,
    pub sha256: Option<String>,
    pub bytes: Option<i64>,
    pub pages: Option<i32>,
    pub text_status: Option<String>,
    #[serde(skip)]
    pub text_sha256: Option<String>,
    pub source_url: String,
    /// The stable GitHub URL; present once the asset is verified in the
    /// public archive. Never set for a gazette of a restricted kind
    /// ([`lanka_core::docs_search::RESTRICTED_KINDS`]): its PDF is archived
    /// only privately, and the public line carries the source URL alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// Verified on GitHub (public or private archive) against the current
    /// checksum. Not published: it only feeds the month's counts.
    #[serde(skip)]
    pub mirrored: bool,
}

/// One document, as published in `metadata/documents`.
#[derive(Debug, Clone, Serialize)]
pub struct DocRec {
    pub doc_id: String,
    pub number: Option<String>,
    pub sub_number: Option<String>,
    pub issued_on: NaiveDate,
    pub title: Value,
    pub keywords: Option<Value>,
    pub upstream_id: String,
    pub upstream_updated_at: Option<DateTime<Utc>>,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub withdrawn_at: Option<DateTime<Utc>>,
    /// The gazette's kind (`docs.documents.kind`); decides whether its text
    /// is public or kept in the private archive ([`super::textmirror::required_text_scope`]).
    /// Not published in the metadata lines.
    #[serde(skip)]
    pub kind: Option<String>,
    pub files: Vec<FileRec>,
}

/// One line of `manifest-YYYY-MM.jsonl`.
#[derive(Debug, Clone, Serialize)]
pub struct ManifestLine {
    pub doc_id: String,
    pub lang: String,
    pub sha256: Option<String>,
    pub bytes: Option<i64>,
    pub pages: Option<i32>,
    pub text_status: Option<String>,
    pub text_sha256: Option<String>,
    pub source_url: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

/// The asset name of an archived PDF.
#[must_use]
pub fn pdf_name(doc_id: &str, lang: &str) -> String {
    format!("{doc_id}_{lang}.pdf")
}

/// The entry name of a file's text in the month's text archive.
#[must_use]
pub fn text_name(doc_id: &str, lang: &str) -> String {
    format!("{doc_id}_{lang}.txt")
}

/// Release tag of the PDFs of a month in a language, `n` = 1 for the first
/// chunk: `gazettes-2022-03-en`, then `gazettes-2022-03-en-2`, ….
#[must_use]
pub fn pdf_tag(month: &str, lang: &str, n: usize) -> String {
    if n <= 1 {
        format!("gazettes-{month}-{lang}")
    } else {
        format!("gazettes-{month}-{lang}-{n}")
    }
}

/// Prefix of the release tags of the restricted PDFs in the private archive.
pub const RESTRICTED_TAG_PREFIX: &str = "gazettes-restricted-";

/// Release tag of the restricted PDFs ([`lanka_core::docs_search::RESTRICTED_KINDS`])
/// of a year in the **private** archive, `n` = 1 for the first chunk:
/// `gazettes-restricted-2024`, then `gazettes-restricted-2024-2`, ….
#[must_use]
pub fn restricted_tag(year: i32, n: usize) -> String {
    if n <= 1 {
        format!("{RESTRICTED_TAG_PREFIX}{year}")
    } else {
        format!("{RESTRICTED_TAG_PREFIX}{year}-{n}")
    }
}

/// The first chunk of `year`'s restricted release whose count in `counts` is
/// below `cap` (the count is taken).
pub fn assign_restricted_tag(
    year: i32,
    counts: &mut BTreeMap<String, usize>,
    cap: usize,
) -> String {
    for n in 1.. {
        let tag = restricted_tag(year, n);
        let c = counts.entry(tag.clone()).or_default();
        if *c < cap {
            *c += 1;
            return tag;
        }
    }
    unreachable!("an unbounded range always yields a tag")
}

/// Where a gazette's PDF is archived, by its kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfRoute {
    /// The public gazette archive.
    Public,
    /// The private archive only ([`lanka_core::docs_search::RESTRICTED_KINDS`]).
    Restricted,
    /// Not classified yet: uploaded nowhere until the kind is known, since
    /// it may turn out to be restricted.
    Unclassified,
}

/// The route of a PDF of a gazette of `kind`.
#[must_use]
pub fn pdf_route(kind: Option<&str>) -> PdfRoute {
    match kind {
        None => PdfRoute::Unclassified,
        Some(k) if lanka_core::docs_search::is_pdf_restricted(k) => PdfRoute::Restricted,
        Some(_) => PdfRoute::Public,
    }
}

/// Release tag of a month's text archive and manifest.
#[must_use]
pub fn text_tag(month: &str) -> String {
    format!("text-{month}")
}

/// The stable public URL of an asset.
#[must_use]
pub fn asset_url(repo: &str, tag: &str, asset: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{asset}")
}

/// The URL the file was fetched from: the collection's proxy plus the encoded path.
#[must_use]
pub fn source_url(file_proxy: &str, upstream_path: &str) -> String {
    format!("{file_proxy}{}", percent_encode(upstream_path))
}

/// Lines of the **public** manifest of a set of documents, sorted by
/// `(doc_id, lang)`: every file, but the text checksum only for the files
/// whose text is public. The text checksum of a title-only kind is never
/// published (it is in the private manifest, [`private_manifest_lines`]).
#[must_use]
pub fn manifest_lines(docs: &[DocRec]) -> Vec<ManifestLine> {
    let mut lines = all_manifest_lines(docs.iter());
    let private: std::collections::HashSet<&str> = docs
        .iter()
        .filter(|d| {
            super::textmirror::required_text_scope(d.kind.as_deref())
                == super::textmirror::Scope::Private
        })
        .map(|d| d.doc_id.as_str())
        .collect();
    for l in &mut lines {
        if private.contains(l.doc_id.as_str()) {
            l.text_sha256 = None;
        }
    }
    lines
}

/// Lines of the **private** manifest (`archive-private`): only the files of
/// the title-only kinds, with their text checksums.
#[must_use]
pub fn private_manifest_lines(docs: &[DocRec]) -> Vec<ManifestLine> {
    all_manifest_lines(docs.iter().filter(|d| {
        super::textmirror::required_text_scope(d.kind.as_deref())
            == super::textmirror::Scope::Private
    }))
}

fn all_manifest_lines<'a>(docs: impl Iterator<Item = &'a DocRec>) -> Vec<ManifestLine> {
    let mut lines: Vec<ManifestLine> = docs
        .flat_map(|d| {
            d.files.iter().map(|f| ManifestLine {
                doc_id: d.doc_id.clone(),
                lang: f.lang.clone(),
                sha256: f.sha256.clone(),
                bytes: f.bytes,
                pages: f.pages,
                text_status: f.text_status.clone(),
                text_sha256: f.text_sha256.clone(),
                source_url: f.source_url.clone(),
                status: f.status.clone(),
                url: f.url.clone(),
                release: f.release.clone(),
                asset: f.asset.clone(),
            })
        })
        .collect();
    lines.sort_by(|a, b| (&a.doc_id, &a.lang).cmp(&(&b.doc_id, &b.lang)));
    lines
}

/// Compact JSON, one object per line, each line ended by `\n`.
pub fn to_jsonl<T: Serialize>(items: &[T]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for i in items {
        serde_json::to_writer(&mut out, i)?;
        out.push(b'\n');
    }
    Ok(out)
}

#[must_use]
pub fn sha_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// SHA-256 and length of a file, read in 1 MiB steps.
pub fn sha_file(path: &Path) -> Result<(String, u64)> {
    let mut f = File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        h.update(&buf[..k]);
        n += k as u64;
    }
    Ok((hex::encode(h.finalize()), n))
}

// ── chunking ───────────────────────────────────────────────────────────────

/// A file waiting for an asset tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub month: String,
    pub lang: String,
    /// The tag it already has (a re-upload keeps it).
    pub tag: Option<String>,
}

/// Gives every untagged slot a release tag, in the order given: the first
/// chunk `n` of `(month, lang)` whose count is below `cap`. `counts` holds the
/// assets each tag already has and is updated. Deterministic: the same files
/// in the same order always land in the same releases, and a tag that holds
/// verified assets is never renumbered.
pub fn assign_tags(slots: &mut [Slot], counts: &mut BTreeMap<String, usize>, cap: usize) {
    for s in slots.iter_mut() {
        if s.tag.is_some() {
            continue;
        }
        for n in 1.. {
            let tag = pdf_tag(&s.month, &s.lang, n);
            let c = counts.entry(tag.clone()).or_default();
            if *c < cap {
                *c += 1;
                s.tag = Some(tag);
                break;
            }
        }
    }
}

// ── months ─────────────────────────────────────────────────────────────────

/// `YYYY-MM` as the half-open date range `[first day, first day of the next month)`.
pub fn month_range(month: &str) -> Result<(NaiveDate, NaiveDate)> {
    let bad = || anyhow!("{month:?} is not a month (expected YYYY-MM)");
    let (y, m) = month.split_once('-').ok_or_else(bad)?;
    if y.len() != 4 || m.len() != 2 {
        return Err(bad());
    }
    let (y, m): (i32, u32) = (y.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    let from = NaiveDate::from_ymd_opt(y, m, 1).ok_or_else(bad)?;
    let to = if m == 12 {
        NaiveDate::from_ymd_opt(y + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(y, m + 1, 1)
    }
    .ok_or_else(bad)?;
    Ok((from, to))
}

fn year_range(year: i32) -> Result<(NaiveDate, NaiveDate)> {
    Ok((
        NaiveDate::from_ymd_opt(year, 1, 1).context("year")?,
        NaiveDate::from_ymd_opt(year + 1, 1, 1).context("year")?,
    ))
}

pub(crate) fn month_name(month: &str) -> Result<String> {
    let (from, _) = month_range(month)?;
    Ok(from.format("%B %Y").to_string())
}

fn lang_name(lang: &str) -> &str {
    match lang {
        "en" => "English",
        "si" => "Sinhala",
        "ta" => "Tamil",
        other => other,
    }
}

#[must_use]
pub fn human_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

/// Counts of a month, for `months/<m>.json`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MonthStats {
    pub documents: usize,
    pub files_ok: usize,
    pub files_missing: usize,
    pub files_corrupt: usize,
    pub files_pending: usize,
    /// Files on GitHub (verified).
    pub files_mirrored: usize,
    /// Archived files by language.
    pub languages: BTreeMap<String, usize>,
    pub pdf_bytes: u64,
    pub first_issued: Option<NaiveDate>,
    pub last_issued: Option<NaiveDate>,
}

#[must_use]
pub fn month_stats(docs: &[DocRec]) -> MonthStats {
    let mut s = MonthStats {
        documents: docs.len(),
        first_issued: docs.iter().map(|d| d.issued_on).min(),
        last_issued: docs.iter().map(|d| d.issued_on).max(),
        ..MonthStats::default()
    };
    for f in docs.iter().flat_map(|d| &d.files) {
        match f.status.as_str() {
            "ok" => {
                s.files_ok += 1;
                s.files_mirrored += usize::from(f.mirrored);
                *s.languages.entry(f.lang.clone()).or_default() += 1;
                s.pdf_bytes += u64::try_from(f.bytes.unwrap_or(0)).unwrap_or(0);
            }
            "missing" => s.files_missing += 1,
            "corrupt" => s.files_corrupt += 1,
            _ => s.files_pending += 1,
        }
    }
    s
}

/// Release notes of a `gazettes-restricted-YYYY` release (private archive).
#[must_use]
pub fn restricted_release_notes(year: i32) -> String {
    format!(
        "Private: the PDFs of the designation and freezing-order gazettes issued in {year}, kept for the \
         archive and never published (PDPA interim safeguard). One asset per PDF, named \
         `<doc_id>_<lang>.pdf`; the official copies are at documents.gov.lk."
    )
}

/// Release notes of a `gazettes-…` release.
#[must_use]
pub fn pdf_release_notes(month: &str, lang: &str) -> String {
    format!(
        "Extraordinary gazettes of Sri Lanka issued in {}, {} files, archived by Lanka Data Layer.\n\n\
         One asset per PDF, named `<doc_id>_<lang>.pdf`. Each file's SHA-256, size and link are in the \
         repository's `metadata/documents/` (GitHub also computes a SHA-256 digest for every asset). \
         The month's text and manifest are in the release `{}`.",
        month_name(month).unwrap_or_else(|_| month.to_owned()),
        lang_name(lang),
        text_tag(month),
    )
}

#[must_use]
pub fn text_release_notes(month: &str) -> String {
    format!(
        "Text and manifest of the extraordinary gazettes issued in {}.\n\n\
         `text-{month}.tar.gz` holds the UTF-8 text of each file (`<doc_id>_<lang>.txt`, pages separated by form \
         feeds); `manifest-{month}.jsonl` lists every file of the month with its SHA-256, size, link and source URL.\n\n\
         The text of the title-only kinds (land acquisition, land title settlement, designation lists and the \
         weekly sections other than General and Provincial Councils) is not published: those gazettes carry \
         personal data of private people. The manifest lists their files without \
         a text checksum.",
        month_name(month).unwrap_or_else(|_| month.to_owned()),
    )
}

/// Release notes of a month's release in the private archive.
#[must_use]
pub fn private_text_release_notes(month: &str) -> String {
    format!(
        "Private: the text of the title-only gazettes issued in {}, kept for the archive and never published.\n\n\
         `text-{month}.tar.gz` holds their UTF-8 text (`<doc_id>_<lang>.txt`); `manifest-{month}.jsonl` lists \
         those files with their text SHA-256.",
        month_name(month).unwrap_or_else(|_| month.to_owned()),
    )
}

// ── text archive ───────────────────────────────────────────────────────────

fn entry_header(size: u64, mtime: u64) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Regular);
    h.set_size(size);
    h.set_mode(0o644);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(mtime);
    h
}

/// Midnight UTC of a date, as a tar mtime.
#[must_use]
pub fn mtime_of(d: NaiveDate) -> u64 {
    u64::try_from(
        d.and_hms_opt(0, 0, 0)
            .map_or(0, |t| t.and_utc().timestamp()),
    )
    .unwrap_or(0)
}

/// A gzip-compressed tar of in-memory entries (already sorted by name).
#[cfg(test)]
pub(crate) fn write_tar_gz(path: &Path, entries: &[(String, u64, Vec<u8>)]) -> Result<()> {
    let mut w = TarGzWriter::create(path)?;
    for (name, mtime, data) in entries {
        w.append(name, *mtime, data)?;
    }
    w.finish()
}

/// A gzip-compressed tar written one entry at a time, so a caller can stream members
/// into the archive instead of holding them all: the bytes written are the
/// same as `write_tar_gz` (tests) of the same entries in the same order.
pub(crate) struct TarGzWriter {
    b: tar::Builder<GzEncoder<BufWriter<File>>>,
}

impl TarGzWriter {
    pub(crate) fn create(path: &Path) -> Result<Self> {
        let f = File::create(path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self {
            b: tar::Builder::new(GzEncoder::new(BufWriter::new(f), Compression::default())),
        })
    }

    pub(crate) fn append(&mut self, name: &str, mtime: u64, data: &[u8]) -> Result<()> {
        let mut h = entry_header(data.len() as u64, mtime);
        self.b.append_data(&mut h, name, data)?;
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<()> {
        let mut w = self.b.into_inner()?.finish()?;
        w.flush()?;
        Ok(())
    }
}

// ── README ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct YearStats {
    pub year: i32,
    pub documents: i64,
    pub ok: i64,
    pub missing: i64,
    pub corrupt: i64,
    /// `pending` and `failed`: still to be fetched.
    pub pending: i64,
    pub bytes: i64,
    /// Archived files whose asset is verified on GitHub.
    pub on_github: i64,
}

/// The statistics block (without its markers).
#[must_use]
pub fn render_stats(
    years: &[YearStats],
    months_published: &BTreeMap<i32, usize>,
    mirrored_at: DateTime<Utc>,
) -> String {
    let mut out = String::new();
    let total = years.iter().fold(YearStats::default(), |mut t, y| {
        t.documents += y.documents;
        t.ok += y.ok;
        t.missing += y.missing;
        t.corrupt += y.corrupt;
        t.pending += y.pending;
        t.bytes += y.bytes;
        t.on_github += y.on_github;
        t
    });
    out.push_str(&format!(
        "Last mirrored: {}.\n\n",
        mirrored_at.format("%Y-%m-%d %H:%M UTC")
    ));
    out.push_str(
        "| Year | Documents | Files ok | On GitHub | Missing | Corrupt | Pending | Months published |\n",
    );
    out.push_str("|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    let mut published_total = 0usize;
    for y in years {
        let m = months_published.get(&y.year).copied().unwrap_or(0);
        published_total += m;
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {m} |\n",
            y.year, y.documents, y.ok, y.on_github, y.missing, y.corrupt, y.pending
        ));
    }
    out.push_str(&format!(
        "| **Total** | **{}** | **{}** | **{}** | **{}** | **{}** | **{}** | **{published_total}** |\n\n",
        total.documents, total.ok, total.on_github, total.missing, total.corrupt, total.pending
    ));
    out.push_str(&format!(
        "Archive total: {} documents, {} archived files ({} of PDFs), {} of them on GitHub.",
        total.documents,
        total.ok,
        human_bytes(u64::try_from(total.bytes).unwrap_or(0)),
        total.on_github
    ));
    out
}

/// Replaces the text between the stats markers; everything else is kept.
pub fn replace_stats_block(readme: &str, block: &str) -> Result<String> {
    let s = readme
        .find(STATS_START)
        .with_context(|| format!("README has no {STATS_START} marker"))?;
    let e = readme
        .find(STATS_END)
        .with_context(|| format!("README has no {STATS_END} marker"))?;
    ensure!(s + STATS_START.len() <= e, "stats markers are out of order");
    Ok(format!(
        "{}{STATS_START}\n{}\n{}",
        &readme[..s],
        block.trim_end(),
        &readme[e..]
    ))
}

// ── database ───────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct DocRow {
    doc_id: String,
    number: Option<String>,
    sub_number: Option<String>,
    issued_on: NaiveDate,
    title: Value,
    keywords: Option<Value>,
    upstream_id: String,
    upstream_updated_at: Option<DateTime<Utc>>,
    first_seen_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    withdrawn_at: Option<DateTime<Utc>>,
    kind: Option<String>,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    doc_id: String,
    lang: String,
    upstream_path: String,
    status: String,
    sha256: Option<String>,
    bytes: Option<i64>,
    pages: Option<i32>,
    text_status: Option<String>,
    text_sha256: Option<String>,
    mirrored: bool,
    mirror_url: Option<String>,
    mirror_tag: Option<String>,
    mirror_asset: Option<String>,
}

/// Documents issued in `[from, to)` with their files, sorted by `doc_id`. A
/// file carries `url`, `release` and `asset` only when its asset is verified
/// against the current checksum, and never when its gazette is of a
/// restricted kind (its PDF is not public).
pub async fn load_docs(
    pool: &PgPool,
    col: &Collection,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<DocRec>> {
    Ok(load_docs_sqlx(pool, col, from, to).await?)
}

async fn load_docs_sqlx(
    pool: &PgPool,
    col: &Collection,
    from: NaiveDate,
    to: NaiveDate,
) -> std::result::Result<Vec<DocRec>, sqlx::Error> {
    let docs: Vec<DocRow> = sqlx::query_as(
        "SELECT doc_id, number, sub_number, issued_on, title, keywords, upstream_id,
                upstream_updated_at, first_seen_at, last_seen_at, withdrawn_at, kind
           FROM docs.documents
          WHERE collection = $1 AND issued_on >= $2 AND issued_on < $3
          ORDER BY doc_id",
    )
    .bind(&col.id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT f.doc_id, f.lang, f.upstream_path, f.status, f.sha256, f.bytes, f.pages,
                f.text_status, f.text_sha256,
                coalesce(f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256, false)
                  AS mirrored,
                CASE WHEN f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
                          AND NOT coalesce(d.kind = ANY($4), false)
                          AND coalesce(f.mirror_tag, '') NOT LIKE 'gazettes-restricted-%'
                     THEN f.mirror_url END AS mirror_url,
                CASE WHEN f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
                          AND NOT coalesce(d.kind = ANY($4), false)
                          AND coalesce(f.mirror_tag, '') NOT LIKE 'gazettes-restricted-%'
                     THEN f.mirror_tag END AS mirror_tag,
                CASE WHEN f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
                          AND NOT coalesce(d.kind = ANY($4), false)
                          AND coalesce(f.mirror_tag, '') NOT LIKE 'gazettes-restricted-%'
                     THEN f.mirror_asset END AS mirror_asset
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND d.issued_on >= $2 AND d.issued_on < $3
          ORDER BY f.doc_id, f.lang",
    )
    .bind(&col.id)
    .bind(from)
    .bind(to)
    .bind(lanka_core::docs_search::RESTRICTED_KINDS)
    .fetch_all(pool)
    .await?;
    let mut by_doc: BTreeMap<String, Vec<FileRec>> = BTreeMap::new();
    let restricted: std::collections::HashSet<&str> = docs
        .iter()
        .filter(|d| {
            d.kind
                .as_deref()
                .is_some_and(lanka_core::docs_search::is_pdf_restricted)
        })
        .map(|d| d.doc_id.as_str())
        .collect();
    for f in files {
        // the SQL already withholds them; this is the second lock
        let public_link = !restricted.contains(f.doc_id.as_str());
        by_doc.entry(f.doc_id).or_default().push(FileRec {
            lang: f.lang,
            status: f.status,
            sha256: f.sha256,
            bytes: f.bytes,
            pages: f.pages,
            text_status: f.text_status,
            text_sha256: f.text_sha256,
            source_url: source_url(&col.cfg.file_proxy, &f.upstream_path),
            url: f.mirror_url.filter(|_| public_link),
            release: f.mirror_tag.filter(|_| public_link),
            asset: f.mirror_asset.filter(|_| public_link),
            mirrored: f.mirrored,
        });
    }
    Ok(docs
        .into_iter()
        .map(|d| DocRec {
            files: by_doc.remove(&d.doc_id).unwrap_or_default(),
            doc_id: d.doc_id,
            number: d.number,
            sub_number: d.sub_number,
            issued_on: d.issued_on,
            title: d.title,
            keywords: d.keywords,
            upstream_id: d.upstream_id,
            upstream_updated_at: d.upstream_updated_at,
            first_seen_at: d.first_seen_at,
            last_seen_at: d.last_seen_at,
            withdrawn_at: d.withdrawn_at,
            kind: d.kind,
        })
        .collect())
}

#[derive(Serialize)]
struct RevisionLine {
    doc_id: String,
    seen_at: DateTime<Utc>,
    meta_hash: String,
    record: Value,
}

async fn load_revisions(
    pool: &PgPool,
    col: &Collection,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<RevisionLine>> {
    let rows: Vec<(String, DateTime<Utc>, String, Value)> = sqlx::query_as(
        "SELECT r.doc_id, r.seen_at, r.meta_hash, r.record
           FROM docs.document_revisions r JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND d.issued_on >= $2 AND d.issued_on < $3
          ORDER BY r.doc_id, r.seen_at",
    )
    .bind(&col.id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(doc_id, seen_at, meta_hash, record)| RevisionLine {
            doc_id,
            seen_at,
            meta_hash,
            record,
        })
        .collect())
}

#[derive(sqlx::FromRow)]
struct YearRow {
    year: i32,
    documents: i64,
    ok: i64,
    missing: i64,
    corrupt: i64,
    pending: i64,
    bytes: i64,
    on_github: i64,
}

async fn year_stats(pool: &PgPool, col: &Collection) -> Result<Vec<YearStats>> {
    let rows: Vec<YearRow> = sqlx::query_as(
        "SELECT extract(year FROM d.issued_on)::int AS year,
                count(DISTINCT d.doc_id) AS documents,
                count(*) FILTER (WHERE f.status = 'ok') AS ok,
                count(*) FILTER (WHERE f.status = 'missing') AS missing,
                count(*) FILTER (WHERE f.status = 'corrupt') AS corrupt,
                count(*) FILTER (WHERE f.status IN ('pending', 'failed')) AS pending,
                coalesce(sum(f.bytes) FILTER (WHERE f.status = 'ok'), 0)::bigint AS bytes,
                count(*) FILTER (WHERE f.status = 'ok' AND f.mirror_verified_at IS NOT NULL
                                   AND f.mirror_sha256 = f.sha256) AS on_github
           FROM docs.documents d LEFT JOIN docs.files f USING (doc_id)
          WHERE d.collection = $1
          GROUP BY 1 ORDER BY 1",
    )
    .bind(&col.id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| YearStats {
            year: r.year,
            documents: r.documents,
            ok: r.ok,
            missing: r.missing,
            corrupt: r.corrupt,
            pending: r.pending,
            bytes: r.bytes,
            on_github: r.on_github,
        })
        .collect())
}

/// A file to mirror.
#[derive(Debug, Clone, sqlx::FromRow)]
struct Todo {
    doc_id: String,
    lang: String,
    sha256: String,
    bytes: i64,
    issued_on: NaiveDate,
    mirror_tag: Option<String>,
    kind: Option<String>,
}

impl Todo {
    fn month(&self) -> String {
        self.issued_on.format("%Y-%m").to_string()
    }

    fn route(&self) -> PdfRoute {
        pdf_route(self.kind.as_deref())
    }
}

async fn load_todo(
    pool: &PgPool,
    col: &Collection,
    months: &[String],
    limit: Option<usize>,
) -> Result<Vec<Todo>> {
    Ok(sqlx::query_as(
        "SELECT f.doc_id, f.lang, f.sha256, f.bytes, d.issued_on, f.mirror_tag, d.kind
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND f.status = 'ok' AND f.sha256 IS NOT NULL AND f.bytes IS NOT NULL
            AND (f.mirror_verified_at IS NULL OR f.mirror_sha256 IS DISTINCT FROM f.sha256
                 -- reclassified out of a restricted kind: archived only privately so far
                 OR (coalesce(f.mirror_tag, '') LIKE 'gazettes-restricted-%'
                     AND d.kind IS NOT NULL AND d.kind <> ALL($4)))
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
          ORDER BY d.issued_on, f.doc_id, f.lang
          LIMIT $3",
    )
    .bind(&col.id)
    .bind(months)
    .bind(limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .bind(lanka_core::docs_search::RESTRICTED_KINDS)
    .fetch_all(pool)
    .await?)
}

/// Assets per release already recorded as verified.
pub(crate) async fn tag_counts(pool: &PgPool) -> Result<BTreeMap<String, usize>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT mirror_tag, count(*) FROM docs.files
          WHERE mirror_tag IS NOT NULL AND mirror_verified_at IS NOT NULL GROUP BY 1",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(t, n)| (t, usize::try_from(n).unwrap_or(0)))
        .collect())
}

// ── git ────────────────────────────────────────────────────────────────────

fn b64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub(crate) fn git(dir: &Path, token: Option<&str>, args: &[&str]) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir);
    if let Some(t) = token {
        // https only; the token never lands in a remote URL or the config
        cmd.args([
            "-c",
            &format!(
                "http.https://github.com/.extraheader=AUTHORIZATION: basic {}",
                b64(format!("x-access-token:{t}").as_bytes())
            ),
        ]);
    }
    let o = cmd.args(args).output().context("running git")?;
    ensure!(
        o.status.success(),
        "git {} failed: {}",
        args.first().copied().unwrap_or(""),
        String::from_utf8_lossy(&o.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The repository clone: a cache of `github_repo`, reset to origin before each
/// run. Returns any paths changed on the local side (discarded local commits
/// and uncommitted changes under `months/`).
fn prepare_repo(opts: &MirrorOptions) -> Result<Vec<String>> {
    prepare_clone(
        &opts.repo_dir,
        &opts.github_repo,
        opts.clone_url.as_deref(),
        opts.token.as_deref(),
    )
}

fn valid_github_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && owner != "."
        && owner != ".."
        && name != "."
        && name != ".."
        && owner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Returns `true` iff `origin_url` names exactly `github.com/{github_repo}` in
/// either HTTPS (`https://github.com/O/R(.git)`) or SSH
/// (`git@github.com:O/R(.git)`) form, and nothing else.
#[must_use]
pub fn origin_matches_github_repo(origin_url: &str, github_repo: &str) -> bool {
    if !valid_github_repo(github_repo) {
        return false;
    }
    let url = origin_url.trim();
    let tail = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"));
    let Some(tail) = tail else {
        return false;
    };
    tail == github_repo || tail.strip_suffix(".git") == Some(github_repo)
}

fn remote_url_matches_expected(actual: &str, expected: &str) -> bool {
    let actual = actual.trim();
    let expected = expected.trim();
    if actual == expected {
        return true;
    }
    if let (Ok(a), Ok(e)) = (
        std::fs::canonicalize(actual),
        std::fs::canonicalize(expected),
    ) {
        return a == e;
    }
    false
}

/// `text` with the userinfo (`user:pass@`, `x-access-token:TOKEN@`) of every
/// `scheme://` URL in it removed, so a credential in a remote URL or a git
/// `url.<base>.insteadOf` key never reaches an error message or a log.
pub(crate) fn redact_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let authority_end = tail
            .find(|c: char| matches!(c, '/' | '?' | '#' | '"' | '\'' | '`') || c.is_whitespace())
            .unwrap_or(tail.len());
        let authority = &tail[..authority_end];
        let host = authority
            .rfind('@')
            .map_or(authority, |at| &authority[at + 1..]);
        out.push_str(host);
        rest = &tail[authority_end..];
    }
    out.push_str(rest);
    out
}

/// Verifies that the local git clone at `dir` has its `origin` fetch and push
/// URLs pinned to `github.com/{github_repo}` (or to `clone_url` when an
/// explicit local bare-repo remote is supplied by tests). Refuses before any
/// fetch, reset, commit, or push if `origin` points anywhere else.
pub(crate) fn verify_clone_origin(
    dir: &Path,
    github_repo: &str,
    clone_url: Option<&str>,
) -> Result<()> {
    let fetch_url = git(dir, None, &["remote", "get-url", "origin"])
        .with_context(|| format!("{}: reading git remote `origin` URL", dir.display()))?;
    let fetch_url = fetch_url.trim();
    let push_urls_raw = git(
        dir,
        None,
        &["remote", "get-url", "--all", "--push", "origin"],
    )
    .with_context(|| format!("{}: reading git remote `origin` push URL", dir.display()))?;
    let push_urls: Vec<&str> = push_urls_raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    ensure!(
        !push_urls.is_empty(),
        "refusing clone at {}: git remote `origin` has no push URL",
        dir.display()
    );

    if let Some(expected) = clone_url {
        let expected = expected.trim();
        if expected.contains("://") || expected.starts_with("git@") {
            ensure!(
                origin_matches_github_repo(expected, github_repo),
                "refusing clone at {}: clone_url {:?} does not name github.com/{github_repo}",
                dir.display(),
                redact_userinfo(expected)
            );
        }
        ensure!(
            remote_url_matches_expected(fetch_url, expected),
            "refusing clone at {}: origin URL {:?} does not match expected remote {:?} for {github_repo}",
            dir.display(),
            redact_userinfo(fetch_url),
            redact_userinfo(expected)
        );
        for push_url in push_urls {
            ensure!(
                remote_url_matches_expected(push_url, expected),
                "refusing clone at {}: origin push URL {:?} does not match expected remote {:?} for {github_repo}",
                dir.display(),
                redact_userinfo(push_url),
                redact_userinfo(expected)
            );
        }
    } else {
        ensure!(
            origin_matches_github_repo(fetch_url, github_repo),
            "refusing clone at {}: origin URL {:?} does not name github.com/{github_repo}",
            dir.display(),
            redact_userinfo(fetch_url)
        );
        for push_url in push_urls {
            ensure!(
                origin_matches_github_repo(push_url, github_repo),
                "refusing clone at {}: origin push URL {:?} does not name github.com/{github_repo}",
                dir.display(),
                redact_userinfo(push_url)
            );
        }
    }
    Ok(())
}

/// The URL a clone of `github_repo` must push to: `clone_url` when one is
/// given (tests use a local bare repository), otherwise
/// `https://github.com/{github_repo}.git`.
fn pinned_remote_url(github_repo: &str, clone_url: Option<&str>) -> Result<String> {
    match clone_url.map(str::trim) {
        Some(u) => {
            if u.contains("://") || u.starts_with("git@") {
                ensure!(
                    origin_matches_github_repo(u, github_repo),
                    "clone_url {u:?} does not name github.com/{github_repo}"
                );
            }
            Ok(u.to_owned())
        }
        None => {
            ensure!(
                valid_github_repo(github_repo),
                "invalid GitHub repository {github_repo:?}"
            );
            Ok(format!("https://github.com/{github_repo}.git"))
        }
    }
}

/// Refuses when a `url.<base>.insteadOf` or `url.<base>.pushInsteadOf` rule in
/// any git config scope would rewrite `url` to a different repository.
fn ensure_no_foreign_url_rewrite(
    dir: &Path,
    url: &str,
    github_repo: &str,
    clone_url: Option<&str>,
) -> Result<()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "config",
            "--null",
            "--get-regexp",
            r"^url\..*\.(push)?insteadof$",
        ])
        .output()
        .context("running git config")?;
    // exit status 1 means no matching keys
    if !config_found(&out)? {
        return Ok(());
    }
    for entry in out.stdout.split(|b| *b == 0) {
        let entry = String::from_utf8_lossy(entry);
        let Some((key, prefix)) = entry.split_once('\n') else {
            continue;
        };
        let Some(base) = key.strip_prefix("url.").and_then(|k| {
            k.strip_suffix(".pushinsteadof")
                .or_else(|| k.strip_suffix(".insteadof"))
        }) else {
            continue;
        };
        if prefix.is_empty() || !url.starts_with(prefix) {
            continue;
        }
        let rewritten = format!("{base}{}", &url[prefix.len()..]);
        let same = rewritten == url
            || origin_matches_github_repo(&rewritten, github_repo)
            || clone_url.is_some_and(|c| remote_url_matches_expected(&rewritten, c));
        ensure!(
            same,
            "refusing to push from {}: git config {} rewrites {:?} to {:?}, not {github_repo}",
            dir.display(),
            redact_userinfo(key),
            redact_userinfo(url),
            redact_userinfo(&rewritten)
        );
    }
    Ok(())
}

fn config_found(o: &std::process::Output) -> Result<bool> {
    match o.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!(
            "git config failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
    }
}

/// Pushes the current branch of the clone at `dir` to `github_repo` and only
/// there. The destination is the explicit URL of that repository (or
/// `clone_url`), never whatever `origin`, `remote.pushDefault` or
/// `branch.<name>.pushRemote` happen to name, and the clone's `origin` is
/// checked again first so a clone directory that belongs to another
/// repository is refused before anything leaves the machine.
pub(crate) fn push_pinned(
    dir: &Path,
    github_repo: &str,
    clone_url: Option<&str>,
    token: Option<&str>,
) -> Result<()> {
    verify_clone_origin(dir, github_repo, clone_url)?;
    let url = pinned_remote_url(github_repo, clone_url)
        .with_context(|| format!("refusing to push from {}", dir.display()))?;
    ensure_no_foreign_url_rewrite(dir, &url, github_repo, clone_url)?;
    let branch = git(dir, None, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .with_context(|| format!("refusing to push from {}: HEAD is detached", dir.display()))?;
    let branch = branch.trim();
    ensure!(
        !branch.is_empty() && !branch.starts_with('-'),
        "refusing to push from {}: no current branch",
        dir.display()
    );
    git(
        dir,
        token,
        &["push", "--", &url, &format!("HEAD:refs/heads/{branch}")],
    )?;
    // keep the remote-tracking ref in step, as a plain `git push` would
    git(
        dir,
        None,
        &[
            "update-ref",
            &format!("refs/remotes/origin/{branch}"),
            "HEAD",
        ],
    )?;
    Ok(())
}

/// [`prepare_repo`] for any repository: the local clone is a cache that is
/// cloned when missing and reset (`git reset --hard`) to origin before every
/// run. Returns the paths changed on the local side (discarded local commits
/// and uncommitted changes under `months/`).
pub(crate) fn prepare_clone(
    dir: &Path,
    github_repo: &str,
    clone_url: Option<&str>,
    token: Option<&str>,
) -> Result<Vec<String>> {
    if !dir.join(".git").exists() {
        let url = match clone_url {
            Some(u) => {
                let u = u.trim();
                if u.contains("://") || u.starts_with("git@") {
                    ensure!(
                        origin_matches_github_repo(u, github_repo),
                        "refusing to clone into {}: clone_url {u:?} does not name github.com/{github_repo}",
                        dir.display()
                    );
                }
                u.to_owned()
            }
            None => {
                ensure!(
                    valid_github_repo(github_repo),
                    "refusing to clone into {}: invalid GitHub repository {github_repo:?}",
                    dir.display()
                );
                format!("https://github.com/{github_repo}.git")
            }
        };
        if let Some(p) = dir.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut cmd = Command::new("git");
        if let Some(t) = token {
            cmd.args([
                "-c",
                &format!(
                    "http.https://github.com/.extraheader=AUTHORIZATION: basic {}",
                    b64(format!("x-access-token:{t}").as_bytes())
                ),
            ]);
        }
        let o = cmd
            .arg("clone")
            .arg(&url)
            .arg(dir)
            .output()
            .context("running git clone")?;
        ensure!(
            o.status.success(),
            "git clone {url} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    let canonical_dir = std::fs::canonicalize(dir).with_context(|| {
        format!(
            "refusing to reset: {} is not the top of a git work tree",
            dir.display()
        )
    })?;
    let toplevel = git(dir, None, &["rev-parse", "--show-toplevel"])
        .ok()
        .and_then(|s| std::fs::canonicalize(s.trim()).ok());
    ensure!(
        toplevel.as_deref() == Some(canonical_dir.as_path()),
        "refusing to reset: {} is not the top of a git work tree",
        dir.display()
    );
    verify_clone_origin(dir, github_repo, clone_url)?;
    git(dir, token, &["fetch", "--prune", "origin"])?;
    let upstream = git(dir, None, &["rev-parse", "@{u}"])?;
    let upstream = upstream.trim();
    let ahead: usize = git(
        dir,
        None,
        &["rev-list", "--count", &format!("{upstream}..HEAD")],
    )?
    .trim()
    .parse()
    .context("parsing ahead commit count")?;
    let mut discarded = if ahead > 0 {
        let behind: usize = git(
            dir,
            None,
            &["rev-list", "--count", &format!("HEAD..{upstream}")],
        )?
        .trim()
        .parse()
        .context("parsing behind commit count")?;
        let paths: Vec<String> = git(
            dir,
            None,
            &["diff", "--name-only", &format!("{upstream}...HEAD")],
        )?
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
        tracing::warn!(
            path = %dir.display(),
            upstream,
            ahead,
            behind,
            "archive clone is ahead of origin; resetting to upstream"
        );
        paths
    } else {
        Vec::new()
    };
    let dirty_months = git(
        dir,
        None,
        &["status", "--porcelain", "-uall", "--", "months/"],
    )?;
    for line in dirty_months.lines() {
        let Some(entry) = line.get(3..) else {
            continue;
        };
        for path in entry.split(" -> ") {
            let path = path.trim();
            if !path.is_empty() && !discarded.iter().any(|p| p == path) {
                discarded.push(path.to_owned());
            }
        }
    }
    git(dir, None, &["reset", "--hard", upstream])?;
    Ok(discarded)
}

// ── the run ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct MonthReport {
    pub month: String,
    /// Files that needed mirroring this run.
    pub files: usize,
    pub bytes: u64,
    pub uploaded: usize,
    /// Already on GitHub with the right digest: recorded, not uploaded.
    pub adopted: usize,
    /// Dry run: would be uploaded.
    pub would_upload: usize,
    pub failed: usize,
    pub releases: BTreeMap<String, usize>,
    pub text_published: bool,
    /// Title-only texts of the month published to the private archive.
    pub text_private: usize,
    /// Title-only texts of the month held in the store: not in the private
    /// archive (none configured, or it is not private). Never public.
    pub text_held: usize,
    /// PDFs of the month not uploaded anywhere this run (restricted without
    /// a usable private archive, or not classified yet).
    pub pdfs_held: usize,
    pub committed: bool,
    pub legacy_retired: bool,
}

/// The restricted PDFs of the run (`restricted` of the job result): the
/// designation and freezing-order lists, archived only privately.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RestrictedReport {
    /// The private archive used, if any.
    pub repo: Option<String>,
    /// Uploaded to (or adopted in) the private archive this run.
    pub archived: usize,
    /// Restricted PDFs held in the store: no usable private archive. Never public.
    pub held: usize,
    /// PDFs whose gazette has no kind yet: held until classified (they may be restricted).
    pub unclassified: usize,
    /// Why restricted PDFs are held.
    pub reason: Option<String>,
}

/// The title-only text of the run (`text_private` of the job result).
#[derive(Debug, Clone, Default, Serialize)]
pub struct TextPrivateReport {
    /// The private archive used, if any.
    pub repo: Option<String>,
    /// Texts published to (or already verified in) the private archive.
    pub published: usize,
    /// Texts kept in the store because the private archive is unavailable.
    pub held: usize,
    /// Why texts are held.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MirrorReport {
    pub dry_run: bool,
    pub repo: String,
    pub files_selected: usize,
    pub uploaded: usize,
    pub adopted: usize,
    pub would_upload: usize,
    pub failed: usize,
    pub bytes_uploaded: u64,
    pub elapsed_secs: u64,
    pub files_per_minute: f64,
    pub github: GhStats,
    pub text_private: TextPrivateReport,
    pub restricted: RestrictedReport,
    /// Restricted PDFs still verified in the public archive (from before the
    /// safeguard). `lanka docs restrict --stage` copies them to the private
    /// archive; they are never deleted automatically.
    pub restricted_public: usize,
    pub months: Vec<MonthReport>,
    pub errors: Vec<String>,
    pub message: String,
}

/// Progress with a rolling ETA, logged to stderr.
struct Progress {
    total: usize,
    total_bytes: u64,
    started: Instant,
    done: AtomicUsize,
    bytes: AtomicU64,
    last_log_ms: AtomicU64,
}

impl Progress {
    fn new(total: usize, total_bytes: u64) -> Self {
        Self {
            total,
            total_bytes,
            started: Instant::now(),
            done: AtomicUsize::new(0),
            bytes: AtomicU64::new(0),
            last_log_ms: AtomicU64::new(0),
        }
    }

    fn line(&self) -> String {
        let done = self.done.load(Ordering::Relaxed);
        let bytes = self.bytes.load(Ordering::Relaxed);
        let secs = self.started.elapsed().as_secs_f64().max(0.001);
        let rate = done as f64 / secs * 60.0;
        let eta = if done == 0 {
            "unknown".to_owned()
        } else {
            let left = (self.total.saturating_sub(done)) as f64 / (done as f64 / secs);
            format_eta(left)
        };
        format!(
            "mirror: {done}/{} files, {} of {}, {rate:.1} files/min, ETA {eta}",
            self.total,
            human_bytes(bytes),
            human_bytes(self.total_bytes)
        )
    }

    fn tick(&self, size: u64) {
        let done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        self.bytes.fetch_add(size, Ordering::Relaxed);
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let last = self.last_log_ms.load(Ordering::Relaxed);
        if done == self.total || done.is_multiple_of(25) || now.saturating_sub(last) >= 20_000 {
            self.last_log_ms.store(now, Ordering::Relaxed);
            eprintln!("{}", self.line());
            tracing::info!("{}", self.line());
        }
    }
}

/// `1h 05m`, `12m`, `45s`.
#[must_use]
pub fn format_eta(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=172_799 => format!("{}h {:02}m", s / 3600, s % 3600 / 60),
        _ => format!("{:.1} days", s as f64 / 86_400.0),
    }
}

pub(crate) struct RelState {
    pub(crate) release: Release,
    pub(crate) assets: HashMap<String, Asset>,
}

pub(crate) struct Ctx<'a> {
    pub(crate) pool: &'a PgPool,
    pub(crate) store: &'a dyn BlobStore,
    pub(crate) gh: &'a dyn Gh,
    pub(crate) repo: &'a str,
    pub(crate) dry_run: bool,
    pub(crate) db_retry_waits: &'a [Duration],
    /// The private archive for the title-only text (`None`: held in the store).
    pub(crate) private: Option<super::textmirror::PrivateTarget<'a>>,
    /// Why there is no usable private archive (reported with held texts).
    pub(crate) private_off: Option<String>,
    /// This context uploads restricted PDFs to the private archive (and
    /// nothing else); a public context never takes one.
    pub(crate) pdf_private: bool,
    unrecorded: AtomicUsize,
    releases: Mutex<HashMap<String, Arc<Mutex<RelState>>>>,
    /// Dry run: tags known not to exist yet.
    absent: Mutex<std::collections::HashSet<String>>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(
        pool: &'a PgPool,
        store: &'a dyn BlobStore,
        gh: &'a dyn Gh,
        repo: &'a str,
        dry_run: bool,
    ) -> Self {
        Self {
            pool,
            store,
            gh,
            repo,
            dry_run,
            db_retry_waits: DEFAULT_DB_RETRY_WAITS,
            private: None,
            private_off: Some(PRIVATE_NOT_CONFIGURED.to_owned()),
            pdf_private: false,
            unrecorded: AtomicUsize::new(0),
            releases: Mutex::new(HashMap::new()),
            absent: Mutex::new(std::collections::HashSet::new()),
        }
    }

    pub(crate) fn with_db_retry_waits(mut self, waits: &'a [Duration]) -> Self {
        self.db_retry_waits = waits;
        self
    }

    pub(crate) fn with_private(mut self, p: Option<super::textmirror::PrivateTarget<'a>>) -> Self {
        if p.is_some() {
            self.private_off = None;
        }
        self.private = p;
        self
    }

    /// The context of the restricted PDFs: `self` must be built on the
    /// private archive's client and repository, confirmed private.
    pub(crate) fn for_restricted_pdfs(mut self) -> Self {
        self.pdf_private = true;
        self
    }

    pub(crate) fn note_uploaded(&self) {
        self.unrecorded.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn note_recorded(&self) {
        self.unrecorded.fetch_sub(1, Ordering::Relaxed);
    }

    pub(crate) fn unrecorded(&self) -> usize {
        self.unrecorded.load(Ordering::Relaxed)
    }
}

impl Ctx<'_> {
    /// The release of `tag` with its asset listing, created when missing
    /// (`None` in a dry run when it does not exist yet).
    pub(crate) async fn release(
        &self,
        tag: &str,
        title: &str,
        notes: &str,
    ) -> Result<Option<Arc<Mutex<RelState>>>> {
        let mut map = self.releases.lock().await;
        if let Some(r) = map.get(tag) {
            return Ok(Some(Arc::clone(r)));
        }
        if self.dry_run && self.absent.lock().await.contains(tag) {
            return Ok(None);
        }
        let release = match self.gh.release_by_tag(tag).await.map_err(gh_err)? {
            Some(r) => r,
            None if self.dry_run => {
                self.absent.lock().await.insert(tag.to_owned());
                return Ok(None);
            }
            None => self
                .gh
                .create_release(tag, title, notes)
                .await
                .map_err(gh_err)?,
        };
        let assets = self
            .gh
            .list_assets(release.id)
            .await
            .map_err(gh_err)?
            .into_iter()
            .map(|a| (a.name.clone(), a))
            .collect();
        let st = Arc::new(Mutex::new(RelState { release, assets }));
        map.insert(tag.to_owned(), Arc::clone(&st));
        Ok(Some(st))
    }
}

pub(crate) fn gh_err(e: GhError) -> anyhow::Error {
    anyhow::Error::new(e)
}

/// Whether `e` indicates GitHub refused the token's credentials or write
/// permissions (not a rate limit).
pub(crate) fn refused(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        if matches!(
            cause.downcast_ref::<GhError>(),
            Some(GhError::Http {
                status: 401 | 403,
                ..
            })
        ) {
            return true;
        }
        let msg = cause.to_string();
        let git_push = msg.contains("git push failed");
        let git_read = msg.contains("git fetch failed")
            || (msg.contains("git clone ") && msg.contains("failed"));
        // Only git's own wording of an HTTP auth failure counts: a bare "403"
        // or "401" can be part of a commit hash, a path or a file name.
        let auth = msg.contains("error: 403")
            || msg.contains("error: 401")
            || msg.contains("The requested URL returned error: 403")
            || msg.contains("The requested URL returned error: 401")
            || msg.contains("Authentication failed")
            || msg.contains("could not read Username");
        (git_push && (auth || msg.contains("Permission to"))) || (git_read && auth)
    })
}

pub(crate) fn refused_err(repo: &str, e: &anyhow::Error) -> anyhow::Error {
    anyhow!(
        "GitHub refused the archive token for {repo} ({e:#}): LANKA_ARCHIVE_GITHUB_TOKEN needs Contents read and write on this repository"
    )
}

/// Returned when a connection-class database error persists past the retry schedule.
#[derive(Debug, thiserror::Error)]
#[error("database unavailable: {source}")]
pub(crate) struct DbUnavailable {
    #[source]
    pub(crate) source: sqlx::Error,
}

/// Connection-class errors that warrant waiting for the database to recover.
pub(crate) fn is_db_connection_error(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => true,
        sqlx::Error::Database(db) => matches!(db.code().as_deref(), Some("53300" | "57P03")),
        _ => false,
    }
}

pub(crate) fn db_unavailable(e: &anyhow::Error) -> Option<&DbUnavailable> {
    e.chain()
        .find_map(|cause| cause.downcast_ref::<DbUnavailable>())
}

pub(crate) fn db_unavailable_err(e: &sqlx::Error, unrecorded: usize) -> anyhow::Error {
    anyhow!(
        "database unavailable for 8 minutes: {e}; {unrecorded} files uploaded but not recorded will be adopted on the next run"
    )
}

/// Retries a database operation on connection-class errors according to `waits`.
/// Non-connection errors return immediately without retrying.
pub(crate) async fn retry_db<T, F, Fut>(waits: &[Duration], op_name: &str, mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<T, sqlx::Error>>,
{
    let mut attempt = 0usize;
    loop {
        match op().await {
            Ok(v) => return Ok(v),
            Err(e) if is_db_connection_error(&e) => {
                if let Some(&wait) = waits.get(attempt) {
                    attempt += 1;
                    tracing::warn!(
                        op = op_name,
                        attempt,
                        total = waits.len(),
                        wait_secs = wait.as_secs(),
                        error = %e,
                        "database connection error; waiting before retry"
                    );
                    eprintln!(
                        "mirror: database error during {op_name} ({e}); retrying in {}s ({attempt}/{})",
                        wait.as_secs(),
                        waits.len()
                    );
                    tokio::time::sleep(wait).await;
                } else {
                    return Err(anyhow::Error::new(DbUnavailable { source: e }));
                }
            }
            Err(e) => return Err(anyhow::Error::new(e)),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Uploaded,
    Adopted,
    WouldUpload,
    /// Dry run: an asset with the right digest is already there.
    WouldAdopt,
}

/// Re-reads the asset from GitHub until its digest shows (GitHub computes it
/// just after the upload), then returns it.
async fn settled(gh: &dyn Gh, a: Asset) -> Result<Asset> {
    let mut a = a;
    for i in 0..6u64 {
        if a.digest.is_some() {
            return Ok(a);
        }
        tokio::time::sleep(Duration::from_millis(500 * (i + 1))).await;
        a = gh.get_asset(a.id).await.map_err(gh_err)?;
    }
    Ok(a)
}

/// Uploads `path` as `name` into the release and verifies GitHub's digest and
/// size against `sha`/`bytes`; replaces a wrong asset of that name. Returns
/// the verified asset and whether it was already there.
pub(crate) async fn put_verified(
    gh: &dyn Gh,
    rel: &Arc<Mutex<RelState>>,
    name: &str,
    path: &Path,
    sha: &str,
    bytes: u64,
) -> Result<(Asset, bool)> {
    ensure!(
        bytes < ASSET_LIMIT,
        "{name} is {bytes} bytes, over GitHub's 2 GiB asset limit"
    );
    let release_id;
    {
        let mut st = rel.lock().await;
        release_id = st.release.id;
        if let Some(a) = st.assets.get(name).cloned() {
            if a.matches(sha, bytes) {
                return Ok((a, true));
            }
            tracing::warn!(asset = name, digest = ?a.digest, state = %a.state, "asset does not match; replacing");
            gh.delete_asset(a.id).await.map_err(gh_err)?;
            st.assets.remove(name);
        }
    }
    let mut last = String::new();
    for _ in 0..3 {
        match gh.upload_asset(release_id, name, path).await {
            Ok(a) => {
                let a = settled(gh, a).await?;
                if a.matches(sha, bytes) {
                    rel.lock().await.assets.insert(name.to_owned(), a.clone());
                    return Ok((a, false));
                }
                last = format!(
                    "uploaded {name} but GitHub reports {} bytes, state {}, digest {:?}; expected {bytes} bytes, sha256:{sha}",
                    a.size, a.state, a.digest
                );
                gh.delete_asset(a.id).await.map_err(gh_err)?;
            }
            Err(GhError::AlreadyExists) => {
                // our listing was stale: look again
                let assets = gh.list_assets(release_id).await.map_err(gh_err)?;
                let mut st = rel.lock().await;
                st.assets = assets.into_iter().map(|a| (a.name.clone(), a)).collect();
                if let Some(a) = st.assets.get(name).cloned() {
                    if a.matches(sha, bytes) {
                        return Ok((a, true));
                    }
                    gh.delete_asset(a.id).await.map_err(gh_err)?;
                    st.assets.remove(name);
                }
            }
            Err(e) => return Err(gh_err(e)),
        }
    }
    bail!("{name}: {last}")
}

/// [`put_verified`] for a month's text tarball of `scope`, uploaded as
/// `name` (the stable [`tar_name`](super::textmirror::tar_name), or the
/// staged [`next_tar_name`](super::textmirror::next_tar_name) of the text
/// split). Unless GitHub already lists exactly this tarball under `name`, the
/// month's verification marks in that scope are cleared (committed) before
/// anything is deleted or uploaded, whenever the asset about to be replaced
/// may be the one those marks point at: always for the stable name, and for
/// any other name when the month's archive row of `scope` records it.
/// Replacing the asset deletes the old one first, and a failure between that
/// deletion and the verified upload must never leave rows marked verified
/// against a tarball that is gone (the cache sweep would evict their only
/// local copy). Before the marks go, the text of every row they cover is put
/// in the store: from `have` (the members of the recorded tarball, already
/// read and verified by the caller) when it holds it, else read back from the
/// old tarball ([`keep_scope_texts`](super::textmirror::keep_scope_texts)).
/// A row that leaves the tarball (reclassified into the other scope, its text
/// changed, its file no longer ok) would otherwise lose its only copy, and so
/// would every member when the new upload fails. `gh` is the client of the
/// repository that holds the tarball. The caller records the new tarball once
/// it is verified.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn put_verified_text_tar(
    pool: &PgPool,
    store: &dyn BlobStore,
    gh: &dyn Gh,
    rel: &Arc<Mutex<RelState>>,
    month: &str,
    scope: super::textmirror::Scope,
    name: &str,
    have: Option<&HashMap<String, Vec<u8>>>,
    path: &Path,
    sha: &str,
    bytes: u64,
) -> Result<(Asset, bool)> {
    use super::textmirror as tm;
    let listed = rel
        .lock()
        .await
        .assets
        .get(name)
        .is_some_and(|a| a.matches(sha, bytes));
    if !listed
        && (name == tm::tar_name(month)
            || tm::recorded_asset(pool, month, scope).await?.as_deref() == Some(name))
    {
        let src = crate::srcarchive::private::PrivateSource::Gh(gh);
        let private = (scope == tm::Scope::Private).then_some(&src);
        tm::keep_scope_texts(pool, store, month, scope, private, have, None).await?;
        tm::clear_scope_marks(pool, month, scope).await?;
    }
    put_verified(gh, rel, name, path, sha, bytes).await
}

/// Mirrors one PDF: a public one with the public context, a restricted one
/// with the private context ([`Ctx::for_restricted_pdfs`]); anything else is
/// refused before GitHub is asked.
async fn mirror_one(ctx: &Ctx<'_>, t: &Todo, tag: &str) -> Result<Outcome> {
    let name = pdf_name(&t.doc_id, &t.lang);
    let month = t.month();
    let bytes = u64::try_from(t.bytes).context("negative byte count")?;
    match t.route() {
        PdfRoute::Unclassified => {
            bail!(
                "{name}: the gazette has no kind yet; its PDF is not uploaded until it is classified"
            )
        }
        PdfRoute::Restricted => ensure!(
            ctx.pdf_private && tag.starts_with(RESTRICTED_TAG_PREFIX),
            "{name}: refusing to upload the PDF of a restricted gazette to {} ({tag})",
            ctx.repo
        ),
        PdfRoute::Public => ensure!(
            !ctx.pdf_private && !tag.starts_with(RESTRICTED_TAG_PREFIX),
            "{name}: a public gazette's PDF does not go to the private archive {}",
            ctx.repo
        ),
    }
    let (title, notes) = if ctx.pdf_private {
        let year = t.issued_on.year();
        (
            format!("Restricted gazettes, {year} (private)"),
            restricted_release_notes(year),
        )
    } else {
        (
            format!("Gazettes {}, {}", month_name(&month)?, lang_name(&t.lang)),
            pdf_release_notes(&month, &t.lang),
        )
    };
    let Some(rel) = ctx.release(tag, &title, &notes).await? else {
        return Ok(Outcome::WouldUpload);
    };
    if ctx.dry_run {
        let st = rel.lock().await;
        return Ok(match st.assets.get(&name) {
            Some(a) if a.matches(&t.sha256, bytes) => Outcome::WouldAdopt,
            _ => Outcome::WouldUpload,
        });
    }

    // the local blob must be the bytes the database describes
    let blob = blob_ref(&t.sha256, t.bytes)?;
    let existing = rel.lock().await.assets.get(&name).cloned();
    let adopt = existing
        .as_ref()
        .is_some_and(|a| a.matches(&t.sha256, bytes));
    let path = if adopt {
        PathBuf::new()
    } else {
        let path = ctx
            .store
            .local_path(Ns::Raw, &blob.key)
            .with_context(|| format!("{name}: the store is not local, cannot upload from it"))?;
        let (p2, want) = (path.clone(), t.sha256.clone());
        let (got, len) = tokio::task::spawn_blocking(move || sha_file(&p2))
            .await?
            .with_context(|| format!("{name}: reading the local blob"))?;
        ensure!(
            got.eq_ignore_ascii_case(&want) && len == bytes,
            "{name}: the local blob is sha256 {got} / {len} bytes, the database says {want} / {bytes}"
        );
        path
    };
    let (asset, existed) = put_verified(ctx.gh, &rel, &name, &path, &t.sha256, bytes).await?;
    ctx.note_uploaded();

    let url = asset_url(ctx.repo, tag, &name);
    let asset_id = i64::try_from(asset.id).unwrap_or(i64::MAX);
    let n = retry_db(ctx.db_retry_waits, "record mirrored file", || async {
        sqlx::query(
            "UPDATE docs.files SET mirror_repo = $3, mirror_tag = $4, mirror_asset = $5,
                    mirror_asset_id = $6, mirror_url = $7, mirror_sha256 = $8,
                    mirror_verified_at = now()
              WHERE doc_id = $1 AND lang = $2 AND sha256 = $8",
        )
        .bind(&t.doc_id)
        .bind(&t.lang)
        .bind(ctx.repo)
        .bind(tag)
        .bind(&name)
        .bind(asset_id)
        .bind(&url)
        .bind(&t.sha256)
        .execute(ctx.pool)
        .await
    })
    .await?
    .rows_affected();
    ctx.note_recorded();
    if n == 0 {
        tracing::warn!(doc = %t.doc_id, lang = %t.lang, "the file changed while it was uploaded; not recorded");
    }
    Ok(if existed {
        Outcome::Adopted
    } else {
        Outcome::Uploaded
    })
}

async fn mirror_task<'a>(
    ctx: &Ctx<'_>,
    restricted: Option<&Ctx<'_>>,
    progress: &Progress,
    t: &'a Todo,
) -> (&'a Todo, Result<Outcome>) {
    let tag = t.mirror_tag.clone().unwrap_or_default();
    let r = match (t.route(), restricted) {
        (PdfRoute::Restricted, Some(p)) => mirror_one(p, t, &tag).await,
        (PdfRoute::Restricted, None) => Err(anyhow!(
            "{} {}: restricted PDF and no usable private archive",
            t.doc_id,
            t.lang
        )),
        _ => mirror_one(ctx, t, &tag).await,
    };
    progress.tick(u64::try_from(t.bytes).unwrap_or(0));
    (t, r)
}

/// Mirrors the files that are not verified on GitHub yet. See the module docs.
pub async fn run(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &MirrorOptions,
) -> Result<MirrorReport> {
    let gh = GhCli::new(
        &opts.gh_bin,
        &opts.github_repo,
        opts.token.clone(),
        opts.per_minute,
        opts.per_hour,
    );
    let mut opts = opts.clone();
    if opts.private_repo.is_none() {
        opts.private_repo = crate::srcarchive::private::configured_private_repo();
    }
    let private_gh = opts.private_repo.as_deref().map(|r| {
        GhCli::new(
            &opts.gh_bin,
            r,
            opts.token.clone(),
            opts.per_minute,
            opts.per_hour,
        )
    });
    run_with_private(
        pool,
        pool,
        store,
        collection,
        &opts,
        &gh,
        private_gh.as_ref().map(|g| g as &dyn Gh),
    )
    .await
}

/// [`run`] with the GitHub side supplied (tests use an in-memory one).
pub async fn run_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &MirrorOptions,
    gh: &dyn Gh,
) -> Result<MirrorReport> {
    run_with_private(pool, pool, store, collection, opts, gh, None).await
}

/// Like [`run_with`], using `record_pool` for recording verified files and checkpointing.
#[doc(hidden)]
pub async fn run_with_record_pool(
    pool: &PgPool,
    record_pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &MirrorOptions,
    gh: &dyn Gh,
) -> Result<MirrorReport> {
    run_with_private(pool, record_pool, store, collection, opts, gh, None).await
}

/// [`run_with_record_pool`] with the GitHub side of the private archive
/// (`opts.private_repo`) supplied: the title-only text goes there.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub async fn run_with_private(
    pool: &PgPool,
    record_pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &MirrorOptions,
    gh: &dyn Gh,
    private_gh: Option<&dyn Gh>,
) -> Result<MirrorReport> {
    let col = load_collection(pool, collection).await?;
    let private_repo = opts
        .private_repo
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    if let Some(r) = private_repo {
        ensure!(
            r != opts.github_repo,
            "refusing private archive {r}: it is the public archive repository"
        );
    }
    // `docs.text_archives` is keyed by (month, scope), not by collection, and
    // the private archive is one repository: only the default collection may
    // write private tarballs, or two collections would replace each other's.
    // The title-only text of another collection is held in the store.
    let shared_key = collection != lanka_core::health::DEFAULT_ARCHIVE_COLLECTION;
    let private = match (private_repo, private_gh) {
        (Some(repo), Some(gh)) if !shared_key => {
            Some(super::textmirror::PrivateTarget { gh, repo })
        }
        _ => None,
    };
    let started = Instant::now();
    let mut report = MirrorReport {
        dry_run: opts.dry_run,
        repo: opts.github_repo.clone(),
        ..MirrorReport::default()
    };
    for m in &opts.months {
        month_range(m)?;
    }
    let discarded = prepare_repo(opts).map_err(|e| {
        if refused(&e) {
            refused_err(&opts.github_repo, &e)
        } else {
            e
        }
    })?;

    // ── plan ──
    let mut todo = load_todo(pool, &col, &opts.months, opts.limit).await?;

    // ── route: restricted PDFs to the private archive only, unclassified
    // ones nowhere yet (PDPA safeguard, 13 §1.5) ──
    report.restricted.repo = private_repo.map(str::to_owned);
    let restricted_target = if todo.iter().any(|t| t.route() == PdfRoute::Restricted) {
        match (private_repo, private_gh) {
            (Some(repo), Some(pgh)) => match pgh.repo_is_private().await {
                Ok(true) => Ok(Some(super::textmirror::PrivateTarget { gh: pgh, repo })),
                Ok(false) => {
                    report.restricted.reason = Some(format!(
                        "refusing to use {repo} as a private archive: GitHub reports it is public (not private)"
                    ));
                    Ok(None)
                }
                // not a definite answer: those PDFs fail this run, nothing is uploaded
                Err(e) => Err(format!(
                    "could not confirm that the private archive {repo} is private ({e}); \
                     restricted PDFs not uploaded"
                )),
            },
            _ => {
                report.restricted.reason = Some(PRIVATE_NOT_CONFIGURED.to_owned());
                Ok(None)
            }
        }
    } else {
        Ok(None)
    };
    let mut held_by_month: BTreeMap<String, usize> = BTreeMap::new();
    let mut restricted_failed = 0usize;
    todo.retain(|t| match (t.route(), &restricted_target) {
        (PdfRoute::Public, _) | (PdfRoute::Restricted, Ok(Some(_))) => true,
        (PdfRoute::Restricted, Ok(None)) => {
            report.restricted.held += 1;
            *held_by_month.entry(t.month()).or_default() += 1;
            false
        }
        (PdfRoute::Restricted, Err(_)) => {
            restricted_failed += 1;
            false
        }
        (PdfRoute::Unclassified, _) => {
            report.restricted.unclassified += 1;
            *held_by_month.entry(t.month()).or_default() += 1;
            false
        }
    });
    if let Err(msg) = &restricted_target {
        eprintln!("mirror: {restricted_failed} restricted PDFs FAILED: {msg}");
        tracing::error!("{msg}");
        report.failed += restricted_failed;
        report.errors.push(msg.clone());
    }
    if report.restricted.held + report.restricted.unclassified > 0 {
        eprintln!(
            "mirror: {} restricted PDFs held ({}), {} PDFs of unclassified gazettes held",
            report.restricted.held,
            report.restricted.reason.as_deref().unwrap_or("-"),
            report.restricted.unclassified
        );
    }
    let restricted_target = restricted_target.ok().flatten();

    // tags: public PDFs by month and language, restricted ones by year in
    // the private archive (a stale tag of the other side is dropped)
    let mut counts = tag_counts(pool).await?;
    let mut slots: Vec<Slot> = Vec::new();
    for t in &mut todo {
        let in_private = t
            .mirror_tag
            .as_deref()
            .is_some_and(|g| g.starts_with(RESTRICTED_TAG_PREFIX));
        if t.route() == PdfRoute::Restricted {
            if !in_private {
                t.mirror_tag = Some(assign_restricted_tag(
                    t.issued_on.year(),
                    &mut counts,
                    opts.max_assets,
                ));
            }
        } else {
            if in_private {
                t.mirror_tag = None;
            }
            slots.push(Slot {
                month: t.month(),
                lang: t.lang.clone(),
                tag: t.mirror_tag.clone(),
            });
        }
    }
    assign_tags(&mut slots, &mut counts, opts.max_assets);
    let mut slots = slots.into_iter();
    for t in todo
        .iter_mut()
        .filter(|t| t.route() != PdfRoute::Restricted)
    {
        t.mirror_tag = slots.next().and_then(|s| s.tag);
    }
    report.files_selected = todo.len();
    let mut months: Vec<String> = todo.iter().map(Todo::month).collect();
    months.dedup();
    for m in &opts.months {
        if !months.contains(m) {
            months.push(m.clone());
        }
    }
    for path in &discarded {
        if let Some(stem) = path
            .strip_prefix("months/")
            .and_then(|s| s.strip_suffix(".json"))
            && month_range(stem).is_ok()
            && !months.iter().any(|m| m == stem)
        {
            months.push(stem.to_owned());
        }
    }
    // a month already split whose title-only set changed since (a gazette
    // reclassified into, or out of, a title-only kind after the month was
    // archived): revisited, so its text moves to the scope its kind requires
    if !shared_key {
        for m in super::textmirror::months_to_resplit(pool, &col.id, &opts.months).await? {
            if !months.contains(&m) {
                months.push(m);
            }
        }
    }
    // a month whose published metadata or manifest may still link the PDF of
    // a restricted gazette: revisited, so the public lines lose the link. A
    // month that is here only for that, and whose text is not split yet, has
    // its metadata rewritten but its text left to `lanka docs text-split`:
    // replacing its public tarball would take the owner's promote step.
    let mut unlink_only: std::collections::HashSet<String> = std::collections::HashSet::new();
    for m in months_to_unlink(pool, &col, &opts.repo_dir).await? {
        if !months.contains(&m) {
            if !text_split_done(pool, &m).await? {
                unlink_only.insert(m.clone());
            }
            months.push(m);
        }
    }
    months.sort();
    let total_bytes = todo
        .iter()
        .map(|t| u64::try_from(t.bytes).unwrap_or(0))
        .sum();
    eprintln!(
        "mirror: {} files ({}) in {} months to do{}",
        todo.len(),
        human_bytes(total_bytes),
        months.len(),
        if opts.dry_run { " (dry run)" } else { "" }
    );

    let ctx = Ctx::new(record_pool, store, gh, &opts.github_repo, opts.dry_run)
        .with_db_retry_waits(&opts.db_retry_waits)
        .with_private(private);
    let ctx = if shared_key && private_repo.is_some() {
        Ctx {
            private_off: Some(PRIVATE_DEFAULT_COLLECTION_ONLY.to_owned()),
            ..ctx
        }
    } else {
        ctx
    };
    report.text_private.repo = private.map(|p| p.repo.to_owned());
    let rctx = restricted_target.map(|p| {
        Ctx::new(record_pool, store, p.gh, p.repo, opts.dry_run)
            .with_db_retry_waits(&opts.db_retry_waits)
            .for_restricted_pdfs()
    });
    let unrecorded = || ctx.unrecorded() + rctx.as_ref().map_or(0, Ctx::unrecorded);
    let progress = Progress::new(todo.len(), total_bytes);
    let work = opts
        .work_dir
        .clone()
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("lanka-mirror-{}", std::process::id()));

    // ── month by month ──
    for month in &months {
        let mut mr = MonthReport {
            month: month.clone(),
            pdfs_held: held_by_month.get(month).copied().unwrap_or(0),
            ..MonthReport::default()
        };
        let items: Vec<&Todo> = todo.iter().filter(|t| &t.month() == month).collect();
        mr.files = items.len();
        mr.bytes = items
            .iter()
            .map(|t| u64::try_from(t.bytes).unwrap_or(0))
            .sum();
        for t in &items {
            if let Some(tag) = &t.mirror_tag {
                *mr.releases.entry(tag.clone()).or_default() += 1;
            }
        }
        // a bounded set of files in flight (no closure over borrowed state:
        // the job runs inside a spawned worker task, which must be `Send`)
        let width = opts.concurrency.clamp(1, 8);
        let mut queue = items.into_iter();
        let mut inflight = futures::stream::FuturesUnordered::new();
        loop {
            while inflight.len() < width {
                let Some(t) = queue.next() else { break };
                inflight.push(mirror_task(&ctx, rctx.as_ref(), &progress, t));
            }
            let Some((t, r)) = inflight.next().await else {
                break;
            };
            if t.route() == PdfRoute::Restricted
                && matches!(r, Ok(Outcome::Uploaded | Outcome::Adopted))
            {
                report.restricted.archived += 1;
            }
            match r {
                Ok(Outcome::Uploaded) => {
                    mr.uploaded += 1;
                    report.bytes_uploaded += u64::try_from(t.bytes).unwrap_or(0);
                }
                Ok(Outcome::Adopted | Outcome::WouldAdopt) => mr.adopted += 1,
                Ok(Outcome::WouldUpload) => mr.would_upload += 1,
                Err(e) => {
                    if refused(&e) {
                        drop(inflight);
                        if !opts.dry_run {
                            let _ = std::fs::remove_dir_all(&work);
                        }
                        return Err(refused_err(&opts.github_repo, &e));
                    }
                    if let Some(u) = db_unavailable(&e) {
                        drop(inflight);
                        if !opts.dry_run {
                            let _ = std::fs::remove_dir_all(&work);
                        }
                        return Err(db_unavailable_err(&u.source, unrecorded()));
                    }
                    mr.failed += 1;
                    let msg = format!("{} {}: {e:#}", t.doc_id, t.lang);
                    eprintln!("mirror: FAILED {msg}");
                    tracing::error!("{msg}");
                    if report.errors.len() < 50 {
                        report.errors.push(msg);
                    }
                }
            }
        }
        drop(inflight);
        report.uploaded += mr.uploaded;
        report.adopted += mr.adopted;
        report.would_upload += mr.would_upload;
        report.failed += mr.failed;

        if !opts.dry_run {
            std::fs::create_dir_all(&work)?;
            let leave_text = unlink_only.contains(month);
            match checkpoint(
                record_pool,
                &col,
                &ctx,
                opts,
                month,
                &work,
                mr.failed == 0,
                leave_text,
            )
            .await
            {
                Ok(cp) => {
                    mr.text_published = cp.text_published;
                    mr.text_private = cp.text_private;
                    mr.text_held = cp.text_held;
                    report.text_private.published += cp.text_private;
                    report.text_private.held += cp.text_held;
                    if cp.text_held > 0 && report.text_private.reason.is_none() {
                        report.text_private.reason.clone_from(&cp.held_reason);
                    }
                    mr.committed = cp.committed;
                    mr.legacy_retired = cp.legacy_retired;
                }
                Err(e) => {
                    if refused(&e) {
                        let _ = std::fs::remove_dir_all(&work);
                        return Err(refused_err(&opts.github_repo, &e));
                    }
                    if let Some(u) = db_unavailable(&e) {
                        let _ = std::fs::remove_dir_all(&work);
                        return Err(db_unavailable_err(&u.source, unrecorded()));
                    }
                    let msg = format!("{month}: checkpoint failed: {e:#}");
                    eprintln!("mirror: {msg}");
                    report.failed += 1;
                    report.errors.push(msg);
                }
            }
        }
        report.months.push(mr);
    }
    if !opts.dry_run {
        let _ = std::fs::remove_dir_all(&work);
    }
    report.restricted_public = restricted_public(pool, &col, &opts.github_repo).await?;
    if report.restricted_public > 0 {
        tracing::warn!(
            files = report.restricted_public,
            "restricted PDFs are still in the public archive: run `lanka docs restrict --stage`"
        );
    }
    report.github = gh.stats();
    report.elapsed_secs = started.elapsed().as_secs();
    report.files_per_minute = if report.elapsed_secs > 0 {
        (report.uploaded + report.adopted) as f64 / (started.elapsed().as_secs_f64() / 60.0)
    } else {
        0.0
    };
    report.message = if opts.dry_run {
        format!(
            "dry run: {} files selected, {} would be uploaded, {} already on GitHub with the right digest",
            report.files_selected, report.would_upload, report.adopted
        )
    } else if report.files_selected == 0 && report.months.is_empty() {
        "nothing to mirror".to_owned()
    } else {
        format!(
            "mirrored {} uploaded, {} adopted, {} failed ({} bytes) in {}s; {} rate-limit hits",
            report.uploaded,
            report.adopted,
            report.failed,
            report.bytes_uploaded,
            report.elapsed_secs,
            report.github.rate_limit_hits
        )
    };
    Ok(report)
}

// ── checkpoint: text, manifest, metadata, git ──────────────────────────────

struct Checkpoint {
    text_published: bool,
    text_private: usize,
    text_held: usize,
    held_reason: Option<String>,
    committed: bool,
    legacy_retired: bool,
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// What [`publish_text`] did.
struct Published {
    text_json: Value,
    manifest_json: Value,
    /// Title-only texts verified in the private archive.
    private: usize,
    /// Title-only texts held in the store (no usable private archive).
    held: usize,
    held_reason: Option<String>,
}

/// Publishes the month's text: first the title-only text to the private
/// archive (or, without one, keeps it in the store), then the public tarball
/// and manifest, which never hold title-only text. Returns the
/// `months/<m>.json` fragments of the public assets.
async fn publish_text(
    ctx: &Ctx<'_>,
    opts: &MirrorOptions,
    month: &str,
    docs: &[DocRec],
    manifest: &[u8],
    manifest_sha: &str,
    work: &Path,
) -> Result<Published> {
    use super::textmirror::{self as tm, Scope};
    let mut out = Published {
        text_json: Value::Null,
        manifest_json: Value::Null,
        private: 0,
        held: 0,
        held_reason: None,
    };

    // ── the title-only text: private archive first ──
    let private_members = tm::members_of(docs, Scope::Private).len();
    let kept = secure_title_only(ctx, month, docs, work).await?;
    out.private = kept.private;
    out.held = kept.held;
    out.held_reason = kept.held_reason;

    // ── the public text and manifest ──
    let tag = text_tag(month);
    let rel = ctx
        .release(
            &tag,
            &format!("Text and manifest, {}", month_name(month)?),
            &text_release_notes(month),
        )
        .await?
        .context("release of the text archive")?;

    let mname = tm::manifest_name(month);
    let mpath = work.join(&mname);
    std::fs::write(&mpath, manifest)?;
    let (masset, _) = put_verified(
        ctx.gh,
        &rel,
        &mname,
        &mpath,
        manifest_sha,
        manifest.len() as u64,
    )
    .await?;
    out.manifest_json = json!({
        "release": tag, "asset": mname, "bytes": manifest.len(), "sha256": manifest_sha,
        "url": asset_url(&opts.github_repo, &tag, &mname),
    });

    // a month whose text is all title-only still gets an (empty) public
    // tarball, which replaces the old full one
    let src = ctx
        .private
        .map(|p| crate::srcarchive::private::PrivateSource::Gh(p.gh));
    let Some(built) = tm::build_from(
        ctx.pool,
        ctx.store,
        docs,
        month,
        work,
        Scope::Public,
        &HashMap::new(),
        private_members > 0,
        src.as_ref(),
    )
    .await?
    else {
        return Ok(out);
    };
    tm::ensure_public_members(month, &built.members, docs)?;
    let tname = tm::tar_name(month);
    let (tasset, _) = put_verified_text_tar(
        ctx.pool,
        ctx.store,
        ctx.gh,
        &rel,
        month,
        Scope::Public,
        &tname,
        None,
        &built.path,
        &built.sha256,
        built.bytes,
    )
    .await?;
    // every member of the verified tarball is now provably on GitHub (ADR 0029)
    tm::record(
        ctx.pool,
        &opts.github_repo,
        month,
        Scope::Public,
        &built,
        &tm::Held {
            name: tname.clone(),
            asset_id: tasset.id,
            sha256: built.sha256.clone(),
            bytes: built.bytes,
        },
        &tm::Held {
            name: mname.clone(),
            asset_id: masset.id,
            sha256: manifest_sha.to_owned(),
            bytes: manifest.len() as u64,
        },
    )
    .await?;
    let _ = std::fs::remove_file(&built.path);
    out.text_json = json!({
        "release": tag, "asset": tname, "bytes": built.bytes, "sha256": built.sha256,
        "files": built.members.len(),
        "url": asset_url(&opts.github_repo, &tag, &tname),
    });
    Ok(out)
}

/// What [`secure_title_only`] did with a month's title-only text.
#[derive(Debug, Default)]
pub(crate) struct TitleOnlyKept {
    /// Verified in the private archive by this call.
    pub(crate) private: usize,
    /// Held in the store (no usable private archive).
    pub(crate) held: usize,
    pub(crate) held_reason: Option<String>,
}

/// Makes the month's title-only text safe before its public tarball is
/// replaced: with a private archive, the private tarball is uploaded and
/// verified first and every title-only text of the month must then be
/// verified there, or this fails. The text is held in the store instead only
/// when no private archive is configured or GitHub answers that the
/// configured one is not private; any other failure to confirm it (a
/// transient GitHub error) fails the month, so nothing public is replaced.
pub(crate) async fn secure_title_only(
    ctx: &Ctx<'_>,
    month: &str,
    docs: &[DocRec],
    work: &Path,
) -> Result<TitleOnlyKept> {
    use super::textmirror as tm;
    let mut out = TitleOnlyKept::default();
    if tm::members_of(docs, tm::Scope::Private).is_empty() {
        return Ok(out);
    }
    let target = match ctx.private {
        Some(p) => match p.gh.repo_is_private().await {
            Ok(true) => Some(p),
            Ok(false) => {
                let why = format!(
                    "refusing to use {} as a private archive: GitHub reports it is public (not private)",
                    p.repo
                );
                tracing::warn!(reason = %why, "title-only text held");
                out.held_reason = Some(why);
                None
            }
            // not a definite answer: the month fails (as text only, so a 401
            // or 403 of the private archive is not taken for a refusal of
            // the public one, which would stop the whole run)
            Err(e) => bail!(
                "{month}: could not confirm that the private archive {} is private ({e}); \
                 refusing to replace the public tarball",
                p.repo
            ),
        },
        None => {
            out.held_reason.clone_from(&ctx.private_off);
            None
        }
    };
    if let Some(p) = target {
        out.private = publish_private_text(ctx, p, month, docs, work).await?;
    }
    // whatever is not verified in the private archive now stays in the store
    // (read back from the tarball that still holds it, if need be) before the
    // public tarball is replaced
    out.held = tm::keep_title_only(ctx.pool, ctx.store, docs).await?;
    if let Some(p) = target {
        ensure!(
            out.held == 0,
            "{month}: {} title-only text(s) are not verified in the private archive {}; \
             refusing to replace the public tarball",
            out.held,
            p.repo
        );
    }
    if out.held == 0 {
        out.held_reason = None;
    }
    Ok(out)
}

/// Uploads the month's title-only text and its private manifest to the
/// private archive (verified against GitHub's digests) and records them.
/// Returns the number of members.
async fn publish_private_text(
    ctx: &Ctx<'_>,
    p: super::textmirror::PrivateTarget<'_>,
    month: &str,
    docs: &[DocRec],
    work: &Path,
) -> Result<usize> {
    use super::textmirror::{self as tm, Scope};
    let src = crate::srcarchive::private::PrivateSource::Gh(p.gh);
    let Some(built) = tm::build_from(
        ctx.pool,
        ctx.store,
        docs,
        month,
        work,
        Scope::Private,
        &HashMap::new(),
        false,
        Some(&src),
    )
    .await?
    else {
        return Ok(0);
    };
    let pctx = Ctx::new(ctx.pool, ctx.store, p.gh, p.repo, ctx.dry_run);
    let tag = text_tag(month);
    let rel = pctx
        .release(
            &tag,
            &format!("Private text and manifest, {}", month_name(month)?),
            &private_text_release_notes(month),
        )
        .await?
        .context("release of the private text archive")?;
    let (manifest, manifest_sha) = tm::manifest_of(docs, Scope::Private)?;
    let mname = tm::manifest_name(month);
    let mdir = work.join(Scope::Private.as_str());
    std::fs::create_dir_all(&mdir)?;
    let mpath = mdir.join(&mname);
    std::fs::write(&mpath, &manifest)?;
    let result = async {
        let (masset, _) = put_verified(
            p.gh,
            &rel,
            &mname,
            &mpath,
            &manifest_sha,
            manifest.len() as u64,
        )
        .await?;
        let tname = tm::tar_name(month);
        let (tasset, _) = put_verified_text_tar(
            ctx.pool,
            ctx.store,
            p.gh,
            &rel,
            month,
            Scope::Private,
            &tname,
            None,
            &built.path,
            &built.sha256,
            built.bytes,
        )
        .await?;
        tm::record(
            ctx.pool,
            p.repo,
            month,
            Scope::Private,
            &built,
            &tm::Held {
                name: tname,
                asset_id: tasset.id,
                sha256: built.sha256.clone(),
                bytes: built.bytes,
            },
            &tm::Held {
                name: mname.clone(),
                asset_id: masset.id,
                sha256: manifest_sha.clone(),
                bytes: manifest.len() as u64,
            },
        )
        .await
    }
    .await;
    let _ = std::fs::remove_file(&built.path);
    let _ = std::fs::remove_file(&mpath);
    result.map(|_| built.members.len())
}

/// The `months/<m>.json` fragments of a month whose public text archive row
/// already records exactly this manifest under the stable asset names (a
/// promoted month): nothing needs publishing.
async fn recorded_public_text(
    pool: &PgPool,
    month: &str,
    manifest_sha: &str,
) -> Result<Option<(Value, Value)>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        repo: String,
        tag: String,
        asset: String,
        url: String,
        sha256: String,
        bytes: i64,
        files: i32,
        manifest_asset: String,
        manifest_sha256: String,
        manifest_bytes: i64,
    }
    let r: Option<Row> = sqlx::query_as(
        "SELECT repo, tag, asset, url, sha256, bytes, files, manifest_asset, manifest_sha256,
                manifest_bytes
           FROM docs.text_archives WHERE month = $1 AND scope = 'public'",
    )
    .bind(month)
    .fetch_optional(pool)
    .await?;
    let Some(r) = r else { return Ok(None) };
    if r.manifest_sha256 != manifest_sha
        || r.asset != super::textmirror::tar_name(month)
        || r.manifest_asset != super::textmirror::manifest_name(month)
    {
        return Ok(None);
    }
    Ok(Some((
        json!({
            "release": r.tag, "asset": r.asset, "bytes": r.bytes, "sha256": r.sha256,
            "files": r.files, "url": r.url,
        }),
        json!({
            "release": r.tag, "asset": r.manifest_asset, "bytes": r.manifest_bytes,
            "sha256": r.manifest_sha256,
            "url": asset_url(&r.repo, &r.tag, &r.manifest_asset),
        }),
    )))
}

/// Whether the month's text is split already: the private archive holds a
/// tarball of it, and the public one is not staged (`.next`).
async fn text_split_done(pool: &PgPool, month: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM docs.text_archives WHERE month = $1 AND scope = 'private')
            AND NOT EXISTS (SELECT 1 FROM docs.text_archives
                             WHERE month = $1 AND scope = 'public' AND asset LIKE '%.next.tar.gz')",
    )
    .bind(month)
    .fetch_one(pool)
    .await?)
}

/// Restricted PDFs of the collection still verified in the public archive `repo`.
async fn restricted_public(pool: &PgPool, col: &Collection, repo: &str) -> Result<usize> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND d.kind = ANY($2) AND f.mirror_repo = $3
            AND f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256",
    )
    .bind(&col.id)
    .bind(lanka_core::docs_search::RESTRICTED_KINDS)
    .bind(repo)
    .fetch_one(pool)
    .await?;
    Ok(usize::try_from(n).unwrap_or(0))
}

/// The months holding a gazette of a restricted kind whose published state
/// in the archive clone `repo_dir` may still link its PDFs: the line of the
/// year's `metadata/documents` carries a `url`, `release` or `asset` for it,
/// or `months/<m>.json` records a manifest other than the one the database
/// gives now (the public manifest carries the same links). A month never
/// published is not listed: its first checkpoint writes it without links.
async fn months_to_unlink(pool: &PgPool, col: &Collection, repo_dir: &Path) -> Result<Vec<String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT d.doc_id, to_char(d.issued_on, 'YYYY-MM')
           FROM docs.documents d JOIN docs.files f USING (doc_id)
          WHERE d.collection = $1 AND d.kind = ANY($2)
          ORDER BY 2, 1",
    )
    .bind(&col.id)
    .bind(lanka_core::docs_search::RESTRICTED_KINDS)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<String> = Vec::new();
    // the year files: a restricted gazette's line with a link
    let mut by_year: BTreeMap<&str, HashMap<&str, &str>> = BTreeMap::new();
    for (doc, month) in &rows {
        by_year
            .entry(&month[..4])
            .or_default()
            .insert(doc.as_str(), month.as_str());
    }
    for (year, docs) in &by_year {
        let path = repo_dir
            .join("metadata/documents")
            .join(format!("{year}.jsonl"));
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in text.lines() {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(month) = v
                .get("doc_id")
                .and_then(Value::as_str)
                .and_then(|d| docs.get(d))
            else {
                continue;
            };
            let linked = v.get("files").and_then(Value::as_array).is_some_and(|fs| {
                fs.iter().any(|f| {
                    ["url", "release", "asset"]
                        .iter()
                        .any(|k| f.get(*k).is_some_and(|x| !x.is_null()))
                })
            });
            if linked && !out.iter().any(|m| m == month) {
                out.push((*month).to_owned());
            }
        }
    }
    // the month files: a manifest that is no longer the database's
    let mut months: Vec<&str> = rows.iter().map(|(_, m)| m.as_str()).collect();
    months.dedup();
    for month in months {
        if out.iter().any(|m| m == month) {
            continue;
        }
        let Some(published) = read_json(&repo_dir.join("months").join(format!("{month}.json")))
        else {
            continue;
        };
        let (from, to) = month_range(month)?;
        let docs = load_docs(pool, col, from, to).await?;
        let sha = sha_hex(&to_jsonl(&manifest_lines(&docs))?);
        let recorded = published
            .get("manifest")
            .and_then(|m| m.get("sha256"))
            .and_then(Value::as_str);
        if recorded != Some(sha.as_str()) {
            out.push(month.to_owned());
        }
    }
    out.sort();
    Ok(out)
}

/// Whether GitHub holds the month's recorded public tarball and manifest with
/// the recorded digests (true when nothing is recorded).
async fn recorded_public_on_github(pool: &PgPool, gh: &dyn Gh, month: &str) -> Result<bool> {
    let r: Option<(String, String, String, i64, String, String, i64)> = sqlx::query_as(
        "SELECT tag, asset, sha256, bytes, manifest_asset, manifest_sha256, manifest_bytes
           FROM docs.text_archives WHERE month = $1 AND scope = 'public'",
    )
    .bind(month)
    .fetch_optional(pool)
    .await?;
    let Some((tag, asset, sha, bytes, masset, msha, mbytes)) = r else {
        return Ok(true);
    };
    let Some(rel) = gh.release_by_tag(&tag).await.map_err(gh_err)? else {
        return Ok(false);
    };
    let assets = gh.list_assets(rel.id).await.map_err(gh_err)?;
    let has = |name: &str, sha: &str, bytes: i64| {
        assets
            .iter()
            .any(|a| a.name == name && a.matches(sha, u64::try_from(bytes).unwrap_or(0)))
    };
    Ok(has(&asset, &sha, bytes) && has(&masset, &msha, mbytes))
}

/// After a month's files: text and manifest, metadata, README, workflow,
/// commit and push; then the old tar release of the month is retired.
/// `leave_text`: the month's text is left as it is (see [`run_with_private`]).
#[allow(clippy::too_many_arguments)]
async fn checkpoint(
    pool: &PgPool,
    col: &Collection,
    ctx: &Ctx<'_>,
    opts: &MirrorOptions,
    month: &str,
    work: &Path,
    all_ok: bool,
    leave_text: bool,
) -> Result<Checkpoint> {
    let repo = &opts.repo_dir;
    let token = opts.token.as_deref();
    let (from, to) = month_range(month)?;
    let docs = retry_db(ctx.db_retry_waits, "checkpoint load docs", || {
        load_docs_sqlx(pool, col, from, to)
    })
    .await?;
    let stats = month_stats(&docs);
    let mut cp = Checkpoint {
        text_published: false,
        text_private: 0,
        text_held: 0,
        held_reason: None,
        committed: false,
        legacy_retired: false,
    };
    if docs.is_empty() {
        return Ok(cp);
    }

    // text archive and manifest, when the month's manifest changed
    let month_path = repo.join("months").join(format!("{month}.json"));
    let previous = read_json(&month_path);
    let lines = manifest_lines(&docs);
    let manifest = to_jsonl(&lines)?;
    let manifest_sha = sha_hex(&manifest);
    let (mut text_json, mut manifest_json) = (Value::Null, Value::Null);
    if let Some(p) = &previous {
        text_json = p.get("text").cloned().unwrap_or(Value::Null);
        manifest_json = p.get("manifest").cloned().unwrap_or(Value::Null);
    }
    // a month staged by `lanka docs text-split --stage` and not promoted is
    // left to `--stage` and `--promote` entirely: replacing its stable public
    // tarball here would be an implicit promote. Its new text stays in the
    // store, unverified, so the sweep never evicts it.
    let staged = leave_text || super::textmirror::month_staged(pool, month).await?;
    // a recorded public asset that GitHub no longer holds as recorded (a
    // replace that failed after its delete) is published again
    let needs_record = super::textmirror::needs_record(pool, &col.id, month).await?
        || (!staged && !recorded_public_on_github(pool, ctx.gh, month).await?);
    let unchanged = manifest_json.get("sha256").and_then(Value::as_str)
        == Some(manifest_sha.as_str())
        && !needs_record;
    let recorded = if unchanged || needs_record || staged {
        None
    } else {
        recorded_public_text(pool, month, &manifest_sha).await?
    };
    if staged {
        if !unchanged {
            tracing::info!(
                month,
                leave_text,
                "text staged by text-split and not promoted, or not split yet: left to --stage/--promote"
            );
        }
    } else if let Some((t, m)) = recorded {
        // promoted by `lanka docs text-split`: only the month file is behind
        (text_json, manifest_json) = (t, m);
    } else if !unchanged && !lines.is_empty() {
        let p = publish_text(ctx, opts, month, &docs, &manifest, &manifest_sha, work).await?;
        (text_json, manifest_json) = (p.text_json, p.manifest_json);
        cp.text_published = true;
        cp.text_private = p.private;
        cp.text_held = p.held;
        cp.held_reason = p.held_reason;
    }

    // months/<m>.json: written only when something but the timestamp changed
    let mut releases: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for f in docs.iter().flat_map(|d| &d.files) {
        if let (Some(tag), Some(b)) = (&f.release, f.bytes) {
            let e = releases.entry(tag.clone()).or_default();
            e.0 += 1;
            e.1 += u64::try_from(b).unwrap_or(0);
        }
    }
    let mut body = json!({
        "month": month,
        "documents": stats.documents,
        "files": {
            "ok": stats.files_ok, "mirrored": stats.files_mirrored,
            "missing": stats.files_missing, "corrupt": stats.files_corrupt,
            "pending": stats.files_pending,
        },
        "languages": stats.languages,
        "pdf_bytes": stats.pdf_bytes,
        "first_issued": stats.first_issued,
        "last_issued": stats.last_issued,
        "releases": releases.iter().map(|(t, (n, b))| json!({"tag": t, "assets": n, "bytes": b})).collect::<Vec<_>>(),
        "text": text_json,
        "manifest": manifest_json,
    });
    let same = previous.as_ref().is_some_and(|p| {
        let mut p = p.clone();
        p.as_object_mut().map(|o| o.remove("mirrored_at"));
        p == body
    });
    let mirrored_at = if same {
        previous
            .as_ref()
            .and_then(|p| p.get("mirrored_at").cloned())
            .unwrap_or(Value::Null)
    } else {
        json!(Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true))
    };
    if let Some(o) = body.as_object_mut() {
        o.insert("mirrored_at".to_owned(), mirrored_at);
    }
    let mut text = serde_json::to_string_pretty(&body)?;
    text.push('\n');
    write_if_changed(&month_path, text.as_bytes())?;

    // metadata of the year, rebuilt from the database
    let year = from.year();
    let (yf, yt) = year_range(year)?;
    let ydocs = load_docs(pool, col, yf, yt).await?;
    let yrevs = load_revisions(pool, col, yf, yt).await?;
    write_if_changed(
        &repo
            .join("metadata/documents")
            .join(format!("{year}.jsonl")),
        &to_jsonl(&ydocs)?,
    )?;
    write_if_changed(
        &repo
            .join("metadata/revisions")
            .join(format!("{year}.jsonl")),
        &to_jsonl(&yrevs)?,
    )?;

    // README (statistics block only changes the time when the numbers moved)
    let mut published: BTreeMap<i32, usize> = BTreeMap::new();
    for e in std::fs::read_dir(repo.join("months"))? {
        let name = e?.file_name().to_string_lossy().into_owned();
        if let Some(stem) = name.strip_suffix(".json")
            && let Ok((f, _)) = month_range(stem)
        {
            *published.entry(f.year()).or_default() += 1;
        }
    }
    let ystats = year_stats(pool, col).await?;
    let readme_path = repo.join("README.md");
    let now = Utc::now();
    let old_readme = std::fs::read_to_string(&readme_path).unwrap_or_default();
    let mut readme = replace_stats_block(
        &README_TEMPLATE.replace("lanka-data-layer/archive-gazettes", &opts.github_repo),
        &render_stats(&ystats, &published, now),
    )?;
    if strip_stamp(&readme) == strip_stamp(&old_readme) {
        readme = old_readme;
    }
    write_if_changed(&readme_path, readme.as_bytes())?;
    write_if_changed(
        &repo.join(".github/workflows/verify.yml"),
        VERIFY_WORKFLOW.as_bytes(),
    )?;
    write_if_changed(
        &repo.join(".github/scripts/verify.py"),
        VERIFY_SCRIPT.as_bytes(),
    )?;

    git(
        repo,
        None,
        &["add", "--", "months", "metadata", "README.md", ".github"],
    )?;
    if !git(repo, None, &["diff", "--cached", "--name-only"])?
        .trim()
        .is_empty()
    {
        verify_clone_origin(repo, &opts.github_repo, opts.clone_url.as_deref())?;
        git(
            repo,
            None,
            &["commit", "-m", &format!("data: mirror {month}")],
        )?;
        push_pinned(repo, &opts.github_repo, opts.clone_url.as_deref(), token)?;
        cp.committed = true;
    }

    // the old tar release goes only once the new layout of the month is complete and pushed
    if opts.retire_legacy
        && all_ok
        && stats.files_ok == stats.files_mirrored
        && let Some(rel) = ctx.gh.release_by_tag(month).await.map_err(gh_err)?
    {
        ctx.gh.delete_release(rel.id, month).await.map_err(gh_err)?;
        cp.legacy_retired = true;
        eprintln!("mirror: retired the old tar release {month}");
    }
    Ok(cp)
}

/// The README without its "Last mirrored" line.
fn strip_stamp(s: &str) -> String {
    s.lines()
        .filter(|l| !l.starts_with("Last mirrored:"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn file(lang: &str, status: &str, sha: Option<&str>) -> FileRec {
        FileRec {
            lang: lang.to_owned(),
            status: status.to_owned(),
            sha256: sha.map(str::to_owned),
            bytes: sha.map(|_| 10),
            pages: sha.map(|_| 2),
            text_status: sha.map(|_| "text".to_owned()),
            text_sha256: sha.map(|_| "bb".to_owned()),
            source_url: format!("https://x/?file={lang}"),
            url: None,
            release: None,
            asset: None,
            mirrored: false,
        }
    }

    fn doc(id: &str, files: Vec<FileRec>) -> DocRec {
        DocRec {
            doc_id: id.to_owned(),
            number: None,
            sub_number: None,
            issued_on: NaiveDate::from_ymd_opt(2026, 11, 3).unwrap(),
            title: json!({"en": "t"}),
            keywords: None,
            upstream_id: "u".to_owned(),
            upstream_updated_at: None,
            first_seen_at: DateTime::UNIX_EPOCH,
            last_seen_at: DateTime::UNIX_EPOCH,
            withdrawn_at: None,
            kind: Some("appointments".to_owned()),
            files,
        }
    }

    #[test]
    fn a_title_only_member_never_passes_the_public_set_check() {
        use crate::docs::textmirror::{Member, ensure_public_members};
        let member = |doc: &str| Member {
            name: text_name(doc, "en"),
            doc_id: doc.to_owned(),
            lang: "en".to_owned(),
            text_sha256: "bb".to_owned(),
        };
        let mut land = doc("gze-2", vec![file("en", "ok", Some("aa"))]);
        land.kind = Some("land_acquisition".to_owned());
        let mut unknown = doc("gze-3", vec![file("en", "ok", Some("aa"))]);
        unknown.kind = None;
        let docs = vec![
            doc("gze-1", vec![file("en", "ok", Some("aa"))]),
            land,
            unknown,
        ];
        ensure_public_members("2026-11", &[member("gze-1")], &docs).unwrap();
        ensure_public_members("2026-11", &[], &docs).unwrap();
        for bad in ["gze-2", "gze-3"] {
            let e = ensure_public_members("2026-11", &[member("gze-1"), member(bad)], &docs)
                .unwrap_err();
            assert!(format!("{e:#}").contains("title-only member"), "{e:#}");
        }
        // a member that is not a gazette of the month is refused too
        let e = ensure_public_members("2026-11", &[member("gze-9")], &docs).unwrap_err();
        assert!(
            format!("{e:#}").contains("not a gazette of the month"),
            "{e:#}"
        );
    }

    #[test]
    fn tags_are_per_month_and_language_with_chunk_suffixes() {
        assert_eq!(pdf_tag("2022-03", "en", 1), "gazettes-2022-03-en");
        assert_eq!(pdf_tag("2022-03", "si", 2), "gazettes-2022-03-si-2");
        assert_eq!(text_tag("2022-03"), "text-2022-03");
        assert_eq!(pdf_name("gze-2515-01", "ta"), "gze-2515-01_ta.pdf");
        assert_eq!(
            asset_url("o/r", "gazettes-2022-03-en", "a_en.pdf"),
            "https://github.com/o/r/releases/download/gazettes-2022-03-en/a_en.pdf"
        );
    }

    fn slot(lang: &str, tag: Option<&str>) -> Slot {
        Slot {
            month: "2022-03".into(),
            lang: lang.into(),
            tag: tag.map(str::to_owned),
        }
    }

    #[test]
    fn chunking_fills_a_release_then_starts_the_next() {
        let mut slots: Vec<Slot> = (0..7).map(|_| slot("en", None)).collect();
        slots.push(slot("si", None));
        let mut counts = BTreeMap::new();
        assign_tags(&mut slots, &mut counts, 3);
        let tags: Vec<&str> = slots.iter().map(|s| s.tag.as_deref().unwrap()).collect();
        assert_eq!(
            tags,
            [
                "gazettes-2022-03-en",
                "gazettes-2022-03-en",
                "gazettes-2022-03-en",
                "gazettes-2022-03-en-2",
                "gazettes-2022-03-en-2",
                "gazettes-2022-03-en-2",
                "gazettes-2022-03-en-3",
                "gazettes-2022-03-si",
            ]
        );
        assert_eq!(counts["gazettes-2022-03-en-2"], 3);
        // a second run adds to what is there and never renumbers: the first
        // chunk is full, so the new file goes to the second chunk's room
        let mut more = vec![slot("en", None)];
        assign_tags(&mut more, &mut counts, 3);
        assert_eq!(more[0].tag.as_deref(), Some("gazettes-2022-03-en-3"));
        // the same input gives the same output
        let mut again: Vec<Slot> = (0..7).map(|_| slot("en", None)).collect();
        again.push(slot("si", None));
        assign_tags(&mut again, &mut BTreeMap::new(), 3);
        assert_eq!(again, slots);
    }

    #[test]
    fn a_file_that_has_a_tag_keeps_it() {
        let mut slots = vec![slot("en", Some("gazettes-2022-03-en-2")), slot("en", None)];
        let mut counts = BTreeMap::new();
        assign_tags(&mut slots, &mut counts, 3);
        assert_eq!(slots[0].tag.as_deref(), Some("gazettes-2022-03-en-2"));
        assert_eq!(slots[1].tag.as_deref(), Some("gazettes-2022-03-en"));
        assert!(!counts.contains_key("gazettes-2022-03-en-2"));
    }

    #[test]
    fn title_only_text_checksums_stay_out_of_the_public_manifest() {
        let mut land = doc("gze-3-01", vec![file("en", "ok", Some("aa"))]);
        land.kind = Some("land_acquisition".to_owned());
        let mut unknown = doc("gze-4-01", vec![file("si", "ok", Some("aa"))]);
        unknown.kind = None;
        let docs = vec![
            doc("gze-1-01", vec![file("en", "ok", Some("aa"))]),
            land,
            unknown,
        ];
        let public = manifest_lines(&docs);
        assert_eq!(public.len(), 3, "every file is listed");
        let sums: Vec<(&str, Option<&str>)> = public
            .iter()
            .map(|l| (l.doc_id.as_str(), l.text_sha256.as_deref()))
            .collect();
        assert_eq!(
            sums,
            [
                ("gze-1-01", Some("bb")),
                ("gze-3-01", None),
                ("gze-4-01", None)
            ]
        );
        let text = String::from_utf8(to_jsonl(&public).unwrap()).unwrap();
        assert_eq!(text.matches("\"text_sha256\":\"bb\"").count(), 1);
        let private = private_manifest_lines(&docs);
        let ids: Vec<(&str, Option<&str>)> = private
            .iter()
            .map(|l| (l.doc_id.as_str(), l.text_sha256.as_deref()))
            .collect();
        assert_eq!(ids, [("gze-3-01", Some("bb")), ("gze-4-01", Some("bb"))]);
    }

    #[test]
    fn manifest_is_sorted_and_carries_the_links() {
        let mut archived = file("ta", "ok", Some("cc"));
        archived.url = Some("https://github.com/o/r/releases/download/t/g_ta.pdf".into());
        archived.release = Some("t".into());
        archived.asset = Some("g_ta.pdf".into());
        let docs = vec![
            doc("gze-2-01", vec![archived, file("en", "missing", None)]),
            doc("gze-1-01", vec![file("si", "ok", Some("aa"))]),
        ];
        let lines = manifest_lines(&docs);
        let keys: Vec<_> = lines
            .iter()
            .map(|l| (l.doc_id.as_str(), l.lang.as_str()))
            .collect();
        assert_eq!(
            keys,
            [("gze-1-01", "si"), ("gze-2-01", "en"), ("gze-2-01", "ta")]
        );
        let text = String::from_utf8(to_jsonl(&lines).unwrap()).unwrap();
        let rows: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(rows[0].get("url").is_none());
        assert_eq!(rows[1]["status"], "missing");
        assert_eq!(rows[2]["asset"], "g_ta.pdf");
        assert_eq!(rows[2]["release"], "t");
        assert!(text.ends_with('\n'));
        assert_eq!(to_jsonl(&manifest_lines(&docs)).unwrap(), text.into_bytes());
    }

    #[test]
    fn source_urls_encode_the_path() {
        assert_eq!(
            source_url(
                "https://documents.gov.lk/api/content-file-proxy?file=",
                "extra-gazette-content/G 48538 (E)_1794986733.pdf"
            ),
            "https://documents.gov.lk/api/content-file-proxy?file=extra-gazette-content%2FG%2048538%20%28E%29_1794986733.pdf"
        );
    }

    #[test]
    fn months_parse_strictly() {
        let (a, b) = month_range("2026-12").unwrap();
        assert_eq!(
            (a.to_string(), b.to_string()),
            ("2026-12-01".into(), "2027-01-01".into())
        );
        for bad in ["2026-13", "2026-1", "26-01", "2026", "2026-00", "x-y"] {
            assert!(month_range(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_tar_gz_is_deterministic() {
        let d = std::env::temp_dir().join(format!("lanka-mirror-gz-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let entries = vec![("a_en.txt".to_owned(), 5u64, b"hello\x0cworld".to_vec())];
        write_tar_gz(&d.join("1.tar.gz"), &entries).unwrap();
        write_tar_gz(&d.join("2.tar.gz"), &entries).unwrap();
        assert_eq!(
            std::fs::read(d.join("1.tar.gz")).unwrap(),
            std::fs::read(d.join("2.tar.gz")).unwrap()
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn mtime_is_midnight_utc_of_the_issue_date() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
        assert_eq!(mtime_of(d) % 86_400, 0);
    }

    #[test]
    fn stats_block_is_replaced_and_the_rest_kept() {
        let readme = "# t\n\nprose\n\n<!-- stats:start -->\n*Not yet mirrored.*\n<!-- stats:end -->\n\ntail\n";
        let years = vec![
            YearStats {
                year: 2025,
                documents: 3,
                ok: 5,
                missing: 1,
                corrupt: 0,
                pending: 2,
                bytes: 2048,
                on_github: 4,
            },
            YearStats {
                year: 2026,
                documents: 4,
                ok: 8,
                missing: 0,
                corrupt: 1,
                pending: 0,
                bytes: 1024,
                on_github: 8,
            },
        ];
        let published = BTreeMap::from([(2026, 2)]);
        let block = render_stats(&years, &published, DateTime::UNIX_EPOCH);
        assert!(block.contains("| 2025 | 3 | 5 | 4 | 1 | 0 | 2 | 0 |"));
        assert!(block.contains("| 2026 | 4 | 8 | 8 | 0 | 1 | 0 | 2 |"));
        assert!(
            block.contains(
                "| **Total** | **7** | **13** | **12** | **1** | **1** | **2** | **2** |"
            )
        );
        assert!(block.contains("Last mirrored: 1970-01-01 00:00 UTC."));
        assert!(block.contains(
            "Archive total: 7 documents, 13 archived files (3.0 KiB of PDFs), 12 of them on GitHub."
        ));
        let out = replace_stats_block(readme, &block).unwrap();
        assert!(out.starts_with("# t\n\nprose\n\n<!-- stats:start -->\nLast mirrored"));
        assert!(out.ends_with("<!-- stats:end -->\n\ntail\n"));
        assert_eq!(replace_stats_block(&out, &block).unwrap(), out);
        assert!(replace_stats_block("no markers", &block).is_err());
        assert!(README_TEMPLATE.contains(STATS_START) && README_TEMPLATE.contains(STATS_END));
    }

    #[test]
    fn eta_is_readable() {
        assert_eq!(format_eta(45.0), "45s");
        assert_eq!(format_eta(600.0), "10m");
        assert_eq!(format_eta(3900.0), "1h 05m");
        assert_eq!(format_eta(9.0 * 86_400.0), "9.0 days");
    }

    #[test]
    fn basic_auth_header_encodes_like_base64() {
        assert_eq!(b64(b"x-access-token:abc"), "eC1hY2Nlc3MtdG9rZW46YWJj");
        assert_eq!(b64(b"ab"), "YWI=");
        assert_eq!(b64(b"a"), "YQ==");
    }

    #[test]
    fn release_notes_name_month_and_language() {
        let n = pdf_release_notes("2026-11", "si");
        assert!(n.contains("November 2026") && n.contains("Sinhala") && n.contains("text-2026-11"));
        assert!(text_release_notes("2026-11").contains("text-2026-11.tar.gz"));
    }

    #[test]
    fn month_stats_count_mirrored_files() {
        let mut a = file("en", "ok", Some("aa"));
        a.url = Some("u".into());
        a.mirrored = true;
        // a restricted file verified in the private archive: mirrored, no link
        let mut r = file("ta", "ok", Some("cc"));
        r.mirrored = true;
        let docs = vec![doc("a", vec![a, file("si", "ok", Some("bb")), r])];
        let s = month_stats(&docs);
        assert_eq!((s.files_ok, s.files_mirrored), (3, 2));
    }

    #[test]
    fn refused_ignores_403_and_401_inside_hashes_and_paths() {
        for msg in [
            "git fetch failed: fatal: bad object 4037a1c0de4011aa",
            "git clone https://github.com/org/repo.git failed: fatal: could not create work tree dir '/store/x/2026-403/': No space left on device",
            "git fetch failed: error: cannot lock ref 'refs/tags/gz-4013': unable to resolve reference",
            "git clone https://github.com/org/repo-401.git failed: fatal: destination path exists",
            "git push failed: ! [rejected] 4031abc -> main (non-fast-forward)",
        ] {
            assert!(!refused(&anyhow!("{msg}")), "{msg}");
        }
        assert!(refused(&anyhow!(
            "git fetch failed: error: 403 while accessing https://github.com/org/repo.git"
        )));
    }

    #[test]
    fn redact_userinfo_strips_credentials_from_every_url() {
        assert_eq!(
            redact_userinfo("https://x-access-token:SECRET@github.com/org/repo.git"),
            "https://github.com/org/repo.git"
        );
        assert_eq!(
            redact_userinfo("url.https://u:p@evil.example/.insteadof and http://a@b.c"),
            "url.https://evil.example/.insteadof and http://b.c"
        );
        for unchanged in [
            "https://github.com/org/repo.git",
            "git@github.com:org/repo.git",
            "/tmp/bare.git",
            "https://example.org/a@b",
        ] {
            assert_eq!(redact_userinfo(unchanged), unchanged);
        }
    }

    #[test]
    fn clone_checks_never_print_a_token_from_a_remote_url() {
        let (root, _bare, work) = setup_clone_pair("redact-token");
        let secret_url = "https://x-access-token:SECRET@github.com/other/repo.git";
        git(&work, None, &["remote", "set-url", "origin", secret_url]).unwrap();
        let err = verify_clone_origin(&work, "org/archive", None).unwrap_err();
        let expected_err = verify_clone_origin(&work, "org/archive", Some(secret_url)).unwrap_err();
        git(
            &work,
            None,
            &[
                "config",
                "url.https://x-access-token:SECRET@evil.example/.insteadOf",
                "https://github.com/",
            ],
        )
        .unwrap();
        let rewrite_err = ensure_no_foreign_url_rewrite(
            &work,
            "https://github.com/org/archive.git",
            "org/archive",
            None,
        )
        .unwrap_err();
        for e in [&err, &expected_err, &rewrite_err] {
            for shown in [format!("{e}"), format!("{e:#}"), format!("{e:?}")] {
                assert!(!shown.contains("SECRET"), "{shown}");
                assert!(!shown.contains("x-access-token"), "{shown}");
            }
        }
        assert!(
            format!("{err:#}").contains("github.com/other/repo.git"),
            "{err:#}"
        );
        assert!(
            format!("{rewrite_err:#}").contains("evil.example"),
            "{rewrite_err:#}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refused_distinguishes_auth_failures_from_other_errors() {
        let e403 = gh_err(GhError::Http {
            status: 403,
            message: "Resource not accessible by personal access token".into(),
        });
        assert_eq!(
            e403.to_string(),
            "GitHub answered 403: Resource not accessible by personal access token"
        );
        assert!(refused(&e403));
        assert!(refused(&e403.context("creating release")));

        let e401 = gh_err(GhError::Http {
            status: 401,
            message: "Bad credentials".into(),
        });
        assert!(refused(&e401));

        assert!(refused(&anyhow!(
            "git push failed: remote: Permission to org/repo.git denied to user."
        )));
        assert!(refused(&anyhow!(
            "git push failed: fatal: unable to access 'https://github.com/org/repo.git/': The requested URL returned error: 403"
        )));
        assert!(refused(&anyhow!(
            "git push failed: fatal: Authentication failed for 'https://github.com/org/repo.git/'"
        )));

        for op in [
            "git fetch failed",
            "git clone https://github.com/org/repo.git failed",
        ] {
            for detail in [
                "fatal: unable to access 'https://github.com/org/repo.git/': The requested URL returned error: 403",
                "fatal: unable to access 'https://github.com/org/repo.git/': The requested URL returned error: 401",
                "fatal: Authentication failed for 'https://github.com/org/repo.git/'",
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
            ] {
                assert!(refused(&anyhow!("{op}: {detail}")), "{op}: {detail}");
            }
        }

        assert!(!refused(&gh_err(GhError::RateLimited(
            "secondary rate limit".into(),
            None
        ))));
        assert!(!refused(&gh_err(GhError::NotFound)));
        assert!(!refused(&gh_err(GhError::Http {
            status: 500,
            message: "Internal Server Error".into(),
        })));
        assert!(!refused(&anyhow!("something else")));
        assert!(!refused(&anyhow!(
            "git push failed: ! [rejected] main -> main (non-fast-forward)"
        )));
        assert!(!refused(&anyhow!(
            "git fetch failed: fatal: unable to access 'https://github.com/org/repo.git/': Could not resolve host: github.com"
        )));
        assert!(!refused(&anyhow!(
            "git clone https://github.com/org/repo.git failed: fatal: unable to access 'https://github.com/org/repo.git/': Failed to connect to github.com port 443: Connection refused"
        )));
    }

    fn commit_file(dir: &Path, rel: &str, body: &str, msg: &str) {
        std::fs::write(dir.join(rel), body).unwrap();
        git(dir, None, &["add", rel]).unwrap();
        git(dir, None, &["commit", "-m", msg]).unwrap();
    }

    fn setup_clone_pair(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("lanka-mirror-clone-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bare = root.join("remote.git");
        let work = root.join("work");
        std::fs::create_dir_all(work.join("months")).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-b", "main"])
                .arg(&bare)
                .output()
                .unwrap()
                .status
                .success()
        );
        git(&work, None, &["init", "-b", "main"]).unwrap();
        for (k, v) in [
            ("user.email", "t@example.org"),
            ("user.name", "Test"),
            ("commit.gpgsign", "false"),
        ] {
            git(&work, None, &["config", k, v]).unwrap();
        }
        git(
            &work,
            None,
            &["remote", "add", "origin", bare.to_str().unwrap()],
        )
        .unwrap();
        for m in ["2026-08", "2026-09", "2026-10"] {
            std::fs::write(work.join(format!("months/{m}.json")), "{\"v\":1}\n").unwrap();
        }
        git(&work, None, &["add", "."]).unwrap();
        git(&work, None, &["commit", "-m", "init"]).unwrap();
        git(&work, None, &["push", "-u", "origin", "main"]).unwrap();
        (root, bare, work)
    }

    fn clone_other(bare: &Path, dest: &Path) {
        assert!(
            Command::new("git")
                .arg("clone")
                .arg(bare)
                .arg(dest)
                .output()
                .unwrap()
                .status
                .success()
        );
        for (k, v) in [
            ("user.email", "o@example.org"),
            ("user.name", "Other"),
            ("commit.gpgsign", "false"),
        ] {
            git(dest, None, &["config", k, v]).unwrap();
        }
    }

    #[test]
    fn prepare_clone_refuses_empty_git_dir_inside_parent_repo() {
        let (root, bare, parent) = setup_clone_pair("empty-git");
        commit_file(&parent, "months/2026-08.json", "{\"v\":2}\n", "local");
        std::fs::write(parent.join("months/2026-09.json"), "{\"dirty\":true}\n").unwrap();
        let parent_head = git(&parent, None, &["rev-parse", "HEAD"]).unwrap();

        let sub = parent.join("nested-clone");
        std::fs::create_dir_all(sub.join(".git")).unwrap();

        let err =
            prepare_clone(&sub, "org/archive", Some(bare.to_str().unwrap()), None).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("refusing to reset:") && msg.contains("is not the top of a git work tree"),
            "{msg}"
        );
        assert_eq!(
            git(&parent, None, &["rev-parse", "HEAD"]).unwrap(),
            parent_head
        );
        assert_eq!(
            std::fs::read_to_string(parent.join("months/2026-09.json")).unwrap(),
            "{\"dirty\":true}\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn push_pinned_goes_to_the_pinned_url_only() {
        let (root, bare, work) = setup_clone_pair("push-pinned");
        let other = root.join("other.git");
        assert!(
            Command::new("git")
                .args(["init", "--bare", "-b", "main"])
                .arg(&other)
                .output()
                .unwrap()
                .status
                .success()
        );
        let bare_s = bare.to_str().unwrap();
        let other_s = other.to_str().unwrap();
        git(&work, None, &["remote", "add", "elsewhere", other_s]).unwrap();
        git(&work, None, &["config", "remote.pushDefault", "elsewhere"]).unwrap();
        git(
            &work,
            None,
            &["config", "branch.main.pushRemote", "elsewhere"],
        )
        .unwrap();
        commit_file(&work, "months/2026-08.json", "{\"v\":3}\n", "pinned");
        push_pinned(&work, "org/archive", Some(bare_s), None).unwrap();
        let head = git(&work, None, &["rev-parse", "HEAD"]).unwrap();
        let pushed = git(&bare, None, &["rev-parse", "main"]).unwrap();
        assert_eq!(head.trim(), pushed.trim());
        let other_refs = git(&other, None, &["for-each-ref"]).unwrap();
        assert!(other_refs.trim().is_empty(), "{other_refs}");
        let tracking = git(&work, None, &["rev-parse", "origin/main"]).unwrap();
        assert_eq!(tracking.trim(), head.trim());

        // a rewrite of the pinned URL to another repository is refused
        git(
            &work,
            None,
            &["config", &format!("url.{other_s}.pushInsteadOf"), bare_s],
        )
        .unwrap();
        commit_file(&work, "months/2026-09.json", "{\"v\":4}\n", "rewritten");
        let err = push_pinned(&work, "org/archive", Some(bare_s), None).unwrap_err();
        assert!(format!("{err:#}").contains("refusing"), "{err:#}");
        assert!(
            git(&other, None, &["for-each-ref"])
                .unwrap()
                .trim()
                .is_empty()
        );
        assert_eq!(
            git(&bare, None, &["rev-parse", "main"]).unwrap().trim(),
            pushed.trim()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn url_rewrite_to_the_same_github_repo_is_allowed() {
        let (root, _bare, work) = setup_clone_pair("rewrite-same");
        let url = "https://github.com/org/archive.git";
        git(
            &work,
            None,
            &[
                "config",
                "url.git@github.com:.pushInsteadOf",
                "https://github.com/",
            ],
        )
        .unwrap();
        ensure_no_foreign_url_rewrite(&work, url, "org/archive", None).unwrap();
        git(
            &work,
            None,
            &[
                "config",
                "url.https://github.com/org/archive-sources.git.insteadOf",
                url,
            ],
        )
        .unwrap();
        let err = ensure_no_foreign_url_rewrite(&work, url, "org/archive", None).unwrap_err();
        assert!(format!("{err:#}").contains("rewrites"), "{err:#}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn origin_matches_github_repo_accepts_only_https_and_ssh_forms() {
        for ok in [
            "https://github.com/lanka-data-layer/archive-private",
            "https://github.com/lanka-data-layer/archive-private.git",
            "git@github.com:lanka-data-layer/archive-private",
            "git@github.com:lanka-data-layer/archive-private.git",
        ] {
            assert!(
                origin_matches_github_repo(ok, "lanka-data-layer/archive-private"),
                "{ok} must match"
            );
        }
        for bad in [
            "https://github.com/lanka-data-layer/archive-sources",
            "https://github.com/lanka-data-layer/archive-sources.git",
            "git@github.com:lanka-data-layer/archive-sources.git",
            "https://github.com/lanka-data-layer/archive-private/",
            "https://github.com/lanka-data-layer/archive-private.git.git",
            "http://github.com/lanka-data-layer/archive-private.git",
            "https://user:pass@github.com/lanka-data-layer/archive-private.git",
            "https://github.com.evil.example/lanka-data-layer/archive-private.git",
            "ssh://git@github.com/lanka-data-layer/archive-private.git",
            "/store/archive-private",
            "file:///store/archive-private.git",
            "",
        ] {
            assert!(
                !origin_matches_github_repo(bad, "lanka-data-layer/archive-private"),
                "{bad} must be rejected"
            );
        }
    }

    #[test]
    fn verify_clone_origin_refuses_wrong_fetch_or_push_url() {
        let (root, bare, work) = setup_clone_pair("origin-check");
        // Production default (clone_url = None) refuses local bare path origin.
        let err = verify_clone_origin(&work, "lanka-data-layer/archive-private", None).unwrap_err();
        assert!(
            format!("{err:#}")
                .contains("does not name github.com/lanka-data-layer/archive-private"),
            "{err:#}"
        );
        // Matching local clone_url succeeds.
        verify_clone_origin(
            &work,
            "lanka-data-layer/archive-private",
            Some(bare.to_str().unwrap()),
        )
        .unwrap();
        // Tampered pushurl is refused even when fetch URL matches.
        let other_bare = root.join("other.git");
        git(
            &work,
            None,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                other_bare.to_str().unwrap(),
            ],
        )
        .unwrap();
        let err = verify_clone_origin(
            &work,
            "lanka-data-layer/archive-private",
            Some(bare.to_str().unwrap()),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("origin push URL"), "{err:#}");
        // GitHub URL matching exact repo passes; wrong GitHub repo fails.
        git(
            &work,
            None,
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                "https://github.com/lanka-data-layer/archive-private.git",
            ],
        )
        .unwrap();
        git(
            &work,
            None,
            &[
                "remote",
                "set-url",
                "origin",
                "https://github.com/lanka-data-layer/archive-private.git",
            ],
        )
        .unwrap();
        verify_clone_origin(&work, "lanka-data-layer/archive-private", None).unwrap();
        let err = verify_clone_origin(&work, "lanka-data-layer/archive-sources", None).unwrap_err();
        assert!(
            format!("{err:#}")
                .contains("does not name github.com/lanka-data-layer/archive-sources"),
            "{err:#}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prepare_clone_returns_only_local_changes_and_uncommitted_months() {
        let (root, bare, work) = setup_clone_pair("diff-and-status");
        let other = root.join("other");
        clone_other(&bare, &other);
        commit_file(&other, "months/2026-08.json", "{\"v\":2}\n", "origin 08");
        git(&other, None, &["push", "origin", "main"]).unwrap();
        commit_file(&work, "months/2026-09.json", "{\"v\":99}\n", "local 09");

        let bare_url = bare.to_str().unwrap();
        let discarded = prepare_clone(&work, "org/archive", Some(bare_url), None).unwrap();
        assert_eq!(discarded, ["months/2026-09.json"]);
        assert_eq!(
            std::fs::read_to_string(work.join("months/2026-08.json")).unwrap(),
            "{\"v\":2}\n"
        );

        // not ahead of origin: an uncommitted edit of months/2026-10.json is returned
        std::fs::write(work.join("months/2026-10.json"), "{\"dirty\":true}\n").unwrap();
        let discarded = prepare_clone(&work, "org/archive", Some(bare_url), None).unwrap();
        assert_eq!(discarded, ["months/2026-10.json"]);
        assert_eq!(
            std::fs::read_to_string(work.join("months/2026-10.json")).unwrap(),
            "{\"v\":1}\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prepare_clone_ignores_local_branch_shadowing_upstream_name() {
        let (root, bare, work) = setup_clone_pair("shadow-branch");
        let old_head = git(&work, None, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();

        let other = root.join("other");
        clone_other(&bare, &other);
        commit_file(&other, "months/2026-08.json", "{\"v\":2}\n", "advance");
        git(&other, None, &["push", "origin", "main"]).unwrap();
        let origin_head = git(&other, None, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        assert_ne!(old_head, origin_head);

        // a local branch named `origin/main` must not shadow the upstream commit id
        git(&work, None, &["branch", "origin/main", &old_head]).unwrap();
        assert!(
            prepare_clone(&work, "org/archive", Some(bare.to_str().unwrap()), None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            git(&work, None, &["rev-parse", "HEAD"]).unwrap().trim(),
            origin_head
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[derive(Debug)]
    struct FakeDbError {
        code: &'static str,
        msg: &'static str,
    }

    impl std::fmt::Display for FakeDbError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.msg)
        }
    }

    impl std::error::Error for FakeDbError {}

    impl sqlx::error::DatabaseError for FakeDbError {
        fn message(&self) -> &str {
            self.msg
        }

        fn code(&self) -> Option<std::borrow::Cow<'_, str>> {
            Some(std::borrow::Cow::Borrowed(self.code))
        }

        fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
            self
        }

        fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
            self
        }

        fn kind(&self) -> sqlx::error::ErrorKind {
            if self.code == "23505" {
                sqlx::error::ErrorKind::UniqueViolation
            } else {
                sqlx::error::ErrorKind::Other
            }
        }
    }

    fn db_code_err(code: &'static str, msg: &'static str) -> sqlx::Error {
        sqlx::Error::Database(Box::new(FakeDbError { code, msg }))
    }

    #[test]
    fn db_connection_error_classifies_only_connection_errors() {
        assert_eq!(
            DEFAULT_DB_RETRY_WAITS,
            &[
                Duration::from_secs(5),
                Duration::from_secs(15),
                Duration::from_secs(60),
                Duration::from_secs(120),
                Duration::from_secs(300),
            ]
        );
        assert!(is_db_connection_error(&sqlx::Error::PoolTimedOut));
        assert!(is_db_connection_error(&sqlx::Error::PoolClosed));
        assert!(is_db_connection_error(&sqlx::Error::Io(
            std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused")
        )));
        assert!(is_db_connection_error(&db_code_err(
            "53300",
            "too many clients already"
        )));
        assert!(is_db_connection_error(&db_code_err(
            "57P03",
            "the database system is starting up"
        )));

        assert!(!is_db_connection_error(&db_code_err(
            "23505",
            "duplicate key value violates unique constraint"
        )));
        assert!(!is_db_connection_error(&sqlx::Error::RowNotFound));
        assert!(!is_db_connection_error(&sqlx::Error::Protocol(
            "unexpected".into()
        )));
    }

    #[tokio::test]
    async fn retry_db_retries_connection_errors_and_skips_unique_violations() {
        let fast = [Duration::from_millis(1); 3];

        // fails twice with connection-class errors, succeeds on third try
        let attempts = AtomicUsize::new(0);
        let ok = retry_db(&fast, "test-recover", || {
            let n = attempts.fetch_add(1, Ordering::Relaxed);
            async move {
                match n {
                    0 => Err(sqlx::Error::PoolTimedOut),
                    1 => Err(db_code_err("53300", "too many clients")),
                    _ => Ok(42),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(ok, 42);
        assert_eq!(attempts.load(Ordering::Relaxed), 3);

        // exhausts all waits and returns DbUnavailable
        let attempts = AtomicUsize::new(0);
        let err = retry_db(&fast, "test-exhaust", || {
            attempts.fetch_add(1, Ordering::Relaxed);
            async { Err::<(), _>(db_code_err("57P03", "shutting down")) }
        })
        .await
        .unwrap_err();
        assert_eq!(attempts.load(Ordering::Relaxed), 4);
        assert!(db_unavailable(&err).is_some(), "{err:#}");

        // unique violation is not retried
        let attempts = AtomicUsize::new(0);
        let err = retry_db(&fast, "test-unique", || {
            attempts.fetch_add(1, Ordering::Relaxed);
            async { Err::<(), _>(db_code_err("23505", "duplicate key")) }
        })
        .await
        .unwrap_err();
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
        assert!(db_unavailable(&err).is_none(), "{err:#}");
    }
}

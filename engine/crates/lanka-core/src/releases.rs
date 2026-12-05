//! Releases and what changed in them: the release list and manifest, the
//! changelog of a release against the one before it (by dataset version,
//! the same diff the bulk-download exporter writes to `CHANGELOG.md`), the
//! feed of dataset changes and the versions of one dataset.
//!
//! Bound statements only; every list is keyset-paged by the caller's cursor.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::catalog::Catalog;
use crate::error::{CoreError, CoreResult, ProblemCode, ProblemItem};

/// Public URL prefix of the bulk downloads (nginx `/dl/`).
pub const DL_PREFIX: &str = "/dl/";

/// Whether `v` has the shape of a release id (`YYYYMMDD.N`).
#[must_use]
pub fn is_release_id(v: &str) -> bool {
    v.split_once('.').is_some_and(|(d, n)| {
        d.len() == 8
            && d.bytes().all(|b| b.is_ascii_digit())
            && !n.is_empty()
            && n.len() <= 6
            && n.bytes().all(|b| b.is_ascii_digit())
    })
}

/// `invalid_parameter` unless `v` is a release id.
pub fn check_release_id(param: &str, v: &str) -> CoreResult<()> {
    if is_release_id(v) {
        return Ok(());
    }
    Err(CoreError::coded(
        ProblemCode::InvalidParameter,
        format!("`{param}={v}`: a release id is YYYYMMDD.N (e.g. 20261204.1)."),
    )
    .with_item(ProblemItem::new(param, "expected a release id YYYYMMDD.N")))
}

fn unknown_release(v: &str) -> CoreError {
    CoreError::not_found(format!("no release \"{v}\""))
}

// ───────────────────────────── the diff (shared with lanka-export) ─────────

/// What changed between two releases, by dataset version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseDiff {
    /// (id, dsv)
    pub added: Vec<(String, String)>,
    /// (id, previous dsv, new dsv)
    pub changed: Vec<(String, String, String)>,
    /// (id, previous dsv)
    pub removed: Vec<(String, String)>,
    pub unchanged: usize,
}

/// Compares `dataset id → dsv` maps.
#[must_use]
pub fn diff_releases(
    prev: &BTreeMap<String, String>,
    cur: &BTreeMap<String, String>,
) -> ReleaseDiff {
    let mut d = ReleaseDiff::default();
    for (id, dsv) in cur {
        match prev.get(id) {
            None => d.added.push((id.clone(), dsv.clone())),
            Some(p) if p != dsv => d.changed.push((id.clone(), p.clone(), dsv.clone())),
            Some(_) => d.unchanged += 1,
        }
    }
    for (id, dsv) in prev {
        if !cur.contains_key(id) {
            d.removed.push((id.clone(), dsv.clone()));
        }
    }
    d
}

/// `dataset id → dsv` of every dataset in a release.
pub async fn release_dsvs(
    pool: &PgPool,
    data_version: &str,
) -> CoreResult<BTreeMap<String, String>> {
    Ok(sqlx::query_as::<_, (String, String)>(
        "SELECT rd.dataset_id, v.dsv FROM data.release_datasets rd
         JOIN data.dataset_versions v ON v.id = rd.version_id WHERE rd.data_version = $1",
    )
    .bind(data_version)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect())
}

// ───────────────────────────── releases ────────────────────────────────────

/// One release (an item of `/v2/releases`).
#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct ReleaseSummary {
    #[serde(skip)]
    pub seq: i64,
    #[schema(example = "20261204.1")]
    pub data_version: String,
    /// When the release was cut (UTC).
    pub created_at: DateTime<Utc>,
    pub notes: Option<String>,
    /// The release before it; null for the first.
    pub previous_release: Option<String>,
    /// The release being served.
    pub current: bool,
    /// Datasets in the release.
    pub datasets: i64,
}

const RELEASE_COLUMNS: &str = "r.seq, r.data_version, r.created_at, r.notes,
    (SELECT p.data_version FROM data.releases p WHERE p.seq < r.seq ORDER BY p.seq DESC LIMIT 1)
        AS previous_release,
    coalesce((SELECT c.data_version FROM data.current_release c) = r.data_version, false) AS current,
    (SELECT count(*) FROM data.release_datasets rd WHERE rd.data_version = r.data_version) AS datasets";

/// Releases newest first, below `before_seq`; one more than `limit` is read
/// to know whether another page follows. Also returns the total count.
pub async fn release_page(
    pool: &PgPool,
    before_seq: Option<i64>,
    limit: i64,
) -> CoreResult<(Vec<ReleaseSummary>, Option<i64>, i64)> {
    let mut rows: Vec<ReleaseSummary> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RELEASE_COLUMNS} FROM data.releases r
         WHERE $1::int8 IS NULL OR r.seq < $1 ORDER BY r.seq DESC LIMIT $2"
    )))
    .bind(before_seq)
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM data.releases")
        .fetch_one(pool)
        .await?;
    let more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next = rows.last().filter(|_| more).map(|r| r.seq);
    Ok((rows, next, total))
}

async fn release_summary(pool: &PgPool, data_version: &str) -> CoreResult<ReleaseSummary> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {RELEASE_COLUMNS} FROM data.releases r WHERE r.data_version = $1"
    )))
    .bind(data_version)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| unknown_release(data_version))
}

/// One dataset version of a release.
#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct ReleaseDataset {
    #[schema(example = "dcs-census-2024-population")]
    pub dataset: String,
    pub title: String,
    pub kind: String,
    pub dsv: String,
    /// Dataset-local sequence number of the version.
    pub seq: i32,
    pub vintage: Option<String>,
    pub row_count: i64,
    /// published | superseded | withdrawn
    pub status: String,
    /// The first release that carried this version.
    pub first_release: Option<String>,
}

/// Where a release's bulk files are.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ReleaseDownloads {
    #[schema(example = "/dl/releases/20261204.1/")]
    pub directory: String,
    #[schema(example = "/dl/releases/20261204.1/manifest.json")]
    pub manifest: String,
    #[schema(example = "/dl/releases/20261204.1/CHANGELOG.md")]
    pub changelog: String,
}

/// A release with its dataset versions (`/v2/releases/{data_version}`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ReleaseDetail {
    #[serde(flatten)]
    pub release: ReleaseSummary,
    /// Every dataset version in the release, by dataset id.
    pub dataset_versions: Vec<ReleaseDataset>,
    pub downloads: ReleaseDownloads,
}

/// The downloads of a release.
#[must_use]
pub fn downloads(data_version: &str) -> ReleaseDownloads {
    let dir = format!("{DL_PREFIX}releases/{data_version}/");
    ReleaseDownloads {
        manifest: format!("{dir}manifest.json"),
        changelog: format!("{dir}CHANGELOG.md"),
        directory: dir,
    }
}

/// A release and its dataset versions; `unknown_release` when there is none.
pub async fn release_detail(pool: &PgPool, data_version: &str) -> CoreResult<ReleaseDetail> {
    check_release_id("data_version", data_version)?;
    let release = release_summary(pool, data_version).await?;
    let dataset_versions: Vec<ReleaseDataset> = sqlx::query_as(
        "SELECT rd.dataset_id AS dataset, d.title, d.kind, v.dsv, v.seq, v.vintage, v.row_count, v.status,
                (SELECT x.data_version FROM data.release_datasets x
                 JOIN data.releases r2 ON r2.data_version = x.data_version
                 WHERE x.version_id = v.id ORDER BY r2.seq LIMIT 1) AS first_release
         FROM data.release_datasets rd
         JOIN data.dataset_versions v ON v.id = rd.version_id
         JOIN catalog.datasets d ON d.id = rd.dataset_id
         WHERE rd.data_version = $1 ORDER BY rd.dataset_id",
    )
    .bind(data_version)
    .fetch_all(pool)
    .await?;
    Ok(ReleaseDetail {
        downloads: downloads(&release.data_version),
        release,
        dataset_versions,
    })
}

// ───────────────────────────── changelog ───────────────────────────────────

/// One dataset of a changelog.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ChangelogEntry {
    pub dataset: String,
    /// Null when the dataset is no longer registered.
    pub title: Option<String>,
    /// The version in this release; null when removed.
    pub dsv: Option<String>,
    /// The version in the previous release; null when added.
    pub previous_dsv: Option<String>,
    /// Row counts against the version it replaced (`data.changelog`), when recorded.
    #[schema(example = "+12 −0 ~3 rows")]
    pub summary: Option<String>,
    pub rows_added: Option<i64>,
    pub rows_removed: Option<i64>,
    pub rows_changed: Option<i64>,
}

/// What a release changed against the one before it, by dataset version.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ReleaseChangelog {
    #[schema(example = "20261204.1")]
    pub data_version: String,
    pub created_at: DateTime<Utc>,
    pub notes: Option<String>,
    /// Null for the first release (every dataset is then `added`).
    pub previous_release: Option<String>,
    pub added: Vec<ChangelogEntry>,
    pub changed: Vec<ChangelogEntry>,
    pub removed: Vec<ChangelogEntry>,
    /// Datasets whose version did not change.
    pub unchanged: usize,
    pub downloads: ReleaseDownloads,
}

#[derive(FromRow)]
struct CountsRow {
    dataset_id: String,
    summary: String,
    rows_added: i64,
    rows_removed: i64,
    rows_changed: i64,
}

/// The changelog of a release; `unknown_release` when there is none.
pub async fn changelog(
    pool: &PgPool,
    cat: &Catalog,
    data_version: &str,
) -> CoreResult<ReleaseChangelog> {
    check_release_id("data_version", data_version)?;
    let r = release_summary(pool, data_version).await?;
    let cur = release_dsvs(pool, &r.data_version).await?;
    let prev = match &r.previous_release {
        Some(p) => release_dsvs(pool, p).await?,
        None => BTreeMap::new(),
    };
    let counts: Vec<CountsRow> = sqlx::query_as(
        "SELECT dataset_id, summary, rows_added, rows_removed, rows_changed
         FROM data.changelog WHERE data_version = $1",
    )
    .bind(&r.data_version)
    .fetch_all(pool)
    .await?;
    let diff = diff_releases(&prev, &cur);
    let entry = |id: &str, dsv: Option<&str>, previous: Option<&str>| {
        let c = counts.iter().find(|c| c.dataset_id == id && dsv.is_some());
        ChangelogEntry {
            dataset: id.to_owned(),
            title: cat.datasets.get(id).map(|d| d.title.clone()),
            dsv: dsv.map(str::to_owned),
            previous_dsv: previous.map(str::to_owned),
            summary: c.map(|c| c.summary.clone()),
            rows_added: c.map(|c| c.rows_added),
            rows_removed: c.map(|c| c.rows_removed),
            rows_changed: c.map(|c| c.rows_changed),
        }
    };
    Ok(ReleaseChangelog {
        added: diff
            .added
            .iter()
            .map(|(id, v)| entry(id, Some(v), None))
            .collect(),
        changed: diff
            .changed
            .iter()
            .map(|(id, p, v)| entry(id, Some(v), Some(p)))
            .collect(),
        removed: diff
            .removed
            .iter()
            .map(|(id, p)| entry(id, None, Some(p)))
            .collect(),
        unchanged: diff.unchanged,
        downloads: downloads(&r.data_version),
        data_version: r.data_version,
        created_at: r.created_at,
        notes: r.notes,
        previous_release: r.previous_release,
    })
}

// ───────────────────────────── the change feed ─────────────────────────────

/// A dataset whose version changed in a release (an item of `/v2/changes`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DatasetChange {
    #[schema(example = "dcs-census-2024-population")]
    pub dataset: String,
    /// Null when the dataset is no longer registered.
    pub title: Option<String>,
    /// added | changed | removed
    #[schema(example = "changed")]
    pub change: String,
    /// The version in that release; null when removed.
    pub dsv: Option<String>,
    /// The version in the release before; null when added.
    pub previous_dsv: Option<String>,
    /// The release that carried the change.
    #[schema(example = "20261204.1")]
    pub data_version: String,
    /// When that release was cut (UTC).
    pub published_at: DateTime<Utc>,
}

/// Position in the change feed: the last (release seq, dataset) returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangePosition {
    pub seq: i64,
    pub dataset: String,
}

#[derive(FromRow)]
struct ChangeRow {
    seq: i64,
    data_version: String,
    created_at: DateTime<Utc>,
    dataset_id: String,
    dsv: Option<String>,
    previous_dsv: Option<String>,
}

/// Datasets whose version changed in releases cut on or after `since`
/// (UTC day), newest release first, by dataset id within a release. Returns
/// the page and the position of the next one.
pub async fn changes(
    pool: &PgPool,
    cat: &Catalog,
    since: Option<NaiveDate>,
    after: Option<&ChangePosition>,
    limit: i64,
) -> CoreResult<(Vec<DatasetChange>, Option<ChangePosition>)> {
    let since = since
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|t| t.and_utc());
    let mut rows: Vec<ChangeRow> = sqlx::query_as(
        "WITH r AS (
           SELECT data_version, seq, created_at, lag(data_version) OVER (ORDER BY seq) AS prev
           FROM data.releases),
         sel AS (
           SELECT * FROM r WHERE ($1::timestamptz IS NULL OR created_at >= $1)
             AND ($2::int8 IS NULL OR seq <= $2)),
         rel AS (
           SELECT rd.data_version, rd.dataset_id, v.dsv FROM data.release_datasets rd
           JOIN data.dataset_versions v ON v.id = rd.version_id
           WHERE rd.data_version IN (SELECT data_version FROM sel UNION SELECT prev FROM sel)),
         ch AS (
           SELECT s.seq, s.data_version, s.created_at, c.dataset_id, c.dsv, p.dsv AS previous_dsv
           FROM sel s JOIN rel c ON c.data_version = s.data_version
           LEFT JOIN rel p ON p.data_version = s.prev AND p.dataset_id = c.dataset_id
           WHERE p.dsv IS DISTINCT FROM c.dsv
           UNION ALL
           SELECT s.seq, s.data_version, s.created_at, p.dataset_id, NULL, p.dsv
           FROM sel s JOIN rel p ON p.data_version = s.prev
           WHERE NOT EXISTS (SELECT 1 FROM rel c
                             WHERE c.data_version = s.data_version AND c.dataset_id = p.dataset_id))
         SELECT seq, data_version, created_at, dataset_id, dsv, previous_dsv FROM ch
         WHERE $2::int8 IS NULL OR seq < $2 OR dataset_id > $3
         ORDER BY seq DESC, dataset_id LIMIT $4",
    )
    .bind(since)
    .bind(after.map(|a| a.seq))
    .bind(after.map(|a| a.dataset.as_str()))
    .bind(limit + 1)
    .fetch_all(pool)
    .await?;
    let more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next = rows.last().filter(|_| more).map(|r| ChangePosition {
        seq: r.seq,
        dataset: r.dataset_id.clone(),
    });
    let items = rows
        .into_iter()
        .map(|r| DatasetChange {
            title: cat.datasets.get(&r.dataset_id).map(|d| d.title.clone()),
            change: match (&r.dsv, &r.previous_dsv) {
                (Some(_), None) => "added",
                (None, _) => "removed",
                _ => "changed",
            }
            .to_owned(),
            dataset: r.dataset_id,
            dsv: r.dsv,
            previous_dsv: r.previous_dsv,
            data_version: r.data_version,
            published_at: r.created_at,
        })
        .collect();
    Ok((items, next))
}

// ───────────────────────────── versions of a dataset ───────────────────────

/// One released version of a dataset (an item of `/v2/datasets/{id}/versions`).
#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct DatasetVersion {
    #[schema(example = "dsv_9c1e0a2b4d6f8e10")]
    pub dsv: String,
    /// Dataset-local sequence number (1, 2, …).
    pub seq: i32,
    pub vintage: Option<String>,
    /// published | superseded | withdrawn
    pub status: String,
    pub row_count: i64,
    pub published_at: Option<DateTime<Utc>>,
    /// Every release that carried this version, oldest first.
    pub releases: Vec<String>,
    /// The version of the current release.
    pub current: bool,
}

/// Released versions of a dataset, newest first, below `before_seq`.
/// Returns the page, the seq to continue below, and the total count.
pub async fn dataset_versions(
    pool: &PgPool,
    cat: &Catalog,
    id: &str,
    before_seq: Option<i32>,
    limit: i64,
) -> CoreResult<(Vec<DatasetVersion>, Option<i32>, i64)> {
    let d = cat
        .datasets
        .get(id)
        .ok_or_else(|| CoreError::not_found(format!("no dataset \"{id}\"")))?;
    let current = d.current.as_ref().map(|c| c.seq);
    let mut rows: Vec<DatasetVersion> = sqlx::query_as(
        "SELECT v.dsv, v.seq, v.vintage, v.status, v.row_count, v.published_at,
                coalesce(array_agg(rd.data_version ORDER BY r.seq)
                         FILTER (WHERE rd.data_version IS NOT NULL), '{}') AS releases,
                v.seq = $4 AS current
         FROM data.dataset_versions v
         LEFT JOIN data.release_datasets rd ON rd.version_id = v.id
         LEFT JOIN data.releases r ON r.data_version = rd.data_version
         WHERE v.dataset_id = $1 AND v.status IN ('published', 'superseded', 'withdrawn')
           AND ($2::int4 IS NULL OR v.seq < $2)
         GROUP BY v.id ORDER BY v.seq DESC LIMIT $3",
    )
    .bind(id)
    .bind(before_seq)
    .bind(limit + 1)
    .bind(current.unwrap_or(-1))
    .fetch_all(pool)
    .await?;
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data.dataset_versions
         WHERE dataset_id = $1 AND status IN ('published', 'superseded', 'withdrawn')",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;
    let more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next = rows.last().filter(|_| more).map(|r| r.seq);
    Ok((rows, next, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_ids() {
        assert!(is_release_id("20261204.1"));
        assert!(!is_release_id("20261204"));
        assert!(!is_release_id("latest"));
        assert!(!is_release_id("2026120.1"));
        assert!(check_release_id("data_version", "x").is_err());
        assert_eq!(
            downloads("20261204.1").manifest,
            "/dl/releases/20261204.1/manifest.json"
        );
    }

    #[test]
    fn diffs_by_dataset_version() {
        let m = |p: &[(&str, &str)]| -> BTreeMap<String, String> {
            p.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let d = diff_releases(
            &m(&[("a", "dsv_1"), ("b", "dsv_2"), ("c", "dsv_3")]),
            &m(&[("a", "dsv_1"), ("b", "dsv_9"), ("d", "dsv_4")]),
        );
        assert_eq!(d.added, vec![("d".to_owned(), "dsv_4".to_owned())]);
        assert_eq!(
            d.changed,
            vec![("b".to_owned(), "dsv_2".to_owned(), "dsv_9".to_owned())]
        );
        assert_eq!(d.removed, vec![("c".to_owned(), "dsv_3".to_owned())]);
        assert_eq!(d.unchanged, 1);
    }
}

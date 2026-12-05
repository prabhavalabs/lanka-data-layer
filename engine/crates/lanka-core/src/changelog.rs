//! What changed in a release: the datasets added, changed and removed
//! compared with the release before it.
//!
//! This is the **shared implementation** of a release changelog for every
//! transport (the MCP `get_changelog` tool, `GET /v2/releases/{v}/changelog`,
//! the CLI). It follows the rules of the bulk-download `CHANGELOG.md`
//! (`lanka-export::datasets`): datasets are compared by dataset version
//! (`dsv`), a dataset whose licence keeps it internal is never named, and a
//! dataset no longer in the catalogue is not named as removed. If another
//! branch adds an equivalent function, keep one and point the callers at it.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::catalog::Catalog;
use crate::error::{CoreError, CoreResult, ProblemCode, ProblemItem};

/// A dataset version added to, or removed from, a release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ChangelogEntry {
    pub dataset: String,
    pub title: Option<String>,
    pub dsv: String,
}

/// A dataset whose version changed between the two releases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ChangelogChange {
    pub dataset: String,
    pub title: Option<String>,
    pub from_dsv: String,
    pub to_dsv: String,
    /// Row counts of the change (`data.changelog`), when recorded.
    pub rows_added: Option<i64>,
    pub rows_removed: Option<i64>,
    pub rows_changed: Option<i64>,
    pub summary: Option<String>,
}

/// The changelog of one release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReleaseChangelog {
    pub data_version: String,
    pub created_at: DateTime<Utc>,
    pub notes: Option<String>,
    /// The release it is compared with; `null` for the first release.
    pub previous_data_version: Option<String>,
    pub is_current: bool,
    pub added: Vec<ChangelogEntry>,
    pub changed: Vec<ChangelogChange>,
    pub removed: Vec<ChangelogEntry>,
    /// Datasets in both releases at the same version.
    pub unchanged: usize,
    /// Root-relative URL of the release's `CHANGELOG.md` in the bulk files.
    pub changelog_md: String,
}

#[derive(sqlx::FromRow)]
struct ReleaseRow {
    data_version: String,
    created_at: DateTime<Utc>,
    notes: Option<String>,
    previous: Option<String>,
    is_current: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct LogRow {
    dataset_id: String,
    rows_added: i64,
    rows_removed: i64,
    rows_changed: i64,
    summary: String,
}

/// Whether a dataset may be named: in the catalogue and not `internal`
/// (every licence of its sources has a known, non-internal redistribution
/// tier). Mirrors the export's listing rule.
fn listed(cat: &Catalog, id: &str) -> bool {
    cat.datasets.get(id).is_some_and(|d| {
        d.source_ids.iter().all(|s| {
            cat.sources
                .get(s)
                .and_then(|s| cat.licences.get(&s.licence_id))
                .is_none_or(|l| l.redistribution != "internal")
        })
    })
}

/// `id → dsv` of a release's datasets.
async fn versions(pool: &PgPool, release: &str) -> CoreResult<BTreeMap<String, String>> {
    Ok(sqlx::query_as::<_, (String, String)>(
        "SELECT rd.dataset_id, v.dsv FROM data.release_datasets rd
         JOIN data.dataset_versions v ON v.id = rd.version_id
         WHERE rd.data_version = $1",
    )
    .bind(release)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect())
}

/// Whether `s` looks like a release id (`YYYYMMDD.N`).
#[must_use]
pub fn is_release_id(s: &str) -> bool {
    let Some((d, n)) = s.split_once('.') else {
        return false;
    };
    d.len() == 8
        && d.bytes().all(|b| b.is_ascii_digit())
        && !n.is_empty()
        && n.len() <= 9
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// The changelog of `data_version` (default: the current release).
pub async fn release_changelog(
    pool: &PgPool,
    cat: &Catalog,
    data_version: Option<&str>,
) -> CoreResult<ReleaseChangelog> {
    let wanted = data_version.map(str::trim).filter(|s| !s.is_empty());
    if let Some(v) = wanted
        && !is_release_id(v)
    {
        return Err(CoreError::coded(
            ProblemCode::InvalidParameter,
            format!("{v:?} is not a release id"),
        )
        .with_item(ProblemItem::new(
            "data_version",
            "a release id YYYYMMDD.N, e.g. 20261205.1",
        )));
    }
    let rel: ReleaseRow = sqlx::query_as(
        "SELECT r.data_version, r.created_at, r.notes,
                (SELECT p.data_version FROM data.releases p WHERE p.seq < r.seq
                 ORDER BY p.seq DESC LIMIT 1) AS previous,
                (SELECT c.data_version FROM data.current_release c) = r.data_version AS is_current
         FROM data.releases r
         WHERE r.data_version = coalesce($1, (SELECT data_version FROM data.current_release))",
    )
    .bind(wanted)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| match wanted {
        Some(v) => CoreError::coded(ProblemCode::UnknownRelease, format!("No release \"{v}\"")),
        None => CoreError::coded(ProblemCode::NotFound, "No release has been published yet"),
    })?;

    let cur: BTreeMap<String, String> = versions(pool, &rel.data_version)
        .await?
        .into_iter()
        .filter(|(id, _)| listed(cat, id))
        .collect();
    let prev: BTreeMap<String, String> = match &rel.previous {
        Some(p) => versions(pool, p)
            .await?
            .into_iter()
            .filter(|(id, _)| listed(cat, id) || cur.contains_key(id))
            .collect(),
        None => BTreeMap::new(),
    };
    let logs: BTreeMap<String, LogRow> = sqlx::query_as::<_, LogRow>(
        "SELECT dataset_id, rows_added, rows_removed, rows_changed, summary
         FROM data.changelog WHERE data_version = $1",
    )
    .bind(&rel.data_version)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.dataset_id.clone(), r))
    .collect();
    let title = |id: &str| cat.datasets.get(id).map(|d| d.title.clone());

    let mut out = ReleaseChangelog {
        changelog_md: format!("/dl/releases/{}/CHANGELOG.md", rel.data_version),
        data_version: rel.data_version,
        created_at: rel.created_at,
        notes: rel.notes,
        previous_data_version: rel.previous,
        is_current: rel.is_current.unwrap_or(false),
        added: Vec::new(),
        changed: Vec::new(),
        removed: Vec::new(),
        unchanged: 0,
    };
    for (id, dsv) in &cur {
        match prev.get(id) {
            None => out.added.push(ChangelogEntry {
                dataset: id.clone(),
                title: title(id),
                dsv: dsv.clone(),
            }),
            Some(p) if p != dsv => {
                let log = logs.get(id);
                out.changed.push(ChangelogChange {
                    dataset: id.clone(),
                    title: title(id),
                    from_dsv: p.clone(),
                    to_dsv: dsv.clone(),
                    rows_added: log.map(|l| l.rows_added),
                    rows_removed: log.map(|l| l.rows_removed),
                    rows_changed: log.map(|l| l.rows_changed),
                    summary: log.map(|l| l.summary.clone()),
                });
            }
            Some(_) => out.unchanged += 1,
        }
    }
    for (id, dsv) in &prev {
        if !cur.contains_key(id) {
            out.removed.push(ChangelogEntry {
                dataset: id.clone(),
                title: title(id),
                dsv: dsv.clone(),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_ids() {
        assert!(is_release_id("20261205.1"));
        assert!(is_release_id("20261205.12"));
        for bad in [
            "20261205",
            "2026120.1",
            "20261205.",
            "x0261205.1",
            "20261205.1a",
        ] {
            assert!(!is_release_id(bad), "{bad}");
        }
    }

    #[test]
    fn internal_datasets_are_not_listed() {
        use crate::catalog::{DatasetInfo, LicenceInfo, SourceInfo};
        let mut cat = Catalog::default();
        for (lic, red) in [("open", "bulk"), ("secret", "internal")] {
            cat.licences.insert(
                lic.into(),
                LicenceInfo {
                    id: lic.into(),
                    status: "open".into(),
                    url: None,
                    spdx: None,
                    redistribution: red.into(),
                },
            );
            cat.sources.insert(
                lic.into(),
                SourceInfo {
                    id: lic.into(),
                    publisher: "P".into(),
                    title: "T".into(),
                    homepage: String::new(),
                    licence_id: lic.into(),
                    attribution: "P".into(),
                    cadence: "annual".into(),
                    access_method: "file".into(),
                    themes: Vec::new(),
                    status: "active".into(),
                },
            );
            cat.datasets.insert(
                lic.into(),
                DatasetInfo {
                    id: lic.into(),
                    key: 1,
                    kind: "indicators".into(),
                    title: lic.into(),
                    description: String::new(),
                    method: String::new(),
                    limits: Vec::new(),
                    publication_class: "A".into(),
                    time_from: None,
                    time_to: None,
                    source_ids: vec![lic.into()],
                    indicator_ids: Vec::new(),
                    current: None,
                },
            );
        }
        assert!(listed(&cat, "open"));
        assert!(!listed(&cat, "secret"));
        assert!(!listed(&cat, "missing"));
    }
}

//! Release pinning for the data reads (06 §2.2 "Versioned URLs"): which
//! dataset version every dataset is read at — the current release, or a past
//! release (`/v2/r/{data_version}/…`) — and `as_of` resolution.
//!
//! Reads at a version use the range-versioned rows of 05 §2:
//! `vfrom <= seq AND vto >= seq`. For the current release that is the same
//! set as `vto = open` (a row is only closed when a later version is
//! released), so one predicate serves both.

use std::collections::HashMap;

use chrono::NaiveDate;
use sqlx::PgPool;

use crate::catalog::Catalog;
use crate::envelope::DatasetVersionRef;
use crate::error::{CoreError, CoreResult};
use crate::frame::release_versions;
use crate::problem::{ProblemCode, ProblemItem};

/// One dataset's version under a pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedDataset {
    pub seq: i32,
    pub dsv: String,
    pub vintage: Option<String>,
    /// The dataset's current version (the partial `vto = open` indexes apply).
    pub current: bool,
}

/// The dataset versions a read uses.
#[derive(Debug, Clone, Default)]
pub struct Versions {
    /// `None` = the current release.
    pub release: Option<String>,
    /// The release id the response reports.
    pub data_version: Option<String>,
    by_dataset: HashMap<String, PinnedDataset>,
}

impl Versions {
    /// The current release of the catalogue snapshot.
    #[must_use]
    pub fn current(cat: &Catalog) -> Self {
        let by_dataset = cat
            .datasets
            .iter()
            .filter_map(|(id, d)| {
                d.current.as_ref().map(|c| {
                    (
                        id.clone(),
                        PinnedDataset {
                            seq: c.seq,
                            dsv: c.dsv.clone(),
                            vintage: c.vintage.clone(),
                            current: true,
                        },
                    )
                })
            })
            .collect();
        Self {
            release: None,
            data_version: cat.data_version.clone(),
            by_dataset,
        }
    }

    /// A past (or the current) release by id; 404 `unknown_release` when
    /// there is no such release.
    pub async fn release(pool: &PgPool, cat: &Catalog, data_version: &str) -> CoreResult<Self> {
        check_data_version(data_version)?;
        let rows = release_versions(pool, data_version).await?.ok_or_else(|| {
            CoreError::coded(
                ProblemCode::UnknownRelease,
                format!("No release \"{data_version}\"; see /v2/releases."),
            )
        })?;
        let by_dataset = rows
            .into_iter()
            .map(|r| {
                let current = cat
                    .datasets
                    .get(&r.dataset_id)
                    .and_then(|d| d.current.as_ref())
                    .is_some_and(|c| c.seq == r.seq);
                (
                    r.dataset_id,
                    PinnedDataset {
                        seq: r.seq,
                        dsv: r.dsv,
                        vintage: r.vintage,
                        current,
                    },
                )
            })
            .collect();
        Ok(Self {
            release: Some(data_version.to_owned()),
            data_version: Some(data_version.to_owned()),
            by_dataset,
        })
    }

    /// The current release, or the release named by `release`.
    pub async fn resolve(pool: &PgPool, cat: &Catalog, release: Option<&str>) -> CoreResult<Self> {
        match release {
            None => Ok(Self::current(cat)),
            Some(dv) => Self::release(pool, cat, dv).await,
        }
    }

    #[must_use]
    pub fn is_pinned(&self) -> bool {
        self.release.is_some()
    }

    #[must_use]
    pub fn get(&self, dataset_id: &str) -> Option<&PinnedDataset> {
        self.by_dataset.get(dataset_id)
    }

    /// `(seq, current?)` of a dataset (the closure shape of
    /// [`crate::frame::source_at_level`]).
    #[must_use]
    pub fn seq_of(&self, dataset_id: &str) -> Option<(i32, bool)> {
        self.get(dataset_id).map(|v| (v.seq, v.current))
    }

    /// The `meta.dataset_versions` entries of the datasets read.
    #[must_use]
    pub fn refs<'a>(&self, datasets: impl IntoIterator<Item = &'a str>) -> Vec<DatasetVersionRef> {
        let mut ids: Vec<&str> = datasets.into_iter().collect();
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .filter_map(|d| {
                self.get(d).map(|v| DatasetVersionRef {
                    dataset: d.to_owned(),
                    dsv: v.dsv.clone(),
                    vintage: v.vintage.clone(),
                })
            })
            .collect()
    }
}

/// `YYYYMMDD.N`, else 400 `invalid_parameter` naming `data_version`.
pub fn check_data_version(dv: &str) -> CoreResult<()> {
    let valid = dv.split_once('.').is_some_and(|(d, n)| {
        d.len() == 8
            && d.bytes().all(|b| b.is_ascii_digit())
            && !n.is_empty()
            && n.len() <= 6
            && n.bytes().all(|b| b.is_ascii_digit())
    });
    if valid {
        Ok(())
    } else {
        Err(CoreError::coded(
            ProblemCode::InvalidParameter,
            format!("`data_version={dv}`: expected a release id YYYYMMDD.N."),
        )
        .with_item(ProblemItem::new("data_version", "expected YYYYMMDD.N")))
    }
}

/// Parses `as_of` (`YYYY-MM-DD`).
pub fn parse_as_of(s: &str) -> CoreResult<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| {
        CoreError::coded(
            ProblemCode::InvalidParameter,
            format!("`as_of={s}`: expected a date YYYY-MM-DD."),
        )
        .with_item(ProblemItem::new("as_of", "expected YYYY-MM-DD"))
    })
}

/// The last release on or before `date` (by the release id's date, the
/// latest of that day); 404 `unknown_release` when none is that old.
pub async fn release_as_of(pool: &PgPool, date: NaiveDate) -> CoreResult<String> {
    let day = date.format("%Y%m%d").to_string();
    let dv: Option<String> = sqlx::query_scalar(
        "SELECT data_version FROM data.releases
         WHERE substring(data_version, 1, 8) <= $1
         ORDER BY substring(data_version, 1, 8) DESC, split_part(data_version, '.', 2)::int DESC
         LIMIT 1",
    )
    .bind(&day)
    .fetch_optional(pool)
    .await?;
    dv.ok_or_else(|| {
        CoreError::coded(
            ProblemCode::UnknownRelease,
            format!("No release on or before {date}; see /v2/releases."),
        )
        .with_item(ProblemItem::new("as_of", "earlier than the first release"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_versions_are_checked() {
        assert!(check_data_version("20261204.1").is_ok());
        assert!(check_data_version("20261204.12").is_ok());
        for bad in [
            "2026120.1",
            "20261204",
            "20261204.",
            "x0261204.1",
            "20261204.1a",
        ] {
            assert!(check_data_version(bad).is_err(), "{bad}");
        }
        assert!(parse_as_of("2026-12-01").is_ok());
        assert!(parse_as_of("2026-13-01").is_err());
        assert!(parse_as_of("20261201").is_err());
    }
}

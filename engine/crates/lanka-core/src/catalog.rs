//! In-memory snapshot of the catalog and the current release.
//!
//! The catalog is small (hundreds of rows), read on every request and only
//! changes on registry sync or release publish, so transports hold one
//! immutable snapshot behind an `Arc` and swap it on `NOTIFY lanka_release`.
//! It also carries the surrogate-key maps (dataset, indicator, dims set) and
//! the country profile, so queries bind integers and render codes without a
//! database round trip.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::envelope::{DatasetVersionRef, LicenceRef, Link, Meta, SourceRef};
use crate::error::{CoreError, CoreResult};
use crate::period::Freq;
use crate::profile::Profile;

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct LicenceInfo {
    pub id: String,
    pub status: String,
    pub url: Option<String>,
    pub spdx: Option<String>,
    /// bulk | api | link | internal
    pub redistribution: String,
}

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct SourceInfo {
    pub id: String,
    pub publisher: String,
    pub title: String,
    pub homepage: String,
    pub licence_id: String,
    /// The attribution this source asks for (its registry `licence.attribution`),
    /// else its publisher. Attribution is per source, never per licence.
    pub attribution: String,
    pub cadence: String,
    pub access_method: String,
    pub themes: Vec<String>,
    pub status: String,
}

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct IndicatorInfo {
    pub id: String,
    #[serde(skip)]
    pub key: i32,
    pub dataset_id: String,
    pub label: String,
    /// UCUM code (ISO 4217 for money), `catalog.units_of_measure`.
    pub unit: Option<String>,
    pub unit_label: Option<String>,
    /// Power of ten applied to values (SDMX `UNIT_MULT`).
    pub unit_mult: i16,
    pub dims: Vec<String>,
    pub geo_levels: Vec<String>,
    pub period_type: String,
    /// SDMX frequency code (A, F, H, S, Q, M, W, D, P).
    pub freq: String,
    pub measure_type: String,
    pub aggregation: String,
    /// official | third_party | derived | estimated
    pub class: String,
    /// The indicator this roll-up completes at levels its source does not
    /// print (04 §8.1, migration 0013).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completes: Option<String>,
    /// Terrain, static hazard maps, climate normals: the period is when the
    /// data was made, not a state that changes (migration 0014). Analyses
    /// never block on its period gap.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub time_invariant: bool,
}

impl IndicatorInfo {
    /// The indicator's frequency.
    pub fn frequency(&self) -> CoreResult<Freq> {
        self.freq
            .chars()
            .next()
            .and_then(Freq::from_char)
            .ok_or_else(|| {
                CoreError::bad_request(format!("indicator {} has no frequency", self.id))
            })
    }
}

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct CurrentVersion {
    #[serde(skip)]
    pub version_id: i64,
    /// Dataset-local sequence number of the version (`vfrom`/`vto` range unit).
    pub seq: i32,
    pub dsv: String,
    pub vintage: Option<String>,
    pub row_count: i64,
    pub published_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow)]
struct DatasetRow {
    id: String,
    key: i32,
    kind: String,
    title: String,
    description: String,
    method: String,
    limits: Vec<String>,
    publication_class: String,
    time_from: Option<String>,
    time_to: Option<String>,
    withdrawn_at: Option<DateTime<Utc>>,
    withdrawn_reason: Option<String>,
}

/// A dataset withdrawn with `lanka dataset withdraw` (migration 0032).
#[derive(Debug, Clone, Serialize)]
pub struct Withdrawal {
    pub at: DateTime<Utc>,
    pub reason: String,
}

impl Withdrawal {
    /// `dataset "<id>" was withdrawn on <date>: <reason>`, the text of every
    /// 410 Gone that names the dataset.
    #[must_use]
    pub fn message(&self, dataset: &str) -> String {
        format!(
            "dataset \"{dataset}\" was withdrawn on {}: {}",
            self.at.format("%Y-%m-%d"),
            self.reason
        )
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DatasetInfo {
    pub id: String,
    #[serde(skip)]
    pub key: i32,
    /// indicators | features | boundaries | grid | crosswalk | codelist
    pub kind: String,
    pub title: String,
    pub description: String,
    pub method: String,
    pub limits: Vec<String>,
    pub publication_class: String,
    pub time_from: Option<String>,
    pub time_to: Option<String>,
    pub source_ids: Vec<String>,
    pub indicator_ids: Vec<String>,
    pub current: Option<CurrentVersion>,
}

/// Interned dimension combinations (`catalog.dim_sets`).
#[derive(Debug, Clone, Default)]
pub struct DimSets {
    by_key: HashMap<i32, String>,
    by_text: HashMap<String, i32>,
    /// `(dim, lower-cased code)` → the code as stored. Codes are unique per
    /// codelist ignoring case (checked: no two differ by case only).
    codes: HashMap<(String, String), String>,
}

impl DimSets {
    /// From `(key, canonical text)` rows of `catalog.dim_sets`.
    pub fn from_rows(rows: impl IntoIterator<Item = (i32, String)>) -> Self {
        let mut s = Self::default();
        for (k, text) in rows {
            for (d, c) in text.split(';').filter_map(|p| p.split_once('=')) {
                s.codes
                    .entry((d.to_owned(), c.to_ascii_lowercase()))
                    .or_insert_with(|| c.to_owned());
            }
            s.by_text.insert(text.clone(), k);
            s.by_key.insert(k, text);
        }
        s
    }

    /// Every stored code of dimension `dim`, sorted.
    #[must_use]
    pub fn codes_of(&self, dim: &str) -> Vec<&str> {
        let mut v: Vec<&str> = self
            .codes
            .iter()
            .filter(|((d, _), _)| d == dim)
            .map(|(_, c)| c.as_str())
            .collect();
        v.sort_unstable();
        v
    }

    /// `dims` with every code in its stored spelling (codes no observation
    /// carries are kept as given).
    #[must_use]
    pub fn canonicalise(&self, dims: &crate::dims::Dims) -> crate::dims::Dims {
        crate::dims::Dims::from_pairs(dims.iter().map(|(k, v)| {
            (
                k.to_owned(),
                self.canonical_code(k, v).unwrap_or(v).to_owned(),
            )
        }))
        .unwrap_or_else(|_| dims.clone())
    }

    /// The stored spelling of `code` for dimension `dim`, matched without
    /// regard to case (`RP100` → `rp100`, `sp.pop.totl` → `SP.POP.TOTL`);
    /// `None` when no observation carries it.
    #[must_use]
    pub fn canonical_code(&self, dim: &str, code: &str) -> Option<&str> {
        self.codes
            .get(&(dim.to_owned(), code.to_ascii_lowercase()))
            .map(String::as_str)
    }

    #[must_use]
    pub fn text(&self, key: i32) -> Option<&str> {
        self.by_key.get(&key).map(String::as_str)
    }

    #[must_use]
    pub fn key(&self, canonical: &str) -> Option<i32> {
        self.by_text.get(canonical).copied()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }
}

/// One series of an indicator: a dimension combination with released values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesInfo {
    pub dims_key: i32,
    /// Areas it is held for.
    pub areas: i64,
    /// The area to read it at: the country when it is held for it, else one
    /// of its areas.
    pub geo: String,
    /// Start of the newest period held at any area.
    pub last: NaiveDate,
}

/// Every released series, and what its dimension codes are called.
#[derive(Debug, Clone, Default)]
pub struct SeriesIndex {
    /// Indicator id → its series, by dims key.
    pub of: HashMap<String, Vec<SeriesInfo>>,
    /// Codelist id → code → its name in English.
    pub codes: HashMap<String, HashMap<String, String>>,
    /// Indicator id → dimension → codelist id.
    pub lists: HashMap<String, HashMap<String, String>>,
}

impl SeriesIndex {
    /// What `code` of dimension `dim` is called (`PCPIPCH` → `Inflation,
    /// average consumer prices (percent change)`).
    #[must_use]
    pub fn label(&self, indicator: &str, dim: &str, code: &str) -> Option<&str> {
        let list = self.lists.get(indicator)?.get(dim)?;
        self.codes.get(list)?.get(code).map(String::as_str)
    }
}

/// Immutable snapshot; cheap to share, rebuilt on change.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub data_version: Option<String>,
    pub datasets: HashMap<String, DatasetInfo>,
    pub indicators: HashMap<String, IndicatorInfo>,
    pub sources: HashMap<String, SourceInfo>,
    pub licences: HashMap<String, LicenceInfo>,
    /// Datasets in stable (id) order, for listings.
    pub dataset_order: Vec<String>,
    pub dataset_by_key: HashMap<i32, String>,
    pub indicator_by_key: HashMap<i32, String>,
    /// Indicator id → the roll-ups that complete it (`completes`), sorted.
    pub completed_by: HashMap<String, Vec<String>>,
    pub dims: DimSets,
    pub series: SeriesIndex,
    /// `(code, English name)` of the districts, to tell a place from a thing.
    pub districts: Vec<(String, String)>,
    /// The synced country profile (`catalog.profile`); `None` before the first sync.
    pub profile: Option<Arc<Profile>>,
    /// Reference boundary set of the admin scheme.
    pub reference_set: Option<String>,
    /// Withdrawn datasets (id → when and why). They and their indicators are
    /// in none of the maps above: never listed, never served; a direct
    /// request answers 410 Gone ([`Catalog::check_dataset`]).
    pub withdrawn: HashMap<String, Withdrawal>,
    /// Indicator id → its withdrawn dataset.
    pub withdrawn_indicators: HashMap<String, String>,
}

#[derive(Debug, Clone, FromRow)]
struct CurrentVersionRow {
    dataset_id: String,
    version_id: i64,
    seq: i32,
    dsv: String,
    vintage: Option<String>,
    row_count: i64,
    published_at: Option<DateTime<Utc>>,
}

impl Catalog {
    /// Loads the catalog and current release in one short read transaction
    /// (REPEATABLE READ so the snapshot is consistent).
    pub async fn load(pool: &PgPool) -> CoreResult<Self> {
        let mut tx = pool.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;

        let profile: Option<(serde_json::Value, Vec<u8>)> =
            sqlx::query_as("SELECT spec, spec_sha256 FROM catalog.profile")
                .fetch_optional(&mut *tx)
                .await?;
        let profile = profile
            .map(|(spec, sha)| {
                let sha: [u8; 32] = sha.try_into().unwrap_or([0; 32]);
                Profile::from_json(spec, sha).map(Arc::new)
            })
            .transpose()
            .map_err(|e| CoreError::bad_request(format!("catalog.profile: {e}")))?;
        let reference_set: Option<String> = match &profile {
            Some(p) => {
                sqlx::query_scalar(
                    "SELECT id FROM geo.boundary_sets WHERE is_reference AND scheme_id = $1",
                )
                .bind(p.admin_scheme())
                .fetch_optional(&mut *tx)
                .await?
            }
            None => None,
        };
        let licences: Vec<LicenceInfo> = sqlx::query_as(
            "SELECT id, status::text AS status, url, spdx, redistribution FROM catalog.licences",
        )
        .fetch_all(&mut *tx)
        .await?;
        let sources: Vec<SourceInfo> = sqlx::query_as(
            "SELECT id, publisher, title, homepage, licence_id,
                    coalesce(nullif(btrim(spec #>> '{licence,attribution}'), ''), publisher) AS attribution,
                    cadence, access_method, themes, status
             FROM catalog.sources",
        )
        .fetch_all(&mut *tx)
        .await?;
        let rows: Vec<DatasetRow> = sqlx::query_as(
            "SELECT id, key, kind, title, description, method, limits,
                    publication_class::text AS publication_class, time_from, time_to,
                    withdrawn_at, withdrawn_reason
             FROM catalog.datasets ORDER BY id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let links: Vec<(String, String)> = sqlx::query_as(
            "SELECT dataset_id, source_id FROM catalog.dataset_sources ORDER BY 1, 2",
        )
        .fetch_all(&mut *tx)
        .await?;
        let indicators: Vec<IndicatorInfo> = sqlx::query_as(
            "SELECT i.id, i.key, i.dataset_id, i.label, i.unit_code AS unit, u.label_en AS unit_label,
                    i.unit_mult, i.dims, i.geo_levels, i.period_type, i.freq::text AS freq,
                    i.measure_type, i.aggregation, i.class, i.completes, i.time_invariant
             FROM catalog.indicators i LEFT JOIN catalog.units_of_measure u ON u.code = i.unit_code
             ORDER BY i.dataset_id, i.sort, i.id",
        )
        .fetch_all(&mut *tx)
        .await?;
        let dims: Vec<(i32, String)> = sqlx::query_as("SELECT key, dims FROM catalog.dim_sets")
            .fetch_all(&mut *tx)
            .await?;
        let data_version: Option<String> =
            sqlx::query_scalar("SELECT data_version FROM data.current_release")
                .fetch_optional(&mut *tx)
                .await?;
        let current: Vec<CurrentVersionRow> = sqlx::query_as(
            "SELECT dataset_id, version_id, seq, dsv, vintage, row_count, published_at
             FROM data.current_versions",
        )
        .fetch_all(&mut *tx)
        .await?;
        // A replaced definition can keep its id for old references without
        // having observations in this release. Check once per catalog snapshot,
        // with a single indexed probe per indicator, never per HTTP request.
        let empty: Vec<i32> = sqlx::query_scalar(
            "SELECT i.key FROM catalog.indicators i
             JOIN catalog.datasets d ON d.id = i.dataset_id
             JOIN data.current_versions cv ON cv.dataset_id = i.dataset_id
             WHERE d.kind = 'indicators' AND (
                SELECT 1 FROM data.observations o
                WHERE o.dataset_key = d.key AND o.indicator_key = i.key
                  AND o.vto = 2147483647 AND o.vfrom <= cv.seq LIMIT 1
             ) IS NULL",
        )
        .fetch_all(&mut *tx)
        .await?;
        let empty: BTreeSet<_> = empty.into_iter().collect();
        let codes: Vec<(String, String, String)> =
            sqlx::query_as("SELECT codelist_id, code, label_en FROM catalog.codes")
                .fetch_all(&mut *tx)
                .await?;
        let lists: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT i.id, d->>'id', d->>'codelist'
             FROM catalog.indicators i CROSS JOIN LATERAL jsonb_array_elements(i.dim_defs) d
             WHERE d->>'id' IS NOT NULL AND d->>'codelist' IS NOT NULL",
        )
        .fetch_all(&mut *tx)
        .await?;
        let districts: Vec<(String, String)> =
            sqlx::query_as("SELECT code, name_en FROM geo.units WHERE level = 2 ORDER BY code")
                .fetch_all(&mut *tx)
                .await?;
        // one scan of the projection per snapshot (0.3 s on 2.4 million rows), never per request
        let root = profile.as_ref().map(|p| p.admin.root().to_owned());
        let held: Vec<(i32, i32, i64, String, NaiveDate)> = sqlx::query_as(
            "WITH root AS (SELECT key FROM geo.units WHERE code = $1)
             SELECT s.indicator_key, s.dims_key, s.areas, u.code, s.last
             FROM (
                SELECT indicator_key, dims_key, count(*) AS areas, max(time_start) AS last,
                       CASE WHEN bool_or(geo_key = (SELECT key FROM root)) THEN (SELECT key FROM root)
                            ELSE min(geo_key) END AS geo_key
                FROM serve.area_latest GROUP BY indicator_key, dims_key
             ) s JOIN geo.units u ON u.key = s.geo_key
             ORDER BY s.indicator_key, s.dims_key",
        )
        .bind(root)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;

        let mut current: HashMap<String, CurrentVersionRow> = current
            .into_iter()
            .map(|r| (r.dataset_id.clone(), r))
            .collect();
        let mut source_ids: HashMap<String, Vec<String>> = HashMap::new();
        for (d, s) in links {
            source_ids.entry(d).or_default().push(s);
        }
        let mut indicator_ids: HashMap<String, Vec<String>> = HashMap::new();
        for i in indicators.iter().filter(|i| !empty.contains(&i.key)) {
            indicator_ids
                .entry(i.dataset_id.clone())
                .or_default()
                .push(i.id.clone());
        }

        let mut withdrawn: HashMap<String, Withdrawal> = HashMap::new();
        let rows: Vec<DatasetRow> = rows
            .into_iter()
            .filter_map(|mut r| match r.withdrawn_at {
                Some(at) => {
                    let reason = r.withdrawn_reason.take().unwrap_or_default();
                    withdrawn.insert(r.id, Withdrawal { at, reason });
                    None
                }
                None => Some(r),
            })
            .collect();
        let (indicators, gone): (Vec<IndicatorInfo>, Vec<IndicatorInfo>) = indicators
            .into_iter()
            .partition(|i| !withdrawn.contains_key(&i.dataset_id));
        let withdrawn_indicators = gone.into_iter().map(|i| (i.id, i.dataset_id)).collect();
        let dataset_order = rows.iter().map(|r| r.id.clone()).collect();
        let dataset_by_key = rows.iter().map(|r| (r.key, r.id.clone())).collect();
        let datasets = rows
            .into_iter()
            .map(|r| {
                let cur = current.remove(&r.id).map(|c| CurrentVersion {
                    version_id: c.version_id,
                    seq: c.seq,
                    dsv: c.dsv,
                    vintage: c.vintage,
                    row_count: c.row_count,
                    published_at: c.published_at,
                });
                let info = DatasetInfo {
                    source_ids: source_ids.remove(&r.id).unwrap_or_default(),
                    indicator_ids: indicator_ids.remove(&r.id).unwrap_or_default(),
                    current: cur,
                    key: r.key,
                    kind: r.kind,
                    id: r.id,
                    title: r.title,
                    description: r.description,
                    method: r.method,
                    limits: r.limits,
                    publication_class: r.publication_class,
                    time_from: r.time_from,
                    time_to: r.time_to,
                };
                (info.id.clone(), info)
            })
            .collect();

        let indicator_by_key: HashMap<i32, String> =
            indicators.iter().map(|i| (i.key, i.id.clone())).collect();
        let mut series = SeriesIndex::default();
        for (list, code, label) in codes {
            series.codes.entry(list).or_default().insert(code, label);
        }
        for (indicator, dim, list) in lists {
            series.lists.entry(indicator).or_default().insert(dim, list);
        }
        for (key, dims_key, areas, geo, last) in held {
            if let Some(id) = indicator_by_key.get(&key) {
                series.of.entry(id.clone()).or_default().push(SeriesInfo {
                    dims_key,
                    areas,
                    geo,
                    last,
                });
            }
        }
        let mut completed_by: HashMap<String, Vec<String>> = HashMap::new();
        for i in &indicators {
            if let Some(t) = &i.completes {
                completed_by
                    .entry(t.clone())
                    .or_default()
                    .push(i.id.clone());
            }
        }
        for v in completed_by.values_mut() {
            v.sort();
        }
        let dims = DimSets::from_rows(dims);
        Ok(Self {
            data_version,
            datasets,
            indicators: indicators.into_iter().map(|i| (i.id.clone(), i)).collect(),
            sources: sources.into_iter().map(|s| (s.id.clone(), s)).collect(),
            licences: licences.into_iter().map(|l| (l.id.clone(), l)).collect(),
            dataset_order,
            dataset_by_key,
            indicator_by_key,
            completed_by,
            dims,
            series,
            districts,
            profile,
            reference_set,
            withdrawn,
            withdrawn_indicators,
        })
    }

    /// `Err(Gone)` when dataset `id` was withdrawn.
    pub fn check_dataset(&self, id: &str) -> CoreResult<()> {
        match self.withdrawn.get(id) {
            Some(w) => Err(CoreError::gone(w.message(id))),
            None => Ok(()),
        }
    }

    /// `Err(Gone)` when indicator `id` belongs to a withdrawn dataset.
    pub fn check_indicator(&self, id: &str) -> CoreResult<()> {
        match self.withdrawn_indicators.get(id) {
            Some(d) => self.check_dataset(d).map_err(|e| match e {
                CoreError::Gone(m) => CoreError::gone(format!("indicator \"{id}\": {m}")),
                e => e,
            }),
            None => Ok(()),
        }
    }

    /// The country profile; requests needing codes fail cleanly before the
    /// first `lanka registry sync`.
    pub fn profile(&self) -> CoreResult<&Profile> {
        self.profile
            .as_deref()
            .ok_or_else(|| CoreError::not_found("country profile (run `lanka registry sync`)"))
    }

    /// The dataset whose boundaries every area response cites.
    #[must_use]
    pub fn boundary_dataset(&self) -> Option<&str> {
        self.profile.as_deref().map(Profile::boundary_dataset)
    }

    /// `(dataset_key, current seq)` of every dataset in the current release.
    #[must_use]
    pub fn current_seqs(&self) -> Vec<(i32, i32)> {
        let mut v: Vec<(i32, i32)> = self
            .datasets
            .values()
            .filter_map(|d| d.current.as_ref().map(|c| (d.key, c.seq)))
            .collect();
        v.sort_unstable();
        v
    }

    /// Builds response meta (versions, sources, licences) for the datasets touched.
    pub fn meta_for<'a>(
        &self,
        dataset_ids: impl IntoIterator<Item = &'a str>,
        next: Vec<Link>,
    ) -> Meta {
        let mut meta = Meta::bare(self.data_version.clone());
        let ds: BTreeSet<&str> = dataset_ids.into_iter().collect();
        let mut src: BTreeSet<&str> = BTreeSet::new();
        for id in &ds {
            if let Some(d) = self.datasets.get(*id) {
                if let Some(c) = &d.current {
                    meta.dataset_versions.push(DatasetVersionRef {
                        dataset: d.id.clone(),
                        dsv: c.dsv.clone(),
                        vintage: c.vintage.clone(),
                    });
                }
                src.extend(d.source_ids.iter().map(String::as_str));
            }
        }
        // licence id → the attributions of the sources (in this response) under it
        let mut lic: std::collections::BTreeMap<&str, BTreeSet<&str>> =
            std::collections::BTreeMap::new();
        for id in src {
            if let Some(s) = self.sources.get(id) {
                meta.sources.push(SourceRef {
                    id: s.id.clone(),
                    publisher: s.publisher.clone(),
                    title: s.title.clone(),
                    url: s.homepage.clone(),
                    licence: s.licence_id.clone(),
                    attribution: s.attribution.clone(),
                });
                lic.entry(s.licence_id.as_str())
                    .or_default()
                    .insert(s.attribution.as_str());
            }
        }
        for (id, texts) in lic {
            if let Some(l) = self.licences.get(id) {
                meta.licences.push(LicenceRef {
                    id: l.id.clone(),
                    status: l.status.clone(),
                    url: l.url.clone(),
                    attribution: Some(texts.into_iter().collect::<Vec<_>>().join("; ")),
                });
            }
        }
        meta.next = next;
        meta
    }
}

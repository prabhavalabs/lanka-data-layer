//! The catalogue as collections (ADR 0030): the dataset and indicator
//! filters, themes, attribution lines, citations and indicator definitions.
//!
//! Pure reads of the [`Catalog`] snapshot (plus one coverage query), shared by
//! REST (`/v2/datasets`, `/v2/indicators`, `/v2/themes`, the dataset card),
//! MCP (`search_catalog`, `describe_indicator`) and the CLI, so the filters
//! mean the same thing on every surface.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::catalog::{Catalog, CurrentVersion, DatasetInfo, IndicatorInfo};
use crate::error::{CoreError, CoreResult, ProblemCode, ProblemItem};
use crate::period::{Freq, Period};

/// Publication classes of a dataset (02 §7).
pub const PUBLICATION_CLASSES: &[&str] = &["A", "B", "C"];
/// Licence statuses (`catalog.licence_status`).
pub const LICENCE_STATUSES: &[&str] = &["open", "attribution", "permission_unclear", "restricted"];
/// Indicator classes.
pub const INDICATOR_CLASSES: &[&str] = &["official", "third_party", "derived", "estimated"];
/// Dataset kinds.
pub const DATASET_KINDS: &[&str] = &[
    "indicators",
    "features",
    "boundaries",
    "grid",
    "crosswalk",
    "codelist",
];
/// Sort keys of `/v2/datasets` (a leading `-` sorts descending).
pub const DATASET_SORT_KEYS: &[&str] = &["id", "title", "updated_at"];
/// Values of the `published` filter.
pub const PUBLISHED_VALUES: &[&str] = &["true", "false", "all"];
/// Admin levels accepted by the `level` filters.
pub const LEVELS: &[&str] = &["0", "1", "2", "3", "4"];
/// Members of a [`CatalogEntry`] (`fields=` of `/v2/datasets`).
pub const DATASET_FIELDS: &[&str] = &[
    "id",
    "title",
    "description",
    "kind",
    "publication_class",
    "themes",
    "levels",
    "licences",
    "licence_statuses",
    "indicator_count",
    "published",
    "dsv",
    "vintage",
    "updated_at",
    "time_from",
    "time_to",
];

/// The EU DCAT-AP data themes with their English labels.
pub const THEMES: &[(&str, &str)] = &[
    ("AGRI", "Agriculture, fisheries, forestry and food"),
    ("ECON", "Economy and finance"),
    ("EDUC", "Education, culture and sport"),
    ("ENER", "Energy"),
    ("ENVI", "Environment"),
    ("GOVE", "Government and public sector"),
    ("HEAL", "Health"),
    ("INTR", "International issues"),
    ("JUST", "Justice, legal system and public safety"),
    ("OP_DATPRO", "Provisional data"),
    ("REGI", "Regions and cities"),
    ("SOCI", "Population and society"),
    ("TECH", "Science and technology"),
    ("TRAN", "Transport"),
];

// ───────────────────────────── parameter parsing ───────────────────────────

/// `invalid_parameter` for `param=given`, listing the valid values.
#[must_use]
pub fn invalid_value(param: &str, given: &str, valid: &[&str]) -> CoreError {
    CoreError::coded(
        ProblemCode::InvalidParameter,
        format!("`{param}={given}`: valid values are {}.", valid.join(", ")),
    )
    .with_item(ProblemItem::new(param, "not a valid value").suggest(given, valid.iter().copied()))
}

/// A trimmed, non-empty value.
fn given(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

/// One of `valid` (matched without regard to case; returned as listed).
pub fn parse_choice(param: &str, v: Option<&str>, valid: &[&str]) -> CoreResult<Option<String>> {
    let Some(v) = given(v) else {
        return Ok(None);
    };
    valid
        .iter()
        .find(|x| x.eq_ignore_ascii_case(v))
        .map(|x| Some((*x).to_owned()))
        .ok_or_else(|| invalid_value(param, v, valid))
}

/// An admin level: `0`–`4`, `national` or `adm0`–`adm4`.
pub fn parse_level(param: &str, v: Option<&str>) -> CoreResult<Option<i16>> {
    let Some(v) = given(v) else {
        return Ok(None);
    };
    let t = v.to_ascii_lowercase();
    let n = if t == "national" {
        Some(0)
    } else {
        t.trim_start_matches("adm").parse::<i16>().ok()
    };
    n.filter(|l| (0..=4).contains(l))
        .map(Some)
        .ok_or_else(|| invalid_value(param, v, LEVELS))
}

/// The registry word of an admin level (`national`, `adm1` …).
#[must_use]
pub fn level_word(level: i16) -> String {
    if level == 0 {
        "national".to_owned()
    } else {
        format!("adm{level}")
    }
}

/// The admin level of a registry word (`national` → 0, `adm2` → 2).
#[must_use]
pub fn level_of(word: &str) -> Option<i16> {
    if word == "national" {
        Some(0)
    } else {
        word.strip_prefix("adm").and_then(|n| n.parse().ok())
    }
}

/// Which datasets (or indicators of which datasets) a listing shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Published {
    /// Only datasets in the current release (`published=true`, the default).
    #[default]
    Only,
    /// Only registered datasets not in the current release (`published=false`).
    Unpublished,
    /// The whole registry (`published=all`).
    All,
}

impl Published {
    /// `true` (default) | `false` | `all`.
    pub fn parse(v: Option<&str>) -> CoreResult<Self> {
        match parse_choice("published", v, PUBLISHED_VALUES)?.as_deref() {
            None | Some("true") => Ok(Self::Only),
            Some("false") => Ok(Self::Unpublished),
            _ => Ok(Self::All),
        }
    }

    #[must_use]
    pub fn admits(self, current: Option<&CurrentVersion>) -> bool {
        match self {
            Self::Only => current.is_some(),
            Self::Unpublished => current.is_none(),
            Self::All => true,
        }
    }
}

/// A `YYYY-MM-DD` date.
pub fn parse_date(param: &str, v: Option<&str>) -> CoreResult<Option<NaiveDate>> {
    let Some(v) = given(v) else {
        return Ok(None);
    };
    NaiveDate::parse_from_str(v, "%Y-%m-%d")
        .map(Some)
        .map_err(|_| {
            CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`{param}={v}`: expected a date YYYY-MM-DD."),
            )
            .with_item(ProblemItem::new(param, "expected a date YYYY-MM-DD"))
        })
}

/// `sort=a,-b`: `(key, descending)` pairs, each key one of `valid`.
pub fn parse_sort(v: Option<&str>, valid: &[&str]) -> CoreResult<Vec<(String, bool)>> {
    let mut out: Vec<(String, bool)> = Vec::new();
    for raw in given(v).unwrap_or_default().split(',') {
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        let (key, desc) = raw
            .strip_prefix('-')
            .map_or((raw, false), |k| (k.trim(), true));
        let key = valid
            .iter()
            .find(|x| x.eq_ignore_ascii_case(key))
            .ok_or_else(|| invalid_value("sort", key, valid))?;
        if !out.iter().any(|(k, _)| k == key) {
            out.push(((*key).to_owned(), desc));
        }
    }
    Ok(out)
}

/// `fields=a,b`: the member names, each one of `valid` (`id` is always kept).
pub fn parse_fields(v: Option<&str>, valid: &[&str]) -> CoreResult<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for f in given(v).unwrap_or_default().split(',') {
        let f = f.trim();
        if f.is_empty() {
            continue;
        }
        let f = valid
            .iter()
            .find(|x| **x == f)
            .ok_or_else(|| invalid_value("fields", f, valid))?;
        if !out.iter().any(|x| x == f) {
            out.push((*f).to_owned());
        }
    }
    if !out.is_empty() && !out.iter().any(|f| f == "id") {
        out.insert(0, "id".to_owned());
    }
    Ok(out)
}

/// Keeps only `fields` of each item (all of them when `fields` is empty).
pub fn project<T: Serialize>(items: &[T], fields: &[String]) -> CoreResult<Vec<serde_json::Value>> {
    items
        .iter()
        .map(|i| {
            let mut v = serde_json::to_value(i)
                .map_err(|e| CoreError::bad_request(format!("serialising: {e}")))?;
            if !fields.is_empty()
                && let Some(o) = v.as_object_mut()
            {
                o.retain(|k, _| fields.iter().any(|f| f == k));
            }
            Ok(v)
        })
        .collect()
}

// ───────────────────────────── paging of snapshot lists ────────────────────

/// Position of a page of a list computed from the snapshot: the last key
/// returned and its index, so a page follows on even when the snapshot was
/// swapped between two requests (the key is found again; the index is the
/// fallback when it disappeared).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListPosition {
    pub after: String,
    pub index: usize,
}

/// The page of `items` after `pos`, and the position of the next page when
/// more remain.
pub fn page_window<T>(
    mut items: Vec<T>,
    key: impl Fn(&T) -> &str,
    pos: Option<&ListPosition>,
    limit: usize,
) -> (Vec<T>, Option<ListPosition>) {
    let start = pos.map_or(0, |p| {
        items
            .iter()
            .position(|i| key(i) == p.after)
            .map_or(p.index.min(items.len()), |i| i + 1)
    });
    let rest = items.split_off(start.min(items.len()));
    let more = rest.len() > limit;
    let page: Vec<T> = rest.into_iter().take(limit).collect();
    let next = page.last().filter(|_| more).map(|l| ListPosition {
        after: key(l).to_owned(),
        index: start + page.len(),
    });
    (page, next)
}

// ───────────────────────────── datasets ────────────────────────────────────

/// One dataset of the catalogue (an item of `/v2/datasets`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CatalogEntry {
    #[schema(example = "dcs-census-2024-population")]
    pub id: String,
    pub title: String,
    pub description: String,
    /// indicators | features | boundaries | grid | crosswalk | codelist
    pub kind: String,
    /// A | B | C
    pub publication_class: String,
    /// EU DCAT theme codes of the dataset's sources.
    pub themes: Vec<String>,
    /// Admin levels the dataset's indicators are published at (`national`, `adm1` …).
    pub levels: Vec<String>,
    /// Licence ids of the dataset's sources.
    pub licences: Vec<String>,
    /// open | attribution | permission_unclear | restricted, per licence.
    pub licence_statuses: Vec<String>,
    pub indicator_count: usize,
    /// In the current release.
    pub published: bool,
    /// Current dataset version; null when unpublished.
    pub dsv: Option<String>,
    pub vintage: Option<String>,
    /// When the current version was published (UTC).
    pub updated_at: Option<DateTime<Utc>>,
    pub time_from: Option<String>,
    pub time_to: Option<String>,
}

/// The filters of the catalogue. Every member narrows the list; `q` words
/// must all match (title, description, indicator ids or labels).
#[derive(Debug, Clone, Default)]
pub struct DatasetFilter {
    pub q: Option<String>,
    /// EU DCAT theme code (any case).
    pub theme: Option<String>,
    /// Only datasets with an indicator published at this admin level.
    pub level: Option<i16>,
    /// Publication class A | B | C.
    pub publication_class: Option<String>,
    /// Only datasets with an indicator of this class.
    pub indicator_class: Option<String>,
    pub licence_status: Option<String>,
    pub kind: Option<String>,
    pub published: Published,
    /// Only datasets whose current version was published on or after this day.
    pub updated_since: Option<NaiveDate>,
}

fn tokens(q: Option<&str>) -> Vec<String> {
    q.unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect()
}

/// Whether an indicator passes a level and class filter.
fn indicator_ok(i: &IndicatorInfo, level: Option<&str>, class: Option<&str>) -> bool {
    class.is_none_or(|c| i.class == c) && level.is_none_or(|l| i.geo_levels.iter().any(|g| g == l))
}

fn dataset_themes(cat: &Catalog, d: &DatasetInfo) -> Vec<String> {
    let mut t: Vec<String> = d
        .source_ids
        .iter()
        .filter_map(|s| cat.sources.get(s))
        .flat_map(|s| s.themes.iter().cloned())
        .collect();
    t.sort();
    t.dedup();
    t
}

fn sorted_levels(words: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = words
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    v.sort_by_key(|w| (level_of(w).unwrap_or(i16::MAX), w.clone()));
    v
}

/// The catalogue entry of one dataset.
#[must_use]
pub fn entry(cat: &Catalog, d: &DatasetInfo) -> CatalogEntry {
    let mut licences: Vec<String> = Vec::new();
    let mut statuses: Vec<String> = Vec::new();
    for s in d.source_ids.iter().filter_map(|s| cat.sources.get(s)) {
        licences.push(s.licence_id.clone());
        if let Some(l) = cat.licences.get(&s.licence_id) {
            statuses.push(l.status.clone());
        }
    }
    licences.sort();
    licences.dedup();
    statuses.sort();
    statuses.dedup();
    let levels = sorted_levels(
        d.indicator_ids
            .iter()
            .filter_map(|i| cat.indicators.get(i))
            .flat_map(|i| i.geo_levels.iter().cloned()),
    );
    CatalogEntry {
        id: d.id.clone(),
        title: d.title.clone(),
        description: d.description.clone(),
        kind: d.kind.clone(),
        publication_class: d.publication_class.clone(),
        themes: dataset_themes(cat, d),
        levels,
        licences,
        licence_statuses: statuses,
        indicator_count: d.indicator_ids.len(),
        published: d.current.is_some(),
        dsv: d.current.as_ref().map(|c| c.dsv.clone()),
        vintage: d.current.as_ref().and_then(|c| c.vintage.clone()),
        updated_at: d.current.as_ref().and_then(|c| c.published_at),
        time_from: d.time_from.clone(),
        time_to: d.time_to.clone(),
    }
}

/// The datasets passing `f`, in id order.
#[must_use]
pub fn datasets(cat: &Catalog, f: &DatasetFilter) -> Vec<CatalogEntry> {
    let words = tokens(f.q.as_deref());
    let theme = f.theme.as_deref().map(str::to_uppercase);
    let level = f.level.map(level_word);
    let class = f.indicator_class.as_deref().map(str::to_lowercase);
    let pclass = f.publication_class.as_deref().map(str::to_uppercase);
    let word_hit = |d: &DatasetInfo, n: &str| {
        d.title.to_lowercase().contains(n)
            || d.description.to_lowercase().contains(n)
            || d.indicator_ids.iter().any(|i| {
                i.contains(n)
                    || cat
                        .indicators
                        .get(i)
                        .is_some_and(|ii| ii.label.to_lowercase().contains(n))
            })
    };
    cat.dataset_order
        .iter()
        .filter_map(|id| cat.datasets.get(id))
        .filter(|d| f.published.admits(d.current.as_ref()))
        .filter(|d| f.kind.as_deref().is_none_or(|k| d.kind == k))
        .filter(|d| pclass.as_deref().is_none_or(|c| d.publication_class == c))
        .filter(|d| {
            f.updated_since.is_none_or(|since| {
                d.current
                    .as_ref()
                    .and_then(|c| c.published_at)
                    .is_some_and(|t| t.date_naive() >= since)
            })
        })
        .filter(|d| words.iter().all(|w| word_hit(d, w)))
        .filter(|d| {
            (level.is_none() && class.is_none())
                || (d.kind == "indicators"
                    && d.indicator_ids
                        .iter()
                        .filter_map(|i| cat.indicators.get(i))
                        .any(|i| indicator_ok(i, level.as_deref(), class.as_deref())))
        })
        .map(|d| entry(cat, d))
        .filter(|e| {
            theme
                .as_deref()
                .is_none_or(|t| e.themes.iter().any(|x| x == t))
        })
        .filter(|e| {
            f.licence_status
                .as_deref()
                .is_none_or(|s| e.licence_statuses.iter().any(|x| x == s))
        })
        .collect()
}

/// Sorts entries by `keys` (`(key, descending)`; keys of
/// [`DATASET_SORT_KEYS`]), then by id. A missing `updated_at` sorts last.
pub fn sort_datasets(entries: &mut [CatalogEntry], keys: &[(String, bool)]) {
    entries.sort_by(|a, b| {
        for (k, desc) in keys {
            let o = match k.as_str() {
                "title" => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                "updated_at" => match (a.updated_at, b.updated_at) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => {
                        return Ordering::Less;
                    }
                    (None, Some(_)) => {
                        return Ordering::Greater;
                    }
                    (None, None) => Ordering::Equal,
                },
                _ => a.id.cmp(&b.id),
            };
            let o = if *desc { o.reverse() } else { o };
            if o != Ordering::Equal {
                return o;
            }
        }
        a.id.cmp(&b.id)
    });
}

// ───────────────────────────── indicators ──────────────────────────────────

/// The filters of the indicator list.
#[derive(Debug, Clone, Default)]
pub struct IndicatorFilter {
    /// Words that must all match the id, label or dataset title.
    pub q: Option<String>,
    pub dataset: Option<String>,
    /// EU DCAT theme code of the dataset's sources (any case).
    pub theme: Option<String>,
    pub level: Option<i16>,
    /// official | third_party | derived | estimated
    pub class: Option<String>,
    pub published: Published,
}

/// The indicators passing `f`, in id order.
#[must_use]
pub fn indicators<'a>(cat: &'a Catalog, f: &IndicatorFilter) -> Vec<&'a IndicatorInfo> {
    let words = tokens(f.q.as_deref());
    let theme = f.theme.as_deref().map(str::to_uppercase);
    let level = f.level.map(level_word);
    let class = f.class.as_deref().map(str::to_lowercase);
    let mut v: Vec<&IndicatorInfo> = cat
        .indicators
        .values()
        .filter(|i| f.dataset.as_deref().is_none_or(|d| i.dataset_id == d))
        // an indicator its dataset no longer lists is not offered
        .filter(|i| {
            cat.datasets
                .get(&i.dataset_id)
                .is_none_or(|d| d.indicator_ids.contains(&i.id))
        })
        .filter(|i| indicator_ok(i, level.as_deref(), class.as_deref()))
        .filter(|i| {
            let ds = cat.datasets.get(&i.dataset_id);
            f.published.admits(ds.and_then(|d| d.current.as_ref()))
                && theme.as_deref().is_none_or(|t| {
                    ds.is_some_and(|d| {
                        d.source_ids
                            .iter()
                            .filter_map(|s| cat.sources.get(s))
                            .any(|s| s.themes.iter().any(|x| x == t))
                    })
                })
        })
        .filter(|i| {
            if words.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {}",
                i.id.to_lowercase(),
                i.label.to_lowercase(),
                cat.datasets
                    .get(&i.dataset_id)
                    .map(|d| d.title.to_lowercase())
                    .unwrap_or_default()
            );
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// One indicator of the list (an item of `/v2/indicators`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IndicatorSummary {
    #[schema(example = "census24.pop_total")]
    pub id: String,
    pub label: String,
    pub dataset: String,
    pub dataset_title: Option<String>,
    /// UCUM code (ISO 4217 for money).
    pub unit: Option<String>,
    pub unit_label: Option<String>,
    /// Power of ten applied to values.
    pub unit_mult: i16,
    /// official | third_party | derived | estimated
    pub class: String,
    /// Admin levels it is published at (`national`, `adm1` …).
    pub levels: Vec<String>,
    /// Dimension names (codes: `/v2/indicators/{id}`).
    pub dims: Vec<String>,
    /// SDMX frequency code (A, Q, M …).
    pub frequency: String,
    pub period_type: String,
    pub measure_type: String,
    /// How values combine across areas (sum, mean, none …).
    pub aggregation: String,
    /// EU DCAT theme codes of the dataset's sources.
    pub themes: Vec<String>,
    /// Its dataset is in the current release.
    pub published: bool,
    /// Current version of its dataset.
    pub dsv: Option<String>,
}

/// The list item of an indicator.
#[must_use]
pub fn indicator_summary(cat: &Catalog, i: &IndicatorInfo) -> IndicatorSummary {
    let ds = cat.datasets.get(&i.dataset_id);
    IndicatorSummary {
        id: i.id.clone(),
        label: i.label.clone(),
        dataset: i.dataset_id.clone(),
        dataset_title: ds.map(|d| d.title.clone()),
        unit: i.unit.clone(),
        unit_label: i.unit_label.clone(),
        unit_mult: i.unit_mult,
        class: i.class.clone(),
        levels: sorted_levels(i.geo_levels.iter().cloned()),
        dims: i.dims.clone(),
        frequency: i.freq.clone(),
        period_type: i.period_type.clone(),
        measure_type: i.measure_type.clone(),
        aggregation: i.aggregation.clone(),
        themes: ds.map(|d| dataset_themes(cat, d)).unwrap_or_default(),
        published: ds.is_some_and(|d| d.current.is_some()),
        dsv: ds.and_then(|d| d.current.as_ref().map(|c| c.dsv.clone())),
    }
}

/// The stored codes of one dimension of an indicator.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DimensionCodes {
    #[schema(example = "sex")]
    pub dim: String,
    pub codes: Vec<String>,
    /// What the codes are called in English, for those with a name.
    pub labels: BTreeMap<String, String>,
}

/// The dataset an indicator belongs to (short form).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IndicatorDataset {
    pub id: String,
    pub title: String,
    pub kind: String,
    /// What the dataset cannot tell you.
    pub limits: Vec<String>,
    pub time_from: Option<String>,
    pub time_to: Option<String>,
    /// Current version; null when unpublished.
    pub current: Option<CurrentVersion>,
}

/// Periods held at one level (current release).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LevelCoverage {
    /// `national`, `adm1` … or `other` (non-admin codes).
    #[schema(example = "adm2")]
    pub level: String,
    /// SDMX frequency code.
    pub frequency: String,
    #[schema(example = "2012")]
    pub first_period: String,
    #[schema(example = "2024")]
    pub last_period: String,
    /// Distinct periods held.
    pub periods: i64,
}

/// The definition of an indicator (`/v2/indicators/{id}`, MCP `describe_indicator`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IndicatorDetail {
    /// Definition: label, unit, dims, levels, frequency, measure type,
    /// aggregation rule, class.
    pub indicator: IndicatorInfo,
    /// Every dimension with its stored codes.
    pub dimensions: Vec<DimensionCodes>,
    pub dataset: Option<IndicatorDataset>,
    /// Roll-ups that complete it at levels its source does not print.
    pub completed_by: Vec<String>,
    /// Other indicators of the same dataset (at most 12).
    pub same_dataset: Vec<String>,
    pub levels_note: String,
    /// EU DCAT theme codes (REST only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub themes: Option<Vec<String>>,
    /// Periods held per level in the current release (REST only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Vec<LevelCoverage>>,
}

/// The definition of an indicator from the snapshot (no coverage).
pub fn indicator_detail(cat: &Catalog, id: &str) -> CoreResult<IndicatorDetail> {
    cat.check_indicator(id)?;
    let i = cat
        .indicators
        .get(id)
        .ok_or_else(|| CoreError::not_found(format!("no indicator \"{id}\"")))?;
    let ds = cat.datasets.get(&i.dataset_id);
    let dimensions = i
        .dims
        .iter()
        .map(|d| {
            // the codes of its own series; before the first release of its
            // data, every stored code of the dimension
            let held = cat.series.of.get(&i.id).filter(|v| !v.is_empty());
            let codes: Vec<String> = match held {
                Some(v) => v
                    .iter()
                    .filter_map(|s| cat.dims.text(s.dims_key))
                    .flat_map(|t| t.split(';'))
                    .filter_map(|p| p.split_once('='))
                    .filter(|(k, _)| k == d)
                    .map(|(_, c)| c.to_owned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
                None => cat
                    .dims
                    .codes_of(d)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            };
            DimensionCodes {
                dim: d.clone(),
                labels: codes
                    .iter()
                    .filter_map(|c| Some((c.clone(), cat.series.label(&i.id, d, c)?.to_owned())))
                    .collect(),
                codes,
            }
        })
        .collect();
    let same_dataset = ds
        .map(|d| {
            d.indicator_ids
                .iter()
                .filter(|x| **x != i.id)
                .take(12)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Ok(IndicatorDetail {
        indicator: i.clone(),
        dimensions,
        dataset: ds.map(|d| IndicatorDataset {
            id: d.id.clone(),
            title: d.title.clone(),
            kind: d.kind.clone(),
            limits: d.limits.clone(),
            time_from: d.time_from.clone(),
            time_to: d.time_to.clone(),
            current: d.current.clone(),
        }),
        completed_by: cat.completed_by.get(&i.id).cloned().unwrap_or_default(),
        same_dataset,
        levels_note: "levels are those the registry declares for the indicator; the latest period at a level comes with query_indicator or rank_areas".to_owned(),
        themes: None,
        coverage: None,
    })
}

/// Periods held per level for an indicator in the current release (empty
/// when its dataset is unpublished). One index scan of the indicator's rows.
pub async fn indicator_coverage(
    pool: &PgPool,
    cat: &Catalog,
    id: &str,
) -> CoreResult<Vec<LevelCoverage>> {
    cat.check_indicator(id)?;
    let i = cat
        .indicators
        .get(id)
        .ok_or_else(|| CoreError::not_found(format!("no indicator \"{id}\"")))?;
    let Some((dkey, seq)) = cat
        .datasets
        .get(&i.dataset_id)
        .and_then(|d| d.current.as_ref().map(|c| (d.key, c.seq)))
    else {
        return Ok(Vec::new());
    };
    let rows: Vec<(i16, i8, NaiveDate, NaiveDate, i64)> = sqlx::query_as(
        "SELECT geo_level, freq, min(time_start), max(time_start), count(DISTINCT time_start)
         FROM data.observations
         WHERE dataset_key = $1 AND indicator_key = $2 AND vto = 2147483647 AND vfrom <= $3
         GROUP BY geo_level, freq ORDER BY geo_level, freq",
    )
    .bind(dkey)
    .bind(i.key)
    .bind(seq)
    .fetch_all(pool)
    .await?;
    let cal = cat.profile.as_deref().map(|p| &p.calendars);
    let render = |f: Option<Freq>, d: NaiveDate| match (f, cal) {
        (Some(freq), Some(c)) => Period { freq, start: d }.render(c),
        _ => d.format("%Y-%m-%d").to_string(),
    };
    Ok(rows
        .into_iter()
        .map(|(level, freq, first, last, periods)| {
            let f = Freq::from_db(freq);
            LevelCoverage {
                level: if (0..=4).contains(&level) {
                    level_word(level)
                } else {
                    "other".to_owned()
                },
                frequency: f.map_or_else(|| "?".to_owned(), |f| f.as_char().to_string()),
                first_period: render(f, first),
                last_period: render(f, last),
                periods,
            }
        })
        .collect())
}

// ───────────────────────────── themes ──────────────────────────────────────

/// A data theme with what the catalogue holds under it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ThemeInfo {
    /// EU DCAT theme code.
    #[schema(example = "SOCI")]
    pub id: String,
    #[schema(example = "Population and society")]
    pub label: String,
    /// Published datasets under the theme.
    pub datasets: usize,
    /// Indicators of those datasets.
    pub indicators: usize,
    /// Registered datasets under the theme, published or not.
    pub registered_datasets: usize,
}

/// Every DCAT theme (and any other theme code a source uses), in code order.
#[must_use]
pub fn themes(cat: &Catalog) -> Vec<ThemeInfo> {
    let mut out: Vec<ThemeInfo> = THEMES
        .iter()
        .map(|(id, label)| ThemeInfo {
            id: (*id).to_owned(),
            label: (*label).to_owned(),
            datasets: 0,
            indicators: 0,
            registered_datasets: 0,
        })
        .collect();
    for d in cat.datasets.values() {
        for t in dataset_themes(cat, d) {
            let pos = match out.iter().position(|x| x.id == t) {
                Some(p) => p,
                None => {
                    out.push(ThemeInfo {
                        id: t.clone(),
                        label: t.clone(),
                        datasets: 0,
                        indicators: 0,
                        registered_datasets: 0,
                    });
                    out.len() - 1
                }
            };
            let th = &mut out[pos];
            th.registered_datasets += 1;
            if d.current.is_some() {
                th.datasets += 1;
                th.indicators += d.indicator_ids.len();
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Theme codes a `theme=` filter accepts: the DCAT codes plus any a source uses.
#[must_use]
pub fn theme_codes(cat: &Catalog) -> Vec<String> {
    themes(cat).into_iter().map(|t| t.id).collect()
}

// ───────────────────────────── attribution and citation ────────────────────

/// One source of a credit line.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AttributionSource {
    pub id: String,
    pub publisher: String,
    pub title: String,
    /// The source's homepage.
    pub url: String,
    /// The credit text the source asks for (else its publisher).
    pub attribution: String,
    pub licence: String,
    /// open | attribution | permission_unclear | restricted
    pub licence_status: Option<String>,
    pub licence_url: Option<String>,
    pub spdx: Option<String>,
}

/// A ready-made credit line for a dataset.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Attribution {
    pub dataset: String,
    pub title: String,
    pub dsv: Option<String>,
    pub data_version: Option<String>,
    /// Plain text, one line.
    #[schema(
        example = "DCS, Census 2024 (lk-gov-unstated). Compiled by Lanka Data Layer: dataset dcs-census-2024-population, version dsv_9c1e, release 20261204.1, https://lanka-data-layer.prabhavalabs.com/data/dcs-census-2024-population"
    )]
    pub text: String,
    /// The same as an HTML fragment with links.
    pub html: String,
    pub sources: Vec<AttributionSource>,
}

fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

/// The public page of a dataset: `<site>/data/<id>` (relative without a site).
#[must_use]
pub fn dataset_page(site: &str, id: &str) -> String {
    format!("{}/data/{id}", site.trim_end_matches('/'))
}

fn dataset_or_404<'a>(cat: &'a Catalog, id: &str) -> CoreResult<&'a DatasetInfo> {
    cat.check_dataset(id)?;
    cat.datasets
        .get(id)
        .ok_or_else(|| CoreError::not_found(format!("no dataset \"{id}\"")))
}

/// The credit line of a dataset: `<source credit> (<SPDX or licence id>)`
/// per source (06 §2), then the dataset, its version, the release and its
/// page on `site`.
pub fn attribution(cat: &Catalog, id: &str, site: &str) -> CoreResult<Attribution> {
    let d = dataset_or_404(cat, id)?;
    let sources: Vec<AttributionSource> = d
        .source_ids
        .iter()
        .filter_map(|s| cat.sources.get(s))
        .map(|s| {
            let l = cat.licences.get(&s.licence_id);
            AttributionSource {
                id: s.id.clone(),
                publisher: s.publisher.clone(),
                title: s.title.clone(),
                url: s.homepage.clone(),
                attribution: s.attribution.clone(),
                licence: s.licence_id.clone(),
                licence_status: l.map(|l| l.status.clone()),
                licence_url: l.and_then(|l| l.url.clone()),
                spdx: l.and_then(|l| l.spdx.clone()),
            }
        })
        .collect();
    let dsv = d.current.as_ref().map(|c| c.dsv.clone());
    let page = dataset_page(site, &d.id);
    let lic_label = |s: &AttributionSource| s.spdx.clone().unwrap_or_else(|| s.licence.clone());
    let mut text = sources
        .iter()
        .map(|s| format!("{} ({})", s.attribution, lic_label(s)))
        .collect::<Vec<_>>()
        .join("; ");
    let mut html = sources
        .iter()
        .map(|s| {
            let who = format!(
                "<a href=\"{}\">{}</a>",
                html_escape(&s.url),
                html_escape(&s.attribution)
            );
            let lic = match &s.licence_url {
                Some(u) => format!(
                    "<a href=\"{}\" rel=\"license\">{}</a>",
                    html_escape(u),
                    html_escape(&lic_label(s))
                ),
                None => html_escape(&lic_label(s)),
            };
            format!("{who} ({lic})")
        })
        .collect::<Vec<_>>()
        .join("; ");
    if !text.is_empty() {
        text.push_str(". ");
        html.push_str(". ");
    }
    let mut tail = format!("dataset {}", d.id);
    if let Some(v) = &dsv {
        let _ = write!(tail, ", version {v}");
    }
    if let Some(dv) = &cat.data_version {
        let _ = write!(tail, ", release {dv}");
    }
    let _ = write!(text, "Compiled by Lanka Data Layer: {tail}, {page}");
    let _ = write!(
        html,
        "Compiled by <a href=\"{}\">Lanka Data Layer</a>: {}",
        html_escape(&page),
        html_escape(&tail)
    );
    Ok(Attribution {
        dataset: d.id.clone(),
        title: d.title.clone(),
        dsv,
        data_version: cat.data_version.clone(),
        text,
        html,
        sources,
    })
}

/// A ready-made citation of a dataset.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Citation {
    /// `Publisher (year). Title [dataset], version dsv, Lanka Data Layer release dv. URL`
    #[schema(
        example = "Department of Census and Statistics (2026). Census of Population and Housing 2024: population [dataset], version dsv_9c1e, Lanka Data Layer release 20261204.1. https://lanka-data-layer.prabhavalabs.com/data/dcs-census-2024-population"
    )]
    pub text: String,
    /// The publishers of the dataset's sources, `; `-joined.
    pub publisher: String,
    /// Year the current version was published; null when unpublished.
    pub year: Option<i32>,
    pub title: String,
    pub dsv: Option<String>,
    pub data_version: Option<String>,
    /// The dataset's public page.
    pub url: String,
}

/// The citation of a dataset at its current version.
pub fn citation(cat: &Catalog, id: &str, site: &str) -> CoreResult<Citation> {
    let d = dataset_or_404(cat, id)?;
    let mut pubs: Vec<&str> = Vec::new();
    for s in d.source_ids.iter().filter_map(|s| cat.sources.get(s)) {
        if !pubs.contains(&s.publisher.as_str()) {
            pubs.push(&s.publisher);
        }
    }
    let publisher = if pubs.is_empty() {
        "Lanka Data Layer".to_owned()
    } else {
        pubs.join("; ")
    };
    let cur = d.current.as_ref();
    let year = cur
        .and_then(|c| c.published_at)
        .map(|t| t.year())
        .or_else(|| {
            cur.and(cat.data_version.as_deref())
                .and_then(|v| v.get(..4))
                .and_then(|y| y.parse().ok())
        });
    let dsv = cur.map(|c| c.dsv.clone());
    let url = dataset_page(site, &d.id);
    let mut text = format!(
        "{publisher} ({}). {} [dataset]",
        year.map_or_else(|| "n.d.".to_owned(), |y| y.to_string()),
        d.title.trim_end_matches('.')
    );
    if let Some(v) = &dsv {
        let _ = write!(text, ", version {v}");
    }
    match (&cat.data_version, cur) {
        (Some(dv), Some(_)) => {
            let _ = write!(text, ", Lanka Data Layer release {dv}");
        }
        _ => text.push_str(", Lanka Data Layer"),
    }
    let _ = write!(text, ". {url}");
    Ok(Citation {
        text,
        publisher,
        year,
        title: d.title.clone(),
        dsv,
        data_version: cur.and(cat.data_version.clone()),
        url,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_levels_and_dates() {
        assert_eq!(
            parse_choice("class", Some("b"), PUBLICATION_CLASSES).ok(),
            Some(Some("B".to_owned()))
        );
        let e = parse_choice("class", Some("Z"), PUBLICATION_CLASSES).expect_err("invalid");
        let p = e.problem_parts();
        assert_eq!(p.code, ProblemCode::InvalidParameter);
        assert_eq!(p.errors[0].valid, ["A", "B", "C"]);
        assert_eq!(parse_level("level", Some("adm2")).ok(), Some(Some(2)));
        assert_eq!(parse_level("level", Some("national")).ok(), Some(Some(0)));
        assert!(parse_level("level", Some("7")).is_err());
        assert_eq!(parse_level("level", Some(" ")).ok(), Some(None));
        assert!(parse_date("updated_since", Some("2026-13-01")).is_err());
        assert_eq!(Published::parse(None).ok(), Some(Published::Only));
        assert_eq!(Published::parse(Some("all")).ok(), Some(Published::All));
        assert!(Published::parse(Some("yes")).is_err());
    }

    #[test]
    fn sort_and_fields() {
        assert_eq!(
            parse_sort(Some("-updated_at,title"), DATASET_SORT_KEYS).ok(),
            Some(vec![("updated_at".into(), true), ("title".into(), false)])
        );
        assert!(parse_sort(Some("size"), DATASET_SORT_KEYS).is_err());
        assert_eq!(
            parse_fields(Some("title,dsv"), DATASET_FIELDS).ok(),
            Some(vec!["id".into(), "title".into(), "dsv".into()])
        );
        assert!(parse_fields(Some("nope"), DATASET_FIELDS).is_err());
    }

    #[test]
    fn windows_follow_on_after_a_swap() {
        let items: Vec<String> = ["a", "b", "c", "d", "e"].map(str::to_owned).to_vec();
        let (p1, n1) = page_window(items.clone(), String::as_str, None, 2);
        assert_eq!(p1, ["a", "b"]);
        let n1 = n1.expect("more");
        let (p2, n2) = page_window(items.clone(), String::as_str, Some(&n1), 2);
        assert_eq!(p2, ["c", "d"]);
        let (p3, n3) = page_window(items.clone(), String::as_str, n2.as_ref(), 2);
        assert_eq!((p3, n3), (vec!["e".to_owned()], None));
        // "b" disappeared: continue from the index
        let swapped: Vec<String> = ["a", "c", "d", "e"].map(str::to_owned).to_vec();
        let (p, _) = page_window(swapped, String::as_str, Some(&n1), 2);
        assert_eq!(p, ["d", "e"]);
        let (p, n) = page_window(Vec::<String>::new(), String::as_str, None, 2);
        assert!(p.is_empty() && n.is_none());
    }

    #[test]
    fn html_is_escaped() {
        assert_eq!(html_escape("a<b>&\"'"), "a&lt;b&gt;&amp;&quot;&#39;");
    }
}

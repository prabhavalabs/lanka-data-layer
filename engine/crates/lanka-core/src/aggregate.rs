//! Aggregation of one indicator's observations (06 §2.1 `GET /v2/aggregate`):
//! the units of one admin level (optionally below a parent) rolled up to
//! the ancestors of a coarser level and/or grouped by dimension codes and
//! period, with `sum | mean | min | max | count`.
//!
//! Meaning first: `sum` needs an additive measure (`measure_type` `count`
//! or `sum`); summing a rate, share, ratio, mean, index, score, rank or
//! category is refused (400 `invalid_query`) — sum its numerator and
//! denominator instead. `mean` is the unweighted mean of the units' values.
//!
//! What is aggregated over: the units of the level (within `parent`); the
//! latest period in `from`/`to` unless `period` is grouped; for every
//! dimension that is neither grouped nor filtered, the total code when the
//! data carries one (so totals and their parts are never added together),
//! else every code.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::catalog::{Catalog, IndicatorInfo};
use crate::envelope::{DEFAULT_DECIMALS, round_value};
use crate::error::{CoreError, CoreResult};
use crate::period::{Freq, Period};
use crate::pin::Versions;
use crate::problem::{ProblemCode, ProblemItem};
use crate::rows::{dims_map, parse_dims, total_codes};

/// Aggregation function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFn {
    Sum,
    Mean,
    Min,
    Max,
    Count,
}

impl AggFn {
    pub const NAMES: [&'static str; 5] = ["sum", "mean", "min", "max", "count"];

    pub fn parse(s: &str) -> CoreResult<Self> {
        Ok(match s.trim() {
            "sum" => Self::Sum,
            "mean" | "avg" => Self::Mean,
            "min" => Self::Min,
            "max" => Self::Max,
            "count" => Self::Count,
            other => {
                return Err(CoreError::coded(
                    ProblemCode::InvalidParameter,
                    format!("`fn={other}`: expected sum, mean, min, max or count."),
                )
                .with_item(
                    ProblemItem::new("fn", "not an aggregation").suggest(other, Self::NAMES),
                ));
            }
        })
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Mean => "mean",
            Self::Min => "min",
            Self::Max => "max",
            Self::Count => "count",
        }
    }
}

/// Measure types that may be summed.
pub const ADDITIVE: [&str; 2] = ["count", "sum"];

/// Whether `f` is meaningful for `ind`; 400 `invalid_query` saying why not.
pub fn check_fn(ind: &IndicatorInfo, f: AggFn) -> CoreResult<()> {
    let mt = ind.measure_type.as_str();
    let refuse = |why: String| {
        Err(CoreError::coded(ProblemCode::InvalidQuery, why).with_item(
            ProblemItem::new("fn", format!("not meaningful for a {mt}"))
                .extra("measure_type", serde_json::json!(mt))
                .extra("aggregation", serde_json::json!(ind.aggregation)),
        ))
    };
    match f {
        AggFn::Count => Ok(()),
        AggFn::Sum if !ADDITIVE.contains(&mt) => refuse(format!(
            "`{}` is a {mt} (aggregation rule: {}); summing {mt} values across units is not meaningful. \
             Use fn=mean, min, max or count, or sum the numerator and denominator indicators and divide.",
            ind.id, ind.aggregation
        )),
        AggFn::Sum | AggFn::Min | AggFn::Max if mt == "category" => refuse(format!(
            "`{}` is a category code; only fn=count is meaningful.",
            ind.id
        )),
        AggFn::Mean if matches!(mt, "category" | "rank") => refuse(format!(
            "`{}` is a {mt}; a mean of {mt} values is not meaningful. Use fn=min, max or count.",
            ind.id
        )),
        _ => Ok(()),
    }
}

#[derive(Debug, Clone, Default)]
pub struct AggregateQuery {
    pub indicator: String,
    /// The level whose observations are aggregated.
    pub level: i16,
    pub parent: Option<String>,
    /// `adm<N>` (N ≤ level), `period`, or dimension ids.
    pub group_by: Vec<String>,
    pub func: Option<AggFn>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub dims: Option<String>,
    pub lang: Option<String>,
}

/// One group.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct AggregateRow {
    #[schema(example = "census24.pop_total")]
    pub indicator: String,
    /// The ancestor unit of the group (`group_by=adm<N>`); null = every unit aggregated together.
    #[schema(example = "LK1")]
    pub geo: Option<String>,
    #[schema(example = "Western")]
    pub geo_name: Option<String>,
    /// Level of `geo` (null with `geo`).
    #[schema(example = 1)]
    pub geo_level: Option<i16>,
    /// The period of the group.
    #[schema(example = "2024")]
    pub period: String,
    /// The dimension codes of the group: grouped dimensions, filtered ones and
    /// the total codes used for the others.
    #[schema(value_type = crate::Dims)]
    pub dims: BTreeMap<String, String>,
    /// `sum` | `mean` | `min` | `max` | `count`.
    #[serde(rename = "fn")]
    #[schema(example = "sum")]
    pub func: String,
    /// The aggregate (rounded); null when no unit had a value.
    #[schema(example = 6_165_000.0)]
    pub value: Option<f64>,
    /// Observations with a value that went into it.
    #[schema(example = 3)]
    pub n: u64,
    /// Observations of the group without a value (skipped).
    #[schema(example = 0)]
    pub missing: u64,
    pub unit: Option<String>,
    pub unit_mult: i16,
}

#[derive(Debug, Clone)]
pub struct Aggregation {
    pub rows: Vec<AggregateRow>,
    /// The dataset read.
    pub dataset: String,
    /// What was aggregated over, in words (period chosen, totals used).
    pub notes: Vec<String>,
}

#[derive(FromRow)]
struct Obs {
    time_start: NaiveDate,
    freq: i8,
    dims_key: i32,
    value: Option<f64>,
    grp: Option<String>,
    grp_en: Option<String>,
    grp_si: Option<String>,
    grp_ta: Option<String>,
}

/// (ancestor code, period start, canonical dims text)
type GroupKey = (Option<String>, NaiveDate, String);

#[derive(Default)]
struct Acc {
    n: u64,
    missing: u64,
    sum: f64,
    min: Option<f64>,
    max: Option<f64>,
    name: Option<String>,
}

/// Aggregates; the rows are ordered by group (geo, period, dims).
#[allow(clippy::too_many_lines)]
pub async fn aggregate(
    pool: &PgPool,
    cat: &Catalog,
    q: &AggregateQuery,
    v: &Versions,
) -> CoreResult<Aggregation> {
    let profile = cat.profile()?;
    let func = q.func.ok_or_else(|| {
        CoreError::coded(
            ProblemCode::MissingParameter,
            "`fn` is required: sum, mean, min, max or count.",
        )
        .with_item(ProblemItem::new("fn", "required").valid(AggFn::NAMES))
    })?;
    cat.check_indicator(&q.indicator)?;
    let ind = cat.indicators.get(&q.indicator).ok_or_else(|| {
        CoreError::coded(
            ProblemCode::UnknownIndicator,
            format!("No indicator \"{}\"; see /v2/indicators.", q.indicator),
        )
    })?;
    check_fn(ind, func)?;
    let max = i16::from(profile.admin.max_level());
    if !(0..=max).contains(&q.level) {
        return Err(CoreError::coded(
            ProblemCode::InvalidParameter,
            format!("`level={}`: expected 0–{max}.", q.level),
        )
        .with_item(ProblemItem::new("level", format!("expected 0–{max}"))));
    }
    // group_by
    let mut group_level: Option<i16> = None;
    let mut by_period = false;
    let mut by_dims: Vec<String> = Vec::new();
    let mut valid: Vec<String> = (0..=q.level).map(|l| format!("adm{l}")).collect();
    valid.push("period".to_owned());
    valid.extend(ind.dims.iter().cloned());
    for g in q
        .group_by
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        if let Some(l) = g.strip_prefix("adm").and_then(|l| l.parse::<i16>().ok()) {
            if l > q.level || l < 0 {
                return Err(CoreError::coded(
                    ProblemCode::InvalidQuery,
                    format!(
                        "`group_by={g}`: units of level {} roll up to a coarser level (adm0–adm{}).",
                        q.level, q.level
                    ),
                )
                .with_item(ProblemItem::new("group_by", "finer than level").valid(valid.clone())));
            }
            if group_level.is_some_and(|x| x != l) {
                return Err(CoreError::coded(
                    ProblemCode::InvalidQuery,
                    "`group_by` takes one admin level.",
                ));
            }
            group_level = Some(l);
        } else if g == "period" {
            by_period = true;
        } else if ind.dims.iter().any(|d| d == g) {
            if !by_dims.iter().any(|d| d == g) {
                by_dims.push(g.to_owned());
            }
        } else {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!(
                    "`group_by`: \"{g}\" is not adm0–adm{}, period or a dimension of `{}`.",
                    q.level, ind.id
                ),
            )
            .with_item(ProblemItem::new("group_by", "not a grouping").suggest(g, valid.clone())));
        }
    }
    let parent: Option<(i32, i16)> =
        match q.parent.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            None => None,
            Some(p) => {
                let pc = profile.admin.parse(p).map_err(|e| {
                    CoreError::coded(ProblemCode::InvalidParameter, format!("`parent`: {e}."))
                        .with_item(ProblemItem::new("parent", e.to_string()))
                })?;
                if i16::from(pc.level()) >= q.level {
                    return Err(CoreError::coded(
                        ProblemCode::InvalidQuery,
                        format!("`parent` {pc} must be above `level` {}.", q.level),
                    ));
                }
                let k: Option<i32> =
                    sqlx::query_scalar("SELECT key FROM geo.units WHERE code = $1")
                        .bind(pc.as_str())
                        .fetch_optional(pool)
                        .await?;
                Some((
                    k.ok_or_else(|| {
                        CoreError::coded(ProblemCode::UnknownArea, format!("No unit {pc}."))
                    })?,
                    i16::from(pc.level()),
                ))
            }
        };
    let sel = parse_dims(cat, q.dims.as_deref(), &[ind])?;
    for (k, _) in sel.iter() {
        if by_dims.iter().any(|d| d == k) {
            return Err(CoreError::coded(
                ProblemCode::InvalidQuery,
                format!("`{k}` is both grouped and filtered; drop it from `dims` or `group_by`."),
            ));
        }
    }
    let ver = v.get(&ind.dataset_id).ok_or_else(|| {
        CoreError::not_found(format!(
            "indicator \"{}\" has no data in release {}",
            ind.id,
            v.release.as_deref().unwrap_or("current")
        ))
    })?;
    let ds_key = cat.datasets.get(&ind.dataset_id).map_or(0, |d| d.key);
    let cal = &profile.calendars;
    let bound = |name: &str, s: Option<&String>| -> CoreResult<Option<NaiveDate>> {
        s.map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| {
                Period::infer(s, cal).map(|p| p.start).map_err(|e| {
                    CoreError::coded(ProblemCode::InvalidParameter, format!("`{name}`: {e}."))
                        .with_item(ProblemItem::new(name, e.to_string()))
                })
            })
            .transpose()
    };
    let (from, to) = (bound("from", q.from.as_ref())?, bound("to", q.to.as_ref())?);
    let obs: Vec<Obs> = sqlx::query_as(
        "SELECT o.time_start, o.freq, o.dims_key, o.value,
                a.code AS grp, a.name_en AS grp_en, a.name_si AS grp_si, a.name_ta AS grp_ta
         FROM data.observations o
         JOIN geo.units u ON u.key = o.geo_key
         LEFT JOIN LATERAL (
           SELECT x.code, x.name_en, x.name_si, x.name_ta FROM geo.units x
           WHERE $8::int2 IS NOT NULL
             AND (x.key = u.key AND u.level = $8 OR x.key = ANY(u.anc_keys) AND x.level = $8)
           LIMIT 1
         ) a ON true
         WHERE o.dataset_key = $1 AND o.indicator_key = $2 AND o.geo_level = $3
           AND o.vfrom <= $4 AND o.vto >= $4
           AND ($5::date IS NULL OR o.time_start >= $5)
           AND ($6::date IS NULL OR o.time_start <= $6)
           AND ($7::int4 IS NULL OR u.anc_keys @> ARRAY[$7::int4])",
    )
    .bind(ds_key)
    .bind(ind.key)
    .bind(q.level)
    .bind(ver.seq)
    .bind(from)
    .bind(to)
    .bind(parent.map(|p| p.0))
    .bind(group_level)
    .fetch_all(pool)
    .await?;

    let mut notes: Vec<String> = Vec::new();
    // dimension selection: grouped → kept; filtered → that code; else the
    // total code when the data has one, else every code.
    let totals = if ind.dims.is_empty() {
        Default::default()
    } else {
        total_codes(pool, std::slice::from_ref(&ind.id)).await?
    };
    let mut fixed: BTreeMap<String, String> = sel
        .iter()
        .map(|(k, c)| (k.to_owned(), c.to_owned()))
        .collect();
    for d in &ind.dims {
        if by_dims.contains(d) || fixed.contains_key(d) {
            continue;
        }
        let total = totals
            .get(&(ind.id.clone(), d.clone()))
            .and_then(|t| cat.dims.canonical_code(d, t));
        if let Some(t) = total {
            fixed.insert(d.clone(), t.to_owned());
        } else {
            notes.push(format!(
                "`{d}` has no total code: its codes are aggregated together"
            ));
        }
    }
    let wanted = |dk: i32| -> Option<BTreeMap<String, String>> {
        let m = dims_map(cat.dims.text(dk).unwrap_or_default());
        if fixed.iter().any(|(k, c)| m.get(k) != Some(c)) {
            return None;
        }
        let mut out: BTreeMap<String, String> = fixed.clone();
        for d in &by_dims {
            out.insert(d.clone(), m.get(d).cloned().unwrap_or_default());
        }
        Some(out)
    };
    // period: grouped, or the latest held (in from/to)
    let freq: Freq = ind.frequency()?;
    let only: Option<NaiveDate> = if by_period {
        None
    } else {
        let latest = obs.iter().map(|o| o.time_start).max();
        if let Some(t) = latest {
            notes.push(format!(
                "period {} (the latest{}; add period to group_by for every period)",
                Period { freq, start: t }.render(cal),
                if from.is_some() || to.is_some() {
                    " in from/to"
                } else {
                    ""
                }
            ));
        }
        latest
    };
    let lang = q.lang.as_deref().unwrap_or("en");
    let mut groups: BTreeMap<GroupKey, (BTreeMap<String, String>, Acc)> = BTreeMap::new();
    let mut f = freq;
    for o in obs {
        if only.is_some_and(|t| t != o.time_start) {
            continue;
        }
        let Some(dims) = wanted(o.dims_key) else {
            continue;
        };
        f = Freq::from_db(o.freq).unwrap_or(freq);
        let key = (o.grp.clone(), o.time_start, crate::rows::dims_text(&dims));
        let e = groups.entry(key).or_insert_with(|| (dims, Acc::default()));
        if e.1.name.is_none() {
            e.1.name = match lang {
                "si" => o.grp_si.clone(),
                "ta" => o.grp_ta.clone(),
                _ => None,
            }
            .or(o.grp_en.clone());
        }
        match o.value.filter(|x| x.is_finite()) {
            None => e.1.missing += 1,
            Some(x) => {
                e.1.n += 1;
                e.1.sum += x;
                e.1.min = Some(e.1.min.map_or(x, |m| m.min(x)));
                e.1.max = Some(e.1.max.map_or(x, |m| m.max(x)));
            }
        }
    }
    if func == AggFn::Mean && !ADDITIVE.contains(&ind.measure_type.as_str()) {
        notes.push(format!(
            "the mean of {} values is unweighted (each unit counts once)",
            ind.measure_type
        ));
    }
    let rows = groups
        .into_iter()
        .map(|((grp, t, _), (dims, a))| {
            #[allow(clippy::cast_precision_loss)]
            let value = match func {
                AggFn::Count => Some(a.n as f64),
                _ if a.n == 0 => None,
                AggFn::Sum => Some(a.sum),
                AggFn::Mean => Some(a.sum / a.n as f64),
                AggFn::Min => a.min,
                AggFn::Max => a.max,
            };
            AggregateRow {
                indicator: ind.id.clone(),
                geo_level: grp.as_ref().and(group_level),
                geo_name: grp.as_ref().and(a.name),
                geo: grp,
                period: Period { freq: f, start: t }.render(cal),
                dims,
                func: func.as_str().to_owned(),
                value: value.map(|x| round_value(x, DEFAULT_DECIMALS)),
                n: a.n,
                missing: a.missing,
                unit: if func == AggFn::Count {
                    None
                } else {
                    ind.unit.clone()
                },
                unit_mult: if func == AggFn::Count {
                    0
                } else {
                    ind.unit_mult
                },
            }
        })
        .collect();
    Ok(Aggregation {
        rows,
        dataset: ind.dataset_id.clone(),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ind(mt: &str, agg: &str) -> IndicatorInfo {
        IndicatorInfo {
            id: "x.y".into(),
            key: 1,
            dataset_id: "d".into(),
            label: "X".into(),
            unit: None,
            unit_label: None,
            unit_mult: 0,
            dims: vec![],
            geo_levels: vec![],
            period_type: "year".into(),
            freq: "A".into(),
            measure_type: mt.into(),
            aggregation: agg.into(),
            class: "official".into(),
            completes: None,
            time_invariant: false,
        }
    }

    #[test]
    fn sums_need_an_additive_measure() {
        assert!(check_fn(&ind("count", "sum"), AggFn::Sum).is_ok());
        assert!(check_fn(&ind("sum", "none"), AggFn::Sum).is_ok());
        for mt in [
            "rate", "share", "ratio", "mean", "index", "score", "rank", "category",
        ] {
            match check_fn(&ind(mt, "sum"), AggFn::Sum) {
                Err(CoreError::Coded(c)) => {
                    assert_eq!(c.code, ProblemCode::InvalidQuery, "{mt}");
                    assert!(c.detail.contains(mt), "{}", c.detail);
                }
                other => panic!("{mt}: {other:?}"),
            }
            assert!(check_fn(&ind(mt, "none"), AggFn::Count).is_ok());
        }
        assert!(check_fn(&ind("rate", "none"), AggFn::Mean).is_ok());
        assert!(check_fn(&ind("rank", "none"), AggFn::Mean).is_err());
        assert!(check_fn(&ind("category", "none"), AggFn::Max).is_err());
        assert_eq!(AggFn::parse("avg").ok(), Some(AggFn::Mean));
        assert!(AggFn::parse("median").is_err());
    }
}

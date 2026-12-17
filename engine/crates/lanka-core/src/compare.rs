//! Side-by-side comparison of 2–25 areas on 1–8 indicators (06 §2.1
//! `GET /v2/compare`, MCP `compare_areas`): the latest value of every
//! (indicator, dims, area) — or the value in one `period` — with its rank
//! among every unit of the areas' level in that period (rank 1 = highest).
//!
//! Built on [`crate::query::series`] (the values) and [`crate::query::map`]
//! (the ranking population), so it agrees with both.

use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::catalog::Catalog;
use crate::error::{CoreError, CoreResult};
use crate::problem::{ProblemCode, ProblemItem};
use crate::query::{self, MapQuery, SeriesQuery};
use crate::rows::{dims_map, dims_text};

pub const MIN_COMPARE_GEOS: usize = 2;
pub const MAX_COMPARE_GEOS: usize = 25;
pub const MAX_COMPARE_INDICATORS: usize = 8;
/// Dimension combinations compared per indicator (filter with `dims`).
pub const MAX_COMPARE_DIMS: usize = 6;

pub const RANK_BASIS: &str = "rank 1 = highest value among all units of the level, same period";

#[derive(Debug, Clone, Default)]
pub struct CompareQuery {
    pub geos: Vec<String>,
    pub indicators: Vec<String>,
    /// One period for all; default: the latest held for each area.
    pub period: Option<String>,
    /// Canonical dims key (as series takes it); default: every combination.
    pub dims: Option<String>,
}

/// `(rank, of)` of `value` among `values` (1 = highest when `desc`); ties share a rank.
#[must_use]
pub fn rank_of(values: &[f64], value: f64, desc: bool) -> usize {
    1 + values
        .iter()
        .filter(|v| if desc { **v > value } else { **v < value })
        .count()
}

/// An area of the comparison.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CompareGeo {
    #[schema(example = "LK11")]
    pub geo: String,
    #[schema(example = "Colombo")]
    pub name: Option<String>,
    #[schema(example = 2)]
    pub level: i16,
}

/// An indicator of the comparison.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CompareIndicator {
    #[schema(example = "census24.pop_total")]
    pub id: String,
    pub label: String,
    pub unit: Option<String>,
    pub unit_label: Option<String>,
    pub unit_mult: i16,
    /// official | third_party | derived | estimated
    pub class: String,
    pub dataset: String,
}

/// One cell of the matrix: an (indicator, dims, area) value and its rank.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CompareRow {
    #[schema(example = "census24.pop_total")]
    pub indicator: String,
    #[schema(value_type = crate::Dims)]
    pub dims: BTreeMap<String, String>,
    /// The canonical dims text (`sex=total`).
    #[serde(skip)]
    pub dims_key: String,
    #[schema(example = "LK11")]
    pub geo: String,
    pub geo_name: Option<String>,
    /// The period of the value (the area's latest, or `period`).
    #[schema(example = "2024")]
    pub period: String,
    pub value: Option<f64>,
    pub lo: Option<f64>,
    pub hi: Option<f64>,
    pub basis: String,
    pub status: String,
    pub obs_id: i64,
    /// Rank among every unit of the level in that period (1 = highest);
    /// null when the areas are at different levels or the value is missing.
    #[schema(example = 1)]
    pub rank: Option<usize>,
    /// Units of the level with a value in that period.
    #[schema(example = 25)]
    pub of: Option<usize>,
    /// The roll-up whose rows complete the indicator at this area's level;
    /// absent when the indicator's own rows are served.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_from: Option<String>,
    /// Dataset of the value when `completed_from` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_dataset: Option<String>,
}

/// The comparison matrix in long form.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Comparison {
    pub geos: Vec<CompareGeo>,
    pub indicators: Vec<CompareIndicator>,
    /// Ordered by indicator (as requested), dims, then area (as requested).
    pub rows: Vec<CompareRow>,
    /// Indicators without values, capped dims, mixed levels.
    pub notes: Vec<String>,
    #[schema(example = "rank 1 = highest value among all units of the level, same period")]
    pub rank_basis: String,
    /// Datasets read.
    #[serde(skip)]
    pub datasets: Vec<String>,
}

fn limit(param: &str, msg: String, min: usize, max: usize) -> CoreError {
    CoreError::coded(ProblemCode::LimitExceeded, msg).with_item(
        ProblemItem::new(param, format!("between {min} and {max}"))
            .extra("minimum", serde_json::json!(min))
            .extra("maximum", serde_json::json!(max)),
    )
}

/// Checks the limits before any query: 2–25 areas, 1–8 indicators.
pub fn check_limits(q: &CompareQuery) -> CoreResult<()> {
    if q.geos.len() < MIN_COMPARE_GEOS || q.geos.len() > MAX_COMPARE_GEOS {
        return Err(limit(
            "geo",
            format!(
                "Compare takes {MIN_COMPARE_GEOS}–{MAX_COMPARE_GEOS} areas ({} given).",
                q.geos.len()
            ),
            MIN_COMPARE_GEOS,
            MAX_COMPARE_GEOS,
        ));
    }
    if q.indicators.is_empty() || q.indicators.len() > MAX_COMPARE_INDICATORS {
        return Err(limit(
            "indicators",
            format!(
                "Compare takes 1–{MAX_COMPARE_INDICATORS} indicators ({} given).",
                q.indicators.len()
            ),
            1,
            MAX_COMPARE_INDICATORS,
        ));
    }
    Ok(())
}

/// Builds the comparison (current release).
pub async fn compare(pool: &PgPool, cat: &Catalog, q: &CompareQuery) -> CoreResult<Comparison> {
    check_limits(q)?;
    let mut geos: Vec<String> = Vec::new();
    for g in &q.geos {
        if !geos.iter().any(|x| x.eq_ignore_ascii_case(g)) {
            geos.push(g.trim().to_owned());
        }
    }
    let mut levels: Vec<u8> = Vec::new();
    let mut codes: Vec<String> = Vec::new();
    for g in &geos {
        let p = query::parse_pcode(cat, g)?;
        levels.push(p.level());
        codes.push(p.as_str().to_owned());
    }
    let same_level = levels.windows(2).all(|w| w[0] == w[1]).then(|| levels[0]);
    let names = crate::places::unit_names(pool, &codes).await?;
    let missing: Vec<&String> = codes.iter().filter(|c| !names.contains_key(*c)).collect();
    if !missing.is_empty() {
        let list: Vec<&str> = missing.iter().map(|s| s.as_str()).collect();
        return Err(CoreError::coded(
            ProblemCode::UnknownArea,
            format!("No unit {}.", list.join(", ")),
        )
        .with_item(ProblemItem::new(
            "geo",
            format!("unknown: {}", list.join(", ")),
        )));
    }
    let dims = q.dims.clone().filter(|s| !s.trim().is_empty());
    let mut out = Comparison {
        geos: codes
            .iter()
            .zip(&levels)
            .map(|(c, l)| CompareGeo {
                geo: c.clone(),
                name: names.get(c).cloned(),
                level: i16::from(*l),
            })
            .collect(),
        indicators: Vec::new(),
        rows: Vec::new(),
        notes: Vec::new(),
        rank_basis: RANK_BASIS.to_owned(),
        datasets: Vec::new(),
    };
    for id in &q.indicators {
        let s = query::series(
            pool,
            cat,
            id,
            &SeriesQuery {
                geos: codes.clone(),
                from: q.period.clone(),
                to: q.period.clone(),
                dims: dims.clone(),
                ..SeriesQuery::default()
            },
        )
        .await?;
        let ind = &s.indicator;
        if out.indicators.iter().any(|i| i.id == ind.id) {
            continue;
        }
        out.datasets.push(ind.dataset_id.clone());
        for d in s.series.iter().filter_map(|l| l.source_dataset.as_ref()) {
            if !out.datasets.contains(d) {
                out.datasets.push(d.clone());
            }
        }
        out.indicators.push(CompareIndicator {
            id: ind.id.clone(),
            label: ind.label.clone(),
            unit: ind.unit.clone(),
            unit_label: ind.unit_label.clone(),
            unit_mult: ind.unit_mult,
            class: ind.class.clone(),
            dataset: ind.dataset_id.clone(),
        });
        // the latest point of every (geo, dims) line, grouped by dims
        let mut groups: BTreeMap<String, Vec<(&query::SeriesLine, &query::SeriesPoint)>> =
            BTreeMap::new();
        for l in &s.series {
            if let Some(p) = l.points.last() {
                groups.entry(dims_text(&l.dims)).or_default().push((l, p));
            }
        }
        if groups.is_empty() {
            out.notes.push(format!(
                "{id}: no values for these units{}",
                q.period
                    .as_deref()
                    .map(|p| format!(" in {p}"))
                    .unwrap_or_default()
            ));
            continue;
        }
        if groups.len() > MAX_COMPARE_DIMS {
            out.notes.push(format!(
                "{id}: {} dimension combinations, the first {MAX_COMPARE_DIMS} are compared (filter with dims)",
                groups.len()
            ));
        }
        for (gdims, mut members) in groups.into_iter().take(MAX_COMPARE_DIMS) {
            // requested order of the areas
            members.sort_by_key(|(l, _)| codes.iter().position(|c| *c == l.geo));
            let ranking: Option<(String, Vec<f64>)> = match same_level {
                Some(level) => {
                    let period = members.iter().map(|(_, p)| p.period.clone()).max();
                    query::map(
                        pool,
                        cat,
                        id,
                        &MapQuery {
                            level: i16::from(level),
                            period,
                            parent: None,
                            dims: (!gdims.is_empty()).then(|| gdims.clone()),
                        },
                    )
                    .await
                    .ok()
                    .map(|m| {
                        let v: Vec<f64> = m.values.iter().flatten().copied().collect();
                        (m.period, v)
                    })
                }
                None => None,
            };
            for (line, p) in members {
                let rank = ranking
                    .as_ref()
                    .zip(p.value)
                    .filter(|((period, _), _)| *period == p.period)
                    .map(|((_, vals), v)| (rank_of(vals, v, true), vals.len()));
                out.rows.push(CompareRow {
                    indicator: ind.id.clone(),
                    dims: dims_map(&gdims),
                    dims_key: gdims.clone(),
                    geo: line.geo.clone(),
                    geo_name: line.name.clone(),
                    period: p.period.clone(),
                    value: p.value,
                    lo: p.lo,
                    hi: p.hi,
                    basis: p.basis.clone(),
                    status: p.status.clone(),
                    obs_id: p.obs_id,
                    rank: rank.map(|r| r.0),
                    of: rank.map(|r| r.1),
                    completed_from: line.completed_from.clone(),
                    source_dataset: line.source_dataset.clone(),
                });
            }
        }
    }
    if same_level.is_none() {
        out.notes.push(
            "the areas are at different levels, so no ranks are given (ranks are within one level)"
                .to_owned(),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_share_ties() {
        let v = [10.0, 30.0, 30.0, 5.0];
        assert_eq!(rank_of(&v, 30.0, true), 1);
        assert_eq!(rank_of(&v, 10.0, true), 3);
        assert_eq!(rank_of(&v, 5.0, false), 1);
        assert_eq!(rank_of(&v, 30.0, false), 3);
    }

    #[test]
    fn limits_are_checked_first() {
        let q = |g: usize, i: usize| CompareQuery {
            geos: (0..g).map(|n| format!("LK{n}")).collect(),
            indicators: (0..i).map(|n| format!("x.{n}")).collect(),
            ..CompareQuery::default()
        };
        assert!(check_limits(&q(2, 1)).is_ok());
        assert!(check_limits(&q(25, 8)).is_ok());
        for (g, i, param) in [
            (1, 1, "geo"),
            (26, 1, "geo"),
            (2, 0, "indicators"),
            (2, 9, "indicators"),
        ] {
            match check_limits(&q(g, i)) {
                Err(CoreError::Coded(c)) => {
                    assert_eq!(c.code, ProblemCode::LimitExceeded);
                    assert_eq!(c.errors[0].parameter.as_deref(), Some(param));
                }
                other => panic!("{g}/{i}: {other:?}"),
            }
        }
    }
}

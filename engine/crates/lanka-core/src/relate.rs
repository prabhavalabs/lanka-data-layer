//! Do two things move together over time, and if not, what does move with
//! them? (`GET /v2/series/compare`, `GET /v2/series/related`, MCP
//! `compare_series` and `related_series`, `lanka compare|related`.)
//!
//! Levels of almost any two series correlate, because both grow. What is
//! compared is the change on the same period of the year before: per cent,
//! or points when the values are percentages themselves. The interval counts
//! only as many observations as the two series are worth
//! ([`lanka_stats::timeseries`]); a link whose interval holds zero is no link.
//!
//! The web page `/ask/compare` computes the same in the browser.

use std::collections::BTreeMap;

use futures::{StreamExt, TryStreamExt, stream};
use lanka_stats::timeseries::{Together, together};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::catalog::{Catalog, IndicatorInfo, SeriesInfo};
use crate::error::{CoreError, CoreResult};
use crate::problem::{ProblemCode, ProblemItem};
use crate::query::{self, SeriesQuery};
use crate::rows::dims_text;
use crate::series_key::{SeriesKey, SeriesRef, series_ref};

/// Fewest periods with a yearly change in both series.
pub const MIN_MONTHS: usize = 18;
pub const MIN_QUARTERS_OR_YEARS: usize = 12;
/// Related series need more, at a stricter level: with this many comparisons
/// one or two at 95 in 100 would be luck.
const MIN_RELATED: usize = 24;
const RELATED_LEVEL: f64 = 0.99;
const MAX_RELATED: usize = 10;

/// The monthly series `related` compares with: prices, money, trade and
/// tourism. The web page's list (`web-v2/src/features/ask/questions.ts`).
const CANDIDATES: &[(&str, &str, &[&str])] = &[
    (
        "econ.cpi.ccpi_index",
        "coicop_group",
        &["total", "food", "nonfood", "04", "07", "06", "10"],
    ),
    (
        "price.wfp_median",
        "pricetype:retail,commodity",
        &[
            "wfp_potatoes_local",
            "wfp_potatoes_imported",
            "wfp_onions_imported",
            "wfp_onions_red_local",
            "wfp_carrots",
            "wfp_beans",
            "wfp_tomatoes",
            "wfp_cabbage",
            "wfp_eggplants",
            "wfp_chili_red_dry_raw",
            "wfp_lentils",
            "wfp_rice_white",
            "wfp_bananas",
            "wfp_papaya",
            "wfp_pineapples",
            "wfp_fish_skipjack_tuna",
            "wfp_fish_yellowfin_tuna",
            "wfp_fish_dry_sprats",
        ],
    ),
    (
        "mon.interest_rate",
        "interest_rate",
        &["awnlr", "awnfdr", "tbill_3m"],
    ),
    ("fx.rate_monthly_avg", "currency", &["USD", "JPY", "INR"]),
    (
        "re.asking_price_index",
        "property_type",
        &["houses", "lands", "condominiums"],
    ),
    (
        "trade.exports_usd",
        "category",
        &["total", "x_garments", "x_tea", "x_spices"],
    ),
    (
        "trade.imports_usd",
        "category",
        &["total", "m_fuel", "m_personal_vehicles"],
    ),
    ("tour.arrivals", "source_country", &["total"]),
    ("tour.earnings_usd", "", &[""]),
    ("econ.remittances_usd", "", &[""]),
];

/// One period of both series.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Pair {
    #[schema(example = "2025-09")]
    pub period: String,
    /// Change of `a` on the same period of the year before.
    pub a: f64,
    /// Change of `b`.
    pub b: f64,
}

/// One side of the comparison.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Side {
    #[serde(flatten)]
    pub series: SeriesRef,
    /// `percent`, or `points` for values that are percentages themselves.
    #[schema(example = "percent")]
    pub change_in: String,
    /// Its values over the compared time, a year before included.
    pub values: Vec<Value>,
    /// What its dataset cannot tell you.
    pub limits: Vec<String>,
}

/// A value as published.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Value {
    pub period: String,
    pub value: f64,
}

/// How closely two series move together.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Link {
    /// Pearson's r of the yearly changes, −1 to 1.
    #[schema(example = 0.84)]
    pub r: f64,
    /// 95 in 100 (related series: 99 in 100) that the true value is inside.
    pub interval: [f64; 2],
    pub interval_level: f64,
    /// `none` (the interval holds zero) | `weak` | `moderate` | `strong`
    #[schema(example = "strong")]
    pub strength: String,
    /// `same` | `opposite`; null without a link.
    pub direction: Option<String>,
    /// Periods compared.
    pub periods: usize,
    /// Independent observations they are worth: neighbouring periods repeat each other.
    pub worth: f64,
    pub from: String,
    pub to: String,
}

/// The comparison of two series over time.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SeriesComparison {
    /// The finding in one sentence.
    pub answer: String,
    pub link: Link,
    pub a: Side,
    pub b: Side,
    /// SDMX frequency compared at.
    pub frequency: String,
    /// The yearly changes of both, oldest first.
    pub pairs: Vec<Pair>,
    /// How to read it.
    pub notes: Vec<String>,
}

/// A series that moves with the one asked about.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RelatedSeries {
    #[serde(flatten)]
    pub series: SeriesRef,
    pub link: Link,
}

/// What moves with a series.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Related {
    pub series: SeriesRef,
    /// Closest first; empty when nothing passes.
    pub related: Vec<RelatedSeries>,
    /// Series it was compared with.
    pub compared_with: usize,
    pub notes: Vec<String>,
}

const NOT_A_CAUSE: &str = "Moving together is not a cause: both can follow a third thing, such as the exchange rate or the 2022 crisis.";

/// A series read for a comparison.
struct Line {
    about: SeriesRef,
    points: bool,
    values: BTreeMap<String, f64>,
}

/// The held series a key names: every dimension given, or the only one left.
fn resolve<'c>(
    cat: &'c Catalog,
    param: &str,
    key: &SeriesKey,
) -> CoreResult<(&'c IndicatorInfo, SeriesInfo)> {
    cat.check_indicator(&key.indicator)?;
    let Some(i) = cat.indicators.get(&key.indicator) else {
        return Err(CoreError::coded(
            ProblemCode::UnknownIndicator,
            format!(
                "`{param}`: there is no indicator \"{}\"; /v2/search?q= finds series by words.",
                key.indicator
            ),
        ));
    };
    let held = cat.series.of.get(&i.id).map_or(&[][..], Vec::as_slice);
    let want = cat.dims.canonicalise(&key.dims);
    let fits: Vec<&SeriesInfo> = held
        .iter()
        .filter(|s| {
            let text = cat.dims.text(s.dims_key).unwrap_or_default();
            want.iter()
                .all(|(k, v)| text.split(';').any(|p| p.split_once('=') == Some((k, v))))
        })
        .collect();
    let one = match fits[..] {
        [one] => one.clone(),
        [] => {
            return Err(CoreError::coded(
                ProblemCode::NotFound,
                format!("`{param}`: nothing is held for {key}."),
            )
            .with_item(names(cat, param, i, held.iter())));
        }
        _ => {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!(
                    "`{param}`: {} series of {} fit; name one of them.",
                    fits.len(),
                    i.id
                ),
            )
            .with_item(names(cat, param, i, fits.iter().copied())));
        }
    };
    let geo = key.geo.clone().unwrap_or_else(|| one.geo.clone());
    Ok((i, SeriesInfo { geo, ..one }))
}

fn names<'s>(
    cat: &Catalog,
    param: &str,
    i: &IndicatorInfo,
    held: impl Iterator<Item = &'s SeriesInfo>,
) -> ProblemItem {
    let valid: Vec<String> = held
        .take(25)
        .map(|s| series_ref(cat, i, s).series)
        .collect();
    ProblemItem::new(param, "one of the series held").extra("valid", serde_json::json!(valid))
}

/// Values that are percentages change by points, and so does what can be negative.
fn in_points(unit: Option<&str>, values: &BTreeMap<String, f64>) -> bool {
    unit == Some("%") || values.values().any(|v| *v <= 0.0)
}

async fn read(
    pool: &PgPool,
    cat: &Catalog,
    i: &IndicatorInfo,
    s: &SeriesInfo,
    from: Option<&str>,
    to: Option<&str>,
) -> CoreResult<Line> {
    let about = series_ref(cat, i, s);
    let found = query::series(
        pool,
        cat,
        &i.id,
        &SeriesQuery {
            geos: vec![s.geo.clone()],
            // the year before the first compared period is needed too
            from: from.map(year_before).transpose()?,
            to: to.map(str::to_owned),
            dims: Some(dims_text(&about.dims)).filter(|d| !d.is_empty()),
            labels: false,
        },
    )
    .await?;
    let values: BTreeMap<String, f64> = found
        .series
        .iter()
        .filter(|l| l.dims == about.dims)
        .flat_map(|l| &l.points)
        // a forecast is not something that happened
        .filter(|p| p.basis != "forecast")
        .filter_map(|p| Some((p.period.clone(), p.value?)))
        .collect();
    Ok(Line {
        points: in_points(i.unit.as_deref(), &values),
        about,
        values,
    })
}

/// `2025-09` → `2024-09`, `2025-Q3` → `2024-Q3`.
fn year_before(period: &str) -> CoreResult<String> {
    period
        .get(..4)
        .and_then(|y| y.parse::<i32>().ok())
        .map(|y| format!("{}{}", y - 1, &period[4..]))
        .ok_or_else(|| {
            CoreError::bad_request(format!(
                "period \"{period}\": expected YYYY, YYYY-Qn or YYYY-MM"
            ))
        })
}

/// The change of each period on the same one of the year before.
fn yearly(values: &BTreeMap<String, f64>, points: bool) -> BTreeMap<String, f64> {
    values
        .iter()
        .filter_map(|(p, v)| {
            let was = values.get(&year_before(p).ok()?)?;
            let change = if points {
                v - was
            } else {
                (v / was - 1.0) * 100.0
            };
            change.is_finite().then(|| (p.clone(), change))
        })
        .collect()
}

/// The mean of each quarter or year with all of its months or quarters.
fn coarser(values: &BTreeMap<String, f64>, from: char, to: char) -> BTreeMap<String, f64> {
    let whole = match (from, to) {
        ('M', 'Q') => 3,
        ('Q', 'A') => 4,
        _ => 12,
    };
    let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for (p, v) in values {
        let key = match (to, p.get(5..7).and_then(|m| m.parse::<u32>().ok())) {
            ('Q', Some(m)) => format!("{}-Q{}", &p[..4], m.div_ceil(3)),
            _ => p[..4].to_owned(),
        };
        groups.entry(key).or_default().push(*v);
    }
    groups
        .into_iter()
        .filter(|(_, v)| v.len() == whole)
        .map(|(k, v)| {
            #[allow(clippy::cast_precision_loss)]
            let n = v.len() as f64;
            (k, v.iter().sum::<f64>() / n)
        })
        .collect()
}

fn rank(f: char) -> Option<u8> {
    Some(match f {
        'M' => 0,
        'Q' => 1,
        'A' => 2,
        _ => return None,
    })
}

fn strength(t: &Together) -> &'static str {
    if t.ci[0] <= 0.0 && t.ci[1] >= 0.0 {
        "none"
    } else if t.r.abs() < 0.3 {
        "weak"
    } else if t.r.abs() < 0.6 {
        "moderate"
    } else {
        "strong"
    }
}

fn link(t: &Together, from: &str, to: &str) -> Link {
    let round = |v: f64| (v * 1000.0).round() / 1000.0;
    let strength = strength(t);
    Link {
        r: round(t.r),
        interval: [round(t.ci[0]), round(t.ci[1])],
        interval_level: t.ci_level,
        strength: strength.to_owned(),
        direction: (strength != "none")
            .then(|| if t.r > 0.0 { "same" } else { "opposite" }.to_owned()),
        periods: t.n,
        worth: (t.effective_n * 10.0).round() / 10.0,
        from: from.to_owned(),
        to: to.to_owned(),
    }
}

fn pairs(a: &BTreeMap<String, f64>, b: &BTreeMap<String, f64>) -> Vec<Pair> {
    a.iter()
        .filter_map(|(p, x)| {
            Some(Pair {
                period: p.clone(),
                a: *x,
                b: *b.get(p)?,
            })
        })
        .collect()
}

fn linked(pairs: &[Pair], level: f64) -> Option<Link> {
    let (x, y): (Vec<f64>, Vec<f64>) = pairs.iter().map(|p| (p.a, p.b)).unzip();
    let t = together(&x, &y, level)?;
    Some(link(&t, &pairs.first()?.period, &pairs.last()?.period))
}

/// Compares two series, each named as in [`SeriesKey`].
pub async fn compare(
    pool: &PgPool,
    cat: &Catalog,
    a: &str,
    b: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> CoreResult<SeriesComparison> {
    let (ka, kb) = (SeriesKey::parse("a", a)?, SeriesKey::parse("b", b)?);
    let ((ia, sa), (ib, sb)) = (resolve(cat, "a", &ka)?, resolve(cat, "b", &kb)?);
    let freq = |i: &IndicatorInfo| i.freq.chars().next().unwrap_or('P');
    let (fa, fb) = (freq(ia), freq(ib));
    let (Some(ra), Some(rb)) = (rank(fa), rank(fb)) else {
        let i = if rank(fa).is_none() { ia } else { ib };
        return Err(CoreError::coded(
            ProblemCode::InvalidParameter,
            format!(
                "{} is not monthly, quarterly or yearly; only those can be compared over time.",
                i.id
            ),
        ));
    };
    let common = if ra >= rb { fa } else { fb };
    let (mut a, mut b) = tokio::try_join!(
        read(pool, cat, ia, &sa, from, to),
        read(pool, cat, ib, &sb, from, to)
    )?;
    if a.about.series == b.about.series {
        return Err(CoreError::bad_request("`a` and `b` are the same series"));
    }
    let mut notes = Vec::new();
    for (line, f) in [(&mut a, fa), (&mut b, fb)] {
        if f != common {
            line.values = coarser(&line.values, f, common);
            notes.push(format!(
                "{} is averaged over each {} to fit the other series.",
                line.about.label,
                if common == 'Q' { "quarter" } else { "year" }
            ));
        }
    }
    let least = if common == 'M' {
        MIN_MONTHS
    } else {
        MIN_QUARTERS_OR_YEARS
    };
    let pairs = pairs(&yearly(&a.values, a.points), &yearly(&b.values, b.points));
    let Some(link) = linked(&pairs, 0.95).filter(|_| pairs.len() >= least) else {
        return Err(CoreError::coded(
            ProblemCode::NotInCoverage,
            format!(
                "Too little time in common to compare: {} periods with a change on the year before in both, at least {least} are needed.",
                pairs.len()
            ),
        ));
    };
    notes.push(format!(
        "Compared is the change on the same {} of the year before, not the values: two growing series always look alike.",
        match common {
            'M' => "month",
            'Q' => "quarter",
            _ => "period",
        }
    ));
    notes.push(NOT_A_CAUSE.to_owned());
    let answer = sentence(&a.about.label, &b.about.label, &link);
    let first = year_before(&link.from)?;
    let side = |l: Line| Side {
        change_in: if l.points { "points" } else { "percent" }.to_owned(),
        limits: cat
            .datasets
            .get(&l.about.dataset)
            .map(|d| d.limits.clone())
            .unwrap_or_default(),
        values: l
            .values
            .into_iter()
            .filter(|(p, _)| *p >= first && *p <= link.to)
            .map(|(period, value)| Value { period, value })
            .collect(),
        series: l.about,
    };
    Ok(SeriesComparison {
        answer,
        a: side(a),
        b: side(b),
        frequency: common.to_string(),
        pairs: pairs
            .into_iter()
            .map(|p| Pair {
                a: (p.a * 100.0).round() / 100.0,
                b: (p.b * 100.0).round() / 100.0,
                ..p
            })
            .collect(),
        notes,
        link,
    })
}

fn sentence(a: &str, b: &str, l: &Link) -> String {
    let when = format!(
        "{} to {}, {} periods worth about {:.0} independent ones",
        l.from, l.to, l.periods, l.worth
    );
    let size = format!(
        "r = {:.2}, {:.0} in 100 between {:.2} and {:.2}",
        l.r,
        l.interval_level * 100.0,
        l.interval[0],
        l.interval[1]
    );
    match l.direction.as_deref() {
        None => format!(
            "No clear link between \"{a}\" and \"{b}\" ({size}; {when}). The range holds zero, so the data cannot tell a link from chance."
        ),
        Some(d) => format!(
            "\"{a}\" and \"{b}\" show a {} link and move in {} ({size}; {when}).",
            l.strength,
            if d == "same" {
                "the same direction"
            } else {
                "opposite directions"
            }
        ),
    }
}

/// What moves with a monthly series, among prices, money, trade and tourism.
pub async fn related(pool: &PgPool, cat: &Catalog, series: &str) -> CoreResult<Related> {
    let key = SeriesKey::parse("series", series)?;
    let (i, s) = resolve(cat, "series", &key)?;
    if i.freq != "M" {
        return Err(CoreError::coded(
            ProblemCode::InvalidParameter,
            format!(
                "{} is not monthly; related series are looked for among monthly ones.",
                i.id
            ),
        ));
    }
    let asked = read(pool, cat, i, &s, None, None).await?;
    let changes = yearly(&asked.values, asked.points);
    let mut others: Vec<(&IndicatorInfo, SeriesInfo)> = Vec::new();
    for (id, dim, codes) in CANDIDATES {
        // the parts of the price index move with the whole by making
        if *id == i.id && *id == "econ.cpi.ccpi_index" {
            continue;
        }
        for code in *codes {
            let text = if dim.is_empty() {
                (*id).to_owned()
            } else {
                format!("{id}/{dim}:{code}")
            };
            // a candidate this release does not hold is left out
            let found = SeriesKey::parse("series", &text).and_then(|k| resolve(cat, "series", &k));
            if let Ok((oi, os)) = found
                && !(oi.id == i.id && os.dims_key == s.dims_key)
            {
                others.push((oi, os));
            }
        }
    }
    // a few at a time: one request must not take every connection
    let reads: Vec<_> = others
        .iter()
        .map(|(oi, os)| read(pool, cat, oi, os, None, None))
        .collect();
    let lines: Vec<Line> = stream::iter(reads).buffered(4).try_collect().await?;
    let mut found: Vec<RelatedSeries> = lines
        .into_iter()
        .filter_map(|l| {
            let p = pairs(&changes, &yearly(&l.values, l.points));
            let link = linked(&p, RELATED_LEVEL).filter(|_| p.len() >= MIN_RELATED)?;
            (link.strength != "none").then_some(RelatedSeries {
                series: l.about,
                link,
            })
        })
        .collect();
    found.sort_by(|x, y| y.link.r.abs().total_cmp(&x.link.r.abs()));
    found.truncate(MAX_RELATED);
    let mut notes = Vec::new();
    if found.is_empty() {
        notes.push(format!(
            "None of the {} series moves with it clearly enough to rule out chance.",
            others.len()
        ));
    }
    notes.push(format!(
        "{} series were tried, so each link has to hold at 99 in 100; still, one can be luck.",
        others.len()
    ));
    notes.push(NOT_A_CAUSE.to_owned());
    Ok(Related {
        series: asked.about,
        related: found,
        compared_with: others.len(),
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(v: &[(&str, f64)]) -> BTreeMap<String, f64> {
        v.iter().map(|(p, x)| ((*p).to_owned(), *x)).collect()
    }

    #[test]
    fn yearly_changes() {
        let v = line(&[("2024-01", 100.0), ("2024-02", 50.0), ("2025-01", 110.0)]);
        let c = yearly(&v, false);
        assert_eq!(c.len(), 1, "{c:?}");
        assert!((c["2025-01"] - 10.0).abs() < 1e-9);
        assert!((yearly(&v, true)["2025-01"] - 10.0).abs() < 1e-9);
        assert_eq!(year_before("2025-Q3").expect("quarter"), "2024-Q3");
        assert!(year_before("x").is_err());
    }

    #[test]
    fn months_to_whole_quarters_and_years() {
        let m: BTreeMap<String, f64> = (1..=11)
            .map(|k| (format!("2025-{k:02}"), f64::from(k)))
            .collect();
        let q = coarser(&m, 'M', 'Q');
        assert_eq!(
            q.keys().collect::<Vec<_>>(),
            ["2025-Q1", "2025-Q2", "2025-Q3"]
        );
        assert!((q["2025-Q2"] - 5.0).abs() < 1e-9);
        assert!(coarser(&m, 'M', 'A').is_empty(), "December is missing");
        let y = coarser(
            &line(&[
                ("2025-Q1", 1.0),
                ("2025-Q2", 2.0),
                ("2025-Q3", 3.0),
                ("2025-Q4", 6.0),
            ]),
            'Q',
            'A',
        );
        assert!((y["2025"] - 3.0).abs() < 1e-9);
    }

    #[test]
    fn percentages_change_by_points() {
        assert!(in_points(Some("%"), &line(&[("2025", 5.0)])));
        assert!(in_points(None, &line(&[("2025", -5.0)])));
        assert!(!in_points(Some("LKR/kg"), &line(&[("2025", 5.0)])));
    }

    #[test]
    fn the_sentence_says_when_there_is_no_link() {
        let t = Together {
            n: 27,
            effective_n: 7.0,
            r: -0.23,
            ci: [-0.75, 0.47],
            ci_level: 0.95,
        };
        let l = link(&t, "2023-07", "2025-09");
        assert_eq!((l.strength.as_str(), &l.direction), ("none", &None));
        assert!(sentence("a", "b", &l).starts_with("No clear link"));
        let t = Together {
            r: 0.84,
            ci: [0.63, 0.94],
            ..t
        };
        let l = link(&t, "2023-01", "2026-11");
        assert_eq!(l.direction.as_deref(), Some("same"));
        assert!(sentence("a", "b", &l).contains("strong link"));
    }
}

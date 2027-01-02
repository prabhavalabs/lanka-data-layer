//! One series in one word: `price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail@LK`.
//!
//! `<indicator>[/<dimension>:<code>,…][@<area>]`; without an area it is the
//! whole country. None of its characters needs quoting in a shell or a URL
//! query, so what a search prints can be pasted into the next call.

use std::collections::BTreeMap;
use std::fmt;

use serde::Serialize;
use utoipa::ToSchema;

use crate::catalog::{Catalog, IndicatorInfo, SeriesInfo};
use crate::dims::Dims;
use crate::error::{CoreError, CoreResult};
use crate::period::Period;
use crate::problem::{ProblemCode, ProblemItem};
use crate::rows::dims_map;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesKey {
    pub indicator: String,
    pub dims: Dims,
    /// `None`: the whole country.
    pub geo: Option<String>,
}

impl SeriesKey {
    /// Parses the text form; `param` names the argument in the problem.
    pub fn parse(param: &str, text: &str) -> CoreResult<Self> {
        let bad = |why: String| {
            CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`{param}` is not a series: {why}."),
            )
            .with_item(ProblemItem::new(
                param,
                "expected indicator/dimension:code,…@area, e.g. fx.rate_monthly_avg/currency:USD",
            ))
        };
        let text = text.trim();
        let (rest, geo) = match text.rsplit_once('@') {
            Some((r, g)) if !g.trim().is_empty() => (r, Some(g.trim().to_owned())),
            Some((r, _)) => (r, None),
            None => (text, None),
        };
        let (indicator, dims) = rest.split_once('/').unwrap_or((rest, ""));
        if indicator.trim().is_empty() {
            return Err(bad("it names no indicator".to_owned()));
        }
        Ok(Self {
            indicator: indicator.trim().to_owned(),
            dims: Dims::parse(dims).map_err(|e| bad(e.to_string()))?,
            geo,
        })
    }
}

impl fmt::Display for SeriesKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.indicator)?;
        for (i, (k, v)) in self.dims.iter().enumerate() {
            write!(f, "{}{k}:{v}", if i == 0 { '/' } else { ',' })?;
        }
        if let Some(g) = &self.geo {
            write!(f, "@{g}")?;
        }
        Ok(())
    }
}

/// A series as search and comparisons name it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SeriesRef {
    /// The series in one word, as `a` and `b` of `/v2/series/compare` take it.
    #[schema(example = "fx.rate_monthly_avg/currency:USD@LK")]
    pub series: String,
    #[schema(example = "Monthly average exchange rate: US dollar")]
    pub label: String,
    #[schema(example = "fx.rate_monthly_avg")]
    pub indicator: String,
    #[schema(value_type = crate::Dims)]
    pub dims: BTreeMap<String, String>,
    /// The area it is read at.
    #[schema(example = "LK")]
    pub geo: String,
    /// Areas it is held for.
    #[schema(example = 1)]
    pub areas: i64,
    pub unit: Option<String>,
    /// SDMX frequency code (A, Q, M …).
    pub frequency: String,
    /// Newest period held.
    #[schema(example = "2026-11")]
    pub last_period: Option<String>,
    /// official | third_party | derived | estimated
    pub class: String,
    pub dataset: String,
}

/// `Monthly average exchange rate: US dollar`, from the names of the codes.
#[must_use]
pub fn label_of(cat: &Catalog, i: &IndicatorInfo, dims: &BTreeMap<String, String>) -> String {
    let codes: Vec<&str> = i
        .dims
        .iter()
        .filter_map(|d| dims.get(d).map(|c| (d, c)))
        .map(|(d, c)| cat.series.label(&i.id, d, c).unwrap_or(c))
        .collect();
    if codes.is_empty() {
        i.label.clone()
    } else {
        format!("{}: {}", i.label, codes.join(", "))
    }
}

/// The reference of one held series.
#[must_use]
pub fn series_ref(cat: &Catalog, i: &IndicatorInfo, s: &SeriesInfo) -> SeriesRef {
    let text = cat.dims.text(s.dims_key).unwrap_or_default();
    let dims = dims_map(text);
    let last_period = i.frequency().ok().and_then(|f| {
        let cal = &cat.profile.as_deref()?.calendars;
        Period::new(f, s.last, cal).ok().map(|p| p.render(cal))
    });
    SeriesRef {
        series: SeriesKey {
            indicator: i.id.clone(),
            dims: Dims::from_pairs(dims.iter()).unwrap_or_default(),
            geo: Some(s.geo.clone()),
        }
        .to_string(),
        label: label_of(cat, i, &dims),
        indicator: i.id.clone(),
        dims,
        geo: s.geo.clone(),
        areas: s.areas,
        unit: i.unit_label.clone().or_else(|| i.unit.clone()),
        frequency: i.freq.clone(),
        last_period,
        class: i.class.clone(),
        dataset: i.dataset_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_and_back() {
        for t in [
            "econ.remittances_usd",
            "re.asking_price_index/property_type:houses@LK11",
            "price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail@LK",
        ] {
            assert_eq!(SeriesKey::parse("a", t).expect(t).to_string(), t);
        }
        let k = SeriesKey::parse("a", " x.y/b=2;a=1 ").expect("canonical dims");
        assert_eq!(k.to_string(), "x.y/a:1,b:2");
        for t in ["", "/a:1", "x/nope", "@LK"] {
            assert!(SeriesKey::parse("a", t).is_err(), "{t:?}");
        }
    }
}

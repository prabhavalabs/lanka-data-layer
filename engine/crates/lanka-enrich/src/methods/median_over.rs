//! `median_over@1` — the median of an indicator across one dimension.
//!
//! For a series whose dimension names a place inside the unit it is
//! reported at (WFP prices: one series per market, each market in one
//! district), each unit gets the median over that dimension, per period and
//! per combination of the other dimensions:
//!
//! ```yaml
//! with:
//!   input: prices
//!   dim: market          # dropped from the output
//!   national: true       # also the median over every member, at level 0
//! ```
//!
//! The median of an even count is the mean of the two middle values. Rows
//! without a value are left out; a group with no value gets no row (never a
//! zero). Each output row lists the input rows it is the median of.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use chrono::NaiveDate;
use lanka_core::{Basis, Dims, Flags, Freq};
use serde_json::{Value, json};

use crate::method::{
    Contrib, ContribKind, Method, MethodCtx, MethodInfo, MethodReport, OutRow, OutputSink,
    PortKind, PortSpec, PortUse, Role, Row, UncertaintyKind, Version, param_str,
};

pub struct MedianOver;

static INFO: MethodInfo = MethodInfo {
    id: "median_over",
    version: Version::new(1, 0, 0),
    summary: "Median of an indicator across one dimension, per unit, period and other dimensions",
    citation: "WFP VAM market monitoring: district and national median prices",
    inputs: &[PortSpec {
        name: "input",
        kind: PortKind::Indicators,
        required: true,
    }],
    params: r#"{
      "$schema": "https://json-schema.org/draft/2020-12/schema",
      "type": "object", "additionalProperties": false, "required": ["input", "dim"],
      "properties": {
        "input": {"type": "string"},
        "dim": {"type": "string"},
        "national": {"type": "boolean"}
      }
    }"#,
    output_basis: Basis::Computed,
    uncertainty: UncertaintyKind::None,
    mandatory_flags: Flags::EMPTY,
    tools: &[],
    partial_recompute: false,
};

/// (indicator, geo, level, freq, start, dims without `dim`)
type Slot = (String, String, i16, Freq, NaiveDate, String);

/// The median of `v` (sorted in place); `None` when it is empty.
#[must_use]
pub fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        f64::midpoint(v[n / 2 - 1], v[n / 2])
    })
}

#[async_trait]
impl Method for MedianOver {
    fn info(&self) -> &MethodInfo {
        &INFO
    }

    fn ports(&self, params: &Value) -> Result<Vec<PortUse>> {
        Ok(vec![PortUse {
            reference: param_str(params, "input")?.to_owned(),
            kind: PortKind::Indicators,
            indicators: Vec::new(),
        }])
    }

    async fn run(
        &self,
        ctx: &MethodCtx<'_>,
        params: &Value,
        out: &mut dyn OutputSink,
    ) -> Result<MethodReport> {
        let port = param_str(params, "input")?;
        let dim = param_str(params, "dim")?;
        let national = params
            .get("national")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let country = if national {
            let units = ctx.inputs.units().await?;
            Some(
                units
                    .list
                    .iter()
                    .find(|u| u.level == 0)
                    .map(|u| u.code.clone())
                    .context("national: the boundary set has no level-0 unit")?,
            )
        } else {
            None
        };

        let rows = ctx.inputs.obs(port).await?;
        let port_name: Arc<str> = Arc::from(port);
        let mut groups: BTreeMap<Slot, (Vec<f64>, Vec<Contrib>)> = BTreeMap::new();
        let mut read = 0u64;
        for (i, r) in rows.iter().enumerate() {
            let dims = Dims::parse(&r.dims)?;
            ensure!(
                dims.get(dim).is_some(),
                "{} {} at {}: no {dim}",
                r.indicator,
                r.dims,
                r.geo
            );
            let Some(v) = r.value else { continue };
            read += 1;
            let rest = Dims::from_pairs(dims.iter().filter(|(k, _)| *k != dim))?.canonical();
            let contrib = Contrib {
                port: port_name.clone(),
                kind: ContribKind::Obs,
                idx: u32::try_from(i)?,
                role: Role::Term,
                weight: 1.0,
            };
            let mut slots = vec![(r.geo.clone(), r.level)];
            if let Some(c) = &country
                && r.level > 0
            {
                slots.push((c.clone(), 0));
            }
            for (geo, level) in slots {
                let g = groups
                    .entry((
                        r.indicator.clone(),
                        geo,
                        level,
                        r.freq,
                        r.start,
                        rest.clone(),
                    ))
                    .or_default();
                g.0.push(v);
                g.1.push(contrib.clone());
            }
        }

        let mut emitted = 0u64;
        for ((indicator, geo, level, freq, start, dims), (mut values, contrib)) in groups {
            let value = median(&mut values);
            out.row(OutRow {
                row: Row::computed(indicator, geo, level, freq, start, dims, value),
                contrib,
            })?;
            emitted += 1;
        }
        Ok(MethodReport {
            rows: emitted,
            diagnostics: json!({ "rows_read": read }),
        })
    }

    fn formula(&self, params: &Value, out: &OutRow) -> String {
        format!(
            "{}[{}, {}; {}] = median over {} of {} value(s)",
            out.row.indicator,
            out.row.geo,
            out.row.start,
            out.row.dims,
            params.get("dim").and_then(Value::as_str).unwrap_or("?"),
            out.contrib.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use lanka_core::Calendars;

    use super::*;
    use crate::method::{CollectSink, MemInputs, Unit, Units};

    fn row(geo: &str, market: &str, commodity: &str, v: Option<f64>) -> Row {
        Row::computed(
            "price",
            geo,
            2,
            Freq::M,
            NaiveDate::from_ymd_opt(2025, 9, 1).expect("date"),
            format!("commodity={commodity};market={market}"),
            v,
        )
    }

    fn unit(code: &str, level: i16, parent: Option<&str>) -> Unit {
        Unit {
            code: code.into(),
            level,
            parent: parent.map(Into::into),
            name: code.into(),
            area_km2: None,
        }
    }

    async fn run(rows: Vec<Row>, national: bool) -> Result<Vec<OutRow>> {
        let inputs = MemInputs {
            obs: HashMap::from([("in".to_owned(), Arc::new(rows))]),
            units: Arc::new(Units::new(vec![
                unit("ZZ", 0, None),
                unit("ZZ11", 2, Some("ZZ")),
                unit("ZZ12", 2, Some("ZZ")),
            ])),
            calendars: Calendars::default(),
            ..MemInputs::default()
        };
        let ctx = MethodCtx {
            inputs: &inputs,
            rng_seed: 0,
            as_of: NaiveDate::MIN,
            changed_keys: None,
        };
        let mut sink = CollectSink::default();
        MedianOver
            .run(
                &ctx,
                &json!({ "input": "in", "dim": "market", "national": national }),
                &mut sink,
            )
            .await?;
        Ok(sink.rows)
    }

    #[test]
    fn medians_of_odd_and_even_counts() {
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(&mut []), None);
    }

    #[tokio::test]
    async fn one_value_per_unit_and_commodity_without_the_market() {
        let out = run(
            vec![
                row("ZZ11", "a", "rice", Some(200.0)),
                row("ZZ11", "b", "rice", Some(220.0)),
                row("ZZ11", "c", "rice", None),
                row("ZZ12", "d", "rice", Some(300.0)),
                row("ZZ12", "d", "dhal", Some(400.0)),
            ],
            true,
        )
        .await
        .expect("run");
        let at = |geo: &str, commodity: &str| {
            out.iter()
                .find(|o| o.row.geo == geo && o.row.dims == format!("commodity={commodity}"))
                .map(|o| (o.row.level, o.row.value, o.contrib.len()))
        };
        // the market without a value is left out, not counted as zero
        assert_eq!(at("ZZ11", "rice"), Some((2, Some(210.0), 2)));
        assert_eq!(at("ZZ12", "rice"), Some((2, Some(300.0), 1)));
        // national: every market with a value, whichever district holds it
        assert_eq!(at("ZZ", "rice"), Some((0, Some(220.0), 3)));
        assert_eq!(at("ZZ", "dhal"), Some((0, Some(400.0), 1)));
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|o| !o.row.dims.contains("market")));
    }

    #[tokio::test]
    async fn without_national_only_the_reported_units() {
        let out = run(vec![row("ZZ11", "a", "rice", Some(1.0))], false)
            .await
            .expect("run");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].row.geo, "ZZ11");
    }

    #[tokio::test]
    async fn a_row_without_the_dimension_is_an_error() {
        let mut r = row("ZZ11", "a", "rice", Some(1.0));
        r.dims = "commodity=rice".into();
        let err = run(vec![r], false).await.expect_err("no market");
        assert!(err.to_string().contains("no market"), "{err}");
    }
}

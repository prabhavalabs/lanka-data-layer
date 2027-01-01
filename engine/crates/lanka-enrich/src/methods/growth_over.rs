//! `growth_over@1` — change of an indicator on the same period of an earlier year.
//!
//! Each value is compared with the value of the same series (indicator, unit
//! and dimensions) and the same season of `years` years before, in per cent:
//!
//! ```yaml
//! with:
//!   input: gdp
//!   years: 1                                # the default
//!   only: { price_basis: constant_2015 }    # rows holding these dimensions
//! ```
//!
//! A period without an earlier value, or with an earlier value that is not
//! above zero, gets no row: a rate of change from zero or from a negative
//! amount has no meaning. Each output row lists the two values it compares.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use chrono::{Months, NaiveDate};
use lanka_core::{Basis, Dims, Flags, Freq};
use serde_json::{Value, json};

use crate::method::{
    Contrib, ContribKind, Method, MethodCtx, MethodInfo, MethodReport, OutRow, OutputSink,
    PortKind, PortSpec, PortUse, Role, Row, UncertaintyKind, Version, param_str,
};

pub struct GrowthOver;

static INFO: MethodInfo = MethodInfo {
    id: "growth_over",
    version: Version::new(1, 0, 0),
    summary: "Change in per cent on the same period of an earlier year, per series",
    citation: "IMF, Quarterly National Accounts Manual (2017), ch. 8: year-on-year rates",
    inputs: &[PortSpec {
        name: "input",
        kind: PortKind::Indicators,
        required: true,
    }],
    params: r#"{
      "$schema": "https://json-schema.org/draft/2020-12/schema",
      "type": "object", "additionalProperties": false, "required": ["input"],
      "properties": {
        "input": {"type": "string"},
        "years": {"type": "integer", "minimum": 1, "maximum": 50},
        "only": {"type": "object", "additionalProperties": {"type": "string"}}
      }
    }"#,
    output_basis: Basis::Computed,
    uncertainty: UncertaintyKind::None,
    mandatory_flags: Flags::EMPTY,
    tools: &[],
    partial_recompute: false,
};

/// (indicator, geo, level, freq, dims): one series.
type Series = (String, String, i16, Freq, String);

/// The change from `before` to `now` in per cent; `None` unless `before` is above zero.
#[must_use]
pub fn growth(now: f64, before: f64) -> Option<f64> {
    (before > 0.0).then(|| (now / before - 1.0) * 100.0)
}

#[async_trait]
impl Method for GrowthOver {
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
        let years = params.get("years").and_then(Value::as_u64).unwrap_or(1);
        let back = Months::new(u32::try_from(years * 12).context("years")?);
        let only: Vec<(String, String)> = params
            .get("only")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default();

        let rows = ctx.inputs.obs(port).await?;
        let port_name: Arc<str> = Arc::from(port);
        let mut series: BTreeMap<Series, BTreeMap<NaiveDate, (f64, u32)>> = BTreeMap::new();
        for (i, r) in rows.iter().enumerate() {
            let dims = Dims::parse(&r.dims)?;
            if only.iter().any(|(k, v)| dims.get(k) != Some(v.as_str())) {
                continue;
            }
            let Some(v) = r.value else { continue };
            let key = (
                r.indicator.clone(),
                r.geo.clone(),
                r.level,
                r.freq,
                dims.canonical(),
            );
            let twice = series
                .entry(key)
                .or_default()
                .insert(r.start, (v, u32::try_from(i)?));
            ensure!(
                twice.is_none(),
                "{} {} at {}: two values for {}",
                r.indicator,
                r.dims,
                r.geo,
                r.start
            );
        }
        ensure!(!series.is_empty(), "{port}: no row matches `only`");

        let (mut emitted, mut without_base) = (0u64, 0u64);
        for ((indicator, geo, level, freq, dims), points) in &series {
            for (start, (now, now_idx)) in points {
                let base = start.checked_sub_months(back).and_then(|d| points.get(&d));
                let Some((value, before_idx)) =
                    base.and_then(|(before, idx)| growth(*now, *before).map(|g| (g, *idx)))
                else {
                    without_base += 1;
                    continue;
                };
                let contrib = |idx, role, weight| Contrib {
                    port: port_name.clone(),
                    kind: ContribKind::Obs,
                    idx,
                    role,
                    weight,
                };
                out.row(OutRow {
                    row: Row::computed(
                        indicator.clone(),
                        geo.clone(),
                        *level,
                        *freq,
                        *start,
                        dims.clone(),
                        Some(value),
                    ),
                    contrib: vec![
                        contrib(*now_idx, Role::Numerator, 1.0),
                        contrib(before_idx, Role::Denominator, 1.0),
                    ],
                })?;
                emitted += 1;
            }
        }
        Ok(MethodReport {
            rows: emitted,
            diagnostics: json!({ "series": series.len(), "without_base": without_base }),
        })
    }

    fn formula(&self, params: &Value, out: &OutRow) -> String {
        format!(
            "{}[{}, {}; {}] = (value / value {} year(s) before - 1) x 100",
            out.row.indicator,
            out.row.geo,
            out.row.start,
            out.row.dims,
            params.get("years").and_then(Value::as_u64).unwrap_or(1)
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::method::{CollectSink, MemInputs};

    fn row(year: i32, month: u32, dims: &str, v: Option<f64>) -> Row {
        Row::computed(
            "gdp",
            "ZZ",
            0,
            Freq::Q,
            NaiveDate::from_ymd_opt(year, month, 1).expect("date"),
            dims,
            v,
        )
    }

    async fn run(rows: Vec<Row>, params: Value) -> Result<Vec<OutRow>> {
        let inputs = MemInputs {
            obs: HashMap::from([("in".to_owned(), Arc::new(rows))]),
            ..MemInputs::default()
        };
        let ctx = MethodCtx {
            inputs: &inputs,
            rng_seed: 0,
            as_of: NaiveDate::MIN,
            changed_keys: None,
        };
        let mut sink = CollectSink::default();
        GrowthOver.run(&ctx, &params, &mut sink).await?;
        Ok(sink.rows)
    }

    /// Sri Lanka, third quarter: Rs 3,329,201 m in 2025, Rs 3,414,446 m in 2026: 2.6 %.
    #[tokio::test]
    async fn compares_with_the_same_quarter_of_the_year_before() {
        let out = run(
            vec![
                row(2025, 4, "basis=real", Some(9.0)),
                row(2025, 7, "basis=real", Some(3_329_201.0)),
                row(2026, 7, "basis=real", Some(3_414_446.0)),
                row(2025, 7, "basis=nominal", Some(1.0)),
                row(2026, 7, "basis=nominal", Some(2.0)),
            ],
            json!({ "input": "in", "only": { "basis": "real" } }),
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 1, "one quarter has a year before it");
        assert!((out[0].row.value.expect("value") - 2.5605).abs() < 1e-3);
        assert_eq!(out[0].row.dims, "basis=real");
        let used: Vec<_> = out[0].contrib.iter().map(|c| (c.idx, c.role)).collect();
        assert_eq!(used, [(2, Role::Numerator), (1, Role::Denominator)]);
    }

    #[tokio::test]
    async fn a_missing_zero_or_negative_base_gives_no_rate() {
        let out = run(
            vec![
                row(2023, 1, "", Some(0.0)),
                row(2024, 1, "", Some(5.0)),
                row(2025, 1, "", None),
                row(2026, 1, "", Some(-1.0)),
                row(2027, 1, "", Some(4.0)),
            ],
            json!({ "input": "in" }),
        )
        .await
        .expect("run");
        assert!(out.is_empty(), "{:?}", out.len());
    }

    #[tokio::test]
    async fn compares_over_several_years() {
        let out = run(
            vec![row(2020, 1, "", Some(100.0)), row(2025, 1, "", Some(150.0))],
            json!({ "input": "in", "years": 5 }),
        )
        .await
        .expect("run");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].row.value, Some(50.0));
    }

    #[tokio::test]
    async fn a_filter_that_matches_nothing_is_an_error() {
        let err = run(
            vec![row(2025, 1, "basis=real", Some(1.0))],
            json!({ "input": "in", "only": { "basis": "reel" } }),
        )
        .await
        .expect_err("nothing matches");
        assert!(err.to_string().contains("no row matches"), "{err}");
    }
}

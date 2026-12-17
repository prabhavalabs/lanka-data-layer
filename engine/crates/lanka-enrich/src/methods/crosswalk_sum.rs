//! `crosswalk_sum@1` — sum rows into groups that a crosswalk names by what the
//! source printed: budget heads into sectors, where a head number can denote
//! another institution in another book.
//!
//! ```yaml
//! with:
//!   input: heads
//!   code_dim: head                    # the code the crosswalk classifies
//!   group_dim: budget_sector          # output dimension of the group
//!   split_dim: expenditure_type       # kept, with a total over it
//!   exclude: "head=total"             # printed totals are not summed again
//!   by_split: { debt_amortization: debt_repayment }  # these splits go to this group
//!   crosswalk: crosswalks/budget-head-sector.csv
//! ```
//!
//! A row is matched on (edition it was read from, code, printed label); the
//! label is compared on its letters and digits only, after the printed head
//! number and page numerals are removed. **Every row must match**: an edition
//! that prints a new name fails the recipe until it is classified.
//!
//! Output, per input indicator, geography and period, with `code_dim=total`:
//! each group by split and by `split_dim=total`, and the grand total
//! (`group_dim=total`); and, for drill-down, each group's members
//! (`code_dim=<code>`, `split_dim=total`). A sum with a missing member is
//! `missing`, never a partial figure.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use chrono::NaiveDate;
use lanka_core::{Basis, Dims, Flags, Freq, Status};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::method::{
    Contrib, ContribKind, Method, MethodCtx, MethodInfo, MethodReport, OutRow, OutputSink,
    PortKind, PortSpec, PortUse, Role, Row, UncertaintyKind, Version, param_str,
};

pub struct CrosswalkSum;

static INFO: MethodInfo = MethodInfo {
    id: "crosswalk_sum",
    version: Version::new(1, 0, 0),
    summary: "Sums rows into the groups a crosswalk gives their printed names",
    citation: "UN Classification of the Functions of Government (COFOG), UNSD 1999",
    inputs: &[PortSpec {
        name: "input",
        kind: PortKind::Indicators,
        required: true,
    }],
    params: r#"{
      "$schema": "https://json-schema.org/draft/2020-12/schema",
      "type": "object", "additionalProperties": false,
      "required": ["input", "code_dim", "group_dim", "split_dim", "crosswalk"],
      "properties": {
        "input": {"type": "string"},
        "code_dim": {"type": "string"},
        "group_dim": {"type": "string"},
        "split_dim": {"type": "string"},
        "exclude": {"type": "string"},
        "by_split": {"type": "object", "additionalProperties": {"type": "string"}},
        "crosswalk": {"type": "array", "minItems": 1, "items": {
          "type": "object", "additionalProperties": false, "required": ["code", "label", "editions", "group"],
          "properties": {
            "code": {"type": "string"}, "label": {"type": "string"}, "group": {"type": "string"},
            "editions": {"type": "array", "items": {"type": "string"}, "minItems": 1}}}}
      }
    }"#,
    output_basis: Basis::Computed,
    uncertainty: UncertaintyKind::None,
    mandatory_flags: Flags::EMPTY,
    tools: &[],
    partial_recompute: false,
};

const TOTAL: &str = "total";

#[derive(Deserialize)]
struct Entry {
    code: String,
    label: String,
    editions: Vec<String>,
    group: String,
}

/// The printed label reduced to what names the institution: without the head
/// number and page numerals around it, letters and digits only, lower case.
#[must_use]
pub fn label_key(label: &str) -> String {
    let numeral = |w: &str| !w.is_empty() && w.chars().all(|c| "IVXL".contains(c));
    let mut s = label.trim();
    // "XXXIII 13 Human Rights…": a page numeral before the head number.
    if let Some((first, rest)) = s.split_once(char::is_whitespace)
        && numeral(first)
    {
        s = rest.trim_start();
    }
    // The head number, with the zeros a scan may read as "O"; "Office of…" has no number to strip.
    let digits = s.trim_start_matches(['0', 'O']);
    if s.starts_with(|c: char| c.is_ascii_digit())
        || digits.starts_with(|c: char| c.is_ascii_digit())
    {
        let after = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        s = after.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
    }
    if let Some((rest, last)) = s.rsplit_once(char::is_whitespace)
        && last.len() > 1
        && numeral(last)
    {
        s = rest;
    }
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

type Slot = (String, String, Freq, NaiveDate, String);

#[derive(Default)]
struct Sum {
    value: f64,
    missing: bool,
    level: i16,
    contrib: Vec<Contrib>,
}

#[async_trait]
impl Method for CrosswalkSum {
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

    #[allow(clippy::too_many_lines)]
    async fn run(
        &self,
        ctx: &MethodCtx<'_>,
        params: &Value,
        out: &mut dyn OutputSink,
    ) -> Result<MethodReport> {
        let port = param_str(params, "input")?;
        let code_dim = param_str(params, "code_dim")?;
        let group_dim = param_str(params, "group_dim")?;
        let split_dim = param_str(params, "split_dim")?;
        let exclude = match params.get("exclude").and_then(Value::as_str) {
            Some(s) => Dims::parse(s).context("exclude")?,
            None => Dims::new(),
        };
        let by_split: BTreeMap<String, String> = match params.get("by_split") {
            Some(v) => serde_json::from_value(v.clone()).context("by_split")?,
            None => BTreeMap::new(),
        };
        let entries: Vec<Entry> = serde_json::from_value(
            params
                .get("crosswalk")
                .cloned()
                .context("crosswalk is required")?,
        )
        .context("crosswalk")?;

        // (edition, code, label key) → entry
        let mut table: HashMap<(String, String, String), usize> = HashMap::new();
        for (i, e) in entries.iter().enumerate() {
            for edition in &e.editions {
                let key = (edition.clone(), e.code.clone(), label_key(&e.label));
                if let Some(j) = table.insert(key, i) {
                    ensure!(
                        entries[j].group == e.group,
                        "crosswalk puts {edition} {} {:?} in both {} and {}",
                        e.code,
                        e.label,
                        entries[j].group,
                        e.group
                    );
                }
            }
        }

        let rows = ctx.inputs.obs(port).await?;
        let printed = ctx.inputs.printed(port).await?;
        ensure!(
            rows.len() == printed.len(),
            "printed labels do not line up with the rows"
        );
        let port_name: Arc<str> = Arc::from(port);
        let mut sums: BTreeMap<Slot, Sum> = BTreeMap::new();
        let mut unmatched: BTreeSet<String> = BTreeSet::new();
        let mut used = vec![false; entries.len()];
        let mut read = 0u64;
        for (i, (r, p)) in rows.iter().zip(printed.iter()).enumerate() {
            let dims = Dims::parse(&r.dims)?;
            if !exclude.is_empty() && exclude.iter().all(|(k, v)| dims.get(k) == Some(v)) {
                continue;
            }
            let (Some(code), Some(split)) = (dims.get(code_dim), dims.get(split_dim)) else {
                bail!("{} {}: no {code_dim} or {split_dim}", r.indicator, r.dims);
            };
            let Some(p) = p else {
                bail!(
                    "{} {}: the source row has no printed label",
                    r.indicator,
                    r.dims
                );
            };
            let key = (p.edition.clone(), code.to_owned(), label_key(&p.label));
            let Some(&e) = table.get(&key) else {
                unmatched.insert(format!("{} {code} {:?}", p.edition, p.label));
                continue;
            };
            used[e] = true;
            read += 1;
            let group = by_split.get(split).unwrap_or(&entries[e].group).as_str();
            let slots = [
                (group, TOTAL, split),
                (group, TOTAL, TOTAL),
                (TOTAL, TOTAL, split),
                (TOTAL, TOTAL, TOTAL),
                (group, code, TOTAL),
            ];
            for (g, c, s) in slots {
                let out_dims =
                    Dims::from_pairs(vec![(code_dim, c), (group_dim, g), (split_dim, s)])?
                        .canonical();
                let sum = sums
                    .entry((
                        r.indicator.clone(),
                        r.geo.clone(),
                        r.freq,
                        r.start,
                        out_dims,
                    ))
                    .or_default();
                sum.level = r.level;
                match r.value {
                    Some(v) => sum.value += v,
                    None => sum.missing = true,
                }
                sum.contrib.push(Contrib {
                    port: port_name.clone(),
                    kind: ContribKind::Obs,
                    idx: u32::try_from(i)?,
                    role: Role::Term,
                    weight: 1.0,
                });
            }
        }
        ensure!(
            unmatched.is_empty(),
            "{} printed row(s) are not in the crosswalk; classify them:\n  {}",
            unmatched.len(),
            unmatched.into_iter().collect::<Vec<_>>().join("\n  ")
        );

        let mut emitted = 0u64;
        for ((indicator, geo, freq, start, dims), sum) in sums {
            let value = (!sum.missing).then_some(sum.value);
            let row = Row {
                status: if sum.missing {
                    Status::Missing
                } else {
                    Status::Normal
                },
                ..Row::computed(indicator, geo, sum.level, freq, start, dims, value)
            };
            out.row(OutRow {
                row,
                contrib: sum.contrib,
            })?;
            emitted += 1;
        }
        let unused: Vec<String> = entries
            .iter()
            .zip(&used)
            .filter(|(_, u)| !**u)
            .map(|(e, _)| format!("{} {}", e.code, e.label))
            .collect();
        Ok(MethodReport {
            rows: emitted,
            diagnostics: json!({ "rows_classified": read, "unused_crosswalk_entries": unused }),
        })
    }

    fn formula(&self, _params: &Value, out: &OutRow) -> String {
        format!(
            "{}[{}, {}; {}] = sum of {} printed rows the crosswalk puts in this group",
            out.row.indicator,
            out.row.geo,
            out.row.start,
            out.row.dims,
            out.contrib.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use lanka_core::Calendars;

    use super::*;
    use crate::method::{CollectSink, MemInputs, Printed};

    fn row(y: i32, head: &str, et: &str, v: f64) -> Row {
        Row::computed(
            "b.estimate",
            "ZZ",
            0,
            Freq::A,
            NaiveDate::from_ymd_opt(y, 1, 1).expect("date"),
            format!("expenditure_type={et};head={head}"),
            Some(v),
        )
    }

    fn printed(edition: &str, label: &str) -> Option<Printed> {
        Some(Printed {
            edition: edition.into(),
            label: label.into(),
        })
    }

    async fn run(rows: Vec<Row>, labels: Vec<Option<Printed>>) -> Result<Vec<Row>> {
        let inputs = MemInputs {
            obs: HashMap::from([("in".to_owned(), Arc::new(rows))]),
            printed: HashMap::from([("in".to_owned(), Arc::new(labels))]),
            calendars: Calendars::default(),
            ..MemInputs::default()
        };
        let ctx = MethodCtx {
            inputs: &inputs,
            rng_seed: 0,
            as_of: NaiveDate::MIN,
            changed_keys: None,
        };
        let params = json!({
            "input": "in", "code_dim": "head", "group_dim": "sector", "split_dim": "expenditure_type",
            "exclude": "head=total", "by_split": {"debt_amortization": "repayment"},
            "crosswalk": [
                {"code": "102", "label": "Ministry of Finance", "editions": ["2024"], "group": "finance"},
                {"code": "111", "label": "Ministry of Health", "editions": ["2024"], "group": "health"},
                {"code": "111", "label": "Ministry of Sports", "editions": ["2025"], "group": "sport"}
            ]
        });
        let mut sink = CollectSink::default();
        CrosswalkSum.run(&ctx, &params, &mut sink).await?;
        Ok(sink.rows.into_iter().map(|o| o.row).collect())
    }

    #[test]
    fn labels_compare_without_numbers_and_print_noise() {
        for printed in [
            "13 Human Rights Commission",
            "013° Human Rights Commission",
            "XXXIII 13 Human Rights Commission",
            "0135 Human Rights  Commission",
            "Human Rights Commission XXXVIII",
        ] {
            assert_eq!(label_key(printed), "humanrightscommission", "{printed}");
        }
        for printed in [
            "Office of the Prime Minister",
            "2 Office of the Prime Minister",
            "O02 Office of the Prime Minister",
        ] {
            assert_eq!(label_key(printed), "officeoftheprimeminister", "{printed}");
        }
        assert_eq!(
            label_key("116 Ministry of Co\u{ad} operative Development"),
            label_key("Ministry of Co-operative Development")
        );
    }

    #[tokio::test]
    async fn sums_by_the_name_each_book_prints_and_reconciles() {
        let rows = vec![
            row(2024, "102", "recurrent", 50.0),
            row(2024, "102", "debt_amortization", 30.0),
            row(2024, "111", "recurrent", 7.0),
            row(2024, "111", "capital", 3.0),
            row(2024, "total", "total", 90.0),
            row(2025, "111", "recurrent", 4.0),
        ];
        let labels = vec![
            printed("2024", "102 Ministry of Finance"),
            printed("2024", "102 Ministry of Finance"),
            printed("2024", "111 Ministry of Health"),
            printed("2024", "0111 Ministry of Health"),
            None,
            printed("2025", "111 Ministry of Sports"),
        ];
        let out = run(rows, labels).await.expect("run");
        let at = |y: &str, dims: &str| {
            out.iter()
                .find(|r| r.start.to_string().starts_with(y) && r.dims == dims)
                .and_then(|r| r.value)
        };
        let get = |y: &str, g: &str, h: &str, t: &str| {
            at(y, &format!("expenditure_type={t};head={h};sector={g}"))
        };
        assert_eq!(get("2024", "health", "total", "total"), Some(10.0));
        assert_eq!(get("2024", "health", "total", "capital"), Some(3.0));
        assert_eq!(get("2024", "health", "111", "total"), Some(10.0));
        assert_eq!(get("2024", "finance", "total", "total"), Some(50.0));
        assert_eq!(get("2024", "repayment", "total", "total"), Some(30.0));
        assert_eq!(get("2024", "total", "total", "total"), Some(90.0));
        // the same head number is another institution in the next book
        assert_eq!(get("2025", "sport", "total", "total"), Some(4.0));
        assert_eq!(get("2025", "health", "total", "total"), None);
    }

    #[tokio::test]
    async fn an_unclassified_name_fails_the_run() {
        let err = run(
            vec![row(2024, "111", "recurrent", 1.0)],
            vec![printed("2024", "111 Ministry of Wellbeing")],
        )
        .await
        .expect_err("unmatched");
        assert!(err.to_string().contains("2024 111"), "{err}");
    }
}

//! Human renderings of the user commands. Every renderer reads the `data`
//! member as JSON, so the database mode and the `--api` mode print the same
//! text from the same shapes (the REST `data` is the query core's struct).
//! Renderers are lenient: a missing member prints as empty, never panics.

use std::fmt::Write as _;

use serde_json::Value;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Format a `dims` member as canonical `k=v;…` text (object in contract 3, string in contract 2).
fn dims_str(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut pairs: Vec<String> = m
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or("")))
                .collect();
            pairs.sort();
            pairs.join(";")
        }
        Value::String(x) => x.clone(),
        _ => String::new(),
    }
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Admin level names of the Sri Lanka profile (`ADM0` … `ADM4`).
#[must_use]
pub fn level_name(level: i64) -> String {
    match level {
        0 => "country".into(),
        1 => "province".into(),
        2 => "district".into(),
        3 => "DS division".into(),
        4 => "GN division".into(),
        n => format!("level {n}"),
    }
}

fn group_thousands(int: &str) -> String {
    let (sign, digits) = int.strip_prefix('-').map_or(("", int), |d| ("-", d));
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{sign}{out}")
}

/// `2374461` → `2,374,461`; `3397.123` → `3,397.12`; `0.123456` → `0.1235`.
#[must_use]
pub fn fmt_num(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string();
    }
    let decimals = if x.fract() == 0.0 {
        0
    } else if x.abs() >= 100.0 {
        2
    } else {
        4
    };
    let t = format!("{x:.decimals$}");
    let t = if t.contains('.') {
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        t
    };
    match t.split_once('.') {
        Some((i, f)) => format!("{}.{f}", group_thousands(i)),
        None => group_thousands(&t),
    }
}

fn num(v: &Value) -> String {
    v.as_f64().map(fmt_num).unwrap_or_default()
}

/// Lines padded into columns (two spaces between columns; last unpadded).
fn table(rows: &[Vec<String>]) -> String {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut w = vec![0usize; n];
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let mut out = String::new();
    for r in rows {
        let mut line = String::new();
        for (i, c) in r.iter().enumerate() {
            if i + 1 == r.len() {
                line.push_str(c);
            } else {
                let pad = w[i] - c.chars().count();
                line.push_str(c);
                line.push_str(&" ".repeat(pad + 2));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// `Sri Lanka › Western Province › Colombo District`
fn chain(ancestors: &[Value]) -> String {
    ancestors
        .iter()
        .filter(|a| a.get("level").and_then(Value::as_i64) != Some(0))
        .map(|a| s(a, "name_en"))
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>()
        .join(" › ")
}

/// `lanka reverse` text output.
#[must_use]
pub fn reverse(d: &Value) -> String {
    let mut out = String::new();
    let dist = d
        .get("distance_m")
        .and_then(Value::as_f64)
        .map(|m| format!(" ({} m)", fmt_num(m)))
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "cell {}  ({}, {})  match={}{dist}",
        d.get("cell_id").map(Value::to_string).unwrap_or_default(),
        num(&d["lat"]),
        num(&d["lon"]),
        s(d, "match"),
    );
    for a in arr(d, "ancestors").iter().chain(d.get("unit")) {
        let _ = writeln!(
            out,
            "  ADM{} {:<10} {}",
            a.get("level").and_then(Value::as_i64).unwrap_or(0),
            s(a, "pcode"),
            s(a, "name_en")
        );
    }
    out
}

/// The candidates of a lookup document: `data` itself when it is a list,
/// else its `results` / `items` / `candidates`, else `data` as one result.
fn lookup_items(d: &Value) -> Vec<&Value> {
    if let Some(a) = d.as_array() {
        return a.iter().collect();
    }
    for k in ["results", "items", "candidates", "matches"] {
        if let Some(a) = d.get(k).and_then(Value::as_array) {
            return a.iter().collect();
        }
    }
    if d.is_object() { vec![d] } else { Vec::new() }
}

/// `lanka lookup` text output: one candidate per line.
#[must_use]
pub fn lookup(d: &Value) -> String {
    let items = lookup_items(d);
    if items.is_empty() {
        return "no match\n".to_owned();
    }
    let mut rows = Vec::new();
    for it in items {
        // A reverse result nests the unit; a search hit flattens it.
        let unit = it.get("unit").filter(|u| u.is_object()).unwrap_or(it);
        let kind = [s(it, "type"), s(it, "kind")]
            .into_iter()
            .find(|k| !k.is_empty())
            .unwrap_or("place");
        let pcode = [s(unit, "pcode"), s(it, "pcode"), s(it, "code")]
            .into_iter()
            .find(|k| !k.is_empty())
            .unwrap_or("");
        let level = unit
            .get("level")
            .and_then(Value::as_i64)
            .map(|l| format!("ADM{l}"))
            .unwrap_or_default();
        let name = [s(unit, "name_en"), s(it, "name"), s(it, "label")]
            .into_iter()
            .find(|k| !k.is_empty())
            .unwrap_or("");
        let mut extra = Vec::new();
        let postal = s(it, "postal_code");
        if !postal.is_empty() {
            extra.push(
                format!("postal {postal} {}", s(it, "place"))
                    .trim_end()
                    .to_owned(),
            );
        }
        let c = chain(arr(it, "ancestors"));
        if !c.is_empty() {
            extra.push(format!("in {c}"));
        }
        if let Some(m) = it.get("match").and_then(Value::as_str) {
            extra.push(format!("match={m}"));
        } else if let Some(m) = it.get("match_kind").and_then(Value::as_str) {
            extra.push(format!("match={m}"));
        }
        rows.push(vec![
            kind.to_owned(),
            pcode.to_owned(),
            level,
            name.to_owned(),
            extra.join("  "),
        ]);
    }
    table(&rows)
}

/// `lanka series` text output: one row per point.
#[must_use]
pub fn series(d: &Value) -> String {
    let ind = &d["indicator"];
    let mut out = String::new();
    let unit = [s(ind, "unit_label"), s(ind, "unit")]
        .into_iter()
        .find(|u| !u.is_empty())
        .unwrap_or("");
    let _ = writeln!(
        out,
        "{}  {}{}",
        s(ind, "id"),
        s(ind, "label"),
        if unit.is_empty() {
            String::new()
        } else {
            format!(" ({unit})")
        }
    );
    let mut rows = vec![
        [
            "geo", "name", "dims", "period", "value", "basis", "status", "obs_id",
        ]
        .map(str::to_owned)
        .to_vec(),
    ];
    let lines = arr(d, "series");
    for l in lines {
        for p in arr(l, "points") {
            rows.push(vec![
                s(l, "geo").to_owned(),
                s(l, "name").to_owned(),
                l.get("dims").map(dims_str).unwrap_or_default(),
                s(p, "period").to_owned(),
                num(&p["value"]),
                s(p, "basis").to_owned(),
                s(p, "status").to_owned(),
                p.get("obs_id").map(Value::to_string).unwrap_or_default(),
            ]);
        }
    }
    if rows.len() == 1 {
        out.push_str("no observations\n");
    } else {
        out.push_str(&table(&rows));
    }
    out
}

/// `lanka search` text output: series first, each with the name the other
/// commands take.
#[must_use]
pub fn search(d: &Value) -> String {
    let mut out = String::new();
    let missing: Vec<&str> = arr(d, "not_found")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    if !missing.is_empty() {
        let _ = writeln!(out, "No data on: {}\n", missing.join(", "));
    }
    for p in arr(d, "places") {
        let _ = writeln!(
            out,
            "{} is {} (lanka area {1})\n",
            s(p, "name"),
            s(p, "geo")
        );
    }
    let (series, datasets) = (arr(d, "series"), arr(d, "datasets"));
    if series.is_empty() && datasets.is_empty() {
        out.push_str("nothing matches\n");
        return out;
    }
    if d.get("exact") == Some(&Value::Bool(false)) {
        out.push_str("Nothing has all the words; the nearest matches:\n\n");
    }
    if !series.is_empty() {
        out.push_str("SERIES  (lanka series <name>, lanka compare <name> <name>)\n");
        for x in series {
            let _ = writeln!(
                out,
                "{}\n    {} ({}; to {})",
                s(x, "series"),
                s(x, "label"),
                s(x, "unit"),
                s(x, "last_period"),
            );
        }
    }
    if !datasets.is_empty() {
        if !series.is_empty() {
            out.push('\n');
        }
        out.push_str("DATASETS  (lanka dataset <id>)\n");
        let rows: Vec<Vec<String>> = datasets
            .iter()
            .map(|e| vec![s(e, "id").to_owned(), s(e, "title").to_owned()])
            .collect();
        out.push_str(&table(&rows));
    }
    out
}

fn r2(v: &Value) -> String {
    v.as_f64().map_or_else(String::new, |x| format!("{x:.2}"))
}

fn notes(out: &mut String, d: &Value) {
    out.push('\n');
    for n in arr(d, "notes").iter().filter_map(Value::as_str) {
        let _ = writeln!(out, "* {n}");
    }
}

/// `lanka compare` text output.
#[must_use]
pub fn comparison(d: &Value) -> String {
    let mut out = format!("{}\n\n", s(d, "answer"));
    let change = |k: &str| {
        let side = &d[k];
        format!(
            "{k}: {} (change in {})",
            s(side, "label"),
            s(side, "change_in")
        )
    };
    let _ = writeln!(out, "{}\n{}\n", change("a"), change("b"));
    let mut rows = vec![["period", "a", "b"].map(str::to_owned).to_vec()];
    for p in arr(d, "pairs") {
        rows.push(vec![s(p, "period").to_owned(), r2(&p["a"]), r2(&p["b"])]);
    }
    out.push_str(&table(&rows));
    notes(&mut out, d);
    out
}

/// `lanka related` text output.
#[must_use]
pub fn related(d: &Value) -> String {
    let mut out = format!("What moves with: {}\n\n", s(&d["series"], "label"));
    let list = arr(d, "related");
    if !list.is_empty() {
        let mut rows = vec![
            ["r", "range", "months", "series"]
                .map(str::to_owned)
                .to_vec(),
        ];
        for x in list {
            let l = &x["link"];
            rows.push(vec![
                r2(&l["r"]),
                format!("{} to {}", r2(&l["interval"][0]), r2(&l["interval"][1])),
                num(&l["periods"]),
                format!("{}  {}", s(x, "label"), s(x, "series")),
            ]);
        }
        out.push_str(&table(&rows));
    }
    notes(&mut out, d);
    out
}

/// `lanka dataset` text output.
#[must_use]
pub fn dataset(d: &Value) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}  ({})", s(d, "title"), s(d, "id"));
    let _ = writeln!(
        out,
        "kind {}  class {}  coverage {}–{}",
        s(d, "kind"),
        s(d, "publication_class"),
        s(d, "time_from"),
        s(d, "time_to")
    );
    if let Some(c) = d.get("current").filter(|c| c.is_object()) {
        let _ = writeln!(
            out,
            "current version {}{}",
            s(c, "dsv"),
            c.get("vintage")
                .and_then(Value::as_str)
                .map(|v| format!(" ({v})"))
                .unwrap_or_default()
        );
    }
    let desc = s(d, "description");
    if !desc.is_empty() {
        let _ = writeln!(out, "\n{desc}");
    }
    let method = s(d, "method");
    if !method.is_empty() {
        let _ = writeln!(out, "\nmethod: {method}");
    }
    let limits = arr(d, "limits");
    if !limits.is_empty() {
        out.push_str("\nlimits:\n");
        for l in limits {
            let _ = writeln!(out, "  - {}", l.as_str().unwrap_or(""));
        }
    }
    let sources = arr(d, "sources");
    if !sources.is_empty() {
        out.push_str("\nsources:\n");
        for src in sources {
            let _ = writeln!(
                out,
                "  {}  {} — licence {}",
                s(src, "id"),
                s(src, "publisher"),
                s(src, "licence_id")
            );
        }
    }
    let lic = arr(d, "licences");
    if !lic.is_empty() {
        out.push_str("\nlicences:\n");
        for l in lic {
            let _ = writeln!(out, "  {}  {}", s(l, "id"), s(l, "status"));
        }
    }
    let inds = arr(d, "indicators");
    if !inds.is_empty() {
        out.push_str("\nindicators:\n");
        let rows: Vec<Vec<String>> = inds
            .iter()
            .map(|i| {
                vec![
                    format!("  {}", s(i, "id")),
                    s(i, "unit").to_owned(),
                    s(i, "label").to_owned(),
                ]
            })
            .collect();
        out.push_str(&table(&rows));
    }
    let fresh = arr(d, "freshness");
    if !fresh.is_empty() {
        out.push_str("\nfreshness:\n");
        for f in fresh {
            let _ = writeln!(
                out,
                "  {}  {}  last success {}",
                s(f, "source_id"),
                s(f, "state"),
                f.get("last_success_at")
                    .and_then(Value::as_str)
                    .unwrap_or("never")
            );
        }
    }
    out
}

/// `lanka prov` text output: `key  value` lines, nulls skipped.
#[must_use]
pub fn provenance(d: &Value) -> String {
    let order = [
        "obs_id",
        "dataset_id",
        "indicator_id",
        "geo_code",
        "period",
        "dims",
        "value",
        "lo",
        "hi",
        "basis",
        "status",
        "flags",
        "dsv",
        "closed_by_dsv",
        "verbatim",
        "locator",
        "method",
        "confidence",
        "review",
        "reviewed_by",
        "reviewed_at",
        "artifact_url",
        "artifact_sha256",
        "fetched_at",
        "media_type",
        "edition",
    ];
    let mut rows = Vec::new();
    let mut push = |k: &str, v: &Value| {
        if k == "dims" {
            let text = dims_str(v);
            if !text.is_empty() {
                rows.push(vec![k.to_owned(), text]);
            }
            return;
        }
        let text = match v {
            Value::Null => return,
            Value::String(x) if x.is_empty() => return,
            Value::Array(a) if a.is_empty() => return,
            Value::String(x) => x.clone(),
            Value::Number(_) if k.ends_with("_id") || k == "obs_id" => v.to_string(),
            Value::Number(_) => num(v),
            other => other.to_string(),
        };
        rows.push(vec![k.to_owned(), text]);
    };
    for k in order {
        if let Some(v) = d.get(k) {
            push(k, v);
        }
    }
    if let Some(m) = d.as_object() {
        for (k, v) in m {
            if !order.contains(&k.as_str()) {
                push(k, v);
            }
        }
    }
    table(&rows)
}

fn md_cell(t: &str) -> String {
    t.replace('|', "\\|").replace('\n', " ")
}

/// `lanka area --md`: the area profile as Markdown.
#[must_use]
pub fn area_markdown(d: &Value, meta: &Value) -> String {
    let mut out = String::new();
    let names: Vec<&str> = ["name_en", "name_si", "name_ta"]
        .iter()
        .map(|k| s(d, k))
        .filter(|n| !n.is_empty())
        .collect();
    let _ = writeln!(out, "# {}\n", names.join(" · "));
    let level = d.get("level").and_then(Value::as_i64).unwrap_or(0);
    let mut facts = vec![format!("`{}`", s(d, "pcode")), level_name(level)];
    let c = chain(arr(d, "ancestors"));
    if !c.is_empty() {
        facts.push(format!("in {c}"));
    }
    if let Some(a) = d.get("area_km2").and_then(Value::as_f64) {
        facts.push(format!("{} km²", fmt_num((a * 10.0).round() / 10.0)));
    }
    let _ = writeln!(out, "{}\n", facts.join(" · "));

    let inds = arr(d, "indicators");
    if inds.is_empty() {
        out.push_str("No indicator values for this area in the current release.\n\n");
    } else {
        out.push_str("| Indicator | Value | Unit | Period | Basis |\n|---|---:|---|---|---|\n");
        for i in inds {
            let unit = match (s(i, "unit"), i.get("unit_mult").and_then(Value::as_i64)) {
                (u, Some(m)) if m != 0 => format!("{u} ×10^{m}").trim().to_owned(),
                (u, _) => u.to_owned(),
            };
            for v in arr(i, "values") {
                let dims = v.get("dims").map(dims_str).unwrap_or_default();
                let label = if dims.is_empty() {
                    s(i, "label").to_owned()
                } else {
                    format!("{} ({dims})", s(i, "label"))
                };
                let mut basis = s(v, "basis").to_owned();
                let status = s(v, "status");
                if !status.is_empty() && status != "normal" {
                    basis = format!("{basis}, {status}");
                }
                let value = match (v["value"].as_f64(), v["lo"].as_f64(), v["hi"].as_f64()) {
                    (Some(x), Some(lo), Some(hi)) => {
                        format!("{} ({}–{})", fmt_num(x), fmt_num(lo), fmt_num(hi))
                    }
                    (Some(x), _, _) => fmt_num(x),
                    (None, _, _) => "–".to_owned(),
                };
                let _ = writeln!(
                    out,
                    "| {} | {} | {} | {} | {} |",
                    md_cell(&label),
                    value,
                    md_cell(&unit),
                    md_cell(s(i, "period")),
                    md_cell(&basis)
                );
            }
        }
        out.push('\n');
    }

    let children = arr(d, "children");
    if !children.is_empty() {
        let list: Vec<String> = children
            .iter()
            .map(|c| format!("`{}` {}", s(c, "pcode"), s(c, "name_en")))
            .collect();
        let _ = writeln!(
            out,
            "**{} {}:** {}\n",
            children.len(),
            if children.len() == 1 {
                "child"
            } else {
                "children"
            },
            list.join(", ")
        );
    }

    // Contract 3 `meta.sources`; contract 2 `meta.source`.
    let sources = meta
        .get("sources")
        .or_else(|| meta.get("source"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if !sources.is_empty() {
        let list: Vec<String> = sources
            .iter()
            .map(|x| {
                let text = [s(x, "attribution"), s(x, "publisher"), s(x, "id")]
                    .into_iter()
                    .find(|t| !t.is_empty())
                    .unwrap_or("");
                let lic = s(x, "licence");
                if lic.is_empty() {
                    md_cell(text)
                } else {
                    format!("{} ({lic})", md_cell(text))
                }
            })
            .collect();
        let _ = writeln!(out, "Sources: {}.", list.join("; "));
    }
    if let Some(v) = meta.get("data_version").and_then(Value::as_str) {
        let _ = writeln!(out, "Data version {v}.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers() {
        assert_eq!(fmt_num(2_374_461.0), "2,374,461");
        assert_eq!(fmt_num(-1234.5), "-1,234.5");
        assert_eq!(fmt_num(3397.123), "3,397.12");
        assert_eq!(fmt_num(0.123_456), "0.1235");
        assert_eq!(fmt_num(12.0), "12");
        assert_eq!(fmt_num(999.0), "999");
        assert_eq!(fmt_num(1000.0), "1,000");
    }

    fn area() -> Value {
        json!({
            "pcode": "LK11", "level": 2, "name_en": "Colombo District",
            "name_si": "කොළඹ දිස්ත්‍රික්කය", "name_ta": null, "area_km2": 699.18,
            "ancestors": [
                {"pcode": "LK", "level": 0, "name_en": "Sri Lanka"},
                {"pcode": "LK1", "level": 1, "name_en": "Western Province"}
            ],
            "children": [{"pcode": "LK1103", "level": 3, "name_en": "Colombo"}],
            "indicators": [
                {"indicator_id": "census24.pop_total", "label": "Population | total", "unit": "{person}",
                 "unit_mult": 0, "period": "2024", "values": [
                    {"dims": {}, "value": 2_374_461.0, "lo": null, "hi": null, "basis": "reported", "status": "provisional"}]},
                {"indicator_id": "x.rate", "label": "Rate", "unit": "%", "unit_mult": 0, "period": "2023",
                 "values": [{"dims": {"sex": "F"}, "value": 4.25, "lo": 3.9, "hi": 4.6, "basis": "estimated", "status": "normal"}]}
            ]
        })
    }

    #[test]
    fn area_markdown_renders() {
        let md = area_markdown(
            &area(),
            &json!({"data_version": "20261204.1", "sources": [{"id": "dcs", "publisher": "DCS",
                    "attribution": "Department of Census and Statistics", "licence": "lk-gov-unstated"}]}),
        );
        let expected = "# Colombo District · කොළඹ දිස්ත්‍රික්කය

`LK11` · district · in Western Province · 699.2 km²

| Indicator | Value | Unit | Period | Basis |
|---|---:|---|---|---|
| Population \\| total | 2,374,461 | {person} | 2024 | reported, provisional |
| Rate (sex=F) | 4.25 (3.9–4.6) | % | 2023 | estimated |

**1 child:** `LK1103` Colombo

Sources: Department of Census and Statistics (lk-gov-unstated).
Data version 20261204.1.
";
        assert_eq!(md, expected);
    }

    #[test]
    fn area_markdown_without_values_or_meta() {
        let md = area_markdown(
            &json!({"pcode": "LK", "level": 0, "name_en": "Sri Lanka"}),
            &Value::Null,
        );
        assert!(md.starts_with("# Sri Lanka\n\n`LK` · country\n"));
        assert!(md.contains("No indicator values"));
    }

    #[test]
    fn lookup_renders_search_hits_and_reverse_results() {
        let out = lookup(&json!({"results": [
            {"type": "area", "pcode": "LK1103", "level": 3, "name_en": "Colombo",
             "ancestors": [{"level": 0, "name_en": "Sri Lanka"}, {"level": 1, "name_en": "Western Province"}],
             "match_kind": "exact"},
            {"type": "coordinate", "unit": {"pcode": "LK1103140", "level": 4, "name_en": "Suduwella"},
             "ancestors": [], "match": "contains"}
        ]}));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with("area"));
        assert!(lines[0].contains("LK1103"));
        assert!(lines[0].contains("in Western Province"));
        assert!(lines[1].contains("LK1103140"));
        assert!(lines[1].contains("ADM4"));
        assert_eq!(lookup(&json!([])), "no match\n");
    }

    #[test]
    fn series_and_catalog_render() {
        let out = series(&json!({
            "indicator": {"id": "census24.pop_total", "label": "Population", "unit": "{person}"},
            "series": [{"geo": "LK11", "name": "Colombo District", "dims": {"sex": "total"}, "points": [
                {"period": "2024", "value": 2_374_461.0, "basis": "reported", "status": "normal", "obs_id": 42}]}]
        }));
        assert!(out.starts_with("census24.pop_total  Population ({person})\n"));
        assert!(out.contains("sex=total"));
        assert!(out.contains("2,374,461"));
        let p = provenance(&json!({
            "obs_id": 42, "indicator_id": "census24.pop_total", "geo_code": "LK11", "period": "2024",
            "dims": {"sex": "female"}, "value": 100.0
        }));
        assert!(p.contains("dims"));
        assert!(p.contains("sex=female"));
        let p_empty = provenance(&json!({
            "obs_id": 42, "indicator_id": "census24.pop_total", "geo_code": "LK11", "period": "2024",
            "dims": {}, "value": 100.0
        }));
        assert!(!p_empty.contains("dims"));
        let out = search(&json!({
            "exact": false, "not_found": ["zebra"],
            "series": [{"series": "fx.r/currency:USD@LK", "label": "Rate: US dollar", "unit": "rupees", "last_period": "2026-11"}],
            "datasets": [{"id": "a", "title": "A"}]
        }));
        assert!(out.starts_with("No data on: zebra\n"), "{out}");
        assert!(out.contains("fx.r/currency:USD@LK\n    Rate: US dollar (rupees; to 2026-11)"));
        assert!(out.ends_with("a  A\n"));
        assert_eq!(search(&json!({})), "nothing matches\n");
    }
}

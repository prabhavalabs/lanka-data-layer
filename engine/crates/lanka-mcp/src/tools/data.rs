//! `query_indicator`, `rank_areas`, `compare_areas`: values of indicators,
//! through the same `query::series` / `query::map` the REST routes call.

use lanka_core::Catalog;
use lanka_core::compare::{CompareQuery, rank_of};
use lanka_core::places::unit_names;
use lanka_core::query::{self, MapQuery, SeriesQuery};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, Level, StringList, check_level, parse, query_string, schema, search_hint};
use crate::McpContext;
use crate::out::{
    MAX_ROWS, Next, Out, ToolError, cap_rows, is_estimate_basis, is_estimate_indicator, num,
    value_text,
};

fn indicator_not_found(e: lanka_core::CoreError, id: &str) -> ToolError {
    let tail = id.rsplit('.').next().unwrap_or(id).replace('_', " ");
    ToolError::from(e).next(search_hint(&tail))
}

/// The `key=code;…` text of a row's `dims` object.
fn dims_of(v: &Value) -> String {
    v.as_object()
        .map(|o| {
            o.iter()
                .map(|(k, c)| format!("{k}={}", c.as_str().unwrap_or_default()))
                .collect::<Vec<_>>()
                .join(";")
        })
        .unwrap_or_default()
}

fn pct(v: Option<f64>) -> String {
    v.map_or_else(|| "—".to_owned(), num)
}

// ───────────────────────────── query_indicator ─────────────────────────────

pub fn query_schema() -> Value {
    schema(
        json!({
            "indicator_id": { "type": "string", "description": "Indicator id, e.g. census24.pop_total (find ids with search_catalog)" },
            "geo": { "type": ["array", "string"], "items": { "type": "string" }, "maxItems": 25, "description": "p-codes for a time series, e.g. [\"LK\", \"LK11\"]. Use this OR level." },
            "level": { "type": ["integer", "string"], "description": "Admin level 0 (national) … 4 (GN division): every unit of the level for one period. Use this OR geo." },
            "parent": { "type": "string", "description": "With level: only units below this p-code" },
            "from": { "type": "string", "description": "First period (YYYY, YYYY-Qn, YYYY-MM, YYYY-MM-DD). With level: the period (default latest)" },
            "to": { "type": "string", "description": "Last period. With level: the period (default latest)" },
            "dims": { "type": "string", "description": "Full or partial dimension filter, e.g. head=102;expenditure_type=capital" },
            "include": { "type": "string", "enum": ["printed_label"], "description": "With geo, include the source row name when available" },
            "offset": { "type": "integer", "minimum": 0, "description": "Start at this zero-based row. Follow next_offset within the same data_version." },
            "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ROWS, "description": "Maximum observations this page" }
        }),
        &["indicator_id"],
    )
}

#[derive(Deserialize)]
struct QueryArgs {
    indicator_id: String,
    geo: Option<StringList>,
    level: Option<Level>,
    parent: Option<String>,
    from: Option<String>,
    to: Option<String>,
    dims: Option<String>,
    include: Option<String>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

// Keep the next offset aligned with the actual page, even for long row labels.
// Reserve room for source metadata, text and follow-up calls in the 256 KiB envelope.
fn page(rows: impl Iterator<Item = Value>, offset: usize, limit: usize) -> Vec<Value> {
    let mut left = 160 * 1024usize;
    rows.skip(offset)
        .take(limit)
        .take_while(|row| {
            let bytes = serde_json::to_vec(row).map_or(0, |v| v.len() + 1);
            let Some(rest) = left.checked_sub(bytes) else {
                return false;
            };
            left = rest;
            true
        })
        .collect()
}

/// Longest text of the values; the rest is in the structured content.
const MAX_LINES_TEXT: usize = 24 * 1024;

/// One line per series, `period=value` in order: many clients show a model
/// only this text. A basis other than `reported` is named once it starts.
fn lines_text(cat: &Catalog, indicator: &str, rows: &[Value]) -> String {
    let mut text = String::new();
    let (mut line, mut basis) = (None, "reported");
    for (n, r) in rows.iter().enumerate() {
        if text.len() > MAX_LINES_TEXT {
            text.push_str(&format!(
                "\n… {} more rows in the structured content",
                rows.len() - n
            ));
            break;
        }
        let s = |k: &str| r[k].as_str().unwrap_or("");
        let here = Some((s("geo"), &r["dims"]));
        if line != here || r["printed_label"].is_string() {
            line = here;
            basis = "reported";
            let names = r["dims"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, c)| cat.series.label(indicator, k, c.as_str()?))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!(
                "{}- {} {} [{}]{}: ",
                if n == 0 { "" } else { "\n" },
                s("geo"),
                r["printed_label"].as_str().unwrap_or(s("name")),
                dims_of(&r["dims"]),
                if names.is_empty() {
                    String::new()
                } else {
                    format!(" {names}")
                },
            ));
        } else {
            text.push_str(", ");
        }
        let value = r["value"]
            .as_f64()
            .map_or_else(|| "—".to_owned(), |v| v.to_string());
        text.push_str(&format!("{}={value}", s("period")));
        if let (Some(lo), Some(hi)) = (r["lo"].as_f64(), r["hi"].as_f64()) {
            text.push_str(&format!(" [{lo}–{hi}]"));
        }
        if s("basis") != basis {
            basis = s("basis");
            text.push_str(&format!(" ({basis} from here)"));
        }
    }
    if !rows.is_empty() {
        text.push('\n');
    }
    text
}

pub async fn query_indicator(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: QueryArgs = parse("query_indicator", args.clone())?;
    let limit = a.limit.unwrap_or(MAX_ROWS);
    if !(1..=MAX_ROWS).contains(&limit) {
        return Err(ToolError::bad(format!(
            "limit must be 1 through {MAX_ROWS}"
        )));
    }
    let labels = match a.include.as_deref() {
        Some("printed_label") => true,
        None => false,
        _ => return Err(ToolError::bad("include must be printed_label")),
    };
    let next_page = |offset: usize| {
        let mut next = args.clone();
        next["offset"] = json!(offset);
        Next::new("query_indicator", next, "next page of observations")
    };
    let id = a.indicator_id.trim().to_owned();
    let mut geos: Vec<String> = a.geo.map(|g| g.0).unwrap_or_default();
    // neither areas nor a level: the country, for what is published for it
    if geos.is_empty()
        && a.level.is_none()
        && !labels
        && cat
            .indicators
            .get(&id)
            .is_some_and(|i| i.geo_levels.iter().any(|g| g == "national"))
        && let Ok(p) = cat.profile()
    {
        geos.push(p.admin.root().to_owned());
    }
    let dims = a.dims.clone().filter(|s| !s.trim().is_empty());

    if !geos.is_empty() {
        // ── a time series for the listed units ──
        let s = query::series(
            &ctx.pool,
            cat,
            &id,
            &SeriesQuery {
                geos: geos.clone(),
                from: a.from.clone(),
                to: a.to.clone(),
                dims: dims.clone(),
                labels,
            },
        )
        .await
        .map_err(|e| indicator_not_found(e, &id))?;
        let ind = &s.indicator;
        let total: usize = s.series.iter().map(|line| line.points.len()).sum();
        let mut estimate = is_estimate_indicator(&ind.id, &ind.class);
        let mut text = format!(
            "{} — {} [{}{}; {}] {}\n",
            ind.id,
            ind.label,
            ind.unit_label
                .as_deref()
                .or(ind.unit.as_deref())
                .unwrap_or("no unit"),
            if ind.unit_mult == 0 {
                String::new()
            } else {
                format!(" ×10^{}", ind.unit_mult)
            },
            ind.class,
            dims.as_deref()
                .map(|d| format!("(dims {d})"))
                .unwrap_or_default()
        );
        let rows = page(
            s.series.iter().flat_map(|line| {
                line.points.iter().map(move |p| {
                    let mut row = json!({
                        "geo": line.geo, "name": line.name, "dims": line.dims, "period": p.period,
                        "value": p.value, "lo": p.lo, "hi": p.hi, "basis": p.basis, "status": p.status,
                        "flags": p.flags, "obs_id": p.obs_id,
                    });
                    if let Some(id) = &line.completed_from {
                        row["completed_from"] = json!(id);
                        row["source_dataset"] = json!(line.source_dataset);
                    }
                    if let Some(label) = &p.printed_label {
                        row["printed_label"] = json!(label);
                    }
                    if !p.correction_obs_ids.is_empty() {
                        row["correction_obs_ids"] = json!(p.correction_obs_ids);
                    }
                    row
                })
            }),
            a.offset,
            limit,
        );
        if a.offset < total && rows.is_empty() {
            return Err(ToolError::bad(
                "row exceeds the response budget, request the REST series",
            ));
        }
        let end = a.offset + rows.len();
        let more = end < total;
        for r in &rows {
            estimate |= r["basis"].as_str().is_some_and(is_estimate_basis);
        }
        text.push_str(&lines_text(cat, &ind.id, &rows));
        if total == 0 {
            text.push_str("No rows for those units, periods or dims. Check describe_indicator for levels and dims.\n");
        } else {
            text.push_str(&format!(
                "{} of {total} observations in structured content, offset {}.\n",
                rows.len(),
                a.offset
            ));
        }
        let first_geo = s.series.first().map(|l| l.geo.clone());
        let mut out = Out::new(
            json!({
                "indicator": { "id": ind.id, "dataset_id": ind.dataset_id, "label": ind.label, "unit": ind.unit, "unit_label": ind.unit_label, "unit_mult": ind.unit_mult, "class": ind.class, "frequency": ind.freq },
                "rows": rows, "row_count": total, "offset": a.offset, "next_offset": more.then_some(end), "truncated": more,
            }),
            text,
        )
        .datasets([ind.dataset_id.clone()])
        .datasets(s.series.iter().filter_map(|line| line.source_dataset.as_deref()))
        .datasets(cat.boundary_dataset().map(str::to_owned))
        .estimate(estimate);
        if more {
            let geo = geos.join(",");
            out = out.next(next_page(end).with_href(query_string(
                "/v2/data",
                &[
                    ("indicators", Some(ind.id.as_str())),
                    ("geo", Some(geo.as_str())),
                    ("from", a.from.as_deref()),
                    ("to", a.to.as_deref()),
                    ("dims", dims.as_deref()),
                ],
            )));
        }
        if let Some(g) = first_geo {
            out = out.next(Next::new(
                "get_area_profile",
                json!({ "geo": g }),
                "everything held for this area",
            ));
        }
        if let Some(l) = ind
            .geo_levels
            .iter()
            .filter_map(|g| g.strip_prefix("adm").and_then(|n| n.parse::<i64>().ok()))
            .min()
        {
            out = out.next(Next::new(
                "rank_areas",
                json!({ "indicator_id": ind.id, "level": l }),
                "rank all units of a level",
            ));
        }
        return Ok(out);
    }

    // ── every unit of one level, one period ──
    if labels {
        return Err(ToolError::bad("printed_label requires a geo series query"));
    }
    let Some(level) = a.level else {
        return Err(ToolError::bad(
            "give `geo` (p-codes, for a series) or `level` (every unit of a level)",
        )
        .hints(json!({ "geo_example": ["LK", "LK11"], "level_example": 2 })));
    };
    check_level(cat, level.0)?;
    let period = match (a.to.as_ref(), a.from.as_ref()) {
        (Some(t), Some(f)) if t != f => {
            return Err(ToolError::bad(
                "a level query returns one period: give `from` = `to`, or use `geo` for a series",
            ));
        }
        (Some(p), _) | (None, Some(p)) => Some(p.clone()),
        (None, None) => None,
    };
    let m = query::map(
        &ctx.pool,
        cat,
        &id,
        &MapQuery {
            level: level.0,
            period,
            parent: a.parent.clone().filter(|s| !s.trim().is_empty()),
            dims: dims.clone(),
        },
    )
    .await
    .map_err(|e| indicator_not_found(e, &id))?;
    let names = unit_names(&ctx.pool, &m.pcodes).await?;
    let ind = cat.indicators.get(&id);
    let estimate = ind.is_some_and(|i| is_estimate_indicator(&i.id, &i.class))
        || m.basis.iter().any(|b| is_estimate_basis(b));
    let total = m.pcodes.len();
    let entries = (0..m.pcodes.len())
        .map(|i| {
            json!({
                "geo": m.pcodes[i], "name": names.get(&m.pcodes[i]), "period": m.period, "dims": m.dims,
                "value": m.values[i], "lo": m.lo[i], "hi": m.hi[i], "basis": m.basis[i], "status": m.status[i],
            })
        });
    let rows = page(entries, a.offset, limit);
    let end = a.offset + rows.len();
    let more = end < total;
    let with_value = m.values.iter().flatten().count();
    let mut text = format!(
        "{} level {} ({} units, {} with a value), period {}{}{}\n",
        m.indicator_id,
        m.level,
        total,
        with_value,
        m.period,
        if m.dims.is_empty() {
            String::new()
        } else {
            format!(", dims {}", lanka_core::rows::dims_text(&m.dims))
        },
        a.parent
            .as_deref()
            .map(|p| format!(", under {p}"))
            .unwrap_or_default(),
    );
    text.push_str(&format!(
        "unit: {}; quantile breaks {}\n",
        value_text(Some(0.0), m.unit.as_deref(), m.unit_mult).trim_start_matches("0 "),
        m.breaks
            .iter()
            .map(|b| num(*b))
            .collect::<Vec<_>>()
            .join(" | ")
    ));
    for r in rows.iter().take(40) {
        text.push_str(&format!(
            "- {} {}: {}{}\n",
            r["geo"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
            r["value"].as_f64().map_or("no value".to_owned(), num),
            if r["basis"] == "reported" {
                String::new()
            } else {
                format!(" ({})", r["basis"].as_str().unwrap_or(""))
            }
        ));
    }
    if rows.len() > 40 {
        text.push_str(&format!(
            "… {} more rows in the structured content\n",
            rows.len() - 40
        ));
    }
    text.push_str(&format!(
        "{} units in structured content, offset {}.\n",
        rows.len(),
        a.offset
    ));
    let mut out = Out::new(
        json!({
            "indicator": { "id": m.indicator_id, "unit": m.unit, "unit_mult": m.unit_mult, "completed_from": m.completed_from },
            "level": m.level, "period": m.period, "dims": m.dims, "available_dims": m.available_dims,
            "breaks": m.breaks, "rows": rows, "row_count": total, "offset": a.offset, "next_offset": more.then_some(end), "truncated": more,
        }),
        text,
    )
    .datasets([m.dataset_id.clone()])
    .datasets(cat.boundary_dataset().map(str::to_owned))
    .estimate(estimate);
    if more {
        let level_text = m.level.to_string();
        out = out.next(next_page(end).with_href(query_string(
            "/v2/data",
            &[
                ("indicators", Some(m.indicator_id.as_str())),
                ("level", Some(level_text.as_str())),
                ("parent", a.parent.as_deref()),
                ("from", Some(m.period.as_str())),
                ("to", Some(m.period.as_str())),
                ("dims", dims.as_deref()),
            ],
        )));
    }
    out = out.next(Next::new(
        "rank_areas",
        json!({ "indicator_id": m.indicator_id, "level": m.level, "parent": a.parent, "order": "desc", "limit": 10 }),
        "highest units",
    ));
    Ok(out)
}

// ───────────────────────────── rank_areas ──────────────────────────────────

pub fn rank_schema() -> Value {
    schema(
        json!({
            "indicator_id": { "type": "string" },
            "level": { "type": ["integer", "string"], "description": "Admin level 0 … 4" },
            "parent": { "type": "string", "description": "Only units below this p-code" },
            "period": { "type": "string", "description": "Default: the latest held at that level" },
            "dims": { "type": "string", "description": "Dimension filter, e.g. \"sex=total\"" },
            "order": { "type": "string", "enum": ["desc", "asc"], "description": "desc = highest first (default)" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Default 10" }
        }),
        &["indicator_id", "level"],
    )
}

#[derive(Deserialize)]
struct RankArgs {
    indicator_id: String,
    level: Level,
    parent: Option<String>,
    period: Option<String>,
    dims: Option<String>,
    order: Option<String>,
    limit: Option<usize>,
}

pub async fn rank_areas(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: RankArgs = parse("rank_areas", args)?;
    let id = a.indicator_id.trim().to_owned();
    check_level(cat, a.level.0)?;
    let desc = match a.order.as_deref().unwrap_or("desc") {
        "desc" => true,
        "asc" => false,
        o => {
            return Err(
                ToolError::bad(format!("order {o:?}")).hints(json!({ "valid": ["desc", "asc"] }))
            );
        }
    };
    let limit = a.limit.unwrap_or(10).clamp(1, 100);
    let m = query::map(
        &ctx.pool,
        cat,
        &id,
        &MapQuery {
            level: a.level.0,
            period: a.period.clone().filter(|s| !s.trim().is_empty()),
            parent: a.parent.clone().filter(|s| !s.trim().is_empty()),
            dims: a.dims.clone().filter(|s| !s.trim().is_empty()),
        },
    )
    .await
    .map_err(|e| indicator_not_found(e, &id))?;
    let mut idx: Vec<usize> = (0..m.pcodes.len())
        .filter(|i| m.values[*i].is_some())
        .collect();
    let n_with = idx.len();
    let all: Vec<f64> = idx.iter().filter_map(|i| m.values[*i]).collect();
    idx.sort_by(|x, y| {
        let (vx, vy) = (m.values[*x].unwrap_or(0.0), m.values[*y].unwrap_or(0.0));
        let ord = vx.partial_cmp(&vy).unwrap_or(std::cmp::Ordering::Equal);
        (if desc { ord.reverse() } else { ord }).then_with(|| m.pcodes[*x].cmp(&m.pcodes[*y]))
    });
    idx.truncate(limit);
    let codes: Vec<String> = idx.iter().map(|i| m.pcodes[*i].clone()).collect();
    let names = unit_names(&ctx.pool, &codes).await?;
    let ind = cat.indicators.get(&id);
    let mut estimate = ind.is_some_and(|i| is_estimate_indicator(&i.id, &i.class));
    let rows: Vec<Value> = idx
        .iter()
        .map(|i| {
            let v = m.values[*i].unwrap_or(0.0);
            estimate |= is_estimate_basis(&m.basis[*i]);
            json!({
                "rank": rank_of(&all, v, desc), "geo": m.pcodes[*i], "name": names.get(&m.pcodes[*i]),
                "value": v, "lo": m.lo[*i], "hi": m.hi[*i], "basis": m.basis[*i], "status": m.status[*i],
            })
        })
        .collect();
    let mut text = format!(
        "RANK {} at level {}{} — {} first, period {}{} ({} of {} units have a value)\n",
        m.indicator_id,
        m.level,
        a.parent
            .as_deref()
            .map(|p| format!(" under {p}"))
            .unwrap_or_default(),
        if desc { "highest" } else { "lowest" },
        m.period,
        if m.dims.is_empty() {
            String::new()
        } else {
            format!(", dims {}", lanka_core::rows::dims_text(&m.dims))
        },
        n_with,
        m.pcodes.len(),
    );
    text.push_str(&format!(
        "unit: {}\n",
        value_text(Some(0.0), m.unit.as_deref(), m.unit_mult).trim_start_matches("0 ")
    ));
    for r in &rows {
        text.push_str(&format!(
            "{}. {} {} — {}{}\n",
            r["rank"],
            r["geo"].as_str().unwrap_or(""),
            r["name"].as_str().unwrap_or(""),
            r["value"].as_f64().map_or("no value".to_owned(), num),
            if r["basis"] == "reported" {
                String::new()
            } else {
                format!(" ({})", r["basis"].as_str().unwrap_or(""))
            }
        ));
    }
    let mut out = Out::new(
        json!({
            "indicator": { "id": m.indicator_id, "unit": m.unit, "unit_mult": m.unit_mult, "completed_from": m.completed_from },
            "level": m.level, "parent": a.parent, "period": m.period, "dims": m.dims, "order": if desc { "desc" } else { "asc" },
            "units_total": m.pcodes.len(), "units_with_value": n_with, "available_dims": m.available_dims, "rows": rows,
        }),
        text,
    )
    .datasets([m.dataset_id.clone()])
    .datasets(cat.boundary_dataset().map(str::to_owned))
    .estimate(estimate);
    if let Some(top) = codes.first() {
        out = out.next(Next::new(
            "get_area_profile",
            json!({ "geo": top }),
            "everything held for the top unit",
        ));
    }
    out = out.next(Next::new(
        "rank_areas",
        json!({ "indicator_id": m.indicator_id, "level": m.level, "parent": a.parent, "order": if desc { "asc" } else { "desc" }, "limit": limit }),
        if desc { "the lowest units" } else { "the highest units" },
    ));
    Ok(out)
}

// ───────────────────────────── compare_areas ───────────────────────────────

pub fn compare_schema() -> Value {
    schema(
        json!({
            "geo": { "type": ["array", "string"], "items": { "type": "string" }, "minItems": 2, "maxItems": 25, "description": "p-codes to compare, e.g. [\"LK11\", \"LK12\", \"LK21\"]" },
            "indicator_ids": { "type": ["array", "string"], "items": { "type": "string" }, "minItems": 1, "maxItems": 8 },
            "period": { "type": "string", "description": "One period for all (default: the latest held for each area)" },
            "dims": { "type": "string", "description": "Dimension filter, e.g. \"sex=total\"" }
        }),
        &["geo", "indicator_ids"],
    )
}

#[derive(Deserialize)]
struct CompareArgs {
    geo: StringList,
    indicator_ids: StringList,
    period: Option<String>,
    dims: Option<String>,
}

pub async fn compare_areas(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: CompareArgs = parse("compare_areas", args)?;
    let geos = a.geo.0;
    let inds = a.indicator_ids.0;
    let q = CompareQuery {
        geos: geos.clone(),
        indicators: inds.clone(),
        period: a.period.clone().filter(|s| !s.trim().is_empty()),
        dims: a.dims.clone().filter(|s| !s.trim().is_empty()),
    };
    // limits first (no database), then the shared core (REST /v2/compare)
    lanka_core::compare::check_limits(&q)?;
    let c = lanka_core::compare::compare(&ctx.pool, cat, &q)
        .await
        .map_err(|e| match inds.first() {
            Some(id) if matches!(&e, lanka_core::CoreError::Coded(c) if c.code == lanka_core::ProblemCode::UnknownIndicator)
                || matches!(&e, lanka_core::CoreError::NotFound(_)) =>
            {
                indicator_not_found(e, id)
            }
            _ => ToolError::from(e),
        })?;
    let mut estimate = false;
    let mut text = format!(
        "COMPARE {} area(s) on {} indicator(s)\n",
        c.geos.len(),
        inds.len()
    );
    let mut rows: Vec<Value> = Vec::new();
    for ind in &c.indicators {
        estimate |= is_estimate_indicator(&ind.id, &ind.class);
        let mine: Vec<&lanka_core::compare::CompareRow> =
            c.rows.iter().filter(|r| r.indicator == ind.id).collect();
        if mine.is_empty() {
            continue;
        }
        text.push_str(&format!(
            "\n{} — {} [{}]\n",
            ind.id,
            ind.label,
            value_text(
                Some(0.0),
                ind.unit_label.as_deref().or(ind.unit.as_deref()),
                ind.unit_mult
            )
            .trim_start_matches("0 ")
        ));
        let mut last_dims: Option<&str> = None;
        for r in mine {
            estimate |= is_estimate_basis(&r.basis);
            if last_dims != Some(r.dims_key.as_str()) {
                if !r.dims_key.is_empty() {
                    text.push_str(&format!("[{}]\n", r.dims_key));
                }
                last_dims = Some(r.dims_key.as_str());
            }
            rows.push(json!({
                "indicator_id": r.indicator, "dims": r.dims_key, "geo": r.geo, "name": r.geo_name, "period": r.period,
                "value": r.value, "lo": r.lo, "hi": r.hi, "basis": r.basis, "status": r.status, "obs_id": r.obs_id,
                "rank": r.rank, "of": r.of,
                "completed_from": r.completed_from, "source_dataset": r.source_dataset,
            }));
            text.push_str(&format!(
                "- {} {} ({}): {}{}{}\n",
                r.geo,
                r.geo_name.as_deref().unwrap_or(""),
                r.period,
                pct(r.value),
                if r.basis == "reported" {
                    String::new()
                } else {
                    format!(" ({})", r.basis)
                },
                r.rank
                    .zip(r.of)
                    .map(|(k, of)| format!(" — rank {k} of {of}"))
                    .unwrap_or_default(),
            ));
        }
    }
    for n in &c.notes {
        text.push_str(&format!("note: {n}\n"));
    }
    let total = rows.len();
    let capped = cap_rows(&mut rows);
    let mut out = Out::new(
        json!({ "geo": geos, "indicator_ids": inds, "rows": rows, "row_count": total, "notes": c.notes, "rank_basis": c.rank_basis }),
        text,
    )
    .datasets(c.datasets.clone())
    .datasets(cat.boundary_dataset().map(str::to_owned))
    .estimate(estimate);
    if capped.is_some() {
        out = out.notice(format!("{total} rows: the first {MAX_ROWS} are returned"));
    }
    if let (Some(g), Some(i)) = (geos.first(), inds.first()) {
        out = out
            .next(Next::new(
                "query_indicator",
                json!({ "indicator_id": i, "geo": geos }),
                "the full time series",
            ))
            .next(Next::new(
                "get_area_profile",
                json!({ "geo": g }),
                "everything held for the first area",
            ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_resume_at_the_first_omitted_row() {
        let rows = || (0..5).map(|id| json!({"id": id, "label": "x".repeat(60000)}));
        assert_eq!(page(rows(), 0, MAX_ROWS).len(), 2);
        assert_eq!(page(rows(), 2, 1)[0]["id"], 2);
        assert!(page(rows(), 5, MAX_ROWS).is_empty());
    }

    #[test]
    fn ranks_share_ties() {
        let v = [10.0, 30.0, 30.0, 5.0];
        assert_eq!(rank_of(&v, 30.0, true), 1);
        assert_eq!(rank_of(&v, 10.0, true), 3);
        assert_eq!(rank_of(&v, 5.0, false), 1);
        assert_eq!(rank_of(&v, 30.0, false), 3);
    }
}

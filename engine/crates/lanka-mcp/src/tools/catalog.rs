//! `search_catalog`, `describe_dataset`, `describe_indicator`, `list_releases`.

use lanka_core::Catalog;
use lanka_core::catalog::IndicatorInfo;
use lanka_core::catalogue::{self, Published};
use lanka_core::places;
use lanka_core::query;
use lanka_core::search::{self, SearchQuery};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, Level, parse, schema, search_hint};
use crate::McpContext;
use crate::out::{Next, Out, ToolError, is_estimate_indicator, level_word};

// ───────────────────────────── search_catalog ──────────────────────────────

pub fn search_schema() -> Value {
    schema(
        json!({
            "query": { "type": "string", "description": "Words or a question, in English, e.g. \"potato price\", \"poverty rate\", \"dollar exchange rate\"" },
            "theme": { "type": "string", "description": "EU DCAT theme code: ECON, SOCI, REGI, ENVI, GOVE, HEAL, EDUC, TRAN, AGRI, ENER, TECH, INTR, JUST, OP_DATPRO" },
            "level": { "type": ["integer", "string"], "description": "Only indicators published at this admin level: 0 (national) … 4, or \"adm3\"" },
            "class": { "type": "string", "enum": ["official", "third_party", "derived", "estimated"], "description": "Only indicators of this class" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Results per list (default 15)" }
        }),
        &["query"],
    )
}

#[derive(Deserialize)]
struct SearchArgs {
    #[serde(default)]
    query: String,
    theme: Option<String>,
    level: Option<Level>,
    class: Option<String>,
    limit: Option<usize>,
}

pub async fn search_catalog(
    _ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: SearchArgs = parse("search_catalog", args)?;
    if let Some(l) = a.level
        && !(0..=9).contains(&l.0)
    {
        return Err(ToolError::bad("level must be 0..4"));
    }
    let level = a.level.map(|l| level_word(i64::from(l.0)));
    let class = a.class.as_deref().map(str::to_lowercase);
    if let Some(c) = &class
        && !catalogue::INDICATOR_CLASSES.contains(&c.as_str())
    {
        return Err(ToolError::bad(format!("class {c:?}"))
            .hints(json!({ "valid": catalogue::INDICATOR_CLASSES })));
    }
    let found = search::search(
        cat,
        &SearchQuery {
            q: a.query.clone(),
            theme: a.theme.clone(),
            level: a.level.map(|l| l.0),
            class: class.clone(),
            published: Published::All,
            limit: a.limit,
        },
    );

    let ds_rows: Vec<Value> = found
        .datasets
        .iter()
        .map(|d| {
            json!({
                "id": d.id, "title": d.title, "kind": d.kind, "publication_class": d.publication_class,
                "themes": d.themes, "licence_statuses": d.licence_statuses,
                "indicator_count": d.indicator_count, "published": d.published, "dsv": d.dsv,
            })
        })
        .collect();
    let ind_rows: Vec<Value> = found
        .indicators
        .iter()
        .map(|i| {
            json!({
                "id": i.id, "label": i.label, "dataset": i.dataset, "dataset_title": i.dataset_title,
                "unit": i.unit_label.clone().or_else(|| i.unit.clone()), "class": i.class,
                "levels": i.levels, "dims": i.dims, "frequency": i.frequency, "published": i.published,
                "estimate": is_estimate_indicator(&i.id, &i.class),
            })
        })
        .collect();

    let filters: String = [
        a.theme.as_deref().map(|t| format!(", theme {t}")),
        level.as_deref().map(|l| format!(", level {l}")),
        class.as_deref().map(|c| format!(", class {c}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    let t = found.totals;
    let mut text = format!(
        "{} series, {} indicator(s) and {} dataset(s) match {:?}{filters}.\n",
        t.series, t.indicators, t.datasets, a.query,
    );
    if !found.not_found.is_empty() {
        text.push_str(&format!(
            "NO DATA on: {}. The catalogue does not know these words; say so instead of guessing.\n",
            found.not_found.join(", ")
        ));
    }
    for p in &found.places {
        text.push_str(&format!("PLACE {} is {} (district).\n", p.name, p.geo));
    }
    if !found.exact && t.series + t.indicators + t.datasets > 0 {
        text.push_str("Nothing has all the words; these are the nearest matches.\n");
    }
    if !found.series.is_empty() {
        text.push_str(
            "\nSERIES (the name in brackets is what compare_series and related_series take)\n",
        );
        for s in &found.series {
            text.push_str(&format!(
                "- {} [{}] {}; {}; to {}{}\n",
                s.label,
                s.series,
                s.unit.as_deref().unwrap_or("no unit"),
                s.class,
                s.last_period.as_deref().unwrap_or("?"),
                if s.areas > 1 {
                    format!("; {} areas", s.areas)
                } else {
                    String::new()
                },
            ));
        }
    }
    if !found.indicators.is_empty() {
        text.push_str("\nINDICATORS\n");
        for i in &found.indicators {
            text.push_str(&format!(
                "- {} — {} [{}; {}; levels {}; {}{}]\n",
                i.id,
                i.label,
                i.unit_label
                    .as_deref()
                    .or(i.unit.as_deref())
                    .unwrap_or("no unit"),
                i.class,
                i.levels.join(","),
                i.dataset,
                if i.published {
                    ""
                } else {
                    "; not published yet"
                },
            ));
        }
    }
    if !found.datasets.is_empty() {
        text.push_str("\nDATASETS\n");
        for d in &found.datasets {
            text.push_str(&format!(
                "- {} — {} [{}; {}; licence: {}; {}]\n",
                d.id,
                d.title,
                d.kind,
                if d.themes.is_empty() {
                    "no theme".to_owned()
                } else {
                    d.themes.join(",")
                },
                if d.licence_statuses.is_empty() {
                    "unknown".to_owned()
                } else {
                    d.licence_statuses.join(",")
                },
                if d.published {
                    format!("{} indicators, published", d.indicator_count)
                } else {
                    "not published yet".to_owned()
                },
            ));
        }
    }
    if t.series + t.indicators + t.datasets == 0 {
        text.push_str(
            "Nothing matched. Try fewer or broader words, or drop the theme/level/class filter.\n",
        );
    }

    let mut out = Out::new(
        json!({
            "query": a.query, "theme": a.theme, "level": level, "class": class,
            "exact": found.exact, "not_found": found.not_found, "places": found.places,
            "series": found.series, "indicators": ind_rows, "datasets": ds_rows,
            "totals": found.totals,
        }),
        text,
    )
    .datasets(found.series.iter().map(|s| s.dataset.clone()))
    .datasets(found.datasets.iter().take(10).map(|d| d.id.clone()))
    .datasets(found.indicators.iter().take(10).map(|i| i.dataset.clone()));
    if let Some(s) = found.series.first() {
        let mut call = json!({ "indicator_id": s.indicator, "geo": [s.geo] });
        if !s.dims.is_empty() {
            call["dims"] = json!(lanka_core::rows::dims_text(&s.dims));
        }
        out = out.next(Next::new(
            "query_indicator",
            call,
            format!("values of {}", s.label),
        ));
    }
    if let Some(d) = found.datasets.first() {
        out = out.next(Next::new(
            "describe_dataset",
            json!({ "dataset_id": d.id }),
            "limits, sources, indicators and example calls",
        ));
    }
    if let Some(i) = found.indicators.first() {
        out = out.next(Next::new(
            "describe_indicator",
            json!({ "indicator_id": i.id }),
            "definition, dims and levels",
        ));
    }
    if found.series.is_empty()
        && let Some(i) = found.indicators.iter().find(|i| i.published)
        && let Some(i) = cat.indicators.get(&i.id)
    {
        out = out.next(Next::new(
            "query_indicator",
            preset_query(i),
            "latest values",
        ));
    }
    Ok(out.estimate(
        found
            .indicators
            .iter()
            .any(|i| is_estimate_indicator(&i.id, &i.class)),
    ))
}

/// A ready-to-send `query_indicator` call for an indicator: national if it
/// has a national level, else its coarsest admin level.
fn preset_query(i: &IndicatorInfo) -> Value {
    if i.geo_levels.iter().any(|g| g == "national") {
        json!({ "indicator_id": i.id, "geo": ["LK"] })
    } else {
        let level = i
            .geo_levels
            .iter()
            .filter_map(|g| g.strip_prefix("adm").and_then(|n| n.parse::<i64>().ok()))
            .min()
            .unwrap_or(1);
        json!({ "indicator_id": i.id, "level": level })
    }
}

// ───────────────────────────── describe_dataset ────────────────────────────

pub fn describe_dataset_schema() -> Value {
    schema(
        json!({ "dataset_id": { "type": "string", "description": "Dataset id, e.g. dcs-census-2024-population" } }),
        &["dataset_id"],
    )
}

#[derive(Deserialize)]
struct DatasetArgs {
    dataset_id: String,
}

pub async fn describe_dataset(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: DatasetArgs = parse("describe_dataset", args)?;
    let card = query::dataset_card(&ctx.pool, cat, a.dataset_id.trim())
        .await
        .map_err(|e| ToolError::from(e).next(search_hint(&a.dataset_id)))?;
    let d = &card.dataset;
    let mut text = format!("DATASET {} — {}\n", d.id, d.title);
    text.push_str(&format!(
        "kind {}; class {}; {}; period {}–{}\n",
        d.kind,
        d.publication_class,
        d.current.as_ref().map_or_else(
            || "NOT PUBLISHED yet".to_owned(),
            |c| format!("version {} ({} rows)", c.dsv, c.row_count)
        ),
        d.time_from.as_deref().unwrap_or("?"),
        d.time_to.as_deref().unwrap_or("?"),
    ));
    text.push_str("\nLIMITS (read first — what this dataset cannot tell you)\n");
    if d.limits.is_empty() {
        text.push_str("- none recorded\n");
    }
    for l in &d.limits {
        text.push_str(&format!("- {l}\n"));
    }
    if !d.description.trim().is_empty() {
        text.push_str(&format!("\nDESCRIPTION\n{}\n", d.description.trim()));
    }
    if !d.method.trim().is_empty() {
        text.push_str(&format!("\nMETHOD\n{}\n", d.method.trim()));
    }
    text.push_str("\nSOURCES AND LICENCES\n");
    for s in &card.sources {
        let lic = card.licences.iter().find(|l| l.id == s.licence_id);
        text.push_str(&format!(
            "- {} ({}) — licence {} [{}]; cadence {}\n",
            s.title,
            s.publisher,
            s.licence_id,
            lic.map_or("unknown", |l| l.status.as_str()),
            s.cadence
        ));
    }
    if !card.freshness.is_empty() {
        text.push_str("\nFRESHNESS\n");
        for f in &card.freshness {
            text.push_str(&format!(
                "- {}: {}{}\n",
                f.source_id,
                f.state,
                f.last_success_at
                    .map(|t| format!(", last success {}", t.format("%Y-%m-%d")))
                    .unwrap_or_default()
            ));
        }
    }
    if !card.indicators.is_empty() {
        text.push_str(&format!("\nINDICATORS ({})\n", card.indicators.len()));
        for i in card.indicators.iter().take(60) {
            text.push_str(&format!(
                "- {} — {} [{}; {}; levels {}; dims {}; freq {}]\n",
                i.id,
                i.label,
                i.unit_label
                    .as_deref()
                    .or(i.unit.as_deref())
                    .unwrap_or("no unit"),
                i.class,
                i.geo_levels.join(","),
                if i.dims.is_empty() {
                    "none".to_owned()
                } else {
                    i.dims.join(",")
                },
                i.freq
            ));
        }
        if card.indicators.len() > 60 {
            text.push_str(&format!(
                "… and {} more (see structured content)\n",
                card.indicators.len() - 60
            ));
        }
    }
    let estimate = card
        .indicators
        .iter()
        .any(|i| is_estimate_indicator(&i.id, &i.class));
    let mut result = serde_json::to_value(&card)
        .map_err(|e| ToolError::new("internal", format!("serialising the card: {e}")))?;
    if let Some(o) = result.as_object_mut() {
        // limits first, then the rest
        let limits = o.remove("limits").unwrap_or(Value::Null);
        let mut ordered = serde_json::Map::new();
        ordered.insert("limits".to_owned(), limits);
        for (k, v) in std::mem::take(o) {
            ordered.insert(k, v);
        }
        *o = ordered;
    }
    let mut out = Out::new(result, text)
        .datasets([d.id.clone()])
        .estimate(estimate);
    if d.kind == "features" {
        out = out.next(Next::new(
            "find_features",
            json!({ "dataset": d.id, "limit": 10 }),
            "a first page of features",
        ));
    }
    for i in card
        .indicators
        .iter()
        .filter(|_| d.current.is_some())
        .take(2)
    {
        out = out.next(Next::new(
            "query_indicator",
            preset_query(i),
            format!("latest values of {}", i.id),
        ));
    }
    Ok(out)
}

// ───────────────────────────── describe_indicator ──────────────────────────

pub fn describe_indicator_schema() -> Value {
    schema(
        json!({ "indicator_id": { "type": "string", "description": "Indicator id, e.g. census24.pop_total" } }),
        &["indicator_id"],
    )
}

#[derive(Deserialize)]
struct IndicatorArgs {
    indicator_id: String,
}

pub async fn describe_indicator(
    _ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: IndicatorArgs = parse("describe_indicator", args)?;
    let id = a.indicator_id.trim();
    let Some(i) = cat.indicators.get(id) else {
        let tail = id.rsplit('.').next().unwrap_or(id).replace('_', " ");
        return Err(
            ToolError::new("not_found", format!("not_found: no indicator \"{id}\""))
                .next(search_hint(&tail)),
        );
    };
    let detail = catalogue::indicator_detail(cat, id)
        .map_err(|e| ToolError::from(e).next(search_hint(id)))?;
    let ds = cat.datasets.get(&i.dataset_id);
    let completed_by: Vec<&String> = detail.completed_by.iter().collect();
    let siblings: Vec<&str> = detail.same_dataset.iter().map(String::as_str).collect();
    let published = ds
        .filter(|d| d.indicator_ids.contains(&i.id))
        .and_then(|d| d.current.as_ref());
    let mut text = format!("INDICATOR {} — {}\n", i.id, i.label);
    text.push_str(&format!(
        "unit: {}{}; measure {}; aggregation {}; class {}{}\n",
        i.unit_label
            .as_deref()
            .or(i.unit.as_deref())
            .unwrap_or("none"),
        if i.unit_mult == 0 {
            String::new()
        } else {
            format!(" (values ×10^{})", i.unit_mult)
        },
        i.measure_type,
        i.aggregation,
        i.class,
        if i.time_invariant {
            "; time-invariant (the period is when it was made)"
        } else {
            ""
        },
    ));
    text.push_str(&format!(
        "levels: {}; frequency {} ({}); dataset {}{}\n",
        i.geo_levels.join(", "),
        i.freq,
        i.period_type,
        i.dataset_id,
        published.map_or("; NOT PUBLISHED yet".to_owned(), |c| format!(
            " (version {})",
            c.dsv
        )),
    ));
    if let Some(c) = &i.completes {
        text.push_str(&format!(
            "completes {c} at levels its source does not print (basis computed)\n"
        ));
    }
    if !completed_by.is_empty() {
        text.push_str(&format!(
            "roll-ups that complete it: {}\n",
            completed_by
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for d in &detail.dimensions {
        text.push_str(&format!(
            "dim {}: {}\n",
            d.dim,
            if d.codes.is_empty() {
                "no codes recorded".to_owned()
            } else {
                d.codes
                    .iter()
                    .map(|c| match d.labels.get(c) {
                        Some(l) if !l.eq_ignore_ascii_case(c) => format!("{c} = {l}"),
                        _ => c.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            }
        ));
    }
    if let Some(d) = ds {
        if !d.limits.is_empty() {
            text.push_str("\nLIMITS of the dataset\n");
            for l in &d.limits {
                text.push_str(&format!("- {l}\n"));
            }
        }
        if !d.indicator_ids.is_empty() && !siblings.is_empty() {
            text.push_str(&format!("\nsame dataset: {}\n", siblings.join(", ")));
        }
    }
    let estimate = is_estimate_indicator(&i.id, &i.class);
    let result = serde_json::to_value(&detail)
        .map_err(|e| ToolError::new("internal", format!("serialising the definition: {e}")))?;
    let mut out = Out::new(result, text)
        .datasets([i.dataset_id.clone()])
        .estimate(estimate);
    if published.is_some() {
        out = out.next(Next::new("query_indicator", preset_query(i), "values"));
        if let Some(l) = i
            .geo_levels
            .iter()
            .filter_map(|g| g.strip_prefix("adm").and_then(|n| n.parse::<i64>().ok()))
            .min()
        {
            out = out.next(Next::new(
                "rank_areas",
                json!({ "indicator_id": i.id, "level": l, "order": "desc", "limit": 10 }),
                "highest areas",
            ));
        }
    }
    out = out.next(Next::new(
        "describe_dataset",
        json!({ "dataset_id": i.dataset_id }),
        "limits, sources and licence",
    ));
    Ok(out)
}

// ───────────────────────────── list_releases ───────────────────────────────

pub fn releases_schema() -> Value {
    schema(
        json!({
            "since": { "type": "string", "description": "Release id (YYYYMMDD.N) or date (YYYYMMDD): releases at or after it" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Default 20" }
        }),
        &[],
    )
}

#[derive(Deserialize)]
struct ReleasesArgs {
    since: Option<String>,
    limit: Option<i64>,
}

pub async fn list_releases(
    ctx: &McpContext,
    _cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: ReleasesArgs = parse("list_releases", args)?;
    let rows = places::releases(&ctx.pool, a.since.as_deref(), a.limit).await?;
    let mut text = format!("{} release(s), newest first\n", rows.len());
    for r in &rows {
        text.push_str(&format!(
            "- {}  {}{}\n",
            r.data_version,
            r.created_at.format("%Y-%m-%d %H:%M UTC"),
            r.notes
                .as_deref()
                .filter(|n| !n.is_empty())
                .map(|n| format!("  — {n}"))
                .unwrap_or_default()
        ));
    }
    Ok(Out::new(json!({ "releases": rows }), text))
}

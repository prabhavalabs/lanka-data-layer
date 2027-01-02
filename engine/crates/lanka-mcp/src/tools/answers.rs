//! `compare_series`, `related_series`, `answer_guide`, and the prompts: from
//! a question to an answer that rests on the data.

use lanka_core::Catalog;
use lanka_core::guides::{GUIDES, Guide, RULES, guide};
use lanka_core::relate;
use lanka_core::series_key::SeriesKey;
use rmcp::model::{GetPromptResult, Prompt, PromptArgument, PromptMessage, Role};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, parse, query_string, schema, search_hint};
use crate::McpContext;
use crate::out::{Next, Out, ToolError, num};

fn internal(e: &serde_json::Error) -> ToolError {
    ToolError::new("internal", format!("serialising the result: {e}"))
}

// ───────────────────────────── compare_series ──────────────────────────────

const SERIES: &str = "A series as search_catalog names it: indicator/dimension:code,…@area, e.g. price.wfp_median/commodity:wfp_potatoes_local,pricetype:retail@LK";

pub fn compare_schema() -> Value {
    schema(
        json!({
            "a": { "type": "string", "description": SERIES },
            "b": { "type": "string", "description": "The other series, named the same way" },
            "from": { "type": "string", "description": "First period compared, e.g. 2019-01 (default: all they have in common)" },
            "to": { "type": "string", "description": "Last period compared" }
        }),
        &["a", "b"],
    )
}

#[derive(Deserialize)]
struct CompareArgs {
    a: String,
    b: String,
    from: Option<String>,
    to: Option<String>,
}

pub async fn compare_series(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: CompareArgs = parse("compare_series", args)?;
    let c = relate::compare(
        &ctx.pool,
        cat,
        &a.a,
        &a.b,
        a.from.as_deref(),
        a.to.as_deref(),
    )
    .await
    .map_err(|e| ToolError::from(e).next(search_hint(&a.a)))?;
    let mut text = format!("{}\n\n", c.answer);
    for (k, s) in [("a", &c.a), ("b", &c.b)] {
        text.push_str(&format!(
            "{k}: {} [{}; change in {}; {}]\n",
            s.series.label,
            s.series.unit.as_deref().unwrap_or("no unit"),
            s.change_in,
            s.series.series,
        ));
    }
    text.push_str("\nYEARLY CHANGE period: a | b\n");
    for p in c.pairs.iter().rev().take(36).rev() {
        text.push_str(&format!("{}: {} | {}\n", p.period, num(p.a), num(p.b)));
    }
    if c.pairs.len() > 36 {
        text.push_str(&format!(
            "({} earlier ones in the structured content)\n",
            c.pairs.len() - 36
        ));
    }
    text.push_str("\nREAD IT LIKE THIS\n");
    for n in &c.notes {
        text.push_str(&format!("- {n}\n"));
    }
    for s in [&c.a, &c.b] {
        for l in &s.limits {
            text.push_str(&format!("- limit of {}: {l}\n", s.series.dataset));
        }
    }
    let href = query_string(
        "/v2/series/compare",
        &[
            ("a", Some(&c.a.series.series)),
            ("b", Some(&c.b.series.series)),
            ("from", a.from.as_deref()),
            ("to", a.to.as_deref()),
        ],
    );
    let mut out = Out::new(serde_json::to_value(&c).map_err(|e| internal(&e))?, text)
        .datasets([c.a.series.dataset.clone(), c.b.series.dataset.clone()]);
    for (k, s) in [&c.a, &c.b].into_iter().enumerate() {
        if s.series.frequency == "M" {
            let next = Next::new(
                "related_series",
                json!({ "series": s.series.series }),
                format!("what moves with {}", s.series.label),
            );
            out = out.next(if k == 0 {
                next.with_href(href.clone())
            } else {
                next
            });
        }
    }
    Ok(out)
}

// ───────────────────────────── related_series ──────────────────────────────

pub fn related_schema() -> Value {
    schema(
        json!({ "series": { "type": "string", "description": format!("{SERIES}. It has to be monthly") } }),
        &["series"],
    )
}

#[derive(Deserialize)]
struct RelatedArgs {
    series: String,
}

pub async fn related_series(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: RelatedArgs = parse("related_series", args)?;
    let r = relate::related(&ctx.pool, cat, &a.series)
        .await
        .map_err(|e| ToolError::from(e).next(search_hint(&a.series)))?;
    let mut text = format!(
        "{} of {} monthly series move with \"{}\", closest first.\n",
        r.related.len(),
        r.compared_with,
        r.series.label
    );
    for x in &r.related {
        text.push_str(&format!(
            "- r = {} ({} to {}; {} months): {} [{}]\n",
            num(x.link.r),
            num(x.link.interval[0]),
            num(x.link.interval[1]),
            x.link.periods,
            x.series.label,
            x.series.series
        ));
    }
    for n in &r.notes {
        text.push_str(&format!("* {n}\n"));
    }
    let mut out = Out::new(serde_json::to_value(&r).map_err(|e| internal(&e))?, text)
        .datasets([r.series.dataset.clone()])
        .datasets(r.related.iter().map(|x| x.series.dataset.clone()));
    if let Some(x) = r.related.first() {
        out = out.next(Next::new(
            "compare_series",
            json!({ "a": r.series.series, "b": x.series.series }),
            "the closest one, month by month",
        ));
    }
    Ok(out)
}

// ───────────────────────────── answer_guide ────────────────────────────────

fn ids() -> Vec<&'static str> {
    GUIDES.iter().map(|g| g.id).collect()
}

pub fn guide_schema() -> Value {
    schema(
        json!({ "topic": { "type": "string", "enum": ids(), "description": "Which question; leave out to list them" } }),
        &[],
    )
}

#[derive(Deserialize)]
struct GuideArgs {
    topic: Option<String>,
}

/// The `query_indicator` call that reads a series of a guide.
fn read_call(cat: &Catalog, series: &str) -> Option<Value> {
    let k = SeriesKey::parse("series", series).ok()?;
    let i = cat.indicators.get(&k.indicator)?;
    let mut call = json!({ "indicator_id": i.id });
    match k.geo {
        Some(g) => call["geo"] = json!([g]),
        None => call["level"] = json!(2),
    }
    if !k.dims.is_empty() {
        call["dims"] = json!(k.dims.canonical());
    }
    Some(call)
}

fn guide_text(g: &Guide, site: &str) -> String {
    let mut t = format!("QUESTION {}\n\nREAD\n", g.question);
    for r in g.read {
        t.push_str(&format!("- {}: {}\n", r.series, r.why));
    }
    t.push_str("\nWORK IT OUT\n");
    for w in g.work_out {
        t.push_str(&format!("- {w}\n"));
    }
    t.push_str("\nTHE DATA CANNOT TELL (say so)\n");
    for l in g.cannot_tell {
        t.push_str(&format!("- {l}\n"));
    }
    t.push_str("\nRULES\n");
    for r in RULES {
        t.push_str(&format!("- {r}\n"));
    }
    if let Some(p) = g.page {
        t.push_str(&format!("\nThe same answer with charts: {site}{p}\n"));
    }
    t
}

pub async fn answer_guide(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: GuideArgs = parse("answer_guide", args)?;
    let Some(topic) = a.topic.filter(|t| !t.trim().is_empty()) else {
        let mut text = "GUIDES (call again with topic)\n".to_owned();
        for g in GUIDES {
            text.push_str(&format!("- {}: {}\n", g.id, g.question));
        }
        text.push_str("\nRULES for every answer\n");
        for r in RULES {
            text.push_str(&format!("- {r}\n"));
        }
        let list: Vec<Value> = GUIDES
            .iter()
            .map(|g| json!({ "id": g.id, "question": g.question }))
            .collect();
        return Ok(Out::new(json!({ "guides": list, "rules": RULES }), text));
    };
    let Some(g) = guide(&topic) else {
        return Err(ToolError::bad(format!("there is no guide \"{topic}\""))
            .hints(json!({ "valid": ids() })));
    };
    let reads: Vec<Value> = g
        .read
        .iter()
        .filter_map(|r| {
            Some(json!({ "series": r.series, "why": r.why, "tool": "query_indicator", "arguments": read_call(cat, r.series)? }))
        })
        .collect();
    let mut out = Out::new(
        json!({
            "id": g.id, "question": g.question, "read": reads,
            "work_out": g.work_out, "cannot_tell": g.cannot_tell, "rules": RULES, "page": g.page,
        }),
        guide_text(g, &ctx.public_base()),
    );
    for r in g.read.iter().take(4) {
        if let Some(call) = read_call(cat, r.series) {
            out = out.next(Next::new("query_indicator", call, r.why));
        }
    }
    Ok(out)
}

// ───────────────────────────── prompts ─────────────────────────────────────

/// The guides as MCP prompts: in many clients they are commands to pick.
#[must_use]
pub fn prompts() -> Vec<Prompt> {
    GUIDES
        .iter()
        .map(|g| {
            Prompt::new(
                g.id,
                Some(g.question),
                Some(vec![
                    PromptArgument::new("details")
                        .with_description(
                            "Your question in your own words, with what you know: a price, a place, a year",
                        )
                        .with_required(false),
                ]),
            )
            .with_title(g.question)
        })
        .collect()
}

/// One prompt with the person's own words in it.
#[must_use]
pub fn prompt(name: &str, details: Option<&str>, site: &str) -> Option<GetPromptResult> {
    let g = guide(name)?;
    let asked = details
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| format!("\nIn my words: {d}\n"))
        .unwrap_or_default();
    let text = format!(
        "{}\n{asked}\nAnswer from the data of Lanka Data Layer. Read the series below with query_indicator (or find others with search_catalog) before you answer.\n\n{}",
        g.question,
        guide_text(g, site)
    );
    Some(
        GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)])
            .with_description(g.question),
    )
}

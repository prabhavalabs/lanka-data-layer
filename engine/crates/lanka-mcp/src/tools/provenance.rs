//! `get_provenance`: one value traced to its source — `lanka_core::query::provenance`,
//! as `GET /v2/observations/{id}/provenance`.

use lanka_core::Catalog;
use lanka_core::query;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, parse};
use crate::McpContext;
use crate::out::{Next, Out, ToolError, is_estimate_basis, num};

pub fn schema() -> Value {
    super::schema(
        json!({
            "obs_id": {
                "type": ["integer", "string"],
                "description": "The obs_id of a value, as query_indicator rows and get_area_profile values carry it (e.g. 4294967297)"
            }
        }),
        &["obs_id"],
    )
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ObsId {
    N(i64),
    S(String),
}

#[derive(Deserialize)]
struct Args {
    obs_id: ObsId,
}

pub async fn get_provenance(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: Args = parse("get_provenance", args)?;
    let obs_id = match a.obs_id {
        ObsId::N(n) => n,
        ObsId::S(s) => s.trim().parse::<i64>().map_err(|_| {
            ToolError::bad(format!("obs_id {s:?} is not a number")).item(
                lanka_core::problem::ProblemItem::new(
                    "obs_id",
                    "a positive integer from a data row",
                ),
            )
        })?,
    };
    if obs_id <= 0 {
        return Err(ToolError::bad("obs_id must be a positive integer"));
    }
    let p = query::provenance(&ctx.pool, cat, obs_id).await?;
    let mut text = format!(
        "VALUE {} — {} {} {}{}: {}{}\n",
        p.obs_id,
        p.indicator_id,
        p.geo_code,
        p.period,
        if p.dims.is_empty() {
            String::new()
        } else {
            format!(" [{}]", lanka_core::rows::dims_text(&p.dims))
        },
        p.value.map_or_else(|| "no value".to_owned(), num),
        match (p.lo, p.hi) {
            (Some(lo), Some(hi)) => format!(" [{}–{}]", num(lo), num(hi)),
            _ => String::new(),
        },
    );
    text.push_str(&format!(
        "basis {}, status {}{}\n",
        p.basis,
        p.status,
        if p.flags.is_empty() {
            String::new()
        } else {
            format!(", flags {}", p.flags)
        }
    ));
    text.push_str(&format!(
        "dataset {} version {}{}\n",
        p.dataset_id,
        p.dsv,
        p.closed_by_dsv
            .as_deref()
            .map(|d| format!(" (superseded by {d})"))
            .unwrap_or_else(|| " (current)".to_owned())
    ));
    match &p.verbatim {
        Some(v) => text.push_str(&format!("published upstream as: {v:?}\n")),
        None => text.push_str("no verbatim token recorded (computed or bulk-loaded value)\n"),
    }
    if let Some(l) = &p.locator {
        text.push_str(&format!("locator in the source file: {l}\n"));
    }
    if let Some(m) = &p.method {
        text.push_str(&format!(
            "method: {m}{}\n",
            p.confidence
                .map(|c| format!(", confidence {}", num(f64::from(c))))
                .unwrap_or_default()
        ));
    }
    if let Some(r) = &p.review {
        text.push_str(&format!(
            "review: {r}{}\n",
            p.reviewed_by
                .as_deref()
                .map(|b| format!(" by {b}"))
                .unwrap_or_default()
        ));
    }
    match (&p.artifact_url, &p.artifact_sha256) {
        (Some(u), Some(h)) => text.push_str(&format!(
            "source file: {u}{} sha256 {h}{}\n",
            p.edition
                .as_deref()
                .map(|e| format!(" (edition {e})"))
                .unwrap_or_default(),
            p.fetched_at
                .map(|t| format!(", fetched {}", t.format("%Y-%m-%d")))
                .unwrap_or_default()
        )),
        (None, Some(h)) => text.push_str(&format!("archived source file sha256 {h}\n")),
        _ => text.push_str("no archived source file is linked to this value\n"),
    }
    let estimate = is_estimate_basis(&p.basis)
        || cat
            .indicators
            .get(&p.indicator_id)
            .is_some_and(|i| crate::out::is_estimate_indicator(&i.id, &i.class));
    let dataset = p.dataset_id.clone();
    let (indicator, geo) = (p.indicator_id.clone(), p.geo_code.clone());
    let data = serde_json::to_value(&p).map_err(|e| ToolError::new("internal", e.to_string()))?;
    Ok(Out::new(data, text)
        .datasets([dataset.clone()])
        .estimate(estimate)
        .next(
            Next::new(
                "query_indicator",
                json!({ "indicator_id": indicator, "geo": [geo] }),
                "the whole series this value belongs to",
            )
            .with_href(format!("/v2/indicators/{indicator}/series?geo={geo}")),
        )
        .next(Next::new(
            "describe_dataset",
            json!({ "dataset_id": dataset }),
            "the dataset's method, limits and licence",
        ))
        .next(Next::link(
            format!("/v2/observations/{obs_id}/provenance"),
            "the same record over REST",
        )))
}

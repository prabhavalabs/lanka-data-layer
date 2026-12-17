//! Only named, public JSON reads. Reusing the HTTP handlers preserves their
//! privacy filters, validation, attribution and paging on both transports.
use std::collections::BTreeMap;

use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use lanka_core::{Catalog, civic::percent_encode};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{Caller, parse, schema};
use crate::{
    McpContext,
    out::{Out, ToolError},
};

// Template, supported query fields. File, tile, redirect and app routes
// deliberately have no entry here.
const READS: &[(&str, &str)] = &[
    (
        "gazettes",
        "q no from to kind type place in sort page cursor limit",
    ),
    ("gazettes/meta", "type"),
    ("gazettes/{doc_id}", ""),
    ("documents/{doc_id}", ""),
    ("civic/instruments", ""),
    ("civic/instruments/{doc_id}/changes", ""),
    ("civic/structure", "at"),
    ("civic/diff", "from to"),
    ("civic/lineage", "from to"),
    ("civic/entities", "q limit"),
    ("civic/entities/{key}", ""),
    ("civic/presidents", ""),
    ("civic/eras", "from to"),
    ("civic/offices", "at"),
    ("civic/offices/counts", "from to"),
    ("civic/persons/{key}", ""),
    ("civic/portfolio-families", ""),
    ("civic/portfolio-families/{family_key}/places", ""),
    ("civic/tenures", "office person family"),
    ("places/{pcode}/government", ""),
    ("observations/{id}/provenance", ""),
    ("indicators/{id}/coverage", ""),
    ("status", ""),
    ("status/sources", "state schedulable"),
    ("status/datasets", "state"),
    ("status/incidents", "open limit"),
    ("status/outages", ""),
    ("status/runs", "since source status cursor limit"),
    ("status/events", "after level source limit"),
    ("units", "level parent cursor limit"),
    ("units/{pcode}/geometry", "simplify"),
    ("tiles", ""),
    ("grids", ""),
    ("grids/{id}", ""),
    ("point", "lat lon layers"),
    ("radius", "lat lon km layer period"),
    ("features/{dataset}", "bbox within kind q cursor limit"),
    ("features/{dataset}/{key}", ""),
];

pub fn read_schema() -> Value {
    let params = READS
        .iter()
        .filter(|(_, q)| !q.is_empty())
        .map(|(r, q)| format!("{r}: {q}"))
        .collect::<Vec<_>>()
        .join("; ");
    schema(
        json!({
            "resource":{"type":"string","enum":READS.iter().map(|r|r.0).collect::<Vec<_>>()},
            "params":{"type":"object","additionalProperties":{"type":"string"},"description":format!("Supply each {{placeholder}} by name, e.g. key or doc_id. Use strings for all values. Query parameters by resource: {params}")},
            "select":{"type":"string","description":"Optional JSON Pointer within the payload, e.g. /portfolios/0."},
            "offset":{"type":"integer","minimum":0,"description":"Resume a selected array or large object at next_offset. For endpoint pagination use params.page or params.cursor."}
        }),
        &["resource"],
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    resource: String,
    #[serde(default)]
    params: BTreeMap<String, String>,
    #[serde(default)]
    select: String,
    #[serde(default)]
    offset: usize,
}

impl Read {
    fn uri(&self) -> Result<String, ToolError> {
        let (_, fields) = READS
            .iter()
            .find(|r| r.0 == self.resource)
            .ok_or_else(|| ToolError::bad("Unknown public resource"))?;
        let mut path = format!("/v2/{}", self.resource);
        let mut query = vec![];
        for (k, v) in &self.params {
            let placeholder = format!("{{{k}}}");
            if v.len() > 2048 || v.chars().any(char::is_control) {
                return Err(ToolError::bad("Invalid parameter value"));
            }
            if path.split('/').any(|segment| segment == placeholder) {
                if matches!(v.as_str(), "" | "." | "..")
                    || (self.resource == "features/{dataset}/{key}" && k == "key" && v == "points")
                {
                    return Err(ToolError::bad("Invalid record identifier"));
                }
                path = path.replace(&placeholder, &percent_encode(v));
            } else if fields.split_whitespace().any(|f| f == k) {
                query.push(format!("{k}={}", percent_encode(v)));
            } else {
                return Err(ToolError::bad(format!("Unsupported parameter {k}")));
            }
        }
        if path.contains('{') {
            return Err(ToolError::bad("Missing path parameter"));
        }
        if !query.is_empty() {
            path.push('?');
            path.push_str(&query.join("&"));
        }
        Ok(path)
    }
}

fn size(v: &Value) -> usize {
    v.to_string().len()
}

fn portion(value: &Value, select: &str, offset: usize) -> Result<Value, ToolError> {
    const BUDGET: usize = 160 * 1024;
    if let Some(rows) = value.as_array() {
        if offset > rows.len() {
            return Err(ToolError::bad("Offset exceeds array length"));
        }
        let mut end = offset;
        let mut bytes = 0;
        for row in rows.iter().skip(offset).take(crate::MAX_ROWS) {
            bytes += size(row) + 1;
            if bytes > BUDGET {
                break;
            }
            end += 1;
        }
        if offset < rows.len() && end == offset {
            return Ok(
                json!({"select_item":format!("{select}/{offset}"), "total":rows.len(),
                "next_offset":(offset+1<rows.len()).then_some(offset+1)}),
            );
        }
        return Ok(
            json!({"payload":&rows[offset..end],"total":rows.len(),"next_offset":(end<rows.len()).then_some(end)}),
        );
    }
    if size(value) > BUDGET {
        let obj = value
            .as_object()
            .ok_or_else(|| ToolError::bad("Field too large for MCP, use the REST endpoint"))?;
        if offset > obj.len() {
            return Err(ToolError::bad("Offset exceeds object length"));
        }
        let mut page = serde_json::Map::new();
        let mut select_fields = Vec::new();
        let mut bytes = 0;
        for (k, v) in obj.iter().skip(offset).take(crate::MAX_ROWS) {
            let cost = k.len() + size(v) + 4;
            if cost > BUDGET {
                select_fields.push(format!(
                    "{select}/{}",
                    k.replace('~', "~0").replace('/', "~1")
                ));
            } else if bytes + cost > BUDGET {
                break;
            } else {
                bytes += cost;
                page.insert(k.clone(), v.clone());
            }
        }
        let end = offset + page.len() + select_fields.len();
        return Ok(
            json!({"payload":page,"select_fields":select_fields,"total":obj.len(),"next_offset":(end<obj.len()).then_some(end)}),
        );
    }
    if offset != 0 {
        return Err(ToolError::bad("Offset requires an array or large object"));
    }
    Ok(json!({"payload":value}))
}

pub async fn read(
    ctx: &McpContext,
    _cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: Read = parse("read_public_data", args)?;
    let uri = a.uri()?;
    let request = Request::get(&uri)
        .body(Body::empty())
        .map_err(|_| ToolError::bad("Invalid parameters"))?;
    let router = ctx
        .public
        .clone()
        .ok_or_else(|| ToolError::unavailable("Public reads unavailable"))?;
    let response = router
        .oneshot(request)
        .await
        .unwrap_or_else(|never| match never {});
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .map_err(|_| ToolError::bad("Response too large, narrow the request"))?;
    if status.is_server_error() {
        return Err(ToolError::unavailable(
            "Public data temporarily unavailable",
        ));
    }
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| ToolError::bad(format!("No JSON response ({status})")))?;
    if !status.is_success() {
        return Err(ToolError::bad(
            body["message"]
                .as_str()
                .unwrap_or("Invalid public data request"),
        ));
    }
    let selected = body
        .get("payload")
        .unwrap_or(&body)
        .pointer(&a.select)
        .ok_or_else(|| ToolError::bad("Unknown payload field"))?;
    let mut result = portion(selected, &a.select, a.offset)?;
    result["meta"] = body["meta"].clone();
    result["href"] = json!(uri);
    let text = format!("{} {}\n{}", a.resource, a.select, result);
    Ok(Out::new(result, text))
}

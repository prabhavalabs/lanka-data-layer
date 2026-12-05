//! Result and error assembly shared by every tool: the response contract of
//! ADR 0030 carried over MCP (06 §4 "Result rules").
//!
//! A successful call's `structuredContent` is the REST success document:
//!
//! ```text
//! { data,                                   // the tool's own result
//!   meta: { request_id, contract_version, data_version, dataset_versions[],
//!           sources[], licences[], page?,   // as REST (page only when the result is a page)
//!           estimate_notice, notices[], truncated },   // MCP additions, always present
//!   links: { self: {tool, arguments},       // the call that produced this result
//!            related: [{tool, arguments, why, href}] } }
//! ```
//!
//! `links.related` keeps the **tool form** (`tool` + `arguments`, ready to
//! send as a `tools/call`) because that is what an MCP client can act on;
//! `href` is the REST route (or bulk file) with the same data, when there is
//! one, and an entry with `tool: null` is a REST/bulk link only.
//!
//! A failed call is `isError: true` and its `structuredContent` is the RFC
//! 9457 problem document of ADR 0030 §4 with the same `code`s as REST, plus
//! the extension members `tool`, `related` (follow-up calls, tool form) and
//! `retry_after_s` when known.
//!
//! The text block (what a model reads first) stays compact: the estimate
//! notice (when any value is modelled), the tool's own text, then a footer
//! with the data version, sources and follow-up calls. At most [`MAX_ROWS`]
//! rows and [`MAX_RESULT_BYTES`] bytes leave the server per call; truncation
//! is always explicit: `meta.page` (with `next_cursor` when the tool pages)
//! and a `links.related` entry with the REST or bulk route of the full data,
//! or `meta.truncated` when the byte cap trimmed a list.

use lanka_core::envelope::PageMeta;
use lanka_core::problem::{ProblemCode, ProblemItem};
use lanka_core::{Catalog, CoreError};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};

/// Rows per result (06 §4).
pub const MAX_ROWS: usize = 500;
/// Bytes per result, structured content and text together (06 §4).
pub const MAX_RESULT_BYTES: usize = 256 * 1024;
/// Text block cap: the structured content carries the full rows.
const MAX_TEXT_BYTES: usize = 20 * 1024;

/// A ready-to-send follow-up call (`links.related` entry).
#[derive(Debug, Clone)]
pub struct Next {
    /// The tool to call; `None` = a REST or bulk link only (`href`).
    pub tool: Option<&'static str>,
    pub arguments: Value,
    pub why: String,
    /// The REST route that returns the same data (downloads, overflow).
    pub href: Option<String>,
}

impl Next {
    pub fn new(tool: &'static str, arguments: Value, why: impl Into<String>) -> Self {
        Self {
            tool: Some(tool),
            arguments: strip_nulls(arguments),
            why: why.into(),
            href: None,
        }
    }

    /// A link to a REST route or a bulk file (no tool does this).
    pub fn link(href: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            tool: None,
            arguments: Value::Null,
            why: why.into(),
            href: Some(href.into()),
        }
    }

    #[must_use]
    pub fn with_href(mut self, href: impl Into<String>) -> Self {
        self.href = Some(href.into());
        self
    }

    fn to_json(&self) -> Value {
        json!({
            "tool": self.tool,
            "arguments": if self.tool.is_some() { self.arguments.clone() } else { Value::Null },
            "why": self.why,
            "href": self.href,
        })
    }

    fn to_text(&self) -> String {
        match self.tool {
            Some(t) => format!("{t}({})", compact_args(&self.arguments)),
            None => format!("GET {}", self.href.as_deref().unwrap_or("")),
        }
    }
}

/// Drops `null` members of an argument object: a follow-up call is sent as
/// written, and `"parent": null` is not an argument.
fn strip_nulls(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(_, v)| !v.is_null()).collect()),
        other => other,
    }
}

/// `{"a":1,"b":"x"}` → `a=1, b="x"`.
fn compact_args(v: &Value) -> String {
    match v {
        Value::Object(m) => m
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

/// A successful tool answer, before the envelope is applied.
#[derive(Debug, Default)]
pub struct Out {
    /// The tool's structured payload (`data`).
    pub result: Value,
    /// The tool's own text rendering.
    pub text: String,
    /// Datasets whose sources and licences the answer cites.
    pub datasets: Vec<String>,
    pub next: Vec<Next>,
    /// Any returned value is estimated, forecast or from an estimate-class indicator.
    pub estimate: bool,
    pub notices: Vec<String>,
    /// Set when the result is one page of a longer list (`meta.page`).
    pub page: Option<PageMeta>,
}

impl Out {
    pub fn new(result: Value, text: String) -> Self {
        Self {
            result,
            text,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn datasets<I, S>(mut self, ids: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.datasets.extend(ids.into_iter().map(Into::into));
        self
    }

    #[must_use]
    pub fn next(mut self, n: Next) -> Self {
        self.next.push(n);
        self
    }

    #[must_use]
    pub fn estimate(mut self, yes: bool) -> Self {
        self.estimate |= yes;
        self
    }

    #[must_use]
    pub fn notice(mut self, n: impl Into<String>) -> Self {
        self.notices.push(n.into());
        self
    }

    /// Marks the result as one page (`meta.page`).
    #[must_use]
    pub fn page(mut self, page: PageMeta) -> Self {
        self.page = Some(page);
        self
    }

    /// Marks a list capped at [`MAX_ROWS`]: `meta.page` with the total and
    /// no cursor, and a `links.related` entry with the REST route of the
    /// whole result (`href`).
    #[must_use]
    pub fn capped(mut self, total: usize, href: impl Into<String>) -> Self {
        self.page = Some(PageMeta::new(
            u32::try_from(MAX_ROWS).unwrap_or(u32::MAX),
            total.min(MAX_ROWS),
            Some(total as u64),
            None,
        ));
        self.next.insert(
            0,
            Next::link(
                href,
                format!("all {total} rows (this result holds the first {MAX_ROWS})"),
            ),
        );
        self
    }
}

/// The one-sentence estimate notice (04 §8): repeated in the text block so a
/// model does not paraphrase a modelled value as a fact.
pub const ESTIMATE_NOTICE: &str = "ESTIMATE: at least one value below is modelled or forecast (basis `estimated` or `forecast`, or an est./idx./acc./exp. indicator), not an official figure. Say \"estimated\" when quoting it, give the interval when there is one, and read the dataset's method page and limits first (describe_dataset).";

/// Whether an indicator id belongs to a reserved estimate namespace
/// (04 §8.2) or its class says so.
#[must_use]
pub fn is_estimate_indicator(id: &str, class: &str) -> bool {
    class == "estimated"
        || ["est.", "idx.", "acc.", "exp."]
            .iter()
            .any(|p| id.starts_with(p))
}

/// Whether a row basis is modelled.
#[must_use]
pub fn is_estimate_basis(basis: &str) -> bool {
    matches!(basis, "estimated" | "forecast")
}

/// The call being answered: what the envelope and the problem document cite.
#[derive(Debug, Clone, Default)]
pub struct Call {
    pub tool: String,
    pub arguments: Value,
    /// The HTTP request's id (`X-Request-Id`) on Streamable HTTP; a fresh
    /// ULID per call over stdio.
    pub request_id: String,
    /// Public site origin for problem `type` URIs (`""` = relative).
    pub site: String,
}

impl Call {
    #[must_use]
    pub fn new(tool: &str, arguments: Value) -> Self {
        Self {
            tool: tool.to_owned(),
            arguments,
            request_id: lanka_core::request::new_request_id(),
            site: String::new(),
        }
    }
}

fn footer(meta: &lanka_core::Meta, next: &[Next]) -> String {
    let mut f = String::new();
    f.push_str("\n—\n");
    f.push_str(&format!(
        "data_version: {}",
        meta.data_version.as_deref().unwrap_or("none")
    ));
    if !meta.sources.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        for s in &meta.sources {
            let status = meta
                .licences
                .iter()
                .find(|l| l.id == s.licence)
                .map_or("", |l| l.status.as_str());
            parts.push(format!(
                "{} [{}{}{}]",
                s.attribution,
                s.licence,
                if status.is_empty() { "" } else { ", " },
                status
            ));
        }
        f.push_str(&format!("\nsources: {}", parts.join("; ")));
    }
    if meta
        .licences
        .iter()
        .any(|l| matches!(l.status.as_str(), "permission_unclear" | "restricted"))
    {
        f.push_str(
            "\nlicence: at least one source has `permission_unclear` or `restricted` status — cite the attribution above and check the licence before redistributing.",
        );
    }
    if !next.is_empty() {
        f.push_str("\nnext: ");
        f.push_str(
            &next
                .iter()
                .take(4)
                .map(Next::to_text)
                .collect::<Vec<_>>()
                .join(" | "),
        );
    }
    f
}

fn truncate_text(mut s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut cut = max;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    s.truncate(cut);
    if let Some(i) = s.rfind('\n') {
        s.truncate(i);
    }
    s.push_str("\n… (text truncated; the structured content has the rest)");
    s
}

/// Halves the longest array under `v` until `size()` fits `budget`; returns
/// a description of what was dropped.
fn shrink_to_fit(v: &mut Value, other_bytes: usize, budget: usize) -> Option<Value> {
    fn longest(v: &mut Value, path: &mut Vec<String>, best: &mut (usize, Vec<String>)) {
        match v {
            Value::Array(a) => {
                if a.len() > best.0 {
                    *best = (a.len(), path.clone());
                }
                for (i, x) in a.iter_mut().enumerate().take(1) {
                    path.push(i.to_string());
                    longest(x, path, best);
                    path.pop();
                }
            }
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    path.push(k.clone());
                    longest(x, path, best);
                    path.pop();
                }
            }
            _ => {}
        }
    }
    let mut dropped: Option<Value> = None;
    for _ in 0..32 {
        let size = other_bytes + serde_json::to_vec(v).map_or(0, |b| b.len());
        if size <= budget {
            break;
        }
        let mut best = (1usize, Vec::new());
        longest(v, &mut Vec::new(), &mut best);
        if best.0 <= 1 {
            break;
        }
        let mut cur: &mut Value = v;
        for k in &best.1 {
            cur = match cur {
                Value::Array(a) => match k.parse::<usize>().ok().and_then(|i| a.get_mut(i)) {
                    Some(x) => x,
                    None => return dropped,
                },
                Value::Object(m) => match m.get_mut(k) {
                    Some(x) => x,
                    None => return dropped,
                },
                _ => return dropped,
            };
        }
        if let Value::Array(a) = cur {
            let keep = (a.len() / 2).max(1);
            let at = best.1.join(".");
            // repeated halvings of one list report its original length
            let was = match &dropped {
                Some(d) if d["at"] == at.as_str() => d["of"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(a.len()),
                _ => a.len(),
            };
            a.truncate(keep);
            dropped = Some(json!({ "at": at, "kept": keep, "of": was }));
        }
    }
    dropped
}

/// Applies the response contract (ADR 0030 §3) and the size limits.
#[must_use]
pub fn finish(cat: &Catalog, call: &Call, out: Out) -> CallToolResult {
    let Out {
        mut result,
        text,
        datasets,
        next,
        estimate,
        notices,
        page,
    } = out;
    let ids: Vec<&str> = datasets.iter().map(String::as_str).collect();
    let mut meta = cat.meta_for(ids, Vec::new());
    meta.request_id.clone_from(&call.request_id);
    meta.page = page;
    let mut text_block = String::new();
    if estimate {
        text_block.push_str(ESTIMATE_NOTICE);
        text_block.push_str("\n\n");
    }
    text_block.push_str(&text);
    if !notices.is_empty() {
        text_block.push_str("\nnotices:\n");
        for n in &notices {
            text_block.push_str(&format!("- {n}\n"));
        }
    }
    let mut text_block = truncate_text(text_block, MAX_TEXT_BYTES);
    let meta_json = |truncated: Option<&Value>| {
        let mut m = serde_json::to_value(&meta).unwrap_or_else(|_| json!({}));
        m["estimate_notice"] = if estimate {
            json!(ESTIMATE_NOTICE)
        } else {
            Value::Null
        };
        m["notices"] = json!(notices);
        m["truncated"] = truncated.cloned().unwrap_or(Value::Null);
        m
    };
    let self_link = json!({ "tool": call.tool, "arguments": call.arguments });
    let envelope = |data: &Value, truncated: Option<&Value>, next: &[Next]| {
        json!({
            "data": data,
            "meta": meta_json(truncated),
            "links": {
                "self": self_link,
                "related": next.iter().map(Next::to_json).collect::<Vec<_>>(),
            },
        })
    };
    // The fixed part is sized with a worst-case truncation note.
    let probe = json!({ "at": "x".repeat(64), "kept": 0, "of": 0 });
    let fixed =
        serde_json::to_vec(&envelope(&Value::Null, Some(&probe), &next)).map_or(0, |b| b.len());
    let foot = footer(&meta, &next);
    // the text block, its footer and the trimming note count against the cap too
    let budget = MAX_RESULT_BYTES.saturating_sub(text_block.len() + foot.len() + 1024);
    let dropped = shrink_to_fit(&mut result, fixed, budget);
    if let Some(d) = &dropped {
        text_block.push_str(&format!(
            "\n(result trimmed to the 256 KB limit: `{}` keeps {} of {}; meta.truncated says so. Narrow the request{})",
            d["at"].as_str().unwrap_or(""),
            d["kept"],
            d["of"],
            if next.iter().any(|n| n.href.is_some()) {
                ", or use the REST/bulk link in links.related"
            } else {
                ""
            }
        ));
    }
    text_block.push_str(&foot);
    let structured = envelope(&result, dropped.as_ref(), &next);
    let mut res = CallToolResult::success(vec![ContentBlock::text(text_block)]);
    res.structured_content = Some(structured);
    res
}

// ───────────────────────────── errors ──────────────────────────────────────

/// A tool failure the model should see and can act on (`isError: true`):
/// becomes the RFC 9457 problem document of ADR 0030 §4, with the REST code.
#[derive(Debug)]
pub struct ToolError {
    pub code: ProblemCode,
    pub message: String,
    /// A legacy hint object (`valid` values, `available_levels`, …): becomes
    /// an `errors[]` entry, exactly as REST turns `CoreError::Invalid` hints.
    pub hints: Value,
    /// `errors[]` entries and extension members (boxed: keeps `Result<_, ToolError>` small).
    pub extra: Box<ProblemExtra>,
    pub next: Vec<Next>,
    pub retry_after_s: Option<u64>,
}

/// The `errors[]` entries and extension members of a [`ToolError`].
#[derive(Debug, Default)]
pub struct ProblemExtra {
    pub errors: Vec<ProblemItem>,
    /// Extension members named in the code's documentation.
    pub extensions: Map<String, Value>,
}

impl ToolError {
    /// `kind` is a problem code (`invalid_parameter`, `unknown_dataset`, …)
    /// or one of the short names `bad_request`, `not_found`, `internal`.
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        let message = message.into();
        let code = match kind {
            "bad_request" => ProblemCode::InvalidParameter,
            "internal" => ProblemCode::InternalError,
            // `not_found` narrows to the `unknown_*` code its message names, as REST does
            "not_found" => CoreError::not_found(message.clone()).problem_code(),
            k => ProblemCode::parse(k).unwrap_or(ProblemCode::InternalError),
        };
        Self::coded(code, message)
    }

    pub fn coded(code: ProblemCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hints: Value::Null,
            extra: Box::default(),
            next: Vec::new(),
            retry_after_s: None,
        }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::coded(ProblemCode::InvalidParameter, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::coded(ProblemCode::Unavailable, message)
    }

    #[must_use]
    pub fn hints(mut self, hints: Value) -> Self {
        self.hints = hints;
        self
    }

    #[must_use]
    pub fn item(mut self, item: ProblemItem) -> Self {
        self.extra.errors.push(item);
        self
    }

    #[must_use]
    pub fn next(mut self, n: Next) -> Self {
        self.next.push(n);
        self
    }
}

impl From<CoreError> for ToolError {
    fn from(e: CoreError) -> Self {
        let not_in_coverage = matches!(e, CoreError::NotInCoverage);
        let c = e.problem_parts();
        let mut t = Self::coded(c.code, c.detail);
        t.extra.errors = c.errors;
        t.extra.extensions = c.extensions;
        if not_in_coverage {
            t.extra.errors.push(ProblemItem::general(
                "latitude/longitude must fall inside Sri Lanka (about 5.9–9.9 N, 79.5–81.9 E)",
            ));
        }
        t
    }
}

/// Generic 500 detail (the cause is logged with the request id, never sent).
const INTERNAL_DETAIL: &str =
    "An unexpected error occurred; quote the request id when reporting it.";

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The problem document of a failed call (ADR 0030 §4).
#[must_use]
pub fn problem(cat: Option<&Catalog>, call: &Call, e: &ToolError) -> Value {
    let code = e.code;
    let detail = if code == ProblemCode::InternalError {
        tracing::error!(tool = %call.tool, request_id = %call.request_id, cause = %e.message, "mcp: tool failed");
        INTERNAL_DETAIL.to_owned()
    } else {
        let m = e.message.trim();
        let m = m
            .strip_prefix(&format!("{}: ", code.as_str()))
            .or_else(|| m.strip_prefix("not_found: "))
            .or_else(|| m.strip_prefix("bad_request: "))
            .unwrap_or(m);
        capitalise(m)
    };
    let mut errors = e.extra.errors.clone();
    if !e.hints.is_null() {
        errors.extend(
            CoreError::invalid(e.message.clone(), e.hints.clone())
                .problem_parts()
                .errors,
        );
    }
    let mut p = json!({
        "type": code.type_uri(&call.site),
        "title": code.title(),
        "status": code.status(),
        "detail": detail,
        "instance": crate::ENDPOINT,
        "code": code,
        "request_id": call.request_id,
        "data_version": cat.and_then(|c| c.data_version.clone()),
    });
    if !errors.is_empty() {
        p["errors"] = serde_json::to_value(&errors).unwrap_or(Value::Array(Vec::new()));
    }
    for (k, v) in &e.extra.extensions {
        p[k] = v.clone();
    }
    p["tool"] = json!(call.tool);
    if !e.next.is_empty() {
        p["related"] = Value::Array(e.next.iter().map(Next::to_json).collect());
    }
    if let Some(s) = e.retry_after_s {
        p["retry_after_s"] = json!(s);
    }
    p
}

/// The error result: `isError: true`, the problem document as structured content.
#[must_use]
pub fn fail(cat: Option<&Catalog>, call: &Call, e: ToolError) -> CallToolResult {
    let p = problem(cat, call, &e);
    let mut text = format!(
        "ERROR {}: {}",
        e.code,
        p["detail"].as_str().unwrap_or_default()
    );
    if let Some(items) = p["errors"].as_array() {
        for it in items {
            let mut line = String::from("\n- ");
            if let Some(param) = it["parameter"].as_str().filter(|s| !s.is_empty()) {
                line.push_str(&format!("{param}: "));
            }
            line.push_str(it["message"].as_str().unwrap_or_default());
            if let Some(v) = it["valid"].as_array().filter(|v| !v.is_empty()) {
                let shown: Vec<String> = v
                    .iter()
                    .take(30)
                    .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
                    .collect();
                line.push_str(&format!(
                    " (valid: {}{})",
                    shown.join(", "),
                    if v.len() > 30 { ", …" } else { "" }
                ));
            }
            if let Some(d) = it["did_you_mean"].as_str() {
                line.push_str(&format!(" — did you mean {d}?"));
            }
            let extra: Map<String, Value> = it
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter(|(k, _)| {
                            !matches!(
                                k.as_str(),
                                "parameter" | "message" | "valid" | "did_you_mean"
                            )
                        })
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if !extra.is_empty() {
                line.push_str(&format!(" {}", Value::Object(extra)));
            }
            text.push_str(&line);
        }
    }
    if let Some(s) = e.retry_after_s {
        text.push_str(&format!("\nretry after {s} s"));
    }
    if !e.next.is_empty() {
        text.push_str("\ntry: ");
        text.push_str(
            &e.next
                .iter()
                .map(Next::to_text)
                .collect::<Vec<_>>()
                .join(" | "),
        );
    }
    let mut res = CallToolResult::error(vec![ContentBlock::text(text)]);
    res.structured_content = Some(p);
    res
}

// ───────────────────────────── text helpers ────────────────────────────────

/// A number for text: up to 6 significant digits, no exponent for ordinary
/// magnitudes, thousands left ungrouped (models misread separators).
#[must_use]
pub fn num(v: f64) -> String {
    if v == 0.0 || !v.is_finite() {
        return format!("{v}");
    }
    let a = v.abs();
    if (1e-4..1e15).contains(&a) {
        let digits = 5 - a.log10().floor() as i32;
        let dp = digits.clamp(0, 8) as usize;
        let s = format!("{v:.dp$}");
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            s
        }
    } else {
        format!("{v:.5e}")
    }
}

/// `value` with its unit label and power-of-ten multiplier.
#[must_use]
pub fn value_text(v: Option<f64>, unit: Option<&str>, mult: i16) -> String {
    let Some(v) = v else {
        return "no value".to_owned();
    };
    let mut s = num(v);
    if mult != 0 {
        s.push_str(&format!(" ×10^{mult}"));
    }
    if let Some(u) = unit.filter(|u| !u.is_empty()) {
        s.push(' ');
        s.push_str(u);
    }
    s
}

/// Level number → the catalogue's `geo_levels` word (`national`, `adm1` …).
#[must_use]
pub fn level_word(level: i64) -> String {
    if level == 0 {
        "national".to_owned()
    } else {
        format!("adm{level}")
    }
}

/// Caps a vector at [`MAX_ROWS`]; returns the original length when capped.
pub fn cap_rows<T>(rows: &mut Vec<T>) -> Option<usize> {
    if rows.len() > MAX_ROWS {
        let n = rows.len();
        rows.truncate(MAX_ROWS);
        Some(n)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_compact() {
        assert_eq!(num(21_763_170.0), "21763170");
        assert_eq!(num(0.123456789), "0.123457");
        assert_eq!(num(3.0), "3");
        assert_eq!(num(1234.5678), "1234.57");
        assert_eq!(num(-2.5), "-2.5");
    }

    #[test]
    fn long_lists_are_halved_until_they_fit() {
        let rows: Vec<Value> = (0..400)
            .map(|i| json!({ "geo": format!("LK{i}"), "pad": "x".repeat(900) }))
            .collect();
        let mut v = json!({ "rows": rows });
        let dropped = shrink_to_fit(&mut v, 0, MAX_RESULT_BYTES).expect("trimmed");
        assert!(serde_json::to_vec(&v).unwrap_or_default().len() <= MAX_RESULT_BYTES);
        assert_eq!(dropped["of"], 400);
        assert!(v["rows"].as_array().is_some_and(|a| a.len() >= 100));
    }

    #[test]
    fn estimate_namespaces_are_recognised() {
        assert!(is_estimate_indicator("est.pop_total", "estimated"));
        assert!(is_estimate_indicator("exp.flood_pop_share", "derived"));
        assert!(!is_estimate_indicator("census24.pop_total", "official"));
        assert!(is_estimate_basis("forecast") && !is_estimate_basis("reported"));
    }

    #[test]
    fn errors_are_problem_documents() {
        let call = Call::new("rank_areas", json!({ "level": 9 }));
        let r = fail(
            None,
            &call,
            ToolError::bad("level must be 0..4").hints(json!({"valid": [0, 1]})),
        );
        assert_eq!(r.is_error, Some(true));
        let s = r.structured_content.expect("structured");
        for k in [
            "type",
            "title",
            "status",
            "detail",
            "instance",
            "code",
            "request_id",
        ] {
            assert!(s.get(k).is_some(), "{k}");
        }
        assert_eq!(s["status"], 400);
        assert_eq!(s["code"], "invalid_parameter");
        assert_eq!(s["title"], "Invalid parameter");
        assert_eq!(s["type"], "/developers/errors#invalid_parameter");
        assert_eq!(s["request_id"], call.request_id);
        assert_eq!(s["errors"][0]["valid"][1], "1");
        assert_eq!(s["tool"], "rank_areas");
        assert!(s["data_version"].is_null());
    }

    #[test]
    fn not_found_narrows_to_the_unknown_code_and_internal_is_masked() {
        let call = Call::new("describe_indicator", json!({}));
        let e = ToolError::new("not_found", "not_found: no indicator \"x.y\"");
        let p = problem(None, &call, &e);
        assert_eq!(p["code"], "unknown_indicator");
        assert_eq!(p["status"], 404);
        assert_eq!(p["detail"], "No indicator \"x.y\"");
        let p = problem(
            None,
            &call,
            &ToolError::new("internal", "pool exploded at row 7"),
        );
        assert_eq!(p["code"], "internal_error");
        assert!(!p["detail"].as_str().unwrap_or("").contains("row 7"));
        let p = problem(None, &call, &ToolError::from(CoreError::NotInCoverage));
        assert_eq!(p["code"], "not_in_coverage");
        assert!(
            p["errors"][0]["message"]
                .as_str()
                .is_some_and(|m| m.contains("Sri Lanka"))
        );
    }

    #[test]
    fn success_is_the_rest_envelope() {
        let cat = Catalog {
            data_version: Some("20261205.1".into()),
            ..Catalog::default()
        };
        let call = Call::new("query_indicator", json!({ "indicator_id": "a.b" }));
        let out = Out::new(json!({ "rows": [1, 2] }), "two rows".into())
            .next(Next::new(
                "rank_areas",
                json!({ "indicator_id": "a.b", "parent": null }),
                "rank",
            ))
            .capped(900, "/v2/data?indicators=a.b&level=4");
        let r = finish(&cat, &call, out);
        assert_eq!(r.is_error, Some(false));
        let s = r.structured_content.expect("structured");
        assert_eq!(s["data"]["rows"][1], 2);
        let m = &s["meta"];
        assert_eq!(m["contract_version"], 3);
        assert_eq!(m["data_version"], "20261205.1");
        assert_eq!(m["request_id"], call.request_id);
        for k in ["dataset_versions", "sources", "licences", "notices"] {
            assert!(m[k].is_array(), "{k}");
        }
        assert!(m["estimate_notice"].is_null() && m["truncated"].is_null());
        assert_eq!(m["page"]["total"], 900);
        assert_eq!(m["page"]["returned"], 500);
        assert!(m["page"]["next_cursor"].is_null());
        assert_eq!(s["links"]["self"]["tool"], "query_indicator");
        let rel = s["links"]["related"].as_array().expect("related");
        assert!(rel[0]["tool"].is_null());
        assert_eq!(rel[0]["href"], "/v2/data?indicators=a.b&level=4");
        assert_eq!(rel[1]["tool"], "rank_areas");
        assert!(rel[1]["arguments"].get("parent").is_none(), "nulls dropped");
        let text = r.content[0]
            .as_text()
            .map(|t| t.text.clone())
            .unwrap_or_default();
        assert!(
            text.contains("GET /v2/data?indicators=a.b&level=4"),
            "{text}"
        );
    }
}

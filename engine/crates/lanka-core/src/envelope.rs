//! The success document of ADR 0030 §3: `{data, meta, links}`.
//!
//! `meta` cites the request id, the release (`data_version`), the exact
//! dataset versions, sources and licences behind the response, and — on
//! collections only — `page`. `links` carries `self`, the paging links of a
//! collection and the suggested follow-up calls (`related`).
//!
//! Handlers keep pushing follow-up calls to [`Meta::next`]; [`Envelope::ok`]
//! moves them to `links.related`. The request id and `links.self` come from
//! the request context ([`crate::request`]) when the envelope is built inside
//! a request.

use serde::Serialize;
use utoipa::ToSchema;

/// Version of the response contract (ADR 0030; 2 was `{success, message, payload, meta}`).
pub const CONTRACT_VERSION: u32 = 3;

/// A success document: the resource (or a collection's items) in `data`.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Envelope<T> {
    /// The resource, or the list of items of a collection.
    pub data: T,
    pub meta: Meta,
    pub links: Links,
}

impl<T> Envelope<T> {
    /// A single resource (or an unpaged list). `meta.next` becomes `links.related`.
    pub fn ok(data: T, mut meta: Meta) -> Self {
        let ctx = crate::request::current();
        if meta.request_id.is_empty() {
            meta.request_id = ctx
                .as_ref()
                .map_or_else(crate::request::new_request_id, |c| c.request_id.clone());
        }
        let links = Links {
            self_: ctx.map(|c| c.instance).unwrap_or_default(),
            first: None,
            next: None,
            related: std::mem::take(&mut meta.next),
        };
        Self { data, meta, links }
    }

    /// A page of a collection: sets `meta.page`, `links.first` and `links.next`
    /// (built from `links.self` with the cursor replaced).
    pub fn page(data: T, meta: Meta, page: PageMeta) -> Self {
        let mut env = Self::ok(data, meta);
        env.set_page(page);
        env
    }

    /// Overrides `links.self` (root-relative path + query).
    #[must_use]
    pub fn with_self(mut self, path_and_query: &str) -> Self {
        let paged = self.meta.page.clone();
        self.links.self_ = path_and_query.to_owned();
        if let Some(p) = paged {
            self.set_page(p);
        }
        self
    }

    fn set_page(&mut self, page: PageMeta) {
        self.links.first = Some(crate::cursor::with_cursor(&self.links.self_, None));
        self.links.next = Some(
            page.next_cursor
                .as_deref()
                .map(|c| crate::cursor::with_cursor(&self.links.self_, Some(c))),
        );
        self.meta.page = Some(page);
    }
}

/// Response metadata. Every member but `page` is always present.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Meta {
    /// Same value as the `X-Request-Id` header.
    pub request_id: String,
    pub contract_version: u32,
    /// Release id (`YYYYMMDD.N`); null before the first release.
    pub data_version: Option<String>,
    /// Exact dataset versions behind this response.
    pub dataset_versions: Vec<DatasetVersionRef>,
    /// Attribution for every source touched.
    pub sources: Vec<SourceRef>,
    pub licences: Vec<LicenceRef>,
    /// Collections only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageMeta>,
    /// Suggested follow-up calls; serialized as `links.related`.
    #[serde(skip)]
    pub next: Vec<Link>,
    /// Additive, endpoint-specific members (e.g. `meta.facets` of
    /// `/v2/gazettes`): summary information about a collection that is not
    /// one of its items. Each operation documents its own.
    #[serde(flatten)]
    #[schema(ignore)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Meta {
    #[must_use]
    pub fn bare(data_version: Option<String>) -> Self {
        Self {
            data_version,
            contract_version: CONTRACT_VERSION,
            ..Self::default()
        }
    }
}

/// Paging state of a collection (ADR 0030 §5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PageMeta {
    /// The page size used (the request's `limit`, or the endpoint default).
    #[schema(example = 100)]
    pub limit: u32,
    /// Items in this page.
    #[schema(example = 100)]
    pub returned: u32,
    /// Items across all pages, when cheap to count; else null.
    #[schema(example = 277)]
    pub total: Option<u64>,
    /// Opaque cursor of the next page; null on the last page.
    pub next_cursor: Option<String>,
}

impl PageMeta {
    #[must_use]
    pub fn new(
        limit: u32,
        returned: usize,
        total: Option<u64>,
        next_cursor: Option<String>,
    ) -> Self {
        Self {
            limit,
            returned: u32::try_from(returned).unwrap_or(u32::MAX),
            total,
            next_cursor,
        }
    }
}

/// Links of a response. Every href is a root-relative path.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct Links {
    /// The request path and query.
    #[serde(rename = "self")]
    #[schema(example = "/v2/status/runs?limit=50")]
    pub self_: String,
    /// The first page (collections only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first: Option<String>,
    /// The next page (collections only); null on the last page.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub next: Option<Option<String>>,
    /// Suggested follow-up calls.
    pub related: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct DatasetVersionRef {
    pub dataset: String,
    pub dsv: String,
    pub vintage: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct SourceRef {
    pub id: String,
    pub publisher: String,
    pub title: String,
    pub url: String,
    /// Licence id of this source.
    pub licence: String,
    /// The attribution text this source asks for (else its publisher).
    pub attribution: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LicenceRef {
    pub id: String,
    /// open | attribution | permission_unclear | restricted
    pub status: String,
    pub url: Option<String>,
    /// The attributions of the sources in this response that use this
    /// licence (`; `-joined) — from each source, never one text per licence.
    pub attribution: Option<String>,
}

/// A suggested follow-up call.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Link {
    #[schema(example = "series")]
    pub rel: String,
    #[schema(example = "/v2/indicators/wdi.sp_pop_totl/series?geo=LK")]
    pub href: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Link {
    pub fn new(rel: impl Into<String>, href: impl Into<String>) -> Self {
        Self {
            rel: rel.into(),
            href: href.into(),
            title: None,
        }
    }

    #[must_use]
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

/// Serializes `env` with an empty `meta.request_id`: bytes that are stable
/// across requests (for body-hash ETags). Put the id back with
/// [`insert_request_id`].
pub fn to_vec_stable<T: Serialize>(env: &mut Envelope<T>) -> serde_json::Result<Vec<u8>> {
    let rid = std::mem::take(&mut env.meta.request_id);
    let out = serde_json::to_vec(env);
    env.meta.request_id = rid;
    out
}

/// Fills the empty `meta.request_id` of bytes made by [`to_vec_stable`].
#[must_use]
pub fn insert_request_id(mut bytes: Vec<u8>, request_id: &str) -> Vec<u8> {
    const NEEDLE: &[u8] = br#""meta":{"request_id":"""#;
    // `meta` follows `data`, and `links` holds only strings (escaped), so the
    // last structural occurrence is the envelope's own.
    if let Some(at) = bytes.windows(NEEDLE.len()).rposition(|w| w == NEEDLE) {
        let pos = at + NEEDLE.len() - 1;
        let id = serde_json::to_string(request_id).unwrap_or_else(|_| "\"\"".to_owned());
        bytes.splice(pos..=pos, id.bytes().skip(1));
    }
    bytes
}

/// Default number of decimals of a value with no declared precision (ADR 0030 §3).
pub const DEFAULT_DECIMALS: u32 = 6;

/// Rounds `v` to `decimals` decimal places and returns the double closest to
/// that decimal, so it serializes without float noise
/// (`76.33598888888886` → `76.335989`). Non-finite values pass through.
#[must_use]
pub fn round_value(v: f64, decimals: u32) -> f64 {
    if !v.is_finite() {
        return v;
    }
    let d = usize::try_from(decimals.min(17)).unwrap_or(17);
    format!("{v:.d$}").parse().unwrap_or(v)
}

/// [`round_value`] for every float in a JSON tree (integers are untouched).
pub fn round_json(v: &mut serde_json::Value, decimals: u32) {
    match v {
        serde_json::Value::Number(n) if n.is_f64() => {
            if let Some(r) = n
                .as_f64()
                .map(|f| round_value(f, decimals))
                .and_then(serde_json::Number::from_f64)
            {
                *n = r;
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| round_json(x, decimals)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|x| round_json(x, decimals)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_envelope_shape() {
        let mut meta = Meta::bare(Some("20261121.1".into()));
        meta.next
            .push(Link::new("series", "/v2/indicators/x/series?geo=ZZ"));
        let v = serde_json::to_value(
            Envelope::ok(serde_json::json!({"a": 1}), meta).with_self("/v2/x?y=1"),
        )
        .expect("serializes");
        assert_eq!(v["data"]["a"], 1);
        assert_eq!(v["meta"]["data_version"], "20261121.1");
        assert_eq!(v["meta"]["contract_version"], CONTRACT_VERSION);
        assert_eq!(v["meta"]["request_id"].as_str().map(str::len), Some(26));
        assert_eq!(v["links"]["self"], "/v2/x?y=1");
        assert_eq!(v["links"]["related"][0]["rel"], "series");
        for key in ["dataset_versions", "sources", "licences"] {
            assert!(v["meta"][key].is_array(), "{key} must always be present");
        }
        for gone in ["success", "message", "payload"] {
            assert!(v.get(gone).is_none(), "{gone}");
        }
        assert!(v["meta"].get("page").is_none() && v["meta"].get("next").is_none());
        assert!(v["links"].get("first").is_none() && v["links"].get("next").is_none());
    }

    #[test]
    fn page_envelope_links() {
        let env = Envelope::page(
            vec![1, 2],
            Meta::bare(None),
            PageMeta::new(2, 2, Some(5), Some("abc".into())),
        )
        .with_self("/v2/things?q=x&cursor=old&limit=2");
        let v = serde_json::to_value(env).expect("serializes");
        assert_eq!(v["meta"]["page"]["limit"], 2);
        assert_eq!(v["meta"]["page"]["total"], 5);
        assert_eq!(v["links"]["first"], "/v2/things?q=x&limit=2");
        assert_eq!(v["links"]["next"], "/v2/things?q=x&limit=2&cursor=abc");
        let last = Envelope::page(vec![1], Meta::bare(None), PageMeta::new(2, 1, None, None))
            .with_self("/v2/things");
        let v = serde_json::to_value(last).expect("serializes");
        assert!(v["links"]["next"].is_null() && v["links"].get("next").is_some());
        assert!(v["meta"]["page"]["total"].is_null());
    }

    #[test]
    fn stable_bytes_round_trip() {
        let mut env = Envelope::ok(
            serde_json::json!({"meta": {"request_id": ""}}),
            Meta::bare(None),
        );
        let rid = env.meta.request_id.clone();
        let stable = to_vec_stable(&mut env).expect("bytes");
        assert_eq!(env.meta.request_id, rid);
        let full = insert_request_id(stable, &rid);
        let v: serde_json::Value = serde_json::from_slice(&full).expect("json");
        assert_eq!(v["meta"]["request_id"], rid.as_str());
        assert_eq!(v["data"]["meta"]["request_id"], "");
    }

    #[test]
    fn rounding_removes_float_noise() {
        assert_eq!(
            round_value(76.335_988_888_888_86, 6).to_string(),
            "76.335989"
        );
        assert_eq!(round_value(0.1 + 0.2, 6).to_string(), "0.3");
        assert!(round_value(f64::NAN, 6).is_nan());
        let mut v = serde_json::json!({"a": [1.234_567_89, 3], "b": {"c": 2.000_000_1}});
        round_json(&mut v, 3);
        assert_eq!(v, serde_json::json!({"a": [1.235, 3], "b": {"c": 2.0}}));
    }
}

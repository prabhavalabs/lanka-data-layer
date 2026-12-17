//! RFC 9457 problem documents (ADR 0030 §4): every error of every API
//! version. `code` is what clients branch on; `title` and `status` are fixed
//! per code; `detail` is human text.

use serde::Serialize;
use utoipa::ToSchema;

/// The stable error codes of ADR 0030 §4.1. Codes are only ever added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    InvalidParameter,
    MissingParameter,
    UnknownParameter,
    InvalidCursor,
    InvalidBody,
    LimitExceeded,
    InvalidQuery,
    NotFound,
    UnknownDataset,
    UnknownIndicator,
    UnknownArea,
    UnknownRelease,
    UnknownFeature,
    NotInCoverage,
    MethodNotAllowed,
    NotAcceptable,
    Withdrawn,
    ResultTooLarge,
    /// Additive (not in the ADR table): a request body over the read limit.
    BodyTooLarge,
    UnsupportedMediaType,
    RateLimited,
    InternalError,
    Unavailable,
    Timeout,
}

impl ProblemCode {
    pub const ALL: &'static [Self] = &[
        Self::InvalidParameter,
        Self::MissingParameter,
        Self::UnknownParameter,
        Self::InvalidCursor,
        Self::InvalidBody,
        Self::LimitExceeded,
        Self::InvalidQuery,
        Self::NotFound,
        Self::UnknownDataset,
        Self::UnknownIndicator,
        Self::UnknownArea,
        Self::UnknownRelease,
        Self::UnknownFeature,
        Self::NotInCoverage,
        Self::MethodNotAllowed,
        Self::NotAcceptable,
        Self::Withdrawn,
        Self::ResultTooLarge,
        Self::BodyTooLarge,
        Self::UnsupportedMediaType,
        Self::RateLimited,
        Self::InternalError,
        Self::Unavailable,
        Self::Timeout,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidParameter => "invalid_parameter",
            Self::MissingParameter => "missing_parameter",
            Self::UnknownParameter => "unknown_parameter",
            Self::InvalidCursor => "invalid_cursor",
            Self::InvalidBody => "invalid_body",
            Self::LimitExceeded => "limit_exceeded",
            Self::InvalidQuery => "invalid_query",
            Self::NotFound => "not_found",
            Self::UnknownDataset => "unknown_dataset",
            Self::UnknownIndicator => "unknown_indicator",
            Self::UnknownArea => "unknown_area",
            Self::UnknownRelease => "unknown_release",
            Self::UnknownFeature => "unknown_feature",
            Self::NotInCoverage => "not_in_coverage",
            Self::MethodNotAllowed => "method_not_allowed",
            Self::NotAcceptable => "not_acceptable",
            Self::Withdrawn => "withdrawn",
            Self::ResultTooLarge => "result_too_large",
            Self::BodyTooLarge => "body_too_large",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::RateLimited => "rate_limited",
            Self::InternalError => "internal_error",
            Self::Unavailable => "unavailable",
            Self::Timeout => "timeout",
        }
    }

    /// The fixed `title` of the code.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::InvalidParameter => "Invalid parameter",
            Self::MissingParameter => "Missing parameter",
            Self::UnknownParameter => "Unknown query parameter",
            Self::InvalidCursor => "Invalid cursor",
            Self::InvalidBody => "Invalid request body",
            Self::LimitExceeded => "Limit exceeded",
            Self::InvalidQuery => "Invalid query",
            Self::NotFound => "Not found",
            Self::UnknownDataset => "Unknown dataset",
            Self::UnknownIndicator => "Unknown indicator",
            Self::UnknownArea => "Unknown area",
            Self::UnknownRelease => "Unknown release",
            Self::UnknownFeature => "Unknown feature",
            Self::NotInCoverage => "Not in coverage",
            Self::MethodNotAllowed => "Method not allowed",
            Self::NotAcceptable => "Not acceptable",
            Self::Withdrawn => "Withdrawn",
            Self::ResultTooLarge => "Result too large",
            Self::BodyTooLarge => "Request body too large",
            Self::UnsupportedMediaType => "Unsupported media type",
            Self::RateLimited => "Rate limited",
            Self::InternalError => "Internal error",
            Self::Unavailable => "Unavailable",
            Self::Timeout => "Timeout",
        }
    }

    /// The fixed HTTP status of the code.
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            Self::InvalidParameter
            | Self::MissingParameter
            | Self::UnknownParameter
            | Self::InvalidCursor
            | Self::InvalidBody
            | Self::LimitExceeded
            | Self::InvalidQuery => 400,
            Self::NotFound
            | Self::UnknownDataset
            | Self::UnknownIndicator
            | Self::UnknownArea
            | Self::UnknownRelease
            | Self::UnknownFeature
            | Self::NotInCoverage => 404,
            Self::MethodNotAllowed => 405,
            Self::NotAcceptable => 406,
            Self::Withdrawn => 410,
            Self::ResultTooLarge | Self::BodyTooLarge => 413,
            Self::UnsupportedMediaType => 415,
            Self::RateLimited => 429,
            Self::InternalError => 500,
            Self::Unavailable => 503,
            Self::Timeout => 504,
        }
    }

    /// The code for a bare status (router fallbacks, framework rejections).
    #[must_use]
    pub const fn for_status(status: u16) -> Self {
        match status {
            404 => Self::NotFound,
            405 => Self::MethodNotAllowed,
            406 => Self::NotAcceptable,
            410 => Self::Withdrawn,
            413 => Self::BodyTooLarge,
            415 => Self::UnsupportedMediaType,
            429 => Self::RateLimited,
            503 => Self::Unavailable,
            504 | 408 => Self::Timeout,
            400..=499 => Self::InvalidParameter,
            _ => Self::InternalError,
        }
    }

    /// Parses a code name.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.as_str() == s)
    }

    /// `<site>/developers/errors#<code>`.
    #[must_use]
    pub fn type_uri(self, site: &str) -> String {
        format!(
            "{}/developers/errors#{}",
            site.trim_end_matches('/'),
            self.as_str()
        )
    }
}

impl std::fmt::Display for ProblemCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One bad input of a 400 (or the bulk alternative of a 413).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct ProblemItem {
    /// The query parameter (or JSON pointer of a body member) at fault.
    #[schema(example = "foo")]
    pub parameter: Option<String>,
    #[schema(example = "not a parameter of this endpoint")]
    pub message: String,
    /// Accepted values or names, when they are a short list.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub valid: Vec<String>,
    /// The closest valid value, when there is one.
    pub did_you_mean: Option<String>,
    /// Code-specific members (`nearest_available_period`, `limit`, `bulk`, …).
    #[serde(flatten)]
    #[schema(value_type = Object)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl ProblemItem {
    pub fn new(parameter: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            parameter: Some(parameter.into()),
            message: message.into(),
            valid: Vec::new(),
            did_you_mean: None,
            extra: serde_json::Map::new(),
        }
    }

    /// An item about the request as a whole (no parameter).
    pub fn general(message: impl Into<String>) -> Self {
        Self {
            parameter: None,
            ..Self::new("", message)
        }
    }

    #[must_use]
    pub fn valid<S: Into<String>>(mut self, valid: impl IntoIterator<Item = S>) -> Self {
        self.valid = valid.into_iter().map(Into::into).collect();
        self
    }

    /// Sets `valid` and `did_you_mean` (the closest valid value to `given`).
    #[must_use]
    pub fn suggest<S: Into<String>>(self, given: &str, valid: impl IntoIterator<Item = S>) -> Self {
        let mut s = self.valid(valid);
        s.did_you_mean = closest(given, &s.valid);
        s
    }

    #[must_use]
    pub fn extra(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.extra.insert(key.into(), value);
        self
    }
}

/// The problem document (`application/problem+json`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Problem {
    /// `<site>/developers/errors#<code>`.
    #[serde(rename = "type")]
    #[schema(
        example = "https://lanka-data-layer.prabhavalabs.com/developers/errors#unknown_parameter"
    )]
    pub type_: String,
    /// Fixed per code.
    #[schema(example = "Unknown query parameter")]
    pub title: String,
    #[schema(example = 400)]
    pub status: u16,
    /// Human text; may change.
    #[schema(example = "This endpoint does not take `foo`.")]
    pub detail: String,
    /// The request path and query.
    #[schema(example = "/v2/catalog?foo=bar")]
    pub instance: String,
    /// Stable; what clients branch on.
    pub code: ProblemCode,
    /// Same value as the `X-Request-Id` header.
    pub request_id: String,
    /// Release id; null when unknown.
    pub data_version: Option<String>,
    /// One entry per bad input (400s), or the bulk alternative.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ProblemItem>,
    /// Extension members named in the code's documentation.
    #[serde(flatten)]
    #[schema(value_type = Object)]
    pub extensions: serde_json::Map<String, serde_json::Value>,
}

impl Problem {
    /// A problem for `code` in the current request context (request id,
    /// instance, release and site origin when inside a request).
    pub fn new(code: ProblemCode, detail: impl Into<String>) -> Self {
        let ctx = crate::request::current().unwrap_or_default();
        Self {
            type_: code.type_uri(&ctx.site),
            title: code.title().to_owned(),
            status: code.status(),
            detail: detail.into(),
            instance: ctx.instance,
            code,
            request_id: if ctx.request_id.is_empty() {
                crate::request::new_request_id()
            } else {
                ctx.request_id
            },
            data_version: ctx.data_version,
            errors: Vec::new(),
            extensions: serde_json::Map::new(),
        }
    }
}

/// Levenshtein distance (for `did_you_mean`).
#[must_use]
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The valid value closest to `given` (case-insensitive), within a third
/// of its length (at least 1, at most 3 edits).
#[must_use]
pub fn closest(given: &str, valid: &[String]) -> Option<String> {
    let g = given.to_lowercase();
    let max = g.chars().count().div_ceil(3).clamp(1, 3);
    valid
        .iter()
        .map(|v| (edit_distance(&g, &v.to_lowercase()), v))
        .filter(|(d, _)| *d <= max)
        .min_by_key(|(d, _)| *d)
        .map(|(_, v)| v.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_consistent() {
        for c in ProblemCode::ALL {
            assert_eq!(ProblemCode::parse(c.as_str()), Some(*c));
            assert_eq!(
                serde_json::to_value(c).expect("json"),
                serde_json::json!(c.as_str())
            );
            assert!((400..600).contains(&c.status()), "{c}");
            assert!(!c.title().is_empty());
        }
        assert_eq!(ProblemCode::for_status(404), ProblemCode::NotFound);
        assert_eq!(ProblemCode::for_status(418), ProblemCode::InvalidParameter);
        assert_eq!(ProblemCode::for_status(502), ProblemCode::InternalError);
        assert_eq!(
            ProblemCode::UnknownParameter.type_uri("https://x.org/"),
            "https://x.org/developers/errors#unknown_parameter"
        );
    }

    #[test]
    fn problem_shape() {
        let mut p = Problem::new(
            ProblemCode::UnknownParameter,
            "This endpoint does not take `foo`.",
        );
        p.errors.push(
            ProblemItem::new("foo", "not a parameter of this endpoint")
                .suggest("fo", ["q", "theme", "limit", "cursor"]),
        );
        p.extensions.insert("hint".into(), serde_json::json!(1));
        let v = serde_json::to_value(&p).expect("json");
        assert_eq!(v["status"], 400);
        assert_eq!(v["code"], "unknown_parameter");
        assert_eq!(v["title"], "Unknown query parameter");
        assert_eq!(v["type"], "/developers/errors#unknown_parameter");
        assert_eq!(v["errors"][0]["valid"][1], "theme");
        assert!(v["errors"][0]["did_you_mean"].is_null());
        assert_eq!(v["hint"], 1);
        assert!(v["data_version"].is_null() && v["request_id"].is_string());
    }

    #[test]
    fn suggestions() {
        let valid: Vec<String> = ["level", "parent", "limit", "cursor"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(closest("levle", &valid).as_deref(), Some("level"));
        assert_eq!(closest("curser", &valid).as_deref(), Some("cursor"));
        assert_eq!(closest("zzzzzz", &valid), None);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }
}

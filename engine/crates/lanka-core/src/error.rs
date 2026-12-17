use std::borrow::Cow;

pub use crate::problem::{ProblemCode, ProblemItem};

/// Errors surfaced by the query core. Transports turn them into problem
/// documents (ADR 0030 §4) through [`CoreError::problem_parts`]:
/// `NotFound` → `not_found` (or the `unknown_*` code its message names),
/// `Gone` → `withdrawn` (410), `NotInCoverage` → `not_in_coverage`,
/// `BadRequest` → `invalid_parameter`,
/// `Invalid` → `invalid_parameter` with its hints in `errors[]`, `Coded` →
/// its code, `Db` → `internal_error` (`timeout` on a statement timeout,
/// `unavailable` when the database cannot be reached; never the message).
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("not_found: {0}")]
    NotFound(Cow<'static, str>),
    /// Existed and was withdrawn (a dataset, or what belongs to it): 410.
    #[error("gone: {0}")]
    Gone(Cow<'static, str>),
    #[error("not_in_coverage")]
    NotInCoverage,
    #[error("bad_request: {0}")]
    BadRequest(Cow<'static, str>),
    /// A 400 with a machine-readable hint object (`{code, …, valid}`): its
    /// members go into the problem's `errors[]` entry.
    #[error("bad_request: {message}")]
    Invalid {
        message: String,
        problem: serde_json::Value,
    },
    /// An error with an explicit problem code.
    #[error("{}: {}", .0.code, .0.detail)]
    Coded(Box<Coded>),
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
}

/// The parts of a problem document a core error determines.
#[derive(Debug, Clone, PartialEq)]
pub struct Coded {
    pub code: ProblemCode,
    pub detail: String,
    pub errors: Vec<ProblemItem>,
    pub extensions: serde_json::Map<String, serde_json::Value>,
}

impl Coded {
    pub fn new(code: ProblemCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
            errors: Vec::new(),
            extensions: serde_json::Map::new(),
        }
    }
}

const DB_DETAIL: &str = "An unexpected error occurred; quote the request id when reporting it.";

impl CoreError {
    pub fn not_found(msg: impl Into<Cow<'static, str>>) -> Self {
        Self::NotFound(msg.into())
    }
    pub fn gone(msg: impl Into<Cow<'static, str>>) -> Self {
        Self::Gone(msg.into())
    }
    pub fn bad_request(msg: impl Into<Cow<'static, str>>) -> Self {
        Self::BadRequest(msg.into())
    }
    pub fn invalid(message: impl Into<String>, problem: serde_json::Value) -> Self {
        Self::Invalid {
            message: message.into(),
            problem,
        }
    }
    /// An error with an explicit problem code.
    pub fn coded(code: ProblemCode, detail: impl Into<String>) -> Self {
        Self::Coded(Box::new(Coded::new(code, detail)))
    }

    /// Adds an `errors[]` entry (turns any error into a coded one).
    #[must_use]
    pub fn with_item(self, item: ProblemItem) -> Self {
        let mut c = self.problem_parts();
        c.errors.push(item);
        Self::Coded(Box::new(c))
    }

    /// Adds an extension member (turns any error into a coded one).
    #[must_use]
    pub fn with_extension(self, key: impl Into<String>, value: serde_json::Value) -> Self {
        let mut c = self.problem_parts();
        c.extensions.insert(key.into(), value);
        Self::Coded(Box::new(c))
    }

    /// The problem code of this error.
    #[must_use]
    pub fn problem_code(&self) -> ProblemCode {
        match self {
            Self::NotFound(m) => not_found_code(m),
            Self::Gone(_) => ProblemCode::Withdrawn,
            Self::NotInCoverage => ProblemCode::NotInCoverage,
            Self::BadRequest(_) | Self::Invalid { .. } => ProblemCode::InvalidParameter,
            Self::Coded(c) => c.code,
            Self::Db(e) => db_code(e),
        }
    }

    /// Code, detail, `errors[]` and extension members of the problem
    /// document for this error. 5xx details never carry internal messages.
    #[must_use]
    pub fn problem_parts(self) -> Coded {
        let code = self.problem_code();
        match self {
            Self::NotFound(m) => Coded::new(code, capitalise(m.trim_start_matches("not_found: "))),
            Self::Gone(m) => Coded::new(code, capitalise(m.trim_start_matches("gone: "))),
            Self::NotInCoverage => Coded::new(
                code,
                "Valid request, but there is no data for it (outside the country or the indicator's levels).",
            ),
            Self::BadRequest(m) => Coded::new(code, capitalise(&m)),
            Self::Invalid { message, problem } => {
                let mut c = Coded::new(code, capitalise(&message));
                c.errors.push(item_from_hint(&message, problem));
                c
            }
            Self::Coded(c) => *c,
            Self::Db(e) => {
                tracing::error!(error = %e, "database error");
                Coded::new(
                    code,
                    match code {
                        ProblemCode::Timeout => {
                            "The query took too long and was cancelled; narrow it (fewer areas, periods or indicators) or use the bulk files."
                        }
                        ProblemCode::Unavailable => {
                            "The database is temporarily unreachable; retry shortly."
                        }
                        _ => DB_DETAIL,
                    },
                )
            }
        }
    }
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// `unknown_*` when the message names the kind of thing that does not exist.
fn not_found_code(m: &str) -> ProblemCode {
    let m = m.trim_start_matches("not_found: ");
    let starts = |p: &[&str]| p.iter().any(|x| m.starts_with(x));
    if m.contains("has no data at level") {
        ProblemCode::NotInCoverage
    } else if starts(&["no dataset ", "dataset "]) && !m.contains(" has no ") {
        ProblemCode::UnknownDataset
    } else if starts(&["no indicator ", "indicator "]) && !m.contains(" has no ") {
        ProblemCode::UnknownIndicator
    } else if starts(&["no admin unit ", "area "]) {
        ProblemCode::UnknownArea
    } else if starts(&["no release "]) {
        ProblemCode::UnknownRelease
    } else if starts(&["feature "]) {
        ProblemCode::UnknownFeature
    } else {
        ProblemCode::NotFound
    }
}

fn db_code(e: &sqlx::Error) -> ProblemCode {
    match e {
        // 57014 query_canceled: statement_timeout
        sqlx::Error::Database(d) if d.code().as_deref() == Some("57014") => ProblemCode::Timeout,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_) => {
            ProblemCode::Unavailable
        }
        _ => ProblemCode::InternalError,
    }
}

/// An `errors[]` entry from a legacy hint object (`{code, valid, …}`).
fn item_from_hint(message: &str, problem: serde_json::Value) -> ProblemItem {
    let mut obj = match problem {
        serde_json::Value::Object(o) => o,
        other => {
            let mut o = serde_json::Map::new();
            if !other.is_null() {
                o.insert("hint".into(), other);
            }
            o
        }
    };
    let parameter = obj
        .remove("parameter")
        .and_then(|v| v.as_str().map(str::to_owned))
        .or_else(|| {
            let code = obj.get("code").and_then(|c| c.as_str()).unwrap_or_default();
            code.to_ascii_lowercase()
                .starts_with("dims")
                .then(|| "dims".to_owned())
        })
        .or_else(|| {
            message
                .split_once(':')
                .map(|(p, _)| p.trim())
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                .map(str::to_owned)
        });
    let mut item = ProblemItem {
        parameter,
        ..ProblemItem::general(message)
    };
    match obj.remove("valid") {
        Some(serde_json::Value::Array(a)) => {
            item.valid = a
                .into_iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect();
        }
        Some(serde_json::Value::Null) | None => {}
        Some(other) => {
            item.extra.insert("valid_values".into(), other);
        }
    }
    if let Some(d) = obj.remove("did_you_mean") {
        item.did_you_mean = d.as_str().map(str::to_owned);
    }
    if let Some(serde_json::Value::String(c)) = obj.remove("code") {
        item.extra
            .insert("reason".into(), serde_json::Value::String(c));
    }
    item.extra.extend(obj);
    item
}

pub type CoreResult<T> = Result<T, CoreError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_to_problem_codes() {
        let c = |e: CoreError| e.problem_code();
        assert_eq!(
            c(CoreError::not_found("no dataset \"x\"")),
            ProblemCode::UnknownDataset
        );
        assert_eq!(
            c(CoreError::not_found("no indicator \"x\"")),
            ProblemCode::UnknownIndicator
        );
        assert_eq!(
            c(CoreError::not_found(
                "indicator \"x\" has no published data yet"
            )),
            ProblemCode::NotFound
        );
        assert_eq!(
            c(CoreError::not_found("no admin unit \"LK9\"")),
            ProblemCode::UnknownArea
        );
        assert_eq!(
            c(CoreError::not_found("no release \"1\"")),
            ProblemCode::UnknownRelease
        );
        assert_eq!(
            c(CoreError::not_found("feature a/b")),
            ProblemCode::UnknownFeature
        );
        assert_eq!(
            c(CoreError::not_found("\"x\" has no data at level 4")),
            ProblemCode::NotInCoverage
        );
        assert_eq!(
            c(CoreError::not_found("no person x")),
            ProblemCode::NotFound
        );
        assert_eq!(c(CoreError::NotInCoverage), ProblemCode::NotInCoverage);
        assert_eq!(
            c(CoreError::gone("dataset \"x\" was withdrawn")),
            ProblemCode::Withdrawn
        );
        assert_eq!(
            c(CoreError::bad_request("x")),
            ProblemCode::InvalidParameter
        );
        assert_eq!(
            c(CoreError::coded(ProblemCode::LimitExceeded, "x")),
            ProblemCode::LimitExceeded
        );
        assert_eq!(
            c(CoreError::Db(sqlx::Error::PoolTimedOut)),
            ProblemCode::Unavailable
        );
        assert_eq!(
            c(CoreError::Db(sqlx::Error::RowNotFound)),
            ProblemCode::InternalError
        );
    }

    #[test]
    fn invalid_hints_become_error_items() {
        let e = CoreError::invalid(
            "dims sex=x match nothing",
            serde_json::json!({"code": "DIMS_NO_MATCH", "valid": {"sex": ["f", "m"]}, "indicator": "a.b"}),
        );
        let p = e.problem_parts();
        assert_eq!(p.code, ProblemCode::InvalidParameter);
        let it = &p.errors[0];
        assert_eq!(it.parameter.as_deref(), Some("dims"));
        assert_eq!(it.extra["valid_values"]["sex"][1], "m");
        assert_eq!(it.extra["reason"], "DIMS_NO_MATCH");
        assert_eq!(it.extra["indicator"], "a.b");
        let p = CoreError::invalid(
            "period: no such period",
            serde_json::json!({"valid": ["2023", "2024"], "did_you_mean": "2024"}),
        )
        .problem_parts();
        assert_eq!(p.errors[0].parameter.as_deref(), Some("period"));
        assert_eq!(p.errors[0].valid, vec!["2023", "2024"]);
        assert_eq!(p.errors[0].did_you_mean.as_deref(), Some("2024"));
    }

    #[test]
    fn db_errors_are_masked() {
        let p = CoreError::Db(sqlx::Error::RowNotFound).problem_parts();
        assert_eq!(p.code, ProblemCode::InternalError);
        assert!(!p.detail.to_lowercase().contains("row"));
    }
}

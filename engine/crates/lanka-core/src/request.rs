//! The request context of ADR 0030: the request id, the request path and
//! query (`links.self`, a problem's `instance`), the release and the public
//! site origin, held in a task-local for the duration of one request so the
//! envelope and problem builders can read them without threading them
//! through every handler. Outside a request (CLI, tests) there is none.

use std::future::Future;

/// What the transport knows about the request being answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestContext {
    /// A ULID, or the caller's valid `X-Request-Id`.
    pub request_id: String,
    /// Root-relative path and query of the request.
    pub instance: String,
    /// Release id when the request started (null before the first release).
    pub data_version: Option<String>,
    /// Public site origin for problem `type` URIs (`""` = relative).
    pub site: String,
}

tokio::task_local! {
    static CONTEXT: RequestContext;
}

/// Runs `fut` with `ctx` as the request context.
pub async fn scope<F: Future>(ctx: RequestContext, fut: F) -> F::Output {
    CONTEXT.scope(ctx, fut).await
}

/// The current request context, if any.
#[must_use]
pub fn current() -> Option<RequestContext> {
    CONTEXT.try_with(Clone::clone).ok()
}

/// A fresh request id (ULID).
#[must_use]
pub fn new_request_id() -> String {
    ulid::Ulid::generate().to_string()
}

/// An incoming `X-Request-Id` the server echoes: 8–64 of `[A-Za-z0-9._-]`.
#[must_use]
pub fn valid_request_id(s: &str) -> bool {
    (8..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids() {
        assert!(valid_request_id("abcd-1234"));
        assert!(valid_request_id(&new_request_id()));
        assert!(!valid_request_id("short"));
        assert!(!valid_request_id("has space in it"));
        assert!(!valid_request_id(&"x".repeat(65)));
    }

    #[tokio::test]
    async fn scoped_context() {
        assert!(current().is_none());
        let ctx = RequestContext {
            request_id: "req-00000001".into(),
            instance: "/v2/x".into(),
            ..RequestContext::default()
        };
        let got = scope(ctx.clone(), async { current() }).await;
        assert_eq!(got, Some(ctx));
    }
}

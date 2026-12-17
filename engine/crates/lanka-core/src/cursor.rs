//! Opaque paging cursors (ADR 0030 §5).
//!
//! A cursor is base64url of a short check followed by the JSON of the
//! endpoint's position (a key, an id, a tuple). The check binds the cursor to
//! the request's *filters* — the path and every query parameter except
//! `cursor`, `limit`, `lang` and `format` — so a cursor reused with other
//! filters, edited, truncated or made up is rejected with `invalid_cursor`.
//! It is not a secret: it only stops accidents and guessing.
//!
//! ```ignore
//! let fp = cursor::fingerprint(uri.path(), uri.query());
//! let after: Option<i64> = p.cursor.as_deref().map(|c| cursor::decode(&fp, c)).transpose()?;
//! // … query one row more than `limit` …
//! let next = more.then(|| cursor::encode(&fp, &last_id));
//! ```

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use crate::error::{CoreError, ProblemCode};

/// Query parameters that do not change which rows a collection returns.
const UNBOUND: &[&str] = &["cursor", "limit", "lang", "format"];
const CHECK_LEN: usize = 8;

/// The filters of a request: its path and its query parameters other than
/// `cursor`, `limit`, `lang`, `format`, in a canonical order.
#[must_use]
pub fn fingerprint(path: &str, query: Option<&str>) -> String {
    let mut pairs: Vec<(&str, &str)> = query
        .unwrap_or_default()
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| kv.split_once('=').unwrap_or((kv, "")))
        .filter(|(k, v)| !UNBOUND.contains(k) && !v.is_empty())
        .collect();
    pairs.sort_unstable();
    let mut h = Sha256::new();
    h.update(path.as_bytes());
    for (k, v) in pairs {
        h.update([0]);
        h.update(k.as_bytes());
        h.update([b'=']);
        h.update(v.as_bytes());
    }
    hex::encode(&h.finalize()[..12])
}

fn check(fp: &str, body: &[u8]) -> [u8; CHECK_LEN] {
    let mut h = Sha256::new();
    h.update(b"lanka-cursor\0");
    h.update(fp.as_bytes());
    h.update([0]);
    h.update(body);
    let d = h.finalize();
    let mut out = [0u8; CHECK_LEN];
    out.copy_from_slice(&d[..CHECK_LEN]);
    out
}

/// A cursor for `position`, valid only with the filters of `fingerprint`.
#[must_use]
pub fn encode<P: Serialize>(fingerprint: &str, position: &P) -> String {
    let body = serde_json::to_vec(position).unwrap_or_default();
    let mut raw = check(fingerprint, &body).to_vec();
    raw.extend_from_slice(&body);
    URL_SAFE_NO_PAD.encode(raw)
}

/// The position of a cursor issued by [`encode`] for the same filters, else
/// `invalid_cursor`.
pub fn decode<P: DeserializeOwned>(fingerprint: &str, cursor: &str) -> Result<P, CoreError> {
    let invalid = || {
        CoreError::coded(
            ProblemCode::InvalidCursor,
            "This cursor was not issued for this request; follow `links.next` of the previous page and keep its filters.",
        )
        .with_item(crate::error::ProblemItem::new(
            "cursor",
            "not a cursor of this endpoint with these filters",
        ))
    };
    let raw = URL_SAFE_NO_PAD
        .decode(cursor.trim())
        .map_err(|_| invalid())?;
    if raw.len() <= CHECK_LEN {
        return Err(invalid());
    }
    let (sum, body) = raw.split_at(CHECK_LEN);
    if sum != check(fingerprint, body) {
        return Err(invalid());
    }
    serde_json::from_slice(body).map_err(|_| invalid())
}

/// `path_and_query` with its `cursor` parameter removed and, when `cursor`
/// is given, `cursor=<cursor>` appended.
#[must_use]
pub fn with_cursor(path_and_query: &str, cursor: Option<&str>) -> String {
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((path_and_query, ""));
    let mut parts: Vec<&str> = query
        .split('&')
        .filter(|kv| !kv.is_empty() && kv.split('=').next() != Some("cursor"))
        .collect();
    let c;
    if let Some(cur) = cursor {
        c = format!("cursor={cur}");
        parts.push(&c);
    }
    if parts.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", parts.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_binding() {
        let fp = fingerprint("/v2/status/runs", Some("source=a&limit=5&cursor=x"));
        assert_eq!(fp, fingerprint("/v2/status/runs", Some("limit=9&source=a")));
        let c = encode(&fp, &(42_i64, "k"));
        assert!(
            c.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        let back: (i64, String) = decode(&fp, &c).expect("decodes");
        assert_eq!(back, (42, "k".to_owned()));
        // other filters, other endpoint
        let other = fingerprint("/v2/status/runs", Some("source=b"));
        assert!(decode::<(i64, String)>(&other, &c).is_err());
        let other = fingerprint("/v2/status/events", Some("source=a"));
        assert!(decode::<(i64, String)>(&other, &c).is_err());
    }

    #[test]
    fn tampering_is_invalid_cursor() {
        let fp = fingerprint("/v2/x", None);
        let c = encode(&fp, &7_i64);
        let mut raw = URL_SAFE_NO_PAD.decode(&c).expect("b64");
        let last = raw.len() - 1;
        raw[last] = b'8';
        let forged = URL_SAFE_NO_PAD.encode(raw);
        for bad in [forged.as_str(), "", "!!!", "AAAA", &c[..c.len() - 2]] {
            let e = decode::<i64>(&fp, bad).expect_err(bad);
            assert_eq!(e.problem_code(), ProblemCode::InvalidCursor, "{bad}");
        }
    }

    #[test]
    fn cursor_links() {
        assert_eq!(with_cursor("/v2/x", None), "/v2/x");
        assert_eq!(with_cursor("/v2/x?cursor=a", None), "/v2/x");
        assert_eq!(
            with_cursor("/v2/x?a=1&cursor=a&b=2", Some("zz")),
            "/v2/x?a=1&b=2&cursor=zz"
        );
    }
}

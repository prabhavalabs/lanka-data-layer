//! The documents archive and its harvester (13 §1): official documents
//! (extraordinary gazettes first) listed from the publisher's site, stored as
//! rows in schema `docs`, with the PDFs and their text in the blob store.
//!
//! | module | what |
//! |---|---|
//! | [`action`] | resolve the Next.js server-action id from the site's own JavaScript (pure parsing) |
//! | [`rsc`] | parse the React Server Components response of the listing call (pure) |
//! | [`weekly`] | the weekly (ordinary) gazette: issue dates, one page per issue, one document per section (13 §1.6) |
//! | [`record`] | normalised record, `meta_hash`, `doc_id` derivation, the stop and withdrawal rules (pure) |
//! | [`harvest`] | listing modes `incremental` and `sweep`, upserts, revisions, `docs.harvests` |
//! | [`files`] | downloads into the store, text layer and OCR through the sandbox, `docs.search` |
//! | [`gh`] | the GitHub side: releases, assets, pacing and rate-limit handling |
//! | [`mirror`] | publishes the PDFs to GitHub (one asset each), text and metadata too (13 §1.4) |
//! | [`readthrough`] | fetches a PDF that is no longer in the store back from GitHub, verified |
//! | [`restrict`] | moves the PDFs of the restricted kinds (designation lists) to the private archive, then deletes the public copies by plan |
//! | [`textmirror`] | the month's text tarball on GitHub: record, recognise, read-through, prune (ADR 0029) |
//! | [`excerpts`] | search excerpts and gazette kinds, kept in the database (13 §1.5) |
//! | [`gazette_places`] | the districts and divisions a gazette title names, as p-codes |
//! | [`prune`] | frees the store's copies of verified, mirrored PDFs |
//! | [`archive`] | the scheduled job: harvest, fetch, text, mirror, prune |

pub mod action;
pub mod archive;
pub mod duplicates;
pub mod excerpts;
pub mod files;
pub mod gazette_places;
pub mod gh;
pub mod harvest;
pub mod legacy_scan;
pub mod mirror;
pub mod prune;
pub mod readthrough;
pub mod record;
pub mod restrict;
pub mod rsc;
pub mod textmirror;
pub mod textsplit;
pub mod weekly;

use std::time::Duration;

use anyhow::Result;

/// User agent of every request of the harvester: names the project and its URL.
pub const USER_AGENT: &str = concat!(
    "lanka-data-layer/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/prabhavalabs/lanka-data-layer)"
);

/// Failures the harvester distinguishes.
#[derive(Debug, thiserror::Error)]
pub enum DocsError {
    /// The site no longer answers the way the harvester expects (the server
    /// action id is gone, or the response has no `data` frame). Never silent
    /// emptiness: the run fails and is recorded.
    #[error("upstream_changed: {0}")]
    UpstreamChanged(String),
}

/// An HTTP client for the harvester (rustls, project user agent).
pub fn client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .timeout(timeout)
        .tls_backend_rustls()
        .build()?)
}

/// Percent-encodes everything except the RFC 3986 unreserved characters
/// (a query-parameter value: `/`, spaces and brackets are encoded).
#[must_use]
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_values_are_encoded() {
        assert_eq!(
            percent_encode("extra-gazette-content/G 48538 (E)_1794986733.pdf"),
            "extra-gazette-content%2FG%2048538%20%28E%29_1794986733.pdf"
        );
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(percent_encode("é"), "%C3%A9");
    }
}

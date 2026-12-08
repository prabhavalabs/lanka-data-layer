//! Dataset source files on GitHub (ADR 0029): the raw artifacts of the other
//! datasets (`ops.artifacts`, `Ns::Raw`) that are not gazette PDFs, published
//! to the public repository `lanka-data-layer/archive-sources` when, and only
//! when, their source's licence clearly allows redistribution.
//!
//! The pattern is the one of the gazette PDFs ([`crate::docs::mirror`]):
//! content-addressed by SHA-256, uploaded once, verified with GitHub's own
//! asset `digest`, the stable `github.com/<repo>/releases/download/<tag>/<asset>`
//! URL recorded in `ops.artifacts.mirror_*`, read back through a verified
//! read-through cache ([`readthrough`]) and deleted locally only once verified
//! ([`prune`]). Intermediate extracts are derived, not published: they are
//! rebuilt from their artifacts on demand ([`extracts`]).
//!
//! | module | what |
//! |---|---|
//! | [`mirror`] | `lanka sources mirror`: upload, verify, record, commit the metadata |
//! | [`readthrough`] | fetch a pruned artifact back from GitHub, verified |
//! | [`prune`] | `lanka sources prune-local`: free the store's copy of verified artifacts |
//! | [`extracts`] | rebuild an extract from its artifacts, prove it, prune provable ones, or mirror non-rebuildable ones to the private archive |
//! | [`inputs`] | `lanka sources mirror-inputs` / `fetch-inputs`: hand-placed inputs in the private archive |
//! | [`private`] | shared private-archive configuration, visibility guard and authenticated asset download |
//! | [`snapshot`] | `lanka archive snapshot` / `restore-snapshot`: the database state in the private archive |
//!
//! **Layout.** One release per source (tag = the source id; a source with more
//! than [`MAX_ASSETS`] artifacts continues in `<id>-2`, `-3`, …), one asset per
//! artifact named `<sha256 first 12 hex>-<original name>.<ext>` (see
//! [`asset_name`]). Git keeps `metadata/<source>.jsonl` (every artifact with
//! its upstream URL, checksum, licence and GitHub URL), the README and a
//! NOTICE with the licence and attribution of every source.

pub mod extracts;
pub mod inputs;
pub mod mirror;
pub mod private;
pub mod prune;
pub mod readthrough;
pub mod snapshot;

use std::collections::BTreeMap;

use serde::Serialize;

/// The public repository the source files are mirrored to.
pub const DEFAULT_REPO: &str = "lanka-data-layer/archive-sources";

/// Assets per release before the next chunk starts (GitHub allows 1000).
pub const MAX_ASSETS: usize = 950;

// ── licences ───────────────────────────────────────────────────────────────

pub use lanka_core::archive_licence::{LK_OFFICIAL_TEXT, Licence, Verdict, classify};

// ── naming ─────────────────────────────────────────────────────────────────

/// A GitHub release tag from a source id: `[A-Za-z0-9._-]`, never empty.
#[must_use]
pub fn sanitize_tag(source_id: &str) -> String {
    let t: String = source_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let t = t.trim_matches(['-', '.']).to_owned();
    if t.is_empty() { "source".to_owned() } else { t }
}

/// Release tag of the `n`-th chunk (1-based) of a source.
#[must_use]
pub fn release_tag(source_id: &str, n: usize) -> String {
    let base = sanitize_tag(source_id);
    if n <= 1 { base } else { format!("{base}-{n}") }
}

/// The stable public URL of an asset.
#[must_use]
pub fn asset_url(repo: &str, tag: &str, asset: &str) -> String {
    format!("https://github.com/{repo}/releases/download/{tag}/{asset}")
}

fn ext_of_media(media: Option<&str>) -> &'static str {
    match media.unwrap_or("").split(';').next().unwrap_or("").trim() {
        "application/zip" => "zip",
        "text/csv" => "csv",
        "application/json" | "application/geo+json" => "json",
        "application/pdf" => "pdf",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.ms-excel" => "xls",
        "application/x-protobuf" => "pbf",
        "image/tiff" => "tif",
        "application/gzip" | "application/x-gzip" => "gz",
        "text/plain" => "txt",
        "text/html" => "html",
        "application/xml" | "text/xml" => "xml",
        _ => "bin",
    }
}

/// The asset name of an artifact: `<first 12 hex of the sha256>-<name>.<ext>`,
/// where `<name>.<ext>` is the file name of the upstream URL, reduced to
/// `[A-Za-z0-9._-]`; without a usable name `artifact-<id>`, without a usable
/// extension one from the media type. The checksum prefix keeps the names of
/// successive versions of the same upstream file apart.
#[must_use]
pub fn asset_name(
    sha256_hex: &str,
    url: &str,
    artifact_id: i64,
    media_type: Option<&str>,
) -> String {
    let prefix = &sha256_hex[..sha256_hex.len().min(12)];
    let path = url.split(['?', '#']).next().unwrap_or("");
    let last = path.rsplit('/').next().unwrap_or("");
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_matches(['.', '_', '-']);
    let (stem, ext) = match clean.rsplit_once('.') {
        Some((s, e))
            if (1..=8).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (s.to_owned(), e.to_ascii_lowercase())
        }
        _ => (clean.to_owned(), ext_of_media(media_type).to_owned()),
    };
    let stem: String = stem
        .trim_matches(['.', '_', '-'])
        .chars()
        .take(60)
        .collect();
    let stem = if stem.is_empty() {
        format!("artifact-{artifact_id}")
    } else {
        stem
    };
    format!("{prefix}-{stem}.{ext}")
}

// ── report types shared by plan and run ────────────────────────────────────

/// Counts and bytes of artifacts in one licence bucket.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BucketTotals {
    pub artifacts: usize,
    pub bytes: u64,
    pub sources: Vec<String>,
    /// Of these, already verified on GitHub.
    pub mirrored: usize,
    pub mirrored_bytes: u64,
}

/// The plan: what the licence allowlist lets us publish and what stays local.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub allowed: BTreeMap<String, BucketTotals>,
    pub denied: BTreeMap<String, BucketTotals>,
    pub allowed_artifacts: usize,
    pub allowed_bytes: u64,
    pub denied_artifacts: usize,
    pub denied_bytes: u64,
    /// Shared with the gazette archive or a portrait: never handled here.
    pub excluded_other_archive: usize,
    /// Of a retired source (dropped from the registry): no new uploads.
    pub retired_artifacts: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_are_safe_and_distinct_per_version() {
        let sha = "7c44faa370e3e15d0b6491766f7278ea75c8de74e09227192d9dae8c84432290";
        assert_eq!(
            asset_name(
                sha,
                "https://download.geonames.org/export/zip/LK.zip",
                1434,
                Some("application/zip")
            ),
            "7c44faa370e3-LK.zip"
        );
        assert_eq!(
            asset_name(
                sha,
                "https://x.org/a b/Report (2024).PDF?download=1#p",
                7,
                None
            ),
            "7c44faa370e3-Report__2024.pdf"
        );
        // no file name: the artifact id; no extension: from the media type
        assert_eq!(
            asset_name(sha, "https://x.org/", 9, Some("text/csv")),
            "7c44faa370e3-artifact-9.csv"
        );
        assert_eq!(
            asset_name(sha, "https://x.org/export", 9, Some("text/csv")),
            "7c44faa370e3-export.csv"
        );
        assert_eq!(
            asset_name(sha, "https://x.org/export", 9, None),
            "7c44faa370e3-export.bin"
        );
        let long = format!("https://x.org/{}.zip", "n".repeat(300));
        assert!(asset_name(sha, &long, 1, None).len() < 90);
    }

    #[test]
    fn tags_chunk_by_number() {
        assert_eq!(release_tag("osm-geofabrik", 1), "osm-geofabrik");
        assert_eq!(release_tag("osm-geofabrik", 3), "osm-geofabrik-3");
        assert_eq!(sanitize_tag("a/b c"), "a-b-c");
        assert_eq!(sanitize_tag("--"), "source");
        assert_eq!(
            asset_url("o/r", "t", "a.zip"),
            "https://github.com/o/r/releases/download/t/a.zip"
        );
    }
}

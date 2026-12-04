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
//! | [`extracts`] | rebuild an extract from its artifacts, prove it, prune provable ones |
//!
//! **Layout.** One release per source (tag = the source id; a source with more
//! than [`MAX_ASSETS`] artifacts continues in `<id>-2`, `-3`, …), one asset per
//! artifact named `<sha256 first 12 hex>-<original name>.<ext>` (see
//! [`asset_name`]). Git keeps `metadata/<source>.jsonl` (every artifact with
//! its upstream URL, checksum, licence and GitHub URL), the README and a
//! NOTICE with the licence and attribution of every source.

pub mod extracts;
pub mod mirror;
pub mod prune;
pub mod readthrough;

use std::collections::BTreeMap;

use serde::Serialize;

/// The public repository the source files are mirrored to.
pub const DEFAULT_REPO: &str = "lanka-data-layer/archive-sources";

/// Assets per release before the next chunk starts (GitHub allows 1000).
pub const MAX_ASSETS: usize = 950;

// ── licences ───────────────────────────────────────────────────────────────

/// The licence of a source as the registry records it (`catalog.licences`).
#[derive(Debug, Clone, Default)]
pub struct Licence {
    pub id: String,
    /// `open`, `attribution`, `permission_unclear` or `restricted`.
    pub status: String,
    /// `bulk`, `api`, `link` or `internal` (08 §2).
    pub redistribution: String,
    pub non_commercial: bool,
}

/// Whether a source's files may be published, and the bucket they count under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allowed(String),
    Denied(String),
}

impl Verdict {
    #[must_use]
    pub fn allowed(&self) -> bool {
        matches!(self, Self::Allowed(_))
    }

    #[must_use]
    pub fn bucket(&self) -> &str {
        match self {
            Self::Allowed(b) | Self::Denied(b) => b,
        }
    }
}

/// The licence id the registry uses to mark Sri Lankan official texts that are
/// excluded from copyright by the Intellectual Property Act No. 36 of 2003,
/// s. 8(b). No source carries it today; `lk-gov-unstated` (permission unclear)
/// does **not** qualify.
pub const LK_OFFICIAL_TEXT: &str = "lk-gov-ip8b";

/// The bucket of one licence-id part, when it is on the allowlist.
fn allowed_part(part: &str) -> Option<&'static str> {
    let p = part.trim();
    if p.contains("-nc") || p.contains("-nd") || p.contains("noncommercial") {
        return None;
    }
    match p {
        "cc0-1.0" | "cc0" | "public-domain" | "pddl" | "pddl-1.0" => {
            Some("public domain / CC0 / PDDL")
        }
        "odbl" | "odbl-1.0" => Some("ODbL"),
        "mit" => Some("MIT"),
        LK_OFFICIAL_TEXT => Some("Sri Lankan official text (IP Act s. 8(b))"),
        _ if p.starts_with("cc-by") => Some("CC BY family"),
        _ if p.starts_with("ogl-") => Some("OGL"),
        _ if p.starts_with("cdla-permissive") => Some("CDLA-Permissive"),
        _ if p.starts_with("pddl") || p.starts_with("cc0") => Some("public domain / CC0 / PDDL"),
        _ => None,
    }
}

/// Classifies a licence against the explicit allowlist (ADR 0029): CC0, PDDL,
/// public domain, ODbL, CC BY and CC BY-SA in any version or jurisdiction
/// (never NC or ND), OGL, CDLA-Permissive, MIT data, and the registry's marker
/// for Sri Lankan official texts. A combined id (`a+b`) needs every part on the
/// list. The registry's own tier must also be `bulk` and the licence not
/// non-commercial. Anything else stays local, with the reason as its bucket.
#[must_use]
pub fn classify(l: &Licence) -> Verdict {
    if l.non_commercial || l.id.contains("-nc") || l.id.contains("-nd") {
        return Verdict::Denied("non-commercial / no-derivatives".to_owned());
    }
    let parts: Vec<&str> = l.id.split('+').collect();
    let buckets: Vec<Option<&'static str>> = parts.iter().map(|p| allowed_part(p)).collect();
    if buckets.iter().all(Option::is_some) && !buckets.is_empty() {
        if l.redistribution != "bulk" {
            return Verdict::Denied(format!(
                "redistribution tier `{}` is not bulk",
                l.redistribution
            ));
        }
        let mut names: Vec<&str> = buckets.into_iter().flatten().collect();
        names.dedup();
        return Verdict::Allowed(names.join(" + "));
    }
    Verdict::Denied(match l.status.as_str() {
        "restricted" => "restricted terms".to_owned(),
        "permission_unclear" => "permission unclear (kept local)".to_owned(),
        _ => "licence not on the allowlist (kept local)".to_owned(),
    })
}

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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lic(id: &str, status: &str, redist: &str, nc: bool) -> Licence {
        Licence {
            id: id.to_owned(),
            status: status.to_owned(),
            redistribution: redist.to_owned(),
            non_commercial: nc,
        }
    }

    #[test]
    fn the_allowlist_admits_open_licences_and_nothing_else() {
        for id in [
            "cc0-1.0",
            "public-domain",
            "odbl-1.0",
            "odbl-1.0+cc-by-sa-4.0",
            "cc-by-4.0",
            "cc-by-4.0+odbl",
            "cc-by-igo-3.0",
            "cc-by-sa-3.0-igo",
            "cc-by-sa-4.0",
            "cdla-permissive-2.0+odbl",
            "mit",
            "ogl-uk-3.0",
            "pddl-1.0",
            LK_OFFICIAL_TEXT,
        ] {
            assert!(
                classify(&lic(id, "attribution", "bulk", false)).allowed(),
                "{id}"
            );
        }
        for (id, status, nc) in [
            ("lk-gov-unstated", "permission_unclear", false),
            ("mit-code+lk-gov-unstated", "permission_unclear", false),
            ("cc-by-nc-4.0", "restricted", true),
            ("cc-by-nc-sa-3.0-igo", "restricted", true),
            ("cc-by-nd-4.0", "restricted", false),
            ("gadm-noncommercial", "restricted", false),
            ("copernicus-dem-licence", "attribution", false),
            ("nasa-open-data", "open", false),
            ("eupl-1.2", "attribution", false),
            ("imf-terms", "permission_unclear", false),
            ("gtfs-licence-unstated", "permission_unclear", false),
            ("gbif-cc0-cc-by-cc-by-nc", "attribution", true),
        ] {
            let v = classify(&lic(id, status, "bulk", nc));
            assert!(!v.allowed(), "{id} must stay local, got {v:?}");
        }
        // an allowlisted id whose tier is not bulk still stays local
        assert!(!classify(&lic("cc-by-4.0", "attribution", "link", false)).allowed());
    }

    #[test]
    fn a_non_commercial_flag_wins_over_a_clean_id() {
        assert!(!classify(&lic("cc-by-4.0", "attribution", "bulk", true)).allowed());
    }

    #[test]
    fn buckets_name_the_licence_family() {
        assert_eq!(
            classify(&lic("cc-by-4.0+odbl", "attribution", "bulk", false)).bucket(),
            "CC BY family + ODbL"
        );
        assert_eq!(
            classify(&lic("cc-by-igo-3.0", "attribution", "bulk", false)).bucket(),
            "CC BY family"
        );
        assert_eq!(
            classify(&lic("lk-gov-unstated", "permission_unclear", "api", false)).bucket(),
            "permission unclear (kept local)"
        );
    }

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

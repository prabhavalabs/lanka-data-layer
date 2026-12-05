//! The pure half of bulk downloads: redistribution tiers, the release
//! manifest and per-directory file index, the changelog, value rounding.
//! Nothing here touches the database or the disk, so it is unit-tested
//! directly; `lanka pull` reads the same types.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// `manifest.json` format. Bumped only on a breaking change to its shape.
pub const MANIFEST_VERSION: u32 = 1;
/// Format of a dataset directory (`files.json` + the files it lists). A
/// directory written under another format is rebuilt.
pub const EXPORT_FORMAT: &str = "ldl-dataset-export/1";
/// Public URL prefix of the store's published subtrees (nginx `/dl/`).
pub const DL_PREFIX: &str = "/dl/";
/// The per-directory index, written last: its presence marks a complete set.
pub const FILES_JSON: &str = "files.json";

/// Redistribution tier (02 §8), strictest last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Bulk,
    Api,
    Link,
    Internal,
}

impl Tier {
    /// Unknown text is treated as the strictest tier.
    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "bulk" => Self::Bulk,
            "api" => Self::Api,
            "link" => Self::Link,
            _ => Self::Internal,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bulk => "bulk",
            Self::Api => "api",
            Self::Link => "link",
            Self::Internal => "internal",
        }
    }

    /// A dataset's tier is the strictest of its sources' licences (02 §8). A
    /// dataset with no known licence is `link`: metadata only.
    #[must_use]
    pub fn strictest(tiers: impl IntoIterator<Item = Self>) -> Self {
        tiers.into_iter().max().unwrap_or(Self::Link)
    }

    /// `bulk` and `api` datasets get per-dataset files (06 §6).
    #[must_use]
    pub const fn has_files(self) -> bool {
        matches!(self, Self::Bulk | Self::Api)
    }

    /// Only `bulk` datasets may go into aggregate downloads (packs, an
    /// unfiltered `lanka pull`).
    #[must_use]
    pub const fn in_aggregate(self) -> bool {
        matches!(self, Self::Bulk)
    }

    /// `internal` datasets are not even listed.
    #[must_use]
    pub const fn listed(self) -> bool {
        !matches!(self, Self::Internal)
    }
}

/// One downloadable file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// File name inside its directory (`data.parquet`).
    pub name: String,
    /// Root-relative URL (`/dl/datasets/<id>/<dsv>/data.parquet`).
    pub url: String,
    pub bytes: u64,
    /// Lower-case hex sha256 of the bytes as served.
    pub sha256: String,
    /// Media type of the content (after decompression when `compression` is set).
    pub media_type: String,
    /// `gzip` when the file is a gzip stream of `media_type`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenceEntry {
    pub id: String,
    #[serde(default)]
    pub spdx: Option<String>,
    /// open | attribution | permission_unclear | restricted
    pub status: String,
    #[serde(default)]
    pub url: Option<String>,
    pub redistribution: Tier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEntry {
    pub id: String,
    pub publisher: String,
    pub title: String,
    pub homepage: String,
    pub licence: String,
    /// The credit line this source asks for.
    pub attribution: String,
}

/// One dataset version in a release.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DatasetEntry {
    pub id: String,
    pub title: String,
    /// indicators | features | boundaries | grid | crosswalk | codelist
    pub kind: String,
    pub dsv: String,
    #[serde(default)]
    pub vintage: Option<String>,
    /// The first release this version appeared in.
    pub first_release: String,
    /// Observation rows of the version.
    pub rows: i64,
    pub redistribution: Tier,
    /// May this dataset go into aggregate downloads (packs, an unfiltered `lanka pull`)?
    pub in_aggregate: bool,
    pub licences: Vec<LicenceEntry>,
    pub sources: Vec<SourceEntry>,
    /// Ready-made credit lines, one per source.
    pub attribution: Vec<String>,
    /// Root-relative URL of the version's directory; `None` without files.
    #[serde(default)]
    pub path: Option<String>,
    pub files: Vec<FileEntry>,
    /// Why there are no files (`link` tier, export pending, nothing to export).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `/dl/releases/<data_version>/manifest.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest_version: u32,
    pub release: String,
    /// When the release was cut (UTC, RFC 3339).
    pub created_at: String,
    #[serde(default)]
    pub previous_release: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Release-level files (the changelog).
    pub files: Vec<FileEntry>,
    pub datasets: Vec<DatasetEntry>,
}

/// `/dl/releases/latest.json`: the pointer to the current release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Latest {
    pub release: String,
    pub created_at: String,
    pub manifest: String,
    pub manifest_sha256: String,
    pub manifest_bytes: u64,
    pub changelog: String,
}

/// `datasets/<id>/<dsv>/files.json`: what a complete directory holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirIndex {
    pub format: String,
    pub dataset: String,
    pub dsv: String,
    pub redistribution: Tier,
    pub files: Vec<FileEntry>,
}

/// Root-relative URL of a dataset version's directory (trailing slash).
#[must_use]
pub fn dataset_dir_url(id: &str, dsv: &str) -> String {
    format!("{DL_PREFIX}datasets/{id}/{dsv}/")
}

/// Root-relative URL of a release's directory (trailing slash).
#[must_use]
pub fn release_dir_url(release: &str) -> String {
    format!("{DL_PREFIX}releases/{release}/")
}

/// Ids and dsvs become path segments and URLs: plain ASCII only.
#[must_use]
pub fn safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Media type and compression of the files an export writes.
#[must_use]
pub fn media_type(name: &str) -> (&'static str, Option<&'static str>) {
    match name {
        "data.parquet" => ("application/vnd.apache.parquet", None),
        "data.csv.gz" => ("text/csv", Some("gzip")),
        "features.geojson.gz" => ("application/geo+json", Some("gzip")),
        "README.md" | "CHANGELOG.md" => ("text/markdown", None),
        "LICENSE.txt" => ("text/plain", None),
        n if n.ends_with(".json") => ("application/json", None),
        _ => ("application/octet-stream", None),
    }
}

/// Rounds a stored value for publication (ADR 0030): to the indicator's
/// declared `decimals` when it has them; otherwise to 6 decimal places for
/// magnitudes ≥ 1 and to 6 significant digits below 1, which removes
/// floating-point noise (`76.33598888888886` → `76.335989`) without ever
/// touching an integer digit.
#[must_use]
pub fn round_value(v: f64, decimals: Option<i16>) -> f64 {
    if !v.is_finite() || v == 0.0 {
        return v;
    }
    let a = v.abs();
    let dp: i32 = match decimals {
        Some(d) => i32::from(d).clamp(0, 15),
        None if a >= 1.0 => 6,
        None => {
            #[allow(clippy::cast_possible_truncation)]
            let mag = a.log10().floor() as i32;
            if mag < -15 {
                return format!("{v:.5e}").parse().unwrap_or(v);
            }
            5 - mag
        }
    };
    #[allow(clippy::cast_sign_loss)]
    let prec = dp as usize;
    format!("{v:.prec$}").parse().unwrap_or(v)
}

/// What changed between two releases, by dataset version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseDiff {
    /// (id, dsv)
    pub added: Vec<(String, String)>,
    /// (id, previous dsv, new dsv)
    pub changed: Vec<(String, String, String)>,
    /// (id, previous dsv)
    pub removed: Vec<(String, String)>,
    pub unchanged: usize,
}

/// Compares `dataset id → dsv` maps.
#[must_use]
pub fn diff_releases(
    prev: &BTreeMap<String, String>,
    cur: &BTreeMap<String, String>,
) -> ReleaseDiff {
    let mut d = ReleaseDiff::default();
    for (id, dsv) in cur {
        match prev.get(id) {
            None => d.added.push((id.clone(), dsv.clone())),
            Some(p) if p != dsv => d.changed.push((id.clone(), p.clone(), dsv.clone())),
            Some(_) => d.unchanged += 1,
        }
    }
    for (id, dsv) in prev {
        if !cur.contains_key(id) {
            d.removed.push((id.clone(), dsv.clone()));
        }
    }
    d
}

/// `CHANGELOG.md` of a release. `titles` and `summaries` (the
/// `data.changelog` row counts) decorate the lines when known.
#[must_use]
pub fn changelog_md(
    m: &Manifest,
    diff: &ReleaseDiff,
    titles: &BTreeMap<String, String>,
    summaries: &BTreeMap<String, String>,
) -> String {
    let mut s = format!("# Lanka Data Layer release {}\n\n", m.release);
    let _ = write!(s, "Cut {}", m.created_at);
    match &m.previous_release {
        Some(p) => {
            let _ = writeln!(s, "; compared with release {p}.");
        }
        None => s.push_str("; the first release.\n"),
    }
    if let Some(n) = m.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        let _ = writeln!(s, "\n> {}", n.trim().replace('\n', "\n> "));
    }
    let label = |id: &str| match titles.get(id) {
        Some(t) => format!("`{id}` ({t})"),
        None => format!("`{id}`"),
    };
    let extra = |id: &str| {
        summaries
            .get(id)
            .map(|x| format!(": {x}"))
            .unwrap_or_default()
    };
    s.push_str("\nDataset versions are immutable; a changed dataset has a new `dsv`.\n");
    if !diff.added.is_empty() {
        s.push_str("\n## Added\n\n");
        for (id, dsv) in &diff.added {
            let _ = writeln!(s, "- {} `{dsv}`{}", label(id), extra(id));
        }
    }
    if !diff.changed.is_empty() {
        s.push_str("\n## Changed\n\n");
        for (id, from, to) in &diff.changed {
            let _ = writeln!(s, "- {} `{from}` → `{to}`{}", label(id), extra(id));
        }
    }
    if !diff.removed.is_empty() {
        s.push_str("\n## Removed\n\n");
        for (id, dsv) in &diff.removed {
            let _ = writeln!(s, "- {} `{dsv}`", label(id));
        }
    }
    let _ = writeln!(
        s,
        "\n{} dataset(s) unchanged. Files and checksums: `manifest.json`.",
        diff.unchanged
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_order_and_rules() {
        assert_eq!(Tier::strictest([Tier::Bulk, Tier::Api]), Tier::Api);
        assert_eq!(Tier::strictest([Tier::Bulk, Tier::Bulk]), Tier::Bulk);
        assert_eq!(
            Tier::strictest([Tier::Link, Tier::Bulk, Tier::Internal]),
            Tier::Internal
        );
        assert_eq!(Tier::strictest([]), Tier::Link);
        assert_eq!(Tier::parse("bogus"), Tier::Internal);
        for t in [Tier::Bulk, Tier::Api, Tier::Link, Tier::Internal] {
            assert_eq!(Tier::parse(t.as_str()), t);
        }
        assert!(Tier::Bulk.has_files() && Tier::Api.has_files());
        assert!(!Tier::Link.has_files() && !Tier::Internal.has_files());
        assert!(Tier::Bulk.in_aggregate() && !Tier::Api.in_aggregate());
        assert!(Tier::Link.listed() && !Tier::Internal.listed());
        assert_eq!(
            serde_json::to_string(&Tier::Api).unwrap_or_default(),
            "\"api\""
        );
    }

    #[test]
    fn rounding_removes_noise_and_keeps_integers() {
        assert_eq!(round_value(76.335_988_888_888_86, None), 76.335_989);
        assert_eq!(round_value(2_375_415.37, None), 2_375_415.37);
        assert_eq!(round_value(2_375_415.0, None), 2_375_415.0);
        assert_eq!(round_value(0.1 + 0.2, None), 0.3);
        assert_eq!(round_value(0.000_123_456_789, None), 0.000_123_457);
        assert_eq!(round_value(-1.5e-9, None), -1.5e-9);
        assert_eq!(round_value(1.234_567e-20, None), 1.23457e-20);
        assert_eq!(round_value(12.345, Some(1)), 12.3);
        assert_eq!(round_value(12.6, Some(0)), 13.0);
        assert_eq!(round_value(0.0, None), 0.0);
        assert!(round_value(f64::NAN, None).is_nan());
    }

    #[test]
    fn segments_and_media_types() {
        assert!(safe_segment("dcs-census-2024"));
        assert!(safe_segment("dsv_0123abcd"));
        for bad in ["", ".", "..", "a/b", "@demo/x", "a b", "é"] {
            assert!(!safe_segment(bad), "{bad:?}");
        }
        assert_eq!(media_type("data.csv.gz"), ("text/csv", Some("gzip")));
        assert_eq!(media_type("datapackage.json").0, "application/json");
        assert_eq!(dataset_dir_url("a", "dsv_1"), "/dl/datasets/a/dsv_1/");
        assert_eq!(release_dir_url("20261205.1"), "/dl/releases/20261205.1/");
    }

    #[test]
    fn diff_and_changelog() {
        let prev: BTreeMap<String, String> = [("a", "dsv_1"), ("b", "dsv_2"), ("c", "dsv_3")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let cur: BTreeMap<String, String> = [("a", "dsv_1"), ("b", "dsv_9"), ("d", "dsv_4")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let d = diff_releases(&prev, &cur);
        assert_eq!(d.added, vec![("d".to_owned(), "dsv_4".to_owned())]);
        assert_eq!(
            d.changed,
            vec![("b".to_owned(), "dsv_2".to_owned(), "dsv_9".to_owned())]
        );
        assert_eq!(d.removed, vec![("c".to_owned(), "dsv_3".to_owned())]);
        assert_eq!(d.unchanged, 1);
        let m = Manifest {
            manifest_version: MANIFEST_VERSION,
            release: "20261205.2".into(),
            created_at: "2026-12-05T06:00:00Z".into(),
            previous_release: Some("20261205.1".into()),
            notes: Some("train 7".into()),
            files: Vec::new(),
            datasets: Vec::new(),
        };
        let titles = BTreeMap::from([("b".to_owned(), "Bee".to_owned())]);
        let sums = BTreeMap::from([("b".to_owned(), "+1 −0 ~2 rows".to_owned())]);
        let md = changelog_md(&m, &d, &titles, &sums);
        assert!(md.starts_with("# Lanka Data Layer release 20261205.2\n"));
        assert!(md.contains("compared with release 20261205.1"));
        assert!(md.contains("## Added\n\n- `d` `dsv_4`\n"));
        assert!(md.contains("- `b` (Bee) `dsv_2` → `dsv_9`: +1 −0 ~2 rows\n"));
        assert!(md.contains("## Removed\n\n- `c` `dsv_3`\n"));
        assert!(md.contains("1 dataset(s) unchanged"));
        assert!(md.contains("> train 7"));
    }

    #[test]
    fn manifest_round_trips() {
        let m = Manifest {
            manifest_version: MANIFEST_VERSION,
            release: "20261205.1".into(),
            created_at: "2026-12-05T06:00:00Z".into(),
            previous_release: None,
            notes: None,
            files: Vec::new(),
            datasets: vec![DatasetEntry {
                id: "x".into(),
                title: "X".into(),
                kind: "indicators".into(),
                dsv: "dsv_1".into(),
                vintage: None,
                first_release: "20261205.1".into(),
                rows: 3,
                redistribution: Tier::Api,
                in_aggregate: false,
                licences: Vec::new(),
                sources: Vec::new(),
                attribution: Vec::new(),
                path: Some(dataset_dir_url("x", "dsv_1")),
                files: vec![FileEntry {
                    name: "data.csv.gz".into(),
                    url: "/dl/datasets/x/dsv_1/data.csv.gz".into(),
                    bytes: 10,
                    sha256: "00".repeat(32),
                    media_type: "text/csv".into(),
                    compression: Some("gzip".into()),
                }],
                note: None,
            }],
        };
        let text = serde_json::to_string(&m).unwrap_or_default();
        assert!(text.contains("\"redistribution\":\"api\""));
        let back: Manifest = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, m);
    }
}

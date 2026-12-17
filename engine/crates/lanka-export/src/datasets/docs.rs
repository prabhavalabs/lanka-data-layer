//! The human and machine descriptions written beside a dataset's data:
//! `README.md`, `LICENSE.txt` and a Frictionless `datapackage.json`.
//! Pure functions of [`DsvMeta`], written once per dataset version.

use std::fmt::Write as _;

use serde_json::{Value, json};

use super::files::Column;
use super::manifest::{FileEntry, LicenceEntry, SourceEntry, Tier, dataset_dir_url};

/// Everything the descriptions say about one dataset version.
#[derive(Debug, Clone)]
pub struct DsvMeta {
    pub id: String,
    pub title: String,
    pub description: String,
    pub method: String,
    pub limits: Vec<String>,
    pub kind: String,
    pub dsv: String,
    pub vintage: Option<String>,
    pub first_release: String,
    pub rows: i64,
    pub tier: Tier,
    pub licences: Vec<LicenceEntry>,
    pub sources: Vec<SourceEntry>,
    /// Public origin without a trailing slash (profile `site.base_url`); may be empty.
    pub site: String,
}

impl DsvMeta {
    /// One credit line per source: `<attribution> (<licence>)`.
    #[must_use]
    pub fn attribution(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .sources
            .iter()
            .map(|s| format!("{} ({})", s.attribution, self.licence_name(&s.licence)))
            .collect();
        v.dedup();
        v
    }

    fn licence_name(&self, id: &str) -> String {
        self.licences
            .iter()
            .find(|l| l.id == id)
            .and_then(|l| l.spdx.clone())
            .unwrap_or_else(|| id.to_owned())
    }

    fn url(&self) -> String {
        format!("{}{}", self.site, dataset_dir_url(&self.id, &self.dsv))
    }

    /// The ready-made citation.
    #[must_use]
    pub fn citation(&self) -> String {
        let credit = self
            .sources
            .iter()
            .map(|s| s.publisher.as_str())
            .collect::<Vec<_>>();
        let mut credit = credit;
        credit.dedup();
        let who = if credit.is_empty() {
            "Lanka Data Layer".to_owned()
        } else {
            credit.join("; ")
        };
        let vintage = self
            .vintage
            .as_deref()
            .map(|v| format!(", {v}"))
            .unwrap_or_default();
        format!(
            "{who}. {}{vintage} [dataset `{}`, version `{}`]. Lanka Data Layer, release {}. {}",
            self.title,
            self.id,
            self.dsv,
            self.first_release,
            self.url()
        )
    }
}

/// The notice that opens the README (and LICENSE) of an `api`-tier dataset.
#[must_use]
pub fn api_notice(m: &DsvMeta) -> String {
    let statuses: Vec<&str> = m.licences.iter().map(|l| l.status.as_str()).collect();
    format!(
        "**Licence notice.** The publisher has not stated terms that clearly allow \
         redistribution of this data (licence status: {}). It is offered here as a \
         single-dataset download only, with attribution, and is never included in \
         aggregate downloads or packs. Credit the source as shown below, and check the \
         publisher's own terms before you republish it.",
        if statuses.is_empty() {
            "unknown".to_owned()
        } else {
            statuses.join(", ")
        }
    )
}

/// `README.md`.
#[must_use]
pub fn readme(m: &DsvMeta, files: &[&str], columns: &[Column]) -> String {
    let mut s = String::new();
    if m.tier == Tier::Api {
        let _ = writeln!(s, "> {}\n", api_notice(m));
    }
    let _ = writeln!(s, "# {}\n", m.title.trim());
    let _ = write!(s, "Dataset `{}`, version `{}`", m.id, m.dsv);
    if let Some(v) = &m.vintage {
        let _ = write!(s, " (vintage: {v})");
    }
    let _ = writeln!(
        s,
        ", first published in Lanka Data Layer release `{}`. {} observation row(s).\n",
        m.first_release, m.rows
    );
    let _ = writeln!(s, "{}\n", m.description.trim());
    let _ = writeln!(s, "## Method\n\n{}\n", m.method.trim());
    if !m.limits.is_empty() {
        s.push_str("## Limits\n\n");
        for l in &m.limits {
            let _ = writeln!(s, "- {}", l.trim());
        }
        s.push('\n');
    }
    s.push_str("## Licence and attribution\n\n");
    let _ = writeln!(
        s,
        "Redistribution tier: `{}`. {}\n",
        m.tier.as_str(),
        match m.tier {
            Tier::Bulk => "These files may be redistributed under the licences below.",
            Tier::Api => "Single-dataset download only; see the notice at the top.",
            Tier::Link | Tier::Internal => "No files are published.",
        }
    );
    s.push_str("| Source | Publisher | Licence | Status | Credit |\n|---|---|---|---|---|\n");
    for src in &m.sources {
        let lic = m.licences.iter().find(|l| l.id == src.licence);
        let name = m.licence_name(&src.licence);
        let name = match lic.and_then(|l| l.url.as_deref()) {
            Some(u) => format!("[{name}]({u})"),
            None => name,
        };
        let _ = writeln!(
            s,
            "| [{}]({}) | {} | {} | {} | {} |",
            src.title.replace('|', "/"),
            src.homepage,
            src.publisher.replace('|', "/"),
            name,
            lic.map_or("unknown", |l| l.status.as_str()),
            src.attribution.replace('|', "/")
        );
    }
    let _ = writeln!(s, "\n## How to cite\n\n> {}\n", m.citation());
    s.push_str("## Files\n\n");
    for f in files {
        let what = match *f {
            "data.parquet" => {
                "observations, one row each (Parquet, zstd; row groups sorted by indicator, geo, period)"
            }
            "data.csv.gz" => "the same observations as gzipped CSV (RFC 4180, UTF-8, header row)",
            "features.geojson.gz" => {
                "the features as a gzipped GeoJSON FeatureCollection (WGS 84, 6 decimals)"
            }
            "datapackage.json" => "Frictionless Data Package descriptor",
            "LICENSE.txt" => "licence notice and attribution",
            _ => "",
        };
        let _ = writeln!(s, "- `{f}`: {what}");
    }
    s.push_str(
        "\nChecksums (sha256) and sizes are in `files.json` here and in the release `manifest.json`.\n",
    );
    if !columns.is_empty() {
        s.push_str("\n## Columns of `data.parquet` and `data.csv.gz`\n\n| Column | Type | Meaning |\n|---|---|---|\n");
        for c in columns {
            let _ = writeln!(s, "| `{}` | {} | {} |", c.name, c.ftype, c.description);
        }
        s.push_str(
            "\nValues are rounded to the indicator's declared decimals; otherwise to 6 decimal \
             places (6 significant digits below 1). Codes and periods follow the Lanka Data Layer \
             standard model; the same data is served by `/v2` of the API.\n",
        );
    }
    s
}

/// `LICENSE.txt`: the licence notice (the registry holds licence ids,
/// statuses and URLs, not licence texts).
#[must_use]
pub fn licence_txt(m: &DsvMeta) -> String {
    let mut s = format!(
        "{} ({}, version {})\nRedistribution tier: {}\n\n",
        m.title.trim(),
        m.id,
        m.dsv,
        m.tier.as_str()
    );
    if m.tier == Tier::Api {
        let _ = writeln!(s, "{}\n", api_notice(m).replace("**", ""));
    }
    s.push_str(
        "This file is a notice. The licence texts are at the URLs given; the terms of every \
         source below apply to the data derived from it.\n\n",
    );
    for l in &m.licences {
        let _ = writeln!(
            s,
            "Licence: {}{}\nStatus: {}\nURL: {}",
            l.id,
            l.spdx
                .as_deref()
                .map(|x| format!(" (SPDX {x})"))
                .unwrap_or_default(),
            l.status,
            l.url.as_deref().unwrap_or("(none stated)")
        );
        let srcs: Vec<&SourceEntry> = m.sources.iter().filter(|x| x.licence == l.id).collect();
        for src in srcs {
            let _ = writeln!(
                s,
                "  Source: {} ({}), {}\n  Credit: {}",
                src.title, src.publisher, src.homepage, src.attribution
            );
        }
        s.push('\n');
    }
    let _ = writeln!(s, "How to cite:\n{}", m.citation());
    s
}

/// Frictionless `name`: lower case, `[a-z0-9._-]`.
fn package_name(id: &str) -> String {
    id.to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// `datapackage.json` (Frictionless Data Package v1). `files` are the data
/// files already written (with their sizes and hashes).
#[must_use]
pub fn datapackage(m: &DsvMeta, files: &[FileEntry], columns: &[Column]) -> Value {
    let schema = json!({
        "fields": columns.iter().map(|c| json!({
            "name": c.name, "type": c.ftype, "description": c.description,
        })).collect::<Vec<_>>(),
        "missingValues": [""],
    });
    let resources: Vec<Value> = files
        .iter()
        .filter_map(|f| {
            let base = |name: &str, format: &str| {
                let mut r = json!({
                    "name": name,
                    "path": f.name,
                    "format": format,
                    "mediatype": f.media_type,
                    "bytes": f.bytes,
                    "hash": format!("sha256:{}", f.sha256),
                });
                if let Some(c) = &f.compression {
                    r["compression"] = json!(if c == "gzip" { "gz" } else { c.as_str() });
                }
                r
            };
            match f.name.as_str() {
                "data.csv.gz" => {
                    let mut r = base("data-csv", "csv");
                    r["encoding"] = json!("utf-8");
                    r["dialect"] =
                        json!({ "delimiter": ",", "lineTerminator": "\r\n", "header": true });
                    r["schema"] = schema.clone();
                    Some(r)
                }
                "data.parquet" => {
                    let mut r = base("data-parquet", "parquet");
                    r["schema"] = schema.clone();
                    Some(r)
                }
                "features.geojson.gz" => Some(base("features", "geojson")),
                _ => None,
            }
        })
        .collect();
    let licenses: Vec<Value> = m
        .licences
        .iter()
        .map(|l| {
            let mut v = json!({ "title": l.id });
            if let Some(spdx) = &l.spdx {
                v["name"] = json!(spdx);
            }
            match (&l.url, m.sources.iter().find(|s| s.licence == l.id)) {
                (Some(u), _) => v["path"] = json!(u),
                (None, Some(s)) => v["path"] = json!(s.homepage),
                (None, None) => {}
            }
            v
        })
        .collect();
    let mut p = json!({
        "profile": "data-package",
        "name": package_name(&m.id),
        "id": m.url(),
        "title": m.title,
        "description": m.description,
        "version": m.dsv,
        "homepage": format!("{}/datasets/{}", m.site, m.id),
        "keywords": [m.kind],
        "licenses": licenses,
        "sources": m.sources.iter().map(|s| json!({
            "title": format!("{} — {}", s.publisher, s.title), "path": s.homepage,
        })).collect::<Vec<_>>(),
        "resources": resources,
        "ldl:redistribution": m.tier.as_str(),
        "ldl:first_release": m.first_release,
        "ldl:citation": m.citation(),
    });
    if let Some(v) = &m.vintage {
        p["ldl:vintage"] = json!(v);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datasets::files::columns;

    fn meta(tier: Tier) -> DsvMeta {
        DsvMeta {
            id: "it-a".into(),
            title: "Integration dataset".into(),
            description: "Fixture.".into(),
            method: "Counted.".into(),
            limits: vec!["Not real.".into()],
            kind: "indicators".into(),
            dsv: "dsv_0123".into(),
            vintage: Some("2024".into()),
            first_release: "20261205.1".into(),
            rows: 4,
            tier,
            licences: vec![LicenceEntry {
                id: "cc-by-4.0".into(),
                spdx: Some("CC-BY-4.0".into()),
                status: if tier == Tier::Api {
                    "permission_unclear".into()
                } else {
                    "open".into()
                },
                url: Some("https://creativecommons.org/licenses/by/4.0/".into()),
                redistribution: tier,
            }],
            sources: vec![SourceEntry {
                id: "it-src".into(),
                publisher: "Test Office".into(),
                title: "Integration source".into(),
                homepage: "https://example.org".into(),
                licence: "cc-by-4.0".into(),
                attribution: "Test Office".into(),
            }],
            site: "https://example.org".into(),
        }
    }

    #[test]
    fn api_tier_readme_opens_with_the_notice() {
        let cols = columns(&["sex".into()]);
        let r = readme(&meta(Tier::Api), &["data.parquet"], &cols);
        assert!(r.starts_with("> **Licence notice.**"), "{r}");
        assert!(r.contains("permission_unclear"));
        let b = readme(&meta(Tier::Bulk), &["data.parquet"], &cols);
        assert!(b.starts_with("# Integration dataset\n"));
        assert!(b.contains("| `dim_sex` | string |"));
        assert!(b.contains("release `20261205.1`"));
        assert!(b.contains(
            "> Test Office. Integration dataset, 2024 [dataset `it-a`, version `dsv_0123`]. Lanka Data Layer, release 20261205.1. https://example.org/dl/datasets/it-a/dsv_0123/"
        ));
        let l = licence_txt(&meta(Tier::Api));
        assert!(l.contains("Redistribution tier: api"));
        assert!(l.contains("Licence notice."));
        assert!(l.contains("Credit: Test Office"));
    }

    #[test]
    fn datapackage_is_minimal_frictionless() {
        let m = meta(Tier::Bulk);
        let files = vec![FileEntry {
            name: "data.csv.gz".into(),
            url: "/dl/datasets/it-a/dsv_0123/data.csv.gz".into(),
            bytes: 12,
            sha256: "ab".repeat(32),
            media_type: "text/csv".into(),
            compression: Some("gzip".into()),
        }];
        let p = datapackage(&m, &files, &columns(&[]));
        assert_eq!(p["name"], "it-a");
        assert_eq!(p["profile"], "data-package");
        assert_eq!(p["licenses"][0]["name"], "CC-BY-4.0");
        let r = &p["resources"][0];
        assert_eq!(r["path"], "data.csv.gz");
        assert_eq!(r["compression"], "gz");
        assert_eq!(r["hash"], format!("sha256:{}", "ab".repeat(32)));
        assert_eq!(r["schema"]["fields"][0]["name"], "dataset");
        assert_eq!(m.attribution(), vec!["Test Office (CC-BY-4.0)".to_owned()]);
        assert_eq!(package_name("A b/C"), "a-b-c");
    }
}

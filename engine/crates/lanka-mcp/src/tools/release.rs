//! `get_changelog` (what changed in a release — `lanka_core::changelog`) and
//! `get_download` (the bulk files of a dataset — the release manifest that
//! `lanka-export::datasets` writes to `<store>/releases/<v>/manifest.json`).

use lanka_core::Catalog;
use lanka_core::changelog;
use lanka_core::problem::{ProblemCode, ProblemItem};
use lanka_export::datasets::{DL_PREFIX, DatasetEntry, Manifest, Tier};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, parse, schema, search_hint};
use crate::McpContext;
use crate::out::{Next, Out, ToolError, num};

// ───────────────────────────── get_changelog ───────────────────────────────

pub fn changelog_schema() -> Value {
    schema(
        json!({
            "data_version": { "type": "string", "description": "Release id YYYYMMDD.N (list_releases gives them). Default: the current release" }
        }),
        &[],
    )
}

#[derive(Deserialize)]
struct ChangelogArgs {
    data_version: Option<String>,
}

pub async fn get_changelog(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: ChangelogArgs = parse("get_changelog", args)?;
    let c = changelog::release_changelog(&ctx.pool, cat, a.data_version.as_deref())
        .await
        .map_err(|e| {
            ToolError::from(e).next(Next::new("list_releases", json!({}), "the release ids"))
        })?;
    let mut text = format!(
        "RELEASE {}{} — {}; {}\n",
        c.data_version,
        if c.is_current { " (current)" } else { "" },
        c.created_at.format("%Y-%m-%d %H:%M UTC"),
        c.previous_data_version.as_deref().map_or_else(
            || "the first release".to_owned(),
            |p| format!("compared with {p}")
        ),
    );
    if let Some(n) = c.notes.as_deref().filter(|n| !n.trim().is_empty()) {
        text.push_str(&format!("notes: {}\n", n.trim()));
    }
    let label = |id: &str, title: Option<&String>| match title {
        Some(t) => format!("{id} ({t})"),
        None => id.to_owned(),
    };
    if !c.added.is_empty() {
        text.push_str(&format!("\nADDED ({})\n", c.added.len()));
        for e in &c.added {
            text.push_str(&format!(
                "- {} {}\n",
                label(&e.dataset, e.title.as_ref()),
                e.dsv
            ));
        }
    }
    if !c.changed.is_empty() {
        text.push_str(&format!("\nCHANGED ({})\n", c.changed.len()));
        for e in &c.changed {
            text.push_str(&format!(
                "- {} {} → {}{}\n",
                label(&e.dataset, e.title.as_ref()),
                e.from_dsv,
                e.to_dsv,
                e.summary
                    .as_deref()
                    .map(|s| format!(": {s}"))
                    .unwrap_or_default()
            ));
        }
    }
    if !c.removed.is_empty() {
        text.push_str(&format!("\nREMOVED ({})\n", c.removed.len()));
        for e in &c.removed {
            text.push_str(&format!(
                "- {} {}\n",
                label(&e.dataset, e.title.as_ref()),
                e.dsv
            ));
        }
    }
    text.push_str(&format!(
        "\n{} dataset(s) unchanged. Dataset versions are immutable: a changed dataset has a new dsv.\n",
        c.unchanged
    ));
    let first = c
        .changed
        .first()
        .map(|e| e.dataset.clone())
        .or_else(|| c.added.first().map(|e| e.dataset.clone()));
    let mut out = Out::new(
        serde_json::to_value(&c).map_err(|e| ToolError::new("internal", e.to_string()))?,
        text,
    );
    if let Some(p) = &c.previous_data_version {
        out = out.next(Next::new(
            "get_changelog",
            json!({ "data_version": p }),
            "the release before",
        ));
    }
    if let Some(id) = first {
        out = out
            .next(Next::new(
                "describe_dataset",
                json!({ "dataset_id": id }),
                "what the changed dataset holds",
            ))
            .next(Next::new(
                "get_download",
                json!({ "dataset_id": id }),
                "its bulk files",
            ));
    }
    Ok(out.next(Next::link(
        c.changelog_md.clone(),
        "the changelog as Markdown (bulk files)",
    )))
}

// ───────────────────────────── get_download ────────────────────────────────

pub fn download_schema() -> Value {
    schema(
        json!({
            "dataset_id": { "type": "string", "description": "Dataset id, e.g. dcs-census-2024-population (search_catalog finds them)" },
            "format": { "type": "string", "enum": ["parquet", "csv", "geojson"], "description": "Only the data file of this format (README, licence and datapackage.json are always listed)" }
        }),
        &["dataset_id"],
    )
}

#[derive(Deserialize)]
struct DownloadArgs {
    dataset_id: String,
    format: Option<String>,
}

/// File names that carry the data of a format.
fn format_files(format: &str) -> &'static [&'static str] {
    match format {
        "parquet" => &["data.parquet"],
        "csv" => &["data.csv.gz"],
        "geojson" => &["features.geojson.gz"],
        _ => &[],
    }
}

const DATA_FILES: [&str; 3] = ["data.parquet", "data.csv.gz", "features.geojson.gz"];

/// The release manifest from the store, when this server has it.
async fn read_manifest(ctx: &McpContext, release: &str) -> Option<Manifest> {
    let dir = ctx.store_dir.as_ref()?;
    if !lanka_export::datasets::manifest::safe_segment(release) {
        return None;
    }
    let path = dir.join("releases").join(release).join("manifest.json");
    let bytes = tokio::fs::read(&path).await.ok()?;
    match serde_json::from_slice::<Manifest>(&bytes) {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "mcp: release manifest unreadable");
            None
        }
    }
}

/// The redistribution tier from the catalogue alone (the strictest of the
/// dataset's sources' licences; the manifest also counts derived inputs).
fn catalogue_tier(cat: &Catalog, source_ids: &[String]) -> Tier {
    Tier::strictest(source_ids.iter().map(|s| {
        cat.sources
            .get(s)
            .and_then(|s| cat.licences.get(&s.licence_id))
            .map_or(Tier::Link, |l| Tier::parse(&l.redistribution))
    }))
}

fn tier_note(t: Tier) -> &'static str {
    match t {
        Tier::Bulk => "bulk: files may be redistributed, also inside aggregate downloads",
        Tier::Api => {
            "api: per-dataset files may be used and shared with the licence notice; not part of aggregate downloads"
        }
        Tier::Link => "link: the licence permits linking to the source only, so there are no files",
        Tier::Internal => "internal: not offered",
    }
}

pub async fn get_download(
    ctx: &McpContext,
    cat: &Catalog,
    args: Value,
    _caller: &Caller,
) -> Result<Out, ToolError> {
    let a: DownloadArgs = parse("get_download", args)?;
    let id = a.dataset_id.trim().to_owned();
    let format = a.format.as_deref().map(str::to_lowercase);
    if let Some(f) = &format
        && format_files(f).is_empty()
    {
        return Err(ToolError::bad(format!("format {f:?} is not offered")).item(
            ProblemItem::new("format", "one of the bulk formats")
                .suggest(f, ["parquet", "csv", "geojson"]),
        ));
    }
    let Some(d) = cat.datasets.get(&id) else {
        let known: Vec<String> = cat.dataset_order.clone();
        return Err(
            ToolError::coded(ProblemCode::UnknownDataset, format!("No dataset \"{id}\""))
                .item(
                    ProblemItem::new("dataset_id", "not a dataset of the catalogue")
                        .suggest(&id, known),
                )
                .next(search_hint(&id.replace('-', " "))),
        );
    };
    let Some(release) = cat.data_version.clone() else {
        return Err(ToolError::coded(
            ProblemCode::NotFound,
            "No release has been published yet, so there are no bulk files",
        ));
    };
    let manifest_url = format!("{DL_PREFIX}releases/{release}/manifest.json");
    let origin = ctx.public_base();
    let manifest = read_manifest(ctx, &release).await;
    let entry: Option<&DatasetEntry> = manifest
        .as_ref()
        .and_then(|m| m.datasets.iter().find(|e| e.id == id));

    let mut text;
    let data = if let Some(e) = entry {
        let files: Vec<Value> = e
            .files
            .iter()
            .filter(|f| match &format {
                Some(fm) => {
                    !DATA_FILES.contains(&f.name.as_str())
                        || format_files(fm).contains(&f.name.as_str())
                }
                None => true,
            })
            .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
            .collect();
        let note = match (&e.note, &format) {
            (Some(n), _) => Some(n.clone()),
            (None, Some(fm))
                if !e
                    .files
                    .iter()
                    .any(|f| format_files(fm).contains(&f.name.as_str())) =>
            {
                Some(format!("no {fm} file for this {} dataset", e.kind))
            }
            _ => None,
        };
        text = format!(
            "DOWNLOAD {} — {} [{}], release {}, version {}{}\n",
            e.id,
            e.title,
            e.kind,
            release,
            e.dsv,
            e.vintage
                .as_deref()
                .map(|v| format!(" (vintage {v})"))
                .unwrap_or_default()
        );
        text.push_str(&format!(
            "redistribution: {}\n",
            tier_note(e.redistribution)
        ));
        for f in &e.files {
            if !files.iter().any(|x| x["name"] == f.name.as_str()) {
                continue;
            }
            text.push_str(&format!(
                "- {}{} — {} bytes ({} MB), sha256 {}{}\n",
                origin,
                f.url,
                f.bytes,
                num(f.bytes as f64 / 1e6),
                f.sha256,
                f.compression
                    .as_deref()
                    .map(|c| format!(", {c} of {}", f.media_type))
                    .unwrap_or_else(|| format!(", {}", f.media_type))
            ));
        }
        if let Some(n) = &note {
            text.push_str(&format!("no files: {n}\n"));
        }
        if !e.attribution.is_empty() {
            text.push_str(&format!("cite: {}\n", e.attribution.join("; ")));
        }
        json!({
            "dataset": e.id, "title": e.title, "kind": e.kind, "data_version": release,
            "dsv": e.dsv, "vintage": e.vintage, "rows": e.rows,
            "redistribution": e.redistribution, "in_aggregate": e.in_aggregate,
            "licences": e.licences, "sources": e.sources, "attribution": e.attribution,
            "path": e.path, "files": files, "note": note,
            "origin": origin, "manifest": manifest_url, "from_manifest": true,
        })
    } else {
        // No manifest entry: the manifest is not on this server, or the
        // dataset is not listed in it (internal tier).
        let tier = catalogue_tier(cat, &d.source_ids);
        let dsv = d.current.as_ref().map(|c| c.dsv.clone());
        let (path, note) = match (&manifest, tier, &dsv) {
            (_, Tier::Internal, _) => (
                None,
                "the licence keeps this dataset internal: it is not offered for download"
                    .to_owned(),
            ),
            (_, Tier::Link, _) => (
                None,
                "the licence permits linking to the source only: no files; see sources".to_owned(),
            ),
            (_, _, None) => (None, "the dataset has no published version yet".to_owned()),
            (Some(_), _, Some(_)) => (
                None,
                "not in this release's manifest (export pending)".to_owned(),
            ),
            (None, _, Some(v)) => (
                Some(lanka_export::datasets::manifest::dataset_dir_url(&id, v)),
                format!(
                    "this server cannot read the release manifest, so file sizes and checksums are not listed here: the directory's files.json and {manifest_url} have them"
                ),
            ),
        };
        text = format!(
            "DOWNLOAD {} — {} [{}], release {}{}\nredistribution: {}\n",
            d.id,
            d.title,
            d.kind,
            release,
            dsv.as_deref()
                .map(|v| format!(", version {v}"))
                .unwrap_or_default(),
            tier_note(tier),
        );
        if let Some(p) = &path {
            text.push_str(&format!(
                "directory: {origin}{p} (index: {origin}{p}files.json)\n"
            ));
        }
        text.push_str(&format!("note: {note}\n"));
        let meta = cat.meta_for([d.id.as_str()], Vec::new());
        json!({
            "dataset": d.id, "title": d.title, "kind": d.kind, "data_version": release,
            "dsv": dsv, "vintage": d.current.as_ref().and_then(|c| c.vintage.clone()),
            "rows": d.current.as_ref().map(|c| c.row_count),
            "redistribution": tier, "in_aggregate": tier.in_aggregate(),
            "licences": meta.licences, "sources": meta.sources,
            "attribution": meta.sources.iter().map(|s| s.attribution.clone()).collect::<Vec<_>>(),
            "path": path, "files": [], "note": note,
            "origin": origin, "manifest": manifest_url, "from_manifest": false,
        })
    };
    let mut out = Out::new(data, text)
        .datasets([id.clone()])
        .next(Next::new(
            "describe_dataset",
            json!({ "dataset_id": id }),
            "limits, method and licence before using the files",
        ))
        .next(Next::link(
            manifest_url,
            "every dataset's files in this release, with checksums",
        ));
    if d.kind == "indicators"
        && let Some(i) = d.indicator_ids.first()
    {
        out = out.next(Next::new(
            "query_indicator",
            json!({ "indicator_id": i, "geo": ["LK"] }),
            "a quick look without downloading",
        ));
    }
    Ok(out)
}

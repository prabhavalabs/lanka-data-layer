//! `lanka docs legacy-scan`: a dry-run report of the legacy-font conversion
//! (`lanka_core::legacy_script`) over the extracted text of the Sinhala and
//! Tamil gazettes: which encodings occur, and the share of files that read as
//! their own script (the excerpt threshold) before and after conversion.
//!
//! It reads text only, writes nothing, and only for gazettes that are
//! searchable by body text (the private-data kinds are never read, 13 §1.5).

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use futures::StreamExt;
use lanka_core::legacy_script::Report;
use lanka_store::BlobStore;
use serde::Serialize;
use sqlx::PgPool;

use super::excerpts::{excerpt_unconverted, prepare, script_share};
use super::textmirror;

#[derive(Debug, Clone)]
pub struct Options {
    /// `si`, `ta` or both.
    pub lang: Option<String>,
    pub limit: Option<usize>,
    pub concurrency: usize,
    /// Sample sentences to keep per language.
    pub samples: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct EncodingStat {
    pub files: usize,
    pub readable_before: usize,
    pub readable_after: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct WordCounts {
    pub fm_abhaya: u64,
    pub bamini: u64,
    pub english: u64,
    pub unicode: u64,
    pub unicode_repaired: u64,
    pub unknown_glyphs: u64,
}

#[derive(Debug, Serialize)]
pub struct Sample {
    pub doc_id: String,
    pub year: i32,
    pub encoding: String,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Default, Serialize)]
pub struct LangStat {
    pub files: usize,
    /// Files whose excerpt passes the script threshold (20% of the letters).
    pub readable_before: usize,
    pub readable_after: usize,
    pub by_encoding: BTreeMap<String, EncodingStat>,
    pub by_year: BTreeMap<i32, EncodingStat>,
    pub words: WordCounts,
    /// The most frequent glyph codes the converter did not know.
    pub unknown_glyphs: Vec<(String, u64)>,
    pub samples: Vec<Sample>,
}

#[derive(Debug, Default, Serialize)]
pub struct ScanReport {
    pub collection: String,
    pub languages: BTreeMap<String, LangStat>,
    pub failed: usize,
    pub errors: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct Row {
    doc_id: String,
    lang: String,
    text_sha256: String,
    year: i32,
}

struct FileScan {
    row: Row,
    encoding: &'static str,
    before: bool,
    after: bool,
    report: Report,
    sample: Option<(String, String)>,
}

/// The first line that makes a readable sentence: long enough, in the script,
/// with its raw (legacy) twin.
fn sample_of(raw: &str, converted: &str, lang: &str) -> Option<(String, String)> {
    raw.lines()
        .zip(converted.lines())
        .skip(8)
        .find(|(_, c)| {
            let n = c.chars().count();
            (70..=240).contains(&n)
                && c.split_whitespace().count() >= 8
                && script_share(c, lang) >= 0.95
        })
        .map(|(r, c)| (r.trim().to_owned(), c.trim().to_owned()))
}

async fn scan_file(pool: &PgPool, store: &dyn BlobStore, row: Row) -> Result<FileScan> {
    let bytes = textmirror::text_bytes(pool, store, &row.text_sha256)
        .await
        .with_context(|| format!("{} {}: text {}", row.doc_id, row.lang, row.text_sha256))?;
    let text = String::from_utf8_lossy(&bytes);
    let before = excerpt_unconverted(&text, &row.lang).is_some();
    let p = prepare(&text, &row.lang);
    let encoding = p.report.label();
    let sample = if p.report.converted() && p.excerpt.is_some() {
        p.converted
            .as_deref()
            .and_then(|c| sample_of(&text, c, &row.lang))
    } else {
        None
    };
    Ok(FileScan {
        encoding,
        before,
        after: p.excerpt.is_some(),
        report: p.report,
        sample,
        row,
    })
}

/// Scans the Sinhala and Tamil files of the gazettes searchable by body text.
pub async fn run(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    opts: &Options,
) -> Result<ScanReport> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT f.doc_id, f.lang, f.text_sha256, extract(year FROM d.issued_on)::int AS year
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND f.text_sha256 IS NOT NULL
            AND f.lang = ANY($2)
            AND d.kind IS NOT NULL AND d.body_searchable
          ORDER BY CASE WHEN $3::bigint < 9223372036854775807 THEN md5(f.doc_id || f.lang) END,
                   d.issued_on, f.doc_id, f.lang
          LIMIT $3",
    )
    .bind(collection)
    .bind(match opts.lang.as_deref() {
        Some(l) => vec![l.to_owned()],
        None => vec!["si".to_owned(), "ta".to_owned()],
    })
    .bind(
        opts.limit
            .map_or(i64::MAX, |n| i64::try_from(n).unwrap_or(i64::MAX)),
    )
    .fetch_all(pool)
    .await?;
    let mut rep = ScanReport {
        collection: collection.to_owned(),
        ..ScanReport::default()
    };
    let mut unknown: BTreeMap<String, BTreeMap<char, u64>> = BTreeMap::new();
    let mut candidates: BTreeMap<String, Vec<Sample>> = BTreeMap::new();
    let total = rows.len();
    let mut stream = futures::stream::iter(rows)
        .map(|r| async move { scan_file(pool, store, r).await })
        .buffer_unordered(opts.concurrency.max(1));
    let mut done = 0usize;
    while let Some(r) = stream.next().await {
        done += 1;
        if done.is_multiple_of(2000) {
            tracing::info!(done, total, "docs legacy-scan");
        }
        let f = match r {
            Ok(f) => f,
            Err(e) => {
                rep.failed += 1;
                if rep.errors.len() < 20 {
                    rep.errors.push(format!("{e:#}"));
                }
                continue;
            }
        };
        let lang = rep.languages.entry(f.row.lang.clone()).or_default();
        lang.files += 1;
        lang.readable_before += usize::from(f.before);
        lang.readable_after += usize::from(f.after);
        for e in [
            lang.by_encoding.entry(f.encoding.to_owned()).or_default(),
            lang.by_year.entry(f.row.year).or_default(),
        ] {
            e.files += 1;
            e.readable_before += usize::from(f.before);
            e.readable_after += usize::from(f.after);
        }
        lang.words.fm_abhaya += f.report.fm_words;
        lang.words.bamini += f.report.bamini_words;
        lang.words.english += f.report.english_words;
        lang.words.unicode += f.report.unicode_words;
        lang.words.unicode_repaired += f.report.repaired_words;
        lang.words.unknown_glyphs += f.report.unknown.total();
        let u = unknown.entry(f.row.lang.clone()).or_default();
        for (c, n) in &f.report.unknown.0 {
            *u.entry(*c).or_default() += n;
        }
        if let Some((before, after)) = f.sample {
            candidates
                .entry(f.row.lang.clone())
                .or_default()
                .push(Sample {
                    doc_id: f.row.doc_id,
                    year: f.row.year,
                    encoding: f.encoding.to_owned(),
                    before,
                    after,
                });
        }
    }
    drop(stream);
    for (lang, st) in &mut rep.languages {
        let mut u: Vec<(String, u64)> = unknown
            .remove(lang)
            .unwrap_or_default()
            .into_iter()
            .map(|(c, n)| (format!("{c:?} U+{:04X}", c as u32), n))
            .collect();
        u.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        u.truncate(25);
        st.unknown_glyphs = u;
        // samples spread over the years: sorted by year, evenly spaced
        let mut c = candidates.remove(lang).unwrap_or_default();
        c.sort_by(|a, b| (a.year, &a.doc_id).cmp(&(b.year, &b.doc_id)));
        let want = opts.samples.min(c.len());
        if want > 0 {
            let step = c.len() as f64 / want as f64;
            let picks: Vec<usize> = (0..want).map(|i| (i as f64 * step) as usize).collect();
            st.samples = c
                .into_iter()
                .enumerate()
                .filter(|(i, _)| picks.contains(i))
                .map(|(_, s)| s)
                .collect();
        }
    }
    Ok(rep)
}

//! Search excerpts and gazette kinds (13 §1.5).
//!
//! Search must never read the text blobs at request time (they are moving to
//! GitHub, ADR 0029), so the first ~1,500 cleaned characters of every file are
//! kept in `docs.files.search_excerpt`, and every gazette gets a `kind`
//! (`docs.documents.kind`) derived from its title by the reviewed rules of
//! `registry/docs/kinds.yaml`.
//!
//! The kinds that carry private personal data (land acquisition, land title
//! settlement, designation lists, and most sections of the weekly gazette)
//! are never searchable by body text: their documents get
//! `body_searchable = false` and no excerpt, and a body safety net moves an
//! extraordinary gazette with a vague title into such a kind when its first
//! characters say so. Acts, bills and the sections of the weekly gazette have
//! the kind their listing fixed (13 §1.6): it is read back, never derived from
//! the title, and the safety net does not apply to them (the text of an Act
//! may well say "Land Acquisition"). Everything is idempotent: a file is done
//! when `excerpt_sha256 = text_sha256`, a document when `kind IS NOT NULL`.
//! `--all` recomputes everything (after the rules changed).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use futures::StreamExt;
use lanka_core::docs_search::KINDS;
use lanka_core::legacy_script;
use lanka_store::BlobStore;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::gazette_places::{self, PlaceIndex};
use super::textmirror;

/// Characters kept per file.
pub const EXCERPT_CHARS: usize = 1500;
/// Characters of the text that are cleaned (a margin over [`EXCERPT_CHARS`]
/// for the boilerplate in front of the notice).
const HEAD_CHARS: usize = 6000;
/// Share of script letters (Sinhala or Tamil) below which a file's text is
/// taken to be in a legacy font encoding (readable only as ASCII noise).
const MIN_SCRIPT_SHARE: f64 = 0.2;

// ── the rules ──────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RulesFile {
    version: u32,
    kinds: Vec<KindSpec>,
}

#[derive(Deserialize)]
struct KindSpec {
    key: String,
    label: String,
    body_searchable: bool,
    /// The kind is fixed by the collection's listing (acts, bills, the sections
    /// of the weekly gazette): it never matches a title and has no patterns.
    #[serde(default)]
    from_listing: bool,
    #[serde(default)]
    title: Vec<String>,
    #[serde(default)]
    body: Vec<String>,
}

/// One compiled kind.
#[derive(Debug)]
pub struct Kind {
    pub key: String,
    pub label: String,
    pub body_searchable: bool,
    /// Fixed by the collection's listing, never derived from a title.
    pub from_listing: bool,
    title: Vec<Regex>,
    body: Vec<Regex>,
}

/// The compiled `registry/docs/kinds.yaml`.
#[derive(Debug)]
pub struct KindRules {
    kinds: Vec<Kind>,
}

fn compile(p: &str) -> Result<Regex> {
    RegexBuilder::new(p)
        .case_insensitive(true)
        .build()
        .with_context(|| format!("pattern {p:?}"))
}

impl KindRules {
    /// Reads `<registry>/docs/kinds.yaml`.
    pub fn load(registry: &Path) -> Result<Self> {
        let path = registry.join("docs").join("kinds.yaml");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Self::from_yaml(&text).with_context(|| path.display().to_string())
    }

    pub fn from_yaml(text: &str) -> Result<Self> {
        let f: RulesFile = lanka_core::yaml::from_str(text).context("parsing the kinds rules")?;
        ensure!(f.version == 1, "kinds.yaml: unknown version {}", f.version);
        let mut kinds = Vec::new();
        for k in f.kinds {
            ensure!(
                KINDS.contains(&k.key.as_str()),
                "kinds.yaml: {:?} is not a known kind ({})",
                k.key,
                KINDS.join(", ")
            );
            ensure!(
                k.from_listing || k.body_searchable || !k.title.is_empty() || !k.body.is_empty(),
                "kinds.yaml: {:?} has no pattern",
                k.key
            );
            ensure!(
                !k.from_listing || (k.title.is_empty() && k.body.is_empty()),
                "kinds.yaml: {:?} is fixed by the listing and takes no pattern",
                k.key
            );
            kinds.push(Kind {
                from_listing: k.from_listing,
                title: k.title.iter().map(|p| compile(p)).collect::<Result<_>>()?,
                body: k.body.iter().map(|p| compile(p)).collect::<Result<_>>()?,
                key: k.key,
                label: k.label,
                body_searchable: k.body_searchable,
            });
        }
        ensure!(
            kinds.last().is_some_and(|k| k.key == "other"),
            "kinds.yaml: the last kind must be `other` (the fallback)"
        );
        for key in KINDS {
            ensure!(
                kinds.iter().any(|k| k.key == *key),
                "kinds.yaml: kind {key:?} is missing"
            );
        }
        // the privacy rule is not a rule file's to relax: these kinds are title-only
        for k in &kinds {
            ensure!(
                k.body_searchable || !lanka_core::docs_search::is_body_searchable(&k.key),
                "kinds.yaml: {:?} must not be marked title-only",
                k.key
            );
            ensure!(
                k.body_searchable == lanka_core::docs_search::is_body_searchable(&k.key),
                "kinds.yaml: {:?} must have body_searchable = {}",
                k.key,
                lanka_core::docs_search::is_body_searchable(&k.key)
            );
        }
        Ok(Self { kinds })
    }

    /// The kind of a title: the first kind with a matching pattern, else `other`.
    #[must_use]
    pub fn classify(&self, title: &str) -> &Kind {
        let t = collapse(title);
        self.kinds
            .iter()
            .filter(|k| !k.from_listing)
            .find(|k| k.title.iter().any(|r| r.is_match(&t)))
            .unwrap_or_else(|| self.kinds.last().expect("checked: `other` exists"))
    }

    /// A title-only kind whose body patterns match `excerpt`: the safety net
    /// for a gazette whose title says too little. Never moves out of a kind.
    #[must_use]
    pub fn promote(&self, excerpt: &str) -> Option<&Kind> {
        self.kinds
            .iter()
            .filter(|k| !k.body_searchable && !k.from_listing)
            .find(|k| k.body.iter().any(|r| r.is_match(excerpt)))
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Kind> {
        self.kinds.iter().find(|k| k.key == key)
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ── cleaning ───────────────────────────────────────────────────────────────

/// Text up to the notice proper: the boilerplate of an extraordinary gazette
/// ends at `(Published by Authority)`.
fn after_boilerplate(head: &str) -> &str {
    const MARK: &str = "(Published by Authority)";
    match head.find(MARK) {
        Some(i) => &head[i + MARK.len()..],
        None => head,
    }
}

/// Whitespace collapsed, control characters, replacement characters and soft
/// hyphens dropped, at most `max` characters.
#[must_use]
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(max.min(text.len()) + 4);
    let mut n = 0usize;
    let mut space = true;
    for c in text.chars() {
        if c.is_whitespace() || c.is_control() {
            if !space {
                out.push(' ');
                space = true;
                n += 1;
            }
        } else if matches!(c, '\u{fffd}' | '\u{00ad}' | '\u{feff}') {
            continue;
        } else {
            out.push(c);
            space = false;
            n += 1;
        }
        if n >= max {
            break;
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// Share of the letters of `s` that are in the script of `lang` (`si`, `ta`);
/// 1 for `en`. A Sinhala or Tamil PDF in a legacy font encoding reads as ASCII
/// noise: share near 0.
#[must_use]
pub fn script_share(s: &str, lang: &str) -> f64 {
    let range = match lang {
        "si" => 0x0D80..=0x0DFF,
        "ta" => 0x0B80..=0x0BFF,
        _ => return 1.0,
    };
    let (mut script, mut other) = (0usize, 0usize);
    for c in s.chars() {
        if range.contains(&(c as u32)) {
            script += 1;
        } else if c.is_alphabetic() {
            other += 1;
        }
    }
    if script + other == 0 {
        return 0.0;
    }
    script as f64 / (script + other) as f64
}

/// The excerpt of already-Unicode (or English) text, or `None` when there is
/// nothing readable to show (empty text, or a Sinhala/Tamil file whose text is
/// not in its script).
fn excerpt_plain(text: &str, lang: &str) -> Option<String> {
    let head: String = text.chars().take(HEAD_CHARS * 4).collect();
    let body = clean(after_boilerplate(&head), HEAD_CHARS);
    let ex = body.chars().take(EXCERPT_CHARS).collect::<String>();
    let ex = ex.trim().to_owned();
    if ex.chars().count() < 8 {
        return None;
    }
    (script_share(&ex, lang) >= MIN_SCRIPT_SHARE).then_some(ex)
}

/// The excerpt of a file's text as the text stands (no conversion): what the
/// archive had before the legacy fonts were converted. Used by the report.
#[must_use]
pub fn excerpt_unconverted(text: &str, lang: &str) -> Option<String> {
    excerpt_plain(text, lang)
}

/// The excerpt of a file's text, or `None` when there is nothing readable to
/// show. A Sinhala or Tamil text in a legacy font is converted to Unicode
/// first (`lanka_core::legacy_script`).
#[must_use]
pub fn excerpt_of(text: &str, lang: &str) -> Option<String> {
    if legacy_script::applies_to(lang) {
        let head: String = text.chars().take(HEAD_CHARS * 4).collect();
        excerpt_plain(&legacy_script::convert(&head, lang).text, lang)
    } else {
        excerpt_plain(text, lang)
    }
}

/// A file's text read for the excerpt and the index.
#[derive(Debug)]
pub struct Prepared {
    pub excerpt: Option<String>,
    /// The whole text in Unicode, when conversion or repair changed it.
    pub converted: Option<String>,
    pub report: legacy_script::Report,
}

/// Converts the text of a Sinhala or Tamil file (other languages pass
/// through) and derives the excerpt from the result.
#[must_use]
pub fn prepare(text: &str, lang: &str) -> Prepared {
    if !legacy_script::applies_to(lang) {
        return Prepared {
            excerpt: excerpt_plain(text, lang),
            converted: None,
            report: legacy_script::Report::default(),
        };
    }
    let c = legacy_script::convert(text, lang);
    let excerpt = excerpt_plain(&c.text, lang);
    let changed = c.text != text;
    Prepared {
        excerpt,
        converted: changed.then_some(c.text),
        report: c.report,
    }
}

// ── the run ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Options {
    /// Recompute every document and file, not only what is missing.
    pub all: bool,
    pub limit: Option<usize>,
    /// Compute and report, write nothing.
    pub dry_run: bool,
    /// Documents in flight at once.
    pub concurrency: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            all: false,
            limit: None,
            dry_run: false,
            concurrency: 6,
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub documents: usize,
    pub classified: usize,
    /// Moved into a title-only kind by the body safety net.
    pub promoted: usize,
    pub excerpts_stored: usize,
    /// Excerpts withheld on purpose (title-only kinds).
    pub excerpts_withheld: usize,
    /// Sinhala/Tamil files whose text is still not readable after the legacy
    /// fonts were converted (no excerpt).
    pub excerpts_unreadable: usize,
    /// Sinhala/Tamil files converted from a legacy font to Unicode.
    pub files_converted: usize,
    /// `docs.search` rows rewritten from the converted text.
    pub index_rewritten: usize,
    /// Converted files of a gazette with a vague title and no English text:
    /// not made searchable, because nothing can confirm it is not a
    /// private-data notice (the body safety net reads English).
    pub withheld_unverified: usize,
    pub files_without_text: usize,
    /// `docs.search` rows of title-only gazettes removed: their body text is
    /// not in the index at all.
    pub search_rows_purged: u64,
    pub failed: usize,
    pub errors: Vec<String>,
    pub kinds: BTreeMap<String, KindCount>,
}

#[derive(Debug, Default, Serialize)]
pub struct KindCount {
    pub documents: i64,
    pub body_searchable: i64,
}

#[derive(sqlx::FromRow)]
struct DocRow {
    doc_id: String,
    title: String,
    /// The kind stored by the listing (acts, bills, weekly sections).
    kind: Option<String>,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    lang: String,
    text_sha256: String,
    excerpt_sha256: Option<String>,
    search_excerpt: Option<String>,
}

struct DocOutcome {
    places: serde_json::Value,
    place_codes: Vec<String>,
    kind: String,
    body_searchable: bool,
    promoted: bool,
    /// (lang, text sha, excerpt)
    files: Vec<(String, String, Option<String>)>,
    withheld: usize,
    unreadable: usize,
    converted: usize,
    unverified: usize,
    /// (lang, whole converted text): the index rows to rewrite once the kind is stored.
    reindex: Vec<(String, String)>,
}

/// The kind a document of a collection whose listing fixes the kind has: the
/// collection's own (`act`, `bill`), else the one stored with the row, and a
/// row without one (it should not exist) is a title-only weekly section.
fn listed_kind<'a>(rules: &'a KindRules, cfg_kind: Option<&str>, stored: Option<&str>) -> &'a Kind {
    cfg_kind
        .or(stored)
        .and_then(|k| rules.get(k))
        .filter(|k| k.from_listing)
        .or_else(|| rules.get("weekly_other"))
        .expect("kinds.yaml has weekly_other (checked at load)")
}

async fn process(
    pool: &PgPool,
    store: &dyn BlobStore,
    rules: &KindRules,
    index: &PlaceIndex,
    doc: &DocRow,
    all: bool,
    listed: Option<&Option<String>>,
) -> Result<DocOutcome> {
    let base = match listed {
        Some(cfg_kind) => listed_kind(rules, cfg_kind.as_deref(), doc.kind.as_deref()),
        None => rules.classify(&doc.title),
    };
    let (places, place_codes) = gazette_places::render(&index.derive(&doc.title));
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT lang, text_sha256, excerpt_sha256, search_excerpt FROM docs.files
          WHERE doc_id = $1 AND text_sha256 IS NOT NULL ORDER BY lang",
    )
    .bind(&doc.doc_id)
    .fetch_all(pool)
    .await?;
    let mut out = DocOutcome {
        places,
        place_codes,
        kind: base.key.clone(),
        body_searchable: base.body_searchable,
        promoted: false,
        files: Vec::new(),
        withheld: 0,
        unreadable: 0,
        converted: 0,
        unverified: 0,
        reindex: Vec::new(),
    };
    if !base.body_searchable {
        // title-only kind: the text is not read, nothing is kept
        for f in &files {
            out.files
                .push((f.lang.clone(), f.text_sha256.clone(), None));
            out.withheld += 1;
        }
        return Ok(out);
    }
    let mut keep: Vec<(String, String, Option<String>)> = Vec::new();
    let mut reindex: Vec<(String, String)> = Vec::new();
    // the body safety net reads English: a vague title with no English text
    // leaves a converted Sinhala/Tamil body unchecked
    let has_english = files.iter().any(|f| f.lang == "en");
    for f in &files {
        let done = !all && f.excerpt_sha256.as_deref() == Some(f.text_sha256.as_str());
        let ex = if done {
            f.search_excerpt.clone()
        } else {
            let bytes = textmirror::text_bytes(pool, store, &f.text_sha256)
                .await
                .with_context(|| format!("{} {}: text {}", doc.doc_id, f.lang, f.text_sha256))?;
            let text = String::from_utf8_lossy(&bytes);
            let p = prepare(&text, &f.lang);
            let was_legacy = p.report.converted();
            if was_legacy && base.key == "other" && !has_english && p.excerpt.is_some() {
                out.unverified += 1;
                None
            } else {
                if p.excerpt.is_some()
                    && let Some(full) = p.converted
                {
                    out.converted += usize::from(was_legacy);
                    reindex.push((f.lang.clone(), full));
                }
                if p.excerpt.is_none()
                    && matches!(f.lang.as_str(), "si" | "ta")
                    && !text.trim().is_empty()
                {
                    out.unreadable += 1;
                }
                p.excerpt
            }
        };
        // the safety net looks at the heading of every file, the new ones and the kept ones; a
        // kind the listing fixed (an Act that is about land acquisition) is not moved
        if listed.is_none()
            && let Some(e) = &ex
            && let Some(k) = rules.promote(e)
        {
            out.kind.clone_from(&k.key);
            out.body_searchable = false;
            out.promoted = true;
        }
        keep.push((f.lang.clone(), f.text_sha256.clone(), ex));
    }
    if out.promoted {
        out.withheld = keep.len();
        out.files = keep.into_iter().map(|(l, s, _)| (l, s, None)).collect();
        out.converted = 0;
    } else {
        out.files = keep;
        out.reindex = reindex;
    }
    Ok(out)
}

async fn write(pool: &PgPool, doc_id: &str, o: &DocOutcome) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE docs.documents SET kind = $2, body_searchable = $3, places = $4, place_codes = $5
          WHERE doc_id = $1",
    )
    .bind(doc_id)
    .bind(&o.kind)
    .bind(o.body_searchable)
    .bind(&o.places)
    .bind(&o.place_codes)
    .execute(&mut *tx)
    .await?;
    for (lang, sha, ex) in &o.files {
        sqlx::query(
            "UPDATE docs.files SET search_excerpt = $4, excerpt_sha256 = $3
              WHERE doc_id = $1 AND lang = $2 AND text_sha256 = $3",
        )
        .bind(doc_id)
        .bind(lang)
        .bind(sha)
        .bind(ex.as_deref())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    // the converted text replaces the legacy-font noise in the body index; `index_text`
    // refuses a gazette of a title-only kind, and the kind is stored by now
    for (lang, text) in &o.reindex {
        super::files::index_text(pool, doc_id, lang, text).await?;
    }
    Ok(())
}

/// Removes the full-text rows of every gazette that is not body-searchable
/// (the private-data kinds and anything not classified yet): the body text of
/// those gazettes is not in the search index at all, and the query-time gate
/// is the second lock, not the only one (13 §1.5).
pub async fn purge_restricted(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query(
        "DELETE FROM docs.search s USING docs.documents d
          WHERE d.doc_id = s.doc_id AND d.kind IS NOT NULL AND NOT d.body_searchable",
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Classifies the gazettes without a kind and computes the excerpts of the
/// files that have none for their current text (`all`: every one).
pub async fn run(
    pool: &PgPool,
    store: &dyn BlobStore,
    rules: &KindRules,
    collection: &str,
    opts: &Options,
) -> Result<Report> {
    let cfg = super::harvest::load_collection(pool, collection).await?.cfg;
    // acts, bills and weekly sections: the listing fixed the kind (`Some(the collection's own kind)`)
    let listed: Option<Option<String>> = cfg.kind_from_listing().then(|| cfg.kind.clone());
    let docs: Vec<DocRow> = sqlx::query_as(
        "SELECT d.doc_id, coalesce(nullif(d.title ->> 'en', ''), d.title ->> 'si', d.title ->> 'ta', '') AS title,
                d.kind
           FROM docs.documents d
          WHERE d.collection = $1
            AND ($2 OR d.kind IS NULL OR d.place_codes IS NULL
                 OR EXISTS (SELECT 1 FROM docs.files f
                             WHERE f.doc_id = d.doc_id AND f.text_sha256 IS NOT NULL
                               AND f.excerpt_sha256 IS DISTINCT FROM f.text_sha256))
          ORDER BY d.issued_on, d.doc_id
          LIMIT $3",
    )
    .bind(collection)
    .bind(opts.all)
    .bind(opts.limit.map_or(i64::MAX, |n| i64::try_from(n).unwrap_or(i64::MAX)))
    .fetch_all(pool)
    .await?;
    let mut rep = Report {
        documents: docs.len(),
        ..Report::default()
    };
    let all = opts.all;
    let index = PlaceIndex::load(pool)
        .await
        .context("loading the admin units")?;
    let index = &index;
    let listed = &listed;
    let mut stream = futures::stream::iter(docs)
        .map(|d| async move {
            let r = process(pool, store, rules, index, &d, all, listed.as_ref()).await;
            (d, r)
        })
        .buffer_unordered(opts.concurrency.max(1));
    let mut done = 0usize;
    while let Some((d, r)) = stream.next().await {
        match r {
            Ok(o) => {
                if !opts.dry_run
                    && let Err(e) = write(pool, &d.doc_id, &o).await
                {
                    rep.failed += 1;
                    rep.errors.push(format!("{}: {e:#}", d.doc_id));
                    continue;
                }
                rep.classified += 1;
                rep.promoted += usize::from(o.promoted);
                rep.excerpts_withheld += o.withheld;
                rep.excerpts_unreadable += o.unreadable;
                rep.files_converted += o.converted;
                rep.withheld_unverified += o.unverified;
                rep.index_rewritten += if opts.dry_run { 0 } else { o.reindex.len() };
                rep.excerpts_stored += o.files.iter().filter(|f| f.2.is_some()).count();
            }
            Err(e) => {
                rep.failed += 1;
                if rep.errors.len() < 20 {
                    rep.errors.push(format!("{}: {e:#}", d.doc_id));
                }
            }
        }
        done += 1;
        if done.is_multiple_of(2000) {
            tracing::info!(done, total = rep.documents, "docs excerpts");
        }
    }
    drop(stream);
    if !opts.dry_run {
        rep.search_rows_purged = purge_restricted(pool).await?;
    }
    rep.files_without_text = usize::try_from(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
              WHERE d.collection = $1 AND f.status = 'ok' AND f.text_sha256 IS NULL",
        )
        .bind(collection)
        .fetch_one(pool)
        .await?,
    )
    .unwrap_or(0);
    let counts: Vec<(Option<String>, bool, i64)> = sqlx::query_as(
        "SELECT kind, body_searchable, count(*) FROM docs.documents
          WHERE collection = $1 GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .bind(collection)
    .fetch_all(pool)
    .await?;
    for (k, searchable, n) in counts {
        let e = rep
            .kinds
            .entry(k.unwrap_or_else(|| "unclassified".to_owned()))
            .or_default();
        e.documents += n;
        if searchable {
            e.body_searchable += n;
        }
    }
    if rep.failed > 0 && rep.classified == 0 && rep.documents > 0 {
        bail!(
            "docs excerpts: every document failed ({})",
            rep.errors.first().map_or("", String::as_str)
        );
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = include_str!("../../../../../registry/docs/kinds.yaml");

    fn rules() -> KindRules {
        KindRules::from_yaml(RULES).expect("rules")
    }

    #[test]
    fn titles_are_classified_in_priority_order() {
        let r = rules();
        for (title, want) in [
            (
                "Land Acquisition - Mirissa South, Weligama D/S Division, Matara District",
                "land_acquisition",
            ),
            (
                "Land Aquisition - Girakaduwa, Pathadumbara D/S Division, Kandy District",
                "land_acquisition",
            ),
            (
                "Ministry of Water Supply - Order to acquire the lands in Matugama",
                "land_acquisition",
            ),
            (
                "Land Title Settlement Department - Mahasenpura, Cad. Map No. 830077",
                "land_title_settlement",
            ),
            (
                "Land Title Settlement  Dept. - Kokunnawa (25/0257)",
                "land_title_settlement",
            ),
            (
                "and title settlement department - Digampathaha",
                "land_title_settlement",
            ),
            (
                "Ministry of Defence - Amendment to the Consolidated List under Regulation 4(2)(B) United Nations Regulations No. 2 of 2012",
                "designation_lists",
            ),
            (
                "Ministry of Defence - Freezing Order Made under Regulation 5",
                "designation_lists",
            ),
            (
                "Election Commission - Elected as a member Mr. A",
                "elections",
            ),
            (
                "Presidential Secretariat - Appointment of the Secretary",
                "appointments",
            ),
            (
                "Ministry of Finance - Duties & Functions assigned to the State Minister",
                "appointments",
            ),
            (
                "Department of Fiscal Policy - Order under Section 5",
                "regulations",
            ),
            (
                "Central Bank of Sri Lanka - Balance sheet as at 30.04.2010",
                "other",
            ),
            (
                "Land Tittle Settlement Dept - T.R. Batugedara, Rathnapura D/S/D (25/0446)",
                "land_title_settlement",
            ),
            (
                "Land Title Settle Dept -karagahagedara, Kurunegala District",
                "land_title_settlement",
            ),
            (
                "Land Tile Settlement Department - Amendment to the Gaz.Ex.No. 2096/78",
                "land_title_settlement",
            ),
            (
                "Land Titile Settlement Department - Mehiella",
                "land_title_settlement",
            ),
            (
                "Land Title Settleemnt Dept - AAthimale, Monaragala District",
                "land_title_settlement",
            ),
            (
                "Land Title Registration Department - Yahalegama, Anuradhapura District",
                "land_title_settlement",
            ),
            (
                "Ministry of Water Supply - Acquisiiton of land in Nikahetiya, Kandy District",
                "land_acquisition",
            ),
            (
                "Ministry of Water Supply - To be acquired for Alupotha Ground Reservoir",
                "land_acquisition",
            ),
            (
                "Ministry of Water Supply - Order to approve the accquisition of the immovable property",
                "land_acquisition",
            ),
            (
                "Urban Development Authority - Aquisition of Lands of Udahamulla",
                "land_acquisition",
            ),
            (
                "Ministry ... - Consolidated List: Regulation on UN Security Council Resolution 1267 - Cad. Map No. 520202",
                "designation_lists",
            ),
            (
                "Department of Fisheries and Aquatic Resources - Prohibited fishing area in Gampaha District",
                "other",
            ),
            (
                "National Aquaculture Development Authority - Fish Farms",
                "other",
            ),
            ("", "other"),
        ] {
            assert_eq!(rules().classify(title).key, want, "{title}");
            assert_eq!(
                r.classify(title).body_searchable,
                !matches!(
                    want,
                    "land_acquisition" | "land_title_settlement" | "designation_lists"
                ),
                "{title}"
            );
        }
    }

    #[test]
    fn the_kinds_the_listing_fixes_never_match_a_title() {
        let r = rules();
        // an Act about land is public law: its title does not make it a land notice
        for t in [
            "Land Acquisition (Amendment)",
            "Weekly Gazette of 27 November 2026 - Part III: Lands",
            "Trusts (Amendment) - Bill",
        ] {
            let k = r.classify(t);
            assert!(!k.from_listing, "{t}: {}", k.key);
        }
        for key in [
            "act",
            "bill",
            "weekly_general",
            "weekly_provincial",
            "weekly_local",
            "weekly_advertising",
            "weekly_trade_marks",
            "weekly_legal",
            "weekly_lands",
            "weekly_other",
        ] {
            let k = r.get(key).expect(key);
            assert!(k.from_listing, "{key}");
            assert_eq!(
                k.body_searchable,
                lanka_core::docs_search::is_body_searchable(key),
                "{key}"
            );
        }
        // and the body safety net does not reach them
        assert!(
            r.promote("An Act to amend the Land Acquisition Act")
                .map(|k| k.from_listing)
                != Some(true)
        );
        // a kind read back from the listing, never from the title; an unknown one is closed
        assert_eq!(listed_kind(&r, Some("act"), None).key, "act");
        assert_eq!(
            listed_kind(&r, None, Some("weekly_general")).key,
            "weekly_general"
        );
        assert_eq!(
            listed_kind(&r, None, Some("weekly_legal")).key,
            "weekly_legal"
        );
        assert_eq!(listed_kind(&r, None, None).key, "weekly_other");
        assert_eq!(listed_kind(&r, None, Some("elections")).key, "weekly_other");
        assert!(!listed_kind(&r, None, None).body_searchable);
    }

    #[test]
    fn a_listing_kind_with_patterns_is_refused() {
        let bad = RULES.replacen(
            "key: weekly_legal\n    label: 'Weekly gazette: legal notices'\n    body_searchable: false\n    from_listing: true\n",
            "key: weekly_legal\n    label: 'Weekly gazette: legal notices'\n    body_searchable: false\n    from_listing: true\n    title: ['probate']\n",
            1,
        );
        assert_ne!(bad, RULES);
        assert!(KindRules::from_yaml(&bad).is_err());
    }

    #[test]
    fn a_vague_title_is_promoted_by_the_heading() {
        let r = rules();
        assert_eq!(
            r.promote("NOTICE under the Land Acquisition Act Section 7")
                .map(|k| k.key.as_str()),
            Some("land_acquisition")
        );
        assert_eq!(
            r.promote("Order under the Foreign Exchange Act")
                .map(|k| k.key.as_str()),
            None
        );
    }

    #[test]
    fn the_rules_file_cannot_relax_the_privacy_rule() {
        for key in lanka_core::docs_search::TITLE_ONLY_KINDS {
            let from = format!("key: {key}\n");
            let at = RULES.find(&from).expect("kind") + from.len();
            let (head, tail) = RULES.split_at(at);
            let bad = format!(
                "{head}{}",
                tail.replacen("body_searchable: false", "body_searchable: true", 1)
            );
            assert_ne!(bad, RULES);
            assert!(KindRules::from_yaml(&bad).is_err(), "{key}");
        }
        let bad = RULES.to_owned();
        assert!(KindRules::from_yaml(&bad).is_ok());
        assert!(KindRules::from_yaml("version: 1\nkinds: []").is_err());
    }

    #[test]
    fn excerpts_are_cleaned_and_skip_the_boilerplate() {
        let text = "I fldgi ( ^I& fPoh\n\x0cEXTRAORDINARY wxl 2062$50\nNo. 2062/50 (Published by Authority)\nPART I\n\nProclamations   \u{00ad}& C.,\tby the President\x0cmore text";
        assert_eq!(
            excerpt_of(text, "en").as_deref(),
            Some("PART I Proclamations & C., by the President more text")
        );
        assert_eq!(clean("a \u{fffd} b\n\n c", 100), "a b c");
        let long = "word ".repeat(1000);
        assert!(excerpt_of(&long, "en").expect("excerpt").chars().count() <= EXCERPT_CHARS);
        assert_eq!(excerpt_of("  \x0c ", "en"), None);
    }

    #[test]
    fn legacy_font_text_is_converted_to_an_excerpt() {
        let legacy = "Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha w;s úfYI wxl 2062$50";
        // before the converter this was no excerpt: it read as ASCII noise
        assert_eq!(excerpt_unconverted(legacy, "si"), None);
        let ex = excerpt_of(legacy, "si").expect("converted");
        assert!(
            ex.starts_with("ශ්\u{200d}රී ලංකා ප්\u{200d}රජාතාන්ත්\u{200d}රික සමාජවාදී ජනරජයේ"),
            "{ex}"
        );
        assert!(ex.contains("2062/50"), "{ex}");
        assert!(excerpt_of("මාතර දිස්ත්‍රික්කයේ ඉඩම් අත්පත් කර ගැනීම", "si").is_some());
        assert!(excerpt_of(legacy, "en").is_some());
    }

    #[test]
    fn text_that_stays_unreadable_is_no_excerpt() {
        // glyph codes of a font the converter does not know
        let junk =
            "\u{2e6}\u{2f3}\u{f0a}\u{f12}\u{2d8}\u{f02}\u{2e0}\u{2c1}\u{1e7}\u{2eb} ".repeat(10);
        assert_eq!(excerpt_of(&junk, "si"), None);
    }

    #[test]
    fn prepare_reports_what_it_converted() {
        let p = prepare("wxl 2062$50 m%cd;dka;%sl", "si");
        assert!(p.report.converted());
        assert!(p.converted.is_some());
        let unicode = prepare("මාතර දිස්ත්‍රික්කයේ ඉඩම් අත්පත් කර ගැනීම", "si");
        assert!(!unicode.report.converted());
        assert!(unicode.converted.is_none());
        assert!(prepare("English only text here", "en").converted.is_none());
    }
}

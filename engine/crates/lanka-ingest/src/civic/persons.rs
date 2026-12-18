//! `lanka civic seed` (13 §2.3, track C3): persons, offices and tenures from
//! `registry/civic/{persons,terms-seed}.yaml`.
//!
//! The registry is read and checked without a database ([`Registry`]). The
//! seed then reads each gazette named as evidence from the archive and
//! refuses to call a term validated unless the quoted words are on the quoted
//! page. It stores the tenures, derives `civic.eras`, and links
//! `civic.instruments.head_of_state` to a `person_key` by the names and
//! aliases of `persons.yaml` (a name that matches nobody stays unlinked).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use lanka_core::civic_offices::{self, PRESIDENT, PRIME_MINISTER, Span};
use lanka_store::BlobStore;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::discover::read_text;
use super::validate::Check;

const BASES: [&str; 5] = [
    "elected",
    "appointed",
    "acting",
    "elected_by_parliament",
    "succession",
];
const ENDS: [&str; 8] = [
    "term_end",
    "resigned",
    "removed",
    "dissolved",
    "died",
    "replaced",
    "restructured",
    "annulled",
];

/// From this date a term must carry gazette evidence (the archive starts in 2010).
const GAZETTE_FROM: &str = "2010-01-01";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonDef {
    pub person_key: String,
    pub name: String,
    pub short_name: String,
    pub wikidata: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
}

/// Evidence of a term: the word `seed`, or a gazette page and the words on it.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Ev {
    Doc {
        doc: String,
        page: i32,
        quote: String,
    },
    Seed(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub office: String,
    pub person: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub basis: String,
    pub ended_by: Option<String>,
    pub party: Option<String>,
    pub election: Option<String>,
    pub evidence: Ev,
    pub end_evidence: Option<Ev>,
    #[serde(default)]
    pub see_also: Vec<String>,
    pub evidence_url: Option<String>,
    #[serde(default)]
    pub contested: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct TermsFile {
    terms: Vec<Term>,
}

/// A curator's pin: a Commons file or an official Parliament photo, and
/// optionally the square to keep.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortraitDef {
    pub person_key: String,
    pub commons_file: Option<String>,
    /// The member id of the official photo on parliament.lk
    /// (`/uploads/images/members/profile_images/thumbs/{id}.jpg`). All rights
    /// reserved: stored as `official_all_rights_reserved`, shown only while
    /// `official_portraits` is `shown`.
    pub parliament_member_id: Option<u32>,
    pub crop: Option<[u32; 4]>,
    pub skip: Option<String>,
    pub note: Option<String>,
}

/// The one switch for every official (all rights reserved) portrait.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficialPortraits {
    /// Served on the site and in the API.
    Shown,
    /// Hidden everywhere (initials instead); the stored photos are kept.
    #[default]
    Withdrawn,
}

impl OfficialPortraits {
    #[must_use]
    pub fn shown(self) -> bool {
        self == Self::Shown
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PortraitsFile {
    /// Missing = `withdrawn`: an official photo is never shown by default.
    #[serde(default)]
    official_portraits: OfficialPortraits,
    portraits: Vec<PortraitDef>,
}

#[derive(Debug, Clone)]
pub struct Registry {
    pub persons: Vec<PersonDef>,
    pub terms: Vec<Term>,
    pub portraits: Vec<PortraitDef>,
    /// `official_portraits` of `portraits.yaml`.
    pub official_portraits: OfficialPortraits,
    /// Keys of the people approved in `person-suggestions.yaml`: they become
    /// persons when appointments are matched, so a portrait may name them too.
    pub approved_keys: BTreeSet<String>,
}

/// The part of a `person-suggestions.yaml` entry the registry check needs.
#[derive(Debug, Clone, Deserialize)]
struct SuggestionKey {
    key: String,
    decision: String,
}

/// A name as compared: lower case, punctuation as spaces, honorifics dropped.
#[must_use]
pub fn norm_name(s: &str) -> String {
    let lower: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    lower
        .split_whitespace()
        .filter(|w| {
            !matches!(
                *w,
                "hon" | "dr" | "mr" | "mrs" | "ms" | "his" | "excellency"
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Registry {
    /// Reads `<registry>/civic/{persons,terms-seed,portraits}.yaml` and the
    /// approved keys of `person-suggestions.yaml`, and checks them.
    pub fn load(registry: &Path) -> Result<Self> {
        let dir = registry.join("civic");
        let read = |f: &str| -> Result<String> {
            let p = dir.join(f);
            std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))
        };
        let persons: Vec<PersonDef> =
            lanka_core::yaml::from_str(&read("persons.yaml")?).context("persons.yaml")?;
        let terms: TermsFile =
            lanka_core::yaml::from_str(&read("terms-seed.yaml")?).context("terms-seed.yaml")?;
        let portraits: PortraitsFile =
            lanka_core::yaml::from_str(&read("portraits.yaml")?).context("portraits.yaml")?;
        let approved_keys = if dir.join("person-suggestions.yaml").exists() {
            let v: Vec<SuggestionKey> =
                lanka_core::yaml::from_str(&read("person-suggestions.yaml")?)
                    .context("person-suggestions.yaml")?;
            v.into_iter()
                .filter(|s| s.decision == "approve")
                .map(|s| s.key)
                .collect()
        } else {
            BTreeSet::new()
        };
        let r = Self {
            persons,
            terms: terms.terms,
            portraits: portraits.portraits,
            official_portraits: portraits.official_portraits,
            approved_keys,
        };
        let problems = r.problems();
        if !problems.is_empty() {
            bail!(
                "the civic registry has problems:\n  {}",
                problems.join("\n  ")
            );
        }
        Ok(r)
    }

    /// Everything wrong with the registry files, without a database.
    #[must_use]
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut keys = BTreeSet::new();
        let mut names: HashMap<String, &str> = HashMap::new();
        for p in &self.persons {
            if !keys.insert(p.person_key.as_str()) {
                out.push(format!("person {} is listed twice", p.person_key));
            }
            if p.person_key.is_empty()
                || !p
                    .person_key
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                out.push(format!("person_key {:?} is not a slug", p.person_key));
            }
            for n in std::iter::once(&p.name).chain(&p.aliases) {
                let k = norm_name(n);
                if let Some(other) = names.insert(k, p.person_key.as_str())
                    && other != p.person_key
                {
                    out.push(format!(
                        "the name {n:?} belongs to both {other} and {}",
                        p.person_key
                    ));
                }
            }
        }
        let mut by_office: BTreeMap<&str, Vec<&Term>> = BTreeMap::new();
        for t in &self.terms {
            let at = format!("{} {} from {}", t.office, t.person, t.from);
            if t.office != PRESIDENT && t.office != PRIME_MINISTER {
                out.push(format!("{at}: unknown office"));
            }
            if !keys.contains(t.person.as_str()) {
                out.push(format!("{at}: unknown person"));
            }
            if !BASES.contains(&t.basis.as_str()) {
                out.push(format!("{at}: unknown basis {}", t.basis));
            }
            match (&t.to, &t.ended_by) {
                (Some(to), Some(e)) => {
                    if *to <= t.from {
                        out.push(format!("{at}: ends before it starts"));
                    }
                    if !ENDS.contains(&e.as_str()) {
                        out.push(format!("{at}: unknown ended_by {e}"));
                    }
                }
                (None, None) => {}
                (Some(_), None) => out.push(format!("{at}: has an end date but no ended_by")),
                (None, Some(_)) => out.push(format!("{at}: has ended_by but no end date")),
            }
            for ev in std::iter::once(&t.evidence).chain(t.end_evidence.as_ref()) {
                match ev {
                    Ev::Seed(s) if s != "seed" => {
                        out.push(format!(
                            "{at}: evidence {s:?} is neither `seed` nor a gazette"
                        ));
                    }
                    Ev::Doc { quote, page, .. } if quote.trim().is_empty() || *page < 1 => {
                        out.push(format!("{at}: evidence needs a page and a quote"));
                    }
                    _ => {}
                }
            }
            if t.evidence_url
                .as_deref()
                .is_some_and(|u| !u.starts_with("https://"))
            {
                out.push(format!("{at}: evidence_url must be https"));
            }
            by_office.entry(t.office.as_str()).or_default().push(t);
        }
        for (office, mut v) in by_office {
            v.sort_by_key(|t| t.from);
            for w in v.windows(2) {
                match w[0].to {
                    Some(to) if to <= w[1].from => {}
                    _ => out.push(format!(
                        "{office}: {} from {} overlaps {} from {}",
                        w[0].person, w[0].from, w[1].person, w[1].from
                    )),
                }
            }
        }
        let mut pinned = BTreeSet::new();
        let mut members: HashMap<u32, &str> = HashMap::new();
        for p in &self.portraits {
            if !keys.contains(p.person_key.as_str()) && !self.approved_keys.contains(&p.person_key)
            {
                out.push(format!("portraits: unknown person {}", p.person_key));
            }
            if !pinned.insert(p.person_key.as_str()) {
                out.push(format!("portraits: {} is listed twice", p.person_key));
            }
            let sources = [
                p.commons_file.is_some(),
                p.parliament_member_id.is_some(),
                p.skip.is_some(),
            ];
            if sources.iter().filter(|s| **s).count() != 1 {
                out.push(format!(
                    "portraits: {} needs exactly one of commons_file, parliament_member_id and skip",
                    p.person_key
                ));
            }
            if let Some(id) = p.parliament_member_id {
                if id == 0 {
                    out.push(format!(
                        "portraits: {} parliament_member_id must be positive",
                        p.person_key
                    ));
                }
                if let Some(other) = members.insert(id, p.person_key.as_str()) {
                    out.push(format!(
                        "portraits: parliament member {id} is pinned to both {other} and {}",
                        p.person_key
                    ));
                }
            }
            if let Some([_, _, w, h]) = p.crop
                && (w != h || w == 0)
            {
                out.push(format!("portraits: {} crop must be a square", p.person_key));
            }
        }
        out
    }
}

/// The text of page `page` (1-based) of a gazette's English file, if archived.
async fn page_text(
    pool: &PgPool,
    store: &dyn BlobStore,
    cache: &mut HashMap<String, Option<String>>,
    doc: &str,
) -> Result<Option<String>> {
    if let Some(t) = cache.get(doc) {
        return Ok(t.clone());
    }
    let sha: Option<Option<String>> = sqlx::query_scalar(
        "SELECT f.text_sha256 FROM docs.files f
         WHERE f.doc_id = $1 AND f.lang = 'en' AND f.status = 'ok'",
    )
    .bind(doc)
    .fetch_optional(pool)
    .await?;
    let text = match sha.flatten() {
        Some(s) => Some(read_text(pool, store, &s).await?),
        None => None,
    };
    cache.insert(doc.to_owned(), text.clone());
    Ok(text)
}

/// Lower case, whitespace collapsed: how a quote is looked up on a page.
fn squash(s: &str) -> String {
    s.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// What reading one piece of evidence found.
#[derive(Debug, Clone)]
struct Verified {
    /// The gazette to store (null when the archive does not hold it).
    doc: Option<String>,
    page: Option<i32>,
    quote: Option<String>,
    check: Check,
}

async fn verify(
    pool: &PgPool,
    store: &dyn BlobStore,
    cache: &mut HashMap<String, Option<String>>,
    which: &str,
    ev: &Ev,
) -> Result<Option<Verified>> {
    let Ev::Doc { doc, page, quote } = ev else {
        return Ok(None);
    };
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM docs.documents WHERE doc_id = $1)")
            .bind(doc)
            .fetch_one(pool)
            .await?;
    let check_name = format!("{which}_quote_found");
    if !exists {
        return Ok(Some(Verified {
            doc: None,
            page: None,
            quote: None,
            check: Check {
                check: check_name,
                ok: false,
                detail: format!("{doc} is not in the archive"),
            },
        }));
    }
    let (ok, detail) = match page_text(pool, store, cache, doc).await? {
        None => (false, format!("{doc}: no archived English text to read")),
        Some(t) => match t.split('\u{c}').nth(usize::try_from(page - 1).unwrap_or(0)) {
            None => (false, format!("{doc} has no page {page}")),
            Some(p) if squash(p).contains(&squash(quote)) => (true, format!("{doc} page {page}")),
            Some(_) => (false, format!("the words are not on {doc} page {page}")),
        },
    };
    Ok(Some(Verified {
        doc: Some(doc.clone()),
        page: Some(*page),
        quote: Some(quote.clone()),
        check: Check {
            check: check_name,
            ok,
            detail,
        },
    }))
}

/// What `seed` did.
#[derive(Debug, Default, Serialize)]
pub struct SeedReport {
    pub persons: usize,
    pub tenures: usize,
    pub validated: usize,
    pub needs_review: usize,
    /// Terms whose gazette quote was found on its page.
    pub evidence_found: usize,
    /// Failed checks, `office person from: check: detail`.
    pub failed: Vec<String>,
    pub eras: usize,
    pub instruments_linked: usize,
    /// Instruments with no head of state printed, or a name that matches nobody.
    pub instruments_unlinked: usize,
    pub unmatched_names: Vec<String>,
    /// Instruments whose linked person was not president on their date.
    pub head_mismatches: Vec<String>,
}

/// Loads the registry into the database (idempotent; replaces the seed and
/// gazette tenures of the two offices in one transaction).
pub async fn seed(pool: &PgPool, store: &dyn BlobStore, reg: &Registry) -> Result<SeedReport> {
    let mut report = SeedReport {
        persons: reg.persons.len(),
        ..SeedReport::default()
    };
    let gazette_from: NaiveDate = GAZETTE_FROM.parse()?;
    let mut cache = HashMap::new();
    let mut rows = Vec::new();
    for t in &reg.terms {
        let label = format!("{} {} {}", t.office, t.person, t.from);
        let mut checks: Vec<Check> = Vec::new();
        let start = verify(pool, store, &mut cache, "start", &t.evidence).await?;
        let end = match &t.end_evidence {
            Some(e) => verify(pool, store, &mut cache, "end", e).await?,
            None => None,
        };
        for v in start.iter().chain(end.iter()) {
            if v.check.ok {
                report.evidence_found += 1;
            }
            checks.push(v.check.clone());
        }
        let mut see_also = Vec::new();
        for d in &t.see_also {
            let ok: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM docs.documents WHERE doc_id = $1)",
            )
            .bind(d)
            .fetch_one(pool)
            .await?;
            checks.push(Check {
                check: "see_also_archived".to_owned(),
                ok,
                detail: d.clone(),
            });
            if ok {
                see_also.push(d.clone());
            }
        }
        let gazette_start = start.as_ref().is_some_and(|v| v.check.ok);
        if t.from >= gazette_from && !gazette_start {
            checks.push(Check {
                check: "gazette_required".to_owned(),
                ok: false,
                detail: "a term from 2010 on needs a gazette that prints it".to_owned(),
            });
        }
        if !gazette_start {
            checks.push(Check {
                check: "verified_against_gazette".to_owned(),
                ok: false,
                detail: "not yet verified against a gazette".to_owned(),
            });
        }
        let all_ok = checks.iter().all(|c| c.ok);
        let (source, status) = if gazette_start && all_ok {
            ("gazette", "validated")
        } else if gazette_start {
            ("gazette", "needs_review")
        } else {
            ("seed", "needs_review")
        };
        for c in checks
            .iter()
            .filter(|c| !c.ok && c.check != "verified_against_gazette")
        {
            report
                .failed
                .push(format!("{label}: {}: {}", c.check, c.detail));
        }
        if status == "validated" {
            report.validated += 1;
        } else {
            report.needs_review += 1;
        }
        rows.push((t, start, end, see_also, source, status, checks));
    }
    report.tenures = rows.len();

    let mut tx = pool.begin().await?;
    for p in &reg.persons {
        sqlx::query(
            "INSERT INTO civic.persons (person_key, name, short_name, aliases, wikidata_qid)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (person_key) DO UPDATE
               SET name = EXCLUDED.name, short_name = EXCLUDED.short_name,
                   aliases = EXCLUDED.aliases, wikidata_qid = EXCLUDED.wikidata_qid",
        )
        .bind(&p.person_key)
        .bind(&p.name)
        .bind(&p.short_name)
        .bind(&p.aliases)
        .bind(&p.wikidata)
        .execute(&mut *tx)
        .await?;
    }
    for (key, kind, title, rank) in [
        (PRESIDENT, "head_of_state", "President", 1),
        (PRIME_MINISTER, "head_of_government", "Prime Minister", 2),
    ] {
        sqlx::query(
            "INSERT INTO civic.offices (office_key, kind, title, rank) VALUES ($1, $2, $3, $4)
             ON CONFLICT (office_key) DO UPDATE SET kind = EXCLUDED.kind, title = EXCLUDED.title, rank = EXCLUDED.rank",
        )
        .bind(key)
        .bind(kind)
        .bind(title)
        .bind(rank)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "DELETE FROM civic.tenures WHERE office_key IN ($1, $2) AND source IN ('seed', 'gazette')",
    )
    .bind(PRESIDENT)
    .bind(PRIME_MINISTER)
    .execute(&mut *tx)
    .await?;
    for (t, start, end, see_also, source, status, checks) in &rows {
        sqlx::query(
            "INSERT INTO civic.tenures
               (office_key, person_key, valid_from, valid_to, basis, ended_by, party, election,
                evidence_doc, evidence_page, evidence_quote,
                end_evidence_doc, end_evidence_page, end_evidence_quote,
                see_also, evidence_url, contested, note, source, status, checks)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)",
        )
        .bind(&t.office)
        .bind(&t.person)
        .bind(t.from)
        .bind(t.to)
        .bind(&t.basis)
        .bind(&t.ended_by)
        .bind(&t.party)
        .bind(&t.election)
        .bind(start.as_ref().and_then(|v| v.doc.clone()))
        .bind(start.as_ref().and_then(|v| v.page))
        .bind(start.as_ref().and_then(|v| v.quote.clone()))
        .bind(end.as_ref().and_then(|v| v.doc.clone()))
        .bind(end.as_ref().and_then(|v| v.page))
        .bind(end.as_ref().and_then(|v| v.quote.clone()))
        .bind(see_also)
        .bind(&t.evidence_url)
        .bind(t.contested)
        .bind(&t.note)
        .bind(source)
        .bind(status)
        .bind(sqlx::types::Json(checks))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    link_heads_of_state(pool, reg, &mut report).await?;
    report.eras = derive_eras(pool).await?;
    Ok(report)
}

/// Sets `civic.instruments.head_of_state_key` from the printed name.
async fn link_heads_of_state(pool: &PgPool, reg: &Registry, report: &mut SeedReport) -> Result<()> {
    let mut by_name: HashMap<String, &str> = HashMap::new();
    for p in &reg.persons {
        for n in std::iter::once(&p.name).chain(&p.aliases) {
            by_name.insert(norm_name(n), p.person_key.as_str());
        }
    }
    let insts: Vec<(String, NaiveDate, Option<String>)> =
        sqlx::query_as("SELECT doc_id, effective_from, head_of_state FROM civic.instruments ORDER BY effective_from")
            .fetch_all(pool)
            .await?;
    let spans = president_spans(pool).await?;
    let mut unmatched = BTreeSet::new();
    for (doc_id, from, name) in insts {
        let key = name
            .as_deref()
            .and_then(|n| by_name.get(&norm_name(n)).copied());
        sqlx::query("UPDATE civic.instruments SET head_of_state_key = $2 WHERE doc_id = $1")
            .bind(&doc_id)
            .bind(key)
            .execute(pool)
            .await?;
        match (key, name) {
            (Some(k), _) => {
                report.instruments_linked += 1;
                let in_office = spans
                    .iter()
                    .any(|s| s.person == k && s.from <= from && s.to.is_none_or(|t| t > from));
                if !in_office {
                    report
                        .head_mismatches
                        .push(format!("{doc_id} ({from}): {k} was not president"));
                }
            }
            (None, Some(n)) => {
                report.instruments_unlinked += 1;
                unmatched.insert(n);
            }
            (None, None) => report.instruments_unlinked += 1,
        }
    }
    report.unmatched_names = unmatched.into_iter().collect();
    Ok(())
}

async fn president_spans(pool: &PgPool) -> Result<Vec<Span>> {
    let rows: Vec<(String, String, NaiveDate, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT office_key, person_key, valid_from, valid_to FROM civic.tenures
         WHERE superseded_at IS NULL AND status <> 'rejected'",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|r| r.0 == PRESIDENT || r.0 == PRIME_MINISTER)
        .map(|(office, person, from, to)| Span {
            office,
            person,
            from,
            to,
        })
        .collect())
}

/// Rebuilds `civic.eras` from the tenures and the structures in force.
/// Returns the number of eras.
pub async fn derive_eras(pool: &PgPool) -> Result<usize> {
    let spans = president_spans(pool).await?;
    let structures = lanka_core::civic::structure_dates(pool).await?;
    let eras = civic_offices::derive_eras(&spans, &structures);
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM civic.eras")
        .execute(&mut *tx)
        .await?;
    for e in &eras {
        sqlx::query(
            "INSERT INTO civic.eras (era_id, valid_from, valid_to, president, prime_minister, structure_doc)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(civic_offices::era_id(e.from))
        .bind(e.from)
        .bind(e.to)
        .bind(&e.president)
        .bind(&e.prime_minister)
        .bind(&e.structure_doc)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(eras.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../registry")
    }

    #[test]
    fn the_shipped_registry_is_consistent() {
        let r = Registry::load(&registry_dir()).expect("registry");
        assert!(r.terms.iter().any(|t| t.person == "dinesh-gunawardena"));
        // two Rajapaksas, kept apart
        let names: Vec<&str> = r.persons.iter().map(|p| p.short_name.as_str()).collect();
        assert!(names.contains(&"M. Rajapaksa") && names.contains(&"G. Rajapaksa"));
        // Mahinda Rajapaksa's 2005 and 2010 terms are two rows
        let m: Vec<_> = r
            .terms
            .iter()
            .filter(|t| t.office == PRESIDENT && t.person == "mahinda-rajapaksa")
            .collect();
        assert_eq!(m.len(), 2);
        // Wickremesinghe's acting presidency is its own row
        assert!(r.terms.iter().any(|t| t.office == PRESIDENT
            && t.person == "ranil-wickremesinghe"
            && t.basis == "acting"));
        // every term from 2010 either names a gazette or is left for review
        for t in r
            .terms
            .iter()
            .filter(|t| t.from.to_string().as_str() >= GAZETTE_FROM)
        {
            if t.evidence == Ev::Seed("seed".into()) {
                assert!(
                    t.note.as_deref().is_some_and(|n| n.contains("gze-1896-29")),
                    "{} {} needs a gazette",
                    t.person,
                    t.from
                );
            }
        }
        // the 2018 term is contested and points at an official judgment
        let c = r
            .terms
            .iter()
            .find(|t| t.ended_by.as_deref() == Some("annulled"))
            .expect("annulled");
        assert!(
            c.contested
                && c.evidence_url
                    .as_deref()
                    .is_some_and(|u| u.contains("supremecourt.lk"))
        );
    }

    fn reg(terms: &str) -> Registry {
        let persons: Vec<PersonDef> = lanka_core::yaml::from_str(
            "- {person_key: a, name: A One, short_name: A, aliases: [Hon. A. One]}\n- {person_key: b, name: B Two, short_name: B}\n",
        )
        .expect("persons");
        let terms: TermsFile = lanka_core::yaml::from_str(terms).expect("terms");
        Registry {
            persons,
            terms: terms.terms,
            portraits: Vec::new(),
            official_portraits: OfficialPortraits::Withdrawn,
            approved_keys: BTreeSet::new(),
        }
    }

    #[test]
    fn registry_checks_catch_overlaps_and_unknowns() {
        let t = |extra: &str| {
            reg(&format!(
                "terms:\n  - {{office: president, person: a, from: 2000-01-01, to: 2005-01-01, basis: elected, ended_by: term_end, evidence: seed}}\n{extra}"
            ))
            .problems()
        };
        assert!(t("").is_empty());
        let p = t(
            "  - {office: president, person: b, from: 2004-01-01, to: null, basis: elected, ended_by: null, evidence: seed}\n",
        );
        assert!(p.iter().any(|m| m.contains("overlaps")), "{p:?}");
        let p = t(
            "  - {office: president, person: zed, from: 2006-01-01, to: null, basis: elected, ended_by: null, evidence: seed}\n",
        );
        assert!(p.iter().any(|m| m.contains("unknown person")), "{p:?}");
        let p = t(
            "  - {office: president, person: b, from: 2006-01-01, to: 2007-01-01, basis: elected, ended_by: null, evidence: seed}\n",
        );
        assert!(p.iter().any(|m| m.contains("no ended_by")), "{p:?}");
        let p = t(
            "  - {office: president, person: b, from: 2006-01-01, to: null, basis: crowned, ended_by: null, evidence: bogus}\n",
        );
        assert!(p.iter().any(|m| m.contains("unknown basis")), "{p:?}");
        assert!(p.iter().any(|m| m.contains("neither `seed`")), "{p:?}");
    }

    #[test]
    fn portraits_may_name_approved_suggestions() {
        let portrait = |key: &str| -> PortraitDef {
            lanka_core::yaml::from_str(&format!("{{person_key: {key}, skip: none found}}"))
                .expect("portrait")
        };
        let mut r = reg("terms: []\n");
        r.portraits = vec![portrait("a"), portrait("c")];
        let p = r.problems();
        assert!(
            p.iter().any(|m| m == "portraits: unknown person c"),
            "{p:?}"
        );
        r.approved_keys.insert("c".to_owned());
        assert!(r.problems().is_empty(), "{:?}", r.problems());
    }

    #[test]
    fn a_portrait_names_exactly_one_source() {
        let portrait = |body: &str| -> PortraitDef {
            lanka_core::yaml::from_str(&format!("{{person_key: a, {body}}}")).expect("portrait")
        };
        let mut r = reg("terms: []\n");
        for ok in [
            "commons_file: A.jpg",
            "parliament_member_id: 3560",
            "parliament_member_id: 3560, crop: [0, 20, 300, 300]",
            "skip: none found",
        ] {
            r.portraits = vec![portrait(ok)];
            assert!(r.problems().is_empty(), "{ok}: {:?}", r.problems());
        }
        for bad in [
            "commons_file: A.jpg, parliament_member_id: 3560",
            "parliament_member_id: 3560, skip: no",
            "note: nothing",
            "parliament_member_id: 0",
        ] {
            r.portraits = vec![portrait(bad)];
            assert!(!r.problems().is_empty(), "{bad} must be refused");
        }
        // one member photo cannot be two people, and one person is pinned once
        let mut b: PortraitDef =
            lanka_core::yaml::from_str("{person_key: b, parliament_member_id: 3560}").expect("b");
        r.portraits = vec![portrait("parliament_member_id: 3560"), b.clone()];
        assert!(
            r.problems().iter().any(|m| m.contains("pinned to both")),
            "{:?}",
            r.problems()
        );
        b.person_key = "a".to_owned();
        b.parliament_member_id = Some(1);
        r.portraits = vec![portrait("parliament_member_id: 3560"), b];
        assert!(r.problems().iter().any(|m| m.contains("listed twice")));
    }

    #[test]
    fn the_official_switch_defaults_to_withdrawn() {
        let f: PortraitsFile = lanka_core::yaml::from_str("portraits: []").expect("file");
        assert_eq!(f.official_portraits, OfficialPortraits::Withdrawn);
        assert!(!f.official_portraits.shown());
        let f: PortraitsFile =
            lanka_core::yaml::from_str("official_portraits: shown\nportraits: []").expect("file");
        assert!(f.official_portraits.shown());
        assert!(
            lanka_core::yaml::from_str::<PortraitsFile>("official_portraits: maybe\nportraits: []")
                .is_err()
        );
    }

    #[test]
    fn names_compare_without_honorifics_and_punctuation() {
        assert_eq!(
            norm_name("Hon. Ranil  Wickremesinghe"),
            "ranil wickremesinghe"
        );
        assert_eq!(
            norm_name("His Excellency Maithripala Sirisena"),
            "maithripala sirisena"
        );
        assert_eq!(norm_name("D. M. Jayaratne"), "d m jayaratne");
    }

    #[test]
    fn quotes_are_found_across_line_breaks() {
        assert!(
            squash("has  removed Hon.\nPrime Minister")
                .contains(&squash("Removed hon. prime minister"))
        );
    }
}

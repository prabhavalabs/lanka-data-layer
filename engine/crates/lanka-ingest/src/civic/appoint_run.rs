//! `lanka civic appointments extract` (13 §2.4): the pipeline from archived
//! Presidential Secretariat gazettes to `civic.appointment_rows`.
//!
//! Discover: documents whose title opens "Presidential Secretariat" and speaks
//! of appointments, resignations, removals, portfolios or ministers, minus the
//! gazettes that are structure instruments. Read: the English text through the
//! read-through ([`super::discover::read_text`]). Parse: [`super::appoint`].
//! Match: names through `persons.yaml` and the approved entries of
//! `person-suggestions.yaml`, titles through the structure in force on the
//! effective date (or the next one within 30 days) and `offices.yaml`. Every
//! row keeps what it could not resolve; nothing is guessed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{Duration, NaiveDate};
use lanka_core::civic::{self, StepHeadings};
use lanka_store::BlobStore;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::appoint::{self, Act, Rank};
use super::appoint_match::{
    HeadingIndex, OfficeMatch, PersonIndex, PersonMatch, exact_key, other_office_key, title_words,
};
use super::discover::read_text;
use super::persons::{PersonDef, Registry};
use super::validate::Check;

/// The default first day read: the first served structure is from 2015.
pub const DEFAULT_FROM: &str = "2015-01-01";

// ───────────────────────────── registry files ───────────────────────────────

/// A printed title that no heading matches, mapped to a portfolio.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfficeAlias {
    /// The title as printed (compared by its words).
    pub title: String,
    pub portfolio: String,
    /// The alias holds from this day, when it only holds for a time.
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct OfficeAliases(pub Vec<OfficeAlias>);

impl OfficeAliases {
    /// Reads `<registry>/civic/offices.yaml` (no file: no aliases).
    pub fn load(registry: &Path) -> Result<Self> {
        let p = registry.join("civic").join("offices.yaml");
        if !p.exists() {
            return Ok(Self::default());
        }
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let v: Vec<OfficeAlias> = lanka_core::yaml::from_str(&s).context("offices.yaml")?;
        Ok(Self(v))
    }

    /// Normalised words to portfolio key, for the aliases in force on `at`.
    #[must_use]
    pub fn at(&self, at: NaiveDate) -> BTreeMap<String, String> {
        self.0
            .iter()
            .filter(|a| a.from.is_none_or(|f| f <= at) && a.to.is_none_or(|t| at <= t))
            .map(|a| {
                (
                    title_words(&a.title)
                        .into_iter()
                        .collect::<Vec<_>>()
                        .join(" "),
                    a.portfolio.clone(),
                )
            })
            .collect()
    }
}

/// A reviewed decision about a name read in a gazette that matched nobody.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    /// The person key this name would have.
    pub key: String,
    /// The fullest printed form.
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// How the person is labelled in a band or chip; default: the surname with
    /// the first initial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    /// Gazettes the name was read in (a few).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen_in: Vec<String>,
    #[serde(default)]
    pub rows: usize,
    /// Existing persons the name might be, when it is ambiguous.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<String>,
    /// `pending` | `approve` (a new person) | `alias` (of `alias_of`) | `reject`
    /// (not a public office holder, or not a name).
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Suggestions(pub Vec<Suggestion>);

pub const SUGGESTIONS_FILE: &str = "person-suggestions.yaml";

impl Suggestions {
    pub fn load(registry: &Path) -> Result<Self> {
        let p = registry.join("civic").join(SUGGESTIONS_FILE);
        if !p.exists() {
            return Ok(Self::default());
        }
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let v: Vec<Suggestion> = lanka_core::yaml::from_str(&s).context(SUGGESTIONS_FILE)?;
        Ok(Self(v))
    }

    /// Writes the file, with its header.
    pub fn save(&self, registry: &Path) -> Result<()> {
        let p = registry.join("civic").join(SUGGESTIONS_FILE);
        let header = "# Names read in appointment gazettes that matched nobody in persons.yaml (13 §2.4),\n# and members of Parliament on parliament.lk we hold no person for (their `note` says so).\n#\n# `lanka civic persons suggest` and `lanka civic portraits parliament-review --apply`\n# write this file; a person decides each entry, nothing is applied automatically.\n# Public office holders only.\n#\n#   decision: approve   a new person: `key` and `name` become a person, `aliases` their other printed forms\n#             alias     the same person as `alias_of` (a person_key): name and aliases are added to them\n#             reject    not a public office holder, or not a name: rows with it are set aside\n#             pending   not decided yet; the rows stay in review\n#   candidates: existing persons the name could also be (check them first)\n";
        std::fs::write(
            &p,
            format!("{header}{}", lanka_core::yaml::to_string(&self.0)?),
        )
        .with_context(|| format!("writing {}", p.display()))
    }

    /// Problems with the reviewed decisions.
    #[must_use]
    pub fn problems(&self, reg: &Registry) -> Vec<String> {
        let mut out = Vec::new();
        let known: BTreeSet<&str> = reg.persons.iter().map(|p| p.person_key.as_str()).collect();
        let mut keys: BTreeSet<&str> = known.clone();
        for s in &self.0 {
            match s.decision.as_str() {
                "approve" => {
                    if !keys.insert(s.key.as_str()) {
                        out.push(format!("{}: person key is used twice", s.key));
                    }
                    if s.key.is_empty()
                        || !s
                            .key
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                    {
                        out.push(format!("{}: not a slug", s.key));
                    }
                }
                "alias" => {
                    if s.alias_of.is_none() {
                        out.push(format!("{}: alias needs alias_of", s.key));
                    }
                }
                "reject" | "pending" => {}
                d => out.push(format!("{}: unknown decision {d}", s.key)),
            }
        }
        for s in &self.0 {
            if let Some(k) = &s.alias_of
                && !keys.contains(k.as_str())
            {
                out.push(format!("{}: alias_of {k} is not a person", s.key));
            }
        }
        out
    }
}

/// Everyone a name can be matched to: `persons.yaml`, the approved
/// suggestions, and the aliases the reviewer added.
#[derive(Debug, Clone, Default)]
pub struct PersonSet {
    pub defs: Vec<PersonDef>,
    /// Names a reviewer rejected, by exact key.
    pub rejected: BTreeSet<String>,
}

impl PersonSet {
    #[must_use]
    pub fn new(reg: &Registry, sugg: &Suggestions) -> Self {
        let mut defs: Vec<PersonDef> = reg.persons.clone();
        let mut rejected = BTreeSet::new();
        for s in &sugg.0 {
            if s.decision == "approve" {
                let mut aliases = s.aliases.clone();
                if !aliases.contains(&s.name) {
                    aliases.push(s.name.clone());
                }
                defs.push(PersonDef {
                    person_key: s.key.clone(),
                    name: s.name.clone(),
                    short_name: s.short_name.clone().unwrap_or_else(|| short_of(&s.name)),
                    wikidata: None,
                    aliases,
                });
            }
        }
        for s in &sugg.0 {
            match s.decision.as_str() {
                "alias" => {
                    if let Some(d) = defs
                        .iter_mut()
                        .find(|d| Some(&d.person_key) == s.alias_of.as_ref())
                    {
                        d.aliases.push(s.name.clone());
                        d.aliases.extend(s.aliases.iter().cloned());
                    }
                }
                "reject" => {
                    rejected.insert(exact_key(&s.name));
                    rejected.extend(s.aliases.iter().map(|a| exact_key(a)));
                }
                _ => {}
            }
        }
        Self { defs, rejected }
    }

    #[must_use]
    pub fn index(&self) -> PersonIndex {
        let entries: Vec<(String, Vec<String>)> = self
            .defs
            .iter()
            .map(|d| {
                let mut v = vec![d.name.clone()];
                v.extend(d.aliases.iter().cloned());
                (d.person_key.clone(), v)
            })
            .collect();
        PersonIndex::new(&entries)
    }
}

/// `Ranjith Madduma Bandara` → `R. Bandara`.
#[must_use]
pub fn short_of(name: &str) -> String {
    let t = super::appoint_match::name_tokens(name);
    match (t.first(), t.last()) {
        (Some(f), Some(l)) if t.len() > 1 => {
            let cap = |s: &str| {
                let mut c = s.chars();
                c.next()
                    .map(|x| x.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            };
            format!(
                "{}. {}",
                f.chars().next().unwrap_or('?').to_uppercase(),
                cap(l)
            )
        }
        _ => name.to_owned(),
    }
}

// ───────────────────────────── office resolution ────────────────────────────

/// What a title resolved to.
#[derive(Debug, Clone)]
pub struct OfficeResolved {
    pub office_key: Option<String>,
    pub portfolio_key: Option<String>,
    pub how: Option<&'static str>,
    pub structure_doc: Option<String>,
}

/// The structure steps with their heading indexes.
pub struct Structures {
    steps: Vec<(StepHeadings, HeadingIndex)>,
}

/// A structure this close after an appointment still counts for it: the
/// appointments often come a few days before the Article 44 gazette.
const NEXT_WITHIN_DAYS: i64 = 30;

impl Structures {
    pub async fn load(pool: &PgPool) -> Result<Self> {
        let steps = civic::step_headings(pool).await?;
        Ok(Self::new(steps))
    }

    #[must_use]
    pub fn new(steps: Vec<StepHeadings>) -> Self {
        Self {
            steps: steps
                .into_iter()
                .map(|s| {
                    let i = HeadingIndex::new(&s.headings);
                    (s, i)
                })
                .collect(),
        }
    }

    #[must_use]
    pub fn steps(&self) -> Vec<&StepHeadings> {
        self.steps.iter().map(|s| &s.0).collect()
    }

    /// Resolves a cabinet title on `at`: the structure in force, then the next
    /// one within 30 days.
    #[must_use]
    pub fn resolve(&self, title: &str, at: NaiveDate, aliases: &OfficeAliases) -> OfficeResolved {
        let al = aliases.at(at);
        let in_force = self.steps.iter().rev().find(|s| s.0.effective_from <= at);
        let next = self.steps.iter().find(|s| {
            s.0.effective_from > at && s.0.effective_from <= at + Duration::days(NEXT_WITHIN_DAYS)
        });
        // exact words first (in force, then the next structure), then fuzzy
        for fuzzy in [false, true] {
            for (cand, label) in [(in_force, false), (next, true)] {
                let Some((step, idx)) = cand else { continue };
                let m = idx.lookup(title, &al);
                let is_fuzzy = matches!(m, OfficeMatch::Fuzzy(..));
                if is_fuzzy != fuzzy {
                    continue;
                }
                if let Some(k) = m.key() {
                    let how = if is_fuzzy {
                        "fuzzy"
                    } else if label {
                        "next_structure"
                    } else if matches!(m, OfficeMatch::Alias(_)) {
                        "alias"
                    } else {
                        "exact"
                    };
                    return OfficeResolved {
                        office_key: Some(format!("minister:{k}")),
                        portfolio_key: Some(k.to_owned()),
                        how: Some(how),
                        structure_doc: Some(step.latest.clone()),
                    };
                }
            }
        }
        OfficeResolved {
            office_key: None,
            portfolio_key: None,
            how: None,
            structure_doc: in_force.map(|s| s.0.latest.clone()),
        }
    }
}

fn rank_prefix(rank: Rank) -> &'static str {
    match rank {
        Rank::Cabinet => "minister",
        Rank::NonCabinet => "non-cabinet-minister",
        Rank::State => "state-minister",
        Rank::Deputy => "deputy-minister",
    }
}

// ───────────────────────────── extract ──────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub doc: Option<String>,
    pub from: NaiveDate,
}

#[derive(Debug, Default, Serialize)]
pub struct ExtractReport {
    pub documents: usize,
    pub with_notices: usize,
    pub notices: usize,
    pub rows: usize,
    pub validated: usize,
    pub needs_review: usize,
    pub rejected: usize,
    pub person_unmatched: usize,
    pub person_ambiguous: usize,
    pub office_unmatched: usize,
    pub incomplete_notices: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct DocRow {
    doc_id: String,
    issued_on: NaiveDate,
    text_sha256: Option<String>,
}

struct Pending {
    notice: i32,
    seq: i32,
    act: Act,
    row: appoint::Row,
    effective: NaiveDate,
    effective_printed: bool,
    layout: &'static str,
    person: Option<(String, &'static str)>,
    candidates: Vec<String>,
    office: OfficeResolved,
    checks: Vec<Check>,
    rejected: bool,
}

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        check: name.to_owned(),
        ok,
        detail: detail.into(),
    }
}

/// A president (or the Prime Minister acting) on `at`, by the seeded tenures.
async fn president_on(pool: &PgPool, at: NaiveDate) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT person_key FROM civic.tenures
         WHERE office_key = 'president' AND superseded_at IS NULL AND status <> 'rejected'
           AND valid_from <= $1 AND (valid_to IS NULL OR valid_to > $1)
         ORDER BY (basis = 'acting') ASC, valid_from DESC LIMIT 1",
    )
    .bind(at)
    .fetch_optional(pool)
    .await?)
}

/// Reads the gazettes, parses and matches them, and replaces their rows.
pub async fn extract(
    pool: &PgPool,
    store: &dyn BlobStore,
    registry: &Path,
    opts: &ExtractOptions,
) -> Result<ExtractReport> {
    let reg = Registry::load(registry)?;
    let sugg = Suggestions::load(registry)?;
    let problems = sugg.problems(&reg);
    if !problems.is_empty() {
        anyhow::bail!(
            "{SUGGESTIONS_FILE} has problems:\n  {}",
            problems.join("\n  ")
        );
    }
    let people = PersonSet::new(&reg, &sugg);
    let index = people.index();
    let aliases = OfficeAliases::load(registry)?;
    let structures = Structures::load(pool).await?;
    ensure_persons(pool, &people).await?;

    let docs: Vec<DocRow> = match &opts.doc {
        Some(d) => {
            sqlx::query_as(
                "SELECT d.doc_id, d.issued_on, f.text_sha256 FROM docs.documents d
                 LEFT JOIN docs.files f ON f.doc_id = d.doc_id AND f.lang = 'en' AND f.status = 'ok'
                 WHERE d.doc_id = $1",
            )
            .bind(d)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as(
                "SELECT d.doc_id, d.issued_on, f.text_sha256 FROM docs.documents d
                 JOIN docs.files f ON f.doc_id = d.doc_id AND f.lang = 'en' AND f.status = 'ok'
                 WHERE d.withdrawn_at IS NULL AND d.issued_on >= $1
                   AND d.title ->> 'en' ~* '^Presidential Secretar'
                   AND d.title ->> 'en' ~* '(appoint|resign|remov|relinquish|portfolio|charge|minister|cease|oath|sworn|change)'
                   AND NOT EXISTS (SELECT 1 FROM civic.instruments i WHERE i.doc_id = d.doc_id)
                 ORDER BY d.issued_on, d.doc_id",
            )
            .bind(opts.from)
            .fetch_all(pool)
            .await?
        }
    };

    let mut report = ExtractReport::default();
    for d in docs {
        report.documents += 1;
        let Some(sha) = d.text_sha256.as_deref() else {
            continue;
        };
        let text = match read_text(pool, store, sha).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(doc_id = %d.doc_id, error = %e, "gazette text not readable");
                continue;
            }
        };
        let notices = appoint::parse(&text, d.issued_on);
        if notices.is_empty() {
            sqlx::query("DELETE FROM civic.appointment_rows WHERE doc_id = $1")
                .bind(&d.doc_id)
                .execute(pool)
                .await?;
            continue;
        }
        report.with_notices += 1;
        let mut pending: Vec<Pending> = Vec::new();
        for (ni, n) in notices.iter().enumerate() {
            report.notices += 1;
            if !n.complete {
                report.incomplete_notices.push(format!(
                    "{} notice {}: {}",
                    d.doc_id,
                    ni + 1,
                    n.warnings.join("; ")
                ));
            }
            // a Cabinet dissolved is one row with no name and no office
            if n.act == Act::Dissolve {
                pending.push(Pending {
                    notice: i32::try_from(ni + 1).unwrap_or(1),
                    seq: 1,
                    act: n.act,
                    row: appoint::Row {
                        name: None,
                        title: "Cabinet of Ministers".to_owned(),
                        rank: Rank::Cabinet,
                        acting: false,
                        from_title: None,
                        effective: None,
                        page: n.page,
                        quote: "Dissolvement of the Cabinet of Ministers".to_owned(),
                    },
                    effective: n.effective,
                    effective_printed: n.effective_printed,
                    layout: n.layout,
                    person: None,
                    candidates: Vec::new(),
                    office: OfficeResolved {
                        office_key: None,
                        portfolio_key: None,
                        how: None,
                        structure_doc: None,
                    },
                    checks: vec![check(
                        "effective_date_read",
                        n.effective_printed,
                        n.effective.to_string(),
                    )],
                    rejected: false,
                });
                continue;
            }
            for (ri, r) in n.rows.iter().enumerate() {
                let effective = r.effective.unwrap_or(n.effective);
                let mut checks = Vec::new();
                let mut candidates = Vec::new();
                let mut rejected = false;
                let person = match (&r.name, n.act) {
                    (None, Act::Charge) => president_on(pool, effective)
                        .await?
                        .map(|k| (k, "president")),
                    (Some(name), _) => {
                        if people.rejected.contains(&exact_key(name)) {
                            rejected = true;
                            None
                        } else {
                            match index.lookup(name) {
                                PersonMatch::One { key, exact } => {
                                    Some((key, if exact { "exact" } else { "spelling" }))
                                }
                                PersonMatch::Ambiguous(c) => {
                                    candidates = c;
                                    report.person_ambiguous += 1;
                                    None
                                }
                                PersonMatch::None => {
                                    report.person_unmatched += 1;
                                    None
                                }
                            }
                        }
                    }
                    (None, _) => None,
                };
                checks.push(check(
                    "person_resolved",
                    person.is_some(),
                    match (&person, candidates.is_empty()) {
                        (Some((k, _)), _) => k.clone(),
                        (None, false) => format!("ambiguous: {}", candidates.join(", ")),
                        (None, true) => "no person matches the name".to_owned(),
                    },
                ));
                let office = match r.rank {
                    Rank::Cabinet => structures.resolve(&r.title, effective, &aliases),
                    other => OfficeResolved {
                        office_key: Some(other_office_key(rank_prefix(other), &r.title)),
                        portfolio_key: None,
                        how: Some("other"),
                        structure_doc: None,
                    },
                };
                if office.office_key.is_none() {
                    report.office_unmatched += 1;
                }
                checks.push(check(
                    "office_resolved",
                    office.office_key.is_some() && office.how != Some("fuzzy"),
                    office
                        .office_key
                        .clone()
                        .map(|k| {
                            if office.how == Some("fuzzy") {
                                format!("{k} (a close match by words, not exact)")
                            } else {
                                k
                            }
                        })
                        .unwrap_or_else(|| {
                            "no heading of the structure in force matches".to_owned()
                        }),
                ));
                // the old office of a change of portfolio is resolved at build
                checks.push(check(
                    "effective_date_read",
                    n.effective_printed || r.effective.is_some(),
                    effective.to_string(),
                ));
                checks.push(check(
                    "notice_complete",
                    n.complete,
                    if n.complete {
                        n.layout.to_owned()
                    } else {
                        n.warnings.join("; ")
                    },
                ));
                checks.push(check(
                    "title_sane",
                    r.title.len() <= 200
                        && !r.title.to_lowercase().contains("gazette")
                        && !r.title.contains("P ART"),
                    r.title.clone(),
                ));
                pending.push(Pending {
                    notice: i32::try_from(ni + 1).unwrap_or(1),
                    seq: i32::try_from(ri + 1).unwrap_or(1),
                    act: n.act,
                    row: r.clone(),
                    effective,
                    effective_printed: n.effective_printed || r.effective.is_some(),
                    layout: n.layout,
                    person,
                    candidates,
                    office,
                    checks,
                    rejected,
                });
            }
        }
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM civic.appointment_rows WHERE doc_id = $1")
            .bind(&d.doc_id)
            .execute(&mut *tx)
            .await?;
        for p in pending {
            let status = if p.rejected {
                "rejected"
            } else if p.checks.iter().all(|c| c.ok) {
                "validated"
            } else {
                "needs_review"
            };
            match status {
                "validated" => report.validated += 1,
                "rejected" => report.rejected += 1,
                _ => report.needs_review += 1,
            }
            report.rows += 1;
            sqlx::query(
                "INSERT INTO civic.appointment_rows
                   (doc_id, notice, seq, act, rank, acting, name_printed, title_printed, from_title,
                    effective_date, effective_printed, page, quote, layout, person_key, person_match,
                    person_candidates, office_key, portfolio_key, office_match, structure_doc, checks, status)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23)",
            )
            .bind(&d.doc_id)
            .bind(p.notice)
            .bind(p.seq)
            .bind(p.act.as_str())
            .bind(p.row.rank.as_str())
            .bind(p.row.acting)
            .bind(&p.row.name)
            .bind(&p.row.title)
            .bind(&p.row.from_title)
            .bind(p.effective)
            .bind(p.effective_printed)
            .bind(p.row.page)
            .bind(&p.row.quote)
            .bind(p.layout)
            .bind(p.person.as_ref().map(|x| x.0.clone()))
            .bind(p.person.as_ref().map(|x| x.1))
            .bind(&p.candidates)
            .bind(&p.office.office_key)
            .bind(&p.office.portfolio_key)
            .bind(p.office.how)
            .bind(&p.office.structure_doc)
            .bind(sqlx::types::Json(&p.checks))
            .bind(status)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    Ok(report)
}

/// Writes the people of the registry and the approved suggestions to
/// `civic.persons` (the seed does it for `persons.yaml`; this adds the
/// ministers).
pub async fn ensure_persons(pool: &PgPool, people: &PersonSet) -> Result<()> {
    for p in &people.defs {
        sqlx::query(
            "INSERT INTO civic.persons (person_key, name, short_name, aliases, wikidata_qid)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (person_key) DO UPDATE
               SET name = EXCLUDED.name, short_name = EXCLUDED.short_name,
                   aliases = EXCLUDED.aliases, wikidata_qid = COALESCE(EXCLUDED.wikidata_qid, civic.persons.wikidata_qid)",
        )
        .bind(&p.person_key)
        .bind(&p.name)
        .bind(&p.short_name)
        .bind(&p.aliases)
        .bind(&p.wikidata)
        .execute(pool)
        .await?;
    }
    Ok(())
}

// ───────────────────────────── person suggestions ───────────────────────────

/// A printed name: as first printed, the gazettes it was read in, the rows, the candidates.
type Seen = (String, Vec<String>, usize, BTreeSet<String>);

/// `lanka civic persons suggest`: the names of rows that matched nobody (or
/// matched weakly), grouped into proposed people, written to
/// `person-suggestions.yaml` for a person to review. Decisions already in the
/// file are kept; nothing is applied automatically.
pub async fn suggest_persons(pool: &PgPool, registry: &Path) -> Result<(usize, usize)> {
    use super::appoint_match::{Strength, compare, name_tokens};
    let reg = Registry::load(registry)?;
    let old = Suggestions::load(registry)?;
    let people = PersonSet::new(&reg, &old);
    let index = people.index();
    let rows: Vec<(String, String, Vec<String>)> = sqlx::query_as(
        "SELECT name_printed, doc_id, person_candidates FROM civic.appointment_rows
         WHERE name_printed IS NOT NULL AND person_key IS NULL AND status <> 'rejected'
         ORDER BY effective_date, doc_id",
    )
    .fetch_all(pool)
    .await?;
    // distinct names with where they were seen
    let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
    for (name, doc, cands) in rows {
        let e = seen
            .entry(exact_key(&name))
            .or_insert_with(|| (name.clone(), Vec::new(), 0, BTreeSet::new()));
        e.2 += 1;
        if e.1.len() < 4 && !e.1.contains(&doc) {
            e.1.push(doc);
        }
        e.3.extend(cands);
    }
    let mut names: Vec<(String, Seen)> = seen.into_iter().collect();
    // fullest names first: they anchor a group
    names.sort_by_key(|(k, v)| (std::cmp::Reverse(name_tokens(&v.0).len()), k.clone()));
    struct Group {
        members: Vec<usize>,
        candidates: BTreeSet<String>,
    }
    let mut groups: Vec<Group> = Vec::new();
    for (i, (_, v)) in names.iter().enumerate() {
        let toks = name_tokens(&v.0);
        let mut hits: Vec<usize> = Vec::new();
        for (gi, g) in groups.iter().enumerate() {
            if g.members
                .iter()
                .any(|m| compare(&toks, &name_tokens(&names[*m].1.0)) == Some(Strength::Strong))
            {
                hits.push(gi);
            }
        }
        let cands = match index.lookup(&v.0) {
            PersonMatch::Ambiguous(c) => c.into_iter().collect(),
            _ => v.3.clone(),
        };
        if hits.len() == 1 {
            let g = &mut groups[hits[0]];
            g.members.push(i);
            g.candidates.extend(cands);
        } else {
            groups.push(Group {
                members: vec![i],
                candidates: cands,
            });
        }
    }
    // keep decisions already made, by the names they cover
    let mut done: BTreeMap<String, &Suggestion> = BTreeMap::new();
    for s in &old.0 {
        done.insert(exact_key(&s.name), s);
        for a in &s.aliases {
            done.insert(exact_key(a), s);
        }
    }
    let mut out: Vec<Suggestion> = old.0.clone();
    let mut added = 0;
    let mut taken: BTreeSet<String> = old.0.iter().map(|s| s.key.clone()).collect();
    taken.extend(reg.persons.iter().map(|p| p.person_key.clone()));
    for g in groups {
        let lead = &names[g.members[0]].1;
        if g.members.iter().all(|m| done.contains_key(&names[*m].0)) {
            continue;
        }
        let toks = name_tokens(&lead.0);
        let mut key = toks.join("-");
        let mut n = 2;
        while taken.contains(&key) {
            key = format!("{}-{n}", toks.join("-"));
            n += 1;
        }
        taken.insert(key.clone());
        let mut aliases = Vec::new();
        let mut seen_in = Vec::new();
        let mut count = 0;
        for m in &g.members {
            let v = &names[*m].1;
            if *m != g.members[0] {
                aliases.push(v.0.clone());
            }
            for d in &v.1 {
                if seen_in.len() < 4 && !seen_in.contains(d) {
                    seen_in.push(d.clone());
                }
            }
            count += v.2;
        }
        out.push(Suggestion {
            key,
            name: lead.0.clone(),
            aliases,
            short_name: None,
            seen_in,
            rows: count,
            candidates: g.candidates.into_iter().collect(),
            decision: "pending".to_owned(),
            alias_of: None,
            note: None,
        });
        added += 1;
    }
    let total = out.len();
    Suggestions(out).save(registry)?;
    Ok((added, total))
}

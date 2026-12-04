//! `lanka civic places extract | build | issuers` (13 §2.5): government linked
//! to places.
//!
//! - **extract**: the Presidential Secretariat gazettes that appoint a
//!   Provincial Governor or Chief Secretary, or print a Governor's resignation
//!   or removal, read into `civic.place_office_rows` ([`super::place_offices`]).
//!   The province is resolved to its p-code here, once; a name is linked to a
//!   person of the registry only when exactly one matches.
//! - **build**: `civic.place_tenures` from the validated and approved rows:
//!   one holder per office at a time, with what the archive does not know said
//!   and not filled in.
//! - **issuers**: `civic.gazette_issuers` from every gazette title
//!   ([`super::issuers`]), matched to the ministry of the structure in force
//!   on the issue date and to the institutions, by exact words only.
//!
//! All three are idempotent and derived: run them again after new gazettes
//! arrive (the daily archive) or after the ministers build.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use chrono::NaiveDate;
use lanka_store::BlobStore;
use serde::Serialize;
use sqlx::PgPool;

use super::appoint_match::{PersonIndex, PersonMatch, Strength, compare, exact_key, name_tokens};
use super::appoint_run::{OfficeAliases, Structures};
use super::discover::read_text;
use super::entity::entity_key;
use super::issuers::{issuer_of, minister_title};
use super::place_offices;
use super::validate::Check;

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        check: name.to_owned(),
        ok,
        detail: detail.into(),
    }
}

// ───────────────────────────── extract ──────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct ExtractOptions {
    /// One gazette; `None` = every candidate.
    pub doc: Option<String>,
    /// Only candidates issued on or after this day (the daily job reads the
    /// new gazettes only, while their text is still on the server).
    pub since: Option<NaiveDate>,
}

#[derive(Debug, Default, Serialize)]
pub struct ExtractReport {
    pub documents: usize,
    /// Candidates with no readable English text: their appointments are missing.
    pub unread: Vec<String>,
    pub with_notices: usize,
    pub notices: usize,
    pub rows: usize,
    pub validated: usize,
    pub needs_review: usize,
    pub persons_linked: usize,
    /// `doc notice: why`, for the notices that did not pair.
    pub unpaired: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct DocRow {
    doc_id: String,
    issued_on: NaiveDate,
    text_sha256: Option<String>,
}

/// `north western` → `LK6`, from the admin units (level 1).
async fn provinces(pool: &PgPool) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT code, name_en FROM geo.units WHERE scheme_id = 'admin' AND level = 1",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(code, name)| (province_key(&name), code))
        .collect())
}

fn province_key(name: &str) -> String {
    name.to_lowercase()
        .replace("province", " ")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

async fn person_index(pool: &PgPool) -> Result<PersonIndex> {
    let rows: Vec<(String, String, Vec<String>)> =
        sqlx::query_as("SELECT person_key, name, aliases FROM civic.persons")
            .fetch_all(pool)
            .await?;
    let entries: Vec<(String, Vec<String>)> = rows
        .into_iter()
        .map(|(k, name, mut aliases)| {
            aliases.insert(0, name);
            (k, aliases)
        })
        .collect();
    Ok(PersonIndex::new(&entries))
}

/// Reads the gazettes, parses them and replaces their rows.
pub async fn extract(
    pool: &PgPool,
    store: &dyn BlobStore,
    opts: &ExtractOptions,
) -> Result<ExtractReport> {
    let provinces = provinces(pool).await?;
    let people = person_index(pool).await?;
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
                 LEFT JOIN docs.files f ON f.doc_id = d.doc_id AND f.lang = 'en' AND f.status = 'ok'
                 WHERE d.withdrawn_at IS NULL
                   AND d.collection = 'lk-gazette-extraordinary'
                   AND d.title ->> 'en' ~* '^\\s*pr\\w*sident'
                   AND d.title ->> 'en' ~* '(governor|chief\\s+secretar)'
                   AND ($1::date IS NULL OR d.issued_on >= $1)
                 ORDER BY d.issued_on, d.doc_id",
            )
            .bind(opts.since)
            .fetch_all(pool)
            .await?
        }
    };

    let mut report = ExtractReport::default();
    for d in docs {
        report.documents += 1;
        let text = match d.text_sha256.as_deref() {
            Some(sha) => read_text(pool, store, sha).await.ok(),
            None => None,
        };
        let Some(text) = text else {
            report.unread.push(d.doc_id.clone());
            continue;
        };
        let notices = place_offices::parse(&text, d.issued_on);
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM civic.place_office_rows WHERE doc_id = $1")
            .bind(&d.doc_id)
            .execute(&mut *tx)
            .await?;
        if !notices.is_empty() {
            report.with_notices += 1;
        }
        for (ni, n) in notices.iter().enumerate() {
            report.notices += 1;
            let notice = i32::try_from(ni + 1).unwrap_or(1);
            let complete = n.warnings.is_empty();
            if n.rows.is_empty() {
                report.unpaired.push(format!(
                    "{} notice {notice}: {}",
                    d.doc_id,
                    n.warnings.join("; ")
                ));
                report.rows += 1;
                report.needs_review += 1;
                sqlx::query(
                    "INSERT INTO civic.place_office_rows
                       (doc_id, notice, seq, act, office_kind, effective_date, effective_printed, page, quote,
                        layout, checks, status)
                     VALUES ($1,$2,1,$3,$4,$5,false,$6,$7,$8,$9,'needs_review')",
                )
                .bind(&d.doc_id)
                .bind(notice)
                .bind(n.act.as_str())
                .bind(n.office.as_str())
                .bind(d.issued_on)
                .bind(n.page)
                .bind(&n.quote)
                .bind(n.layout)
                .bind(sqlx::types::Json(vec![check(
                    "notice_paired",
                    false,
                    n.warnings.join("; "),
                )]))
                .execute(&mut *tx)
                .await?;
                continue;
            }
            for (ri, r) in n.rows.iter().enumerate() {
                let pcode = provinces.get(&province_key(&r.place)).cloned();
                let person = match people.lookup(&r.name) {
                    PersonMatch::One { key, exact } => {
                        Some((key, if exact { "exact" } else { "spelling" }))
                    }
                    _ => None,
                };
                let checks = vec![
                    check(
                        "place_resolved",
                        pcode.is_some(),
                        pcode
                            .clone()
                            .unwrap_or_else(|| format!("no province is named {:?}", r.place)),
                    ),
                    check(
                        "effective_date_read",
                        r.effective_printed,
                        r.effective.to_string(),
                    ),
                    check(
                        "notice_paired",
                        complete,
                        if complete {
                            n.layout.to_owned()
                        } else {
                            n.warnings.join("; ")
                        },
                    ),
                    check(
                        "name_sane",
                        r.name.len() <= 120 && r.name.split_whitespace().count() >= 2,
                        r.name.clone(),
                    ),
                    check(
                        "date_sane",
                        r.effective <= d.issued_on + chrono::Duration::days(60)
                            && r.effective >= d.issued_on - chrono::Duration::days(730),
                        format!("effective {}, gazette of {}", r.effective, d.issued_on),
                    ),
                ];
                let status = if checks.iter().all(|c| c.ok) {
                    report.validated += 1;
                    "validated"
                } else {
                    report.needs_review += 1;
                    "needs_review"
                };
                report.rows += 1;
                if person.is_some() {
                    report.persons_linked += 1;
                }
                sqlx::query(
                    "INSERT INTO civic.place_office_rows
                       (doc_id, notice, seq, act, office_kind, name_printed, place_printed, pcode,
                        effective_date, effective_printed, page, quote, layout, person_key, person_match,
                        checks, status)
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17)",
                )
                .bind(&d.doc_id)
                .bind(notice)
                .bind(i32::try_from(ri + 1).unwrap_or(1))
                .bind(n.act.as_str())
                .bind(n.office.as_str())
                .bind(&r.name)
                .bind(&r.place)
                .bind(&pcode)
                .bind(r.effective)
                .bind(r.effective_printed)
                .bind(n.page)
                .bind(&n.quote)
                .bind(n.layout)
                .bind(person.as_ref().map(|p| p.0.clone()))
                .bind(person.as_ref().map(|p| p.1))
                .bind(sqlx::types::Json(&checks))
                .bind(status)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
    }
    Ok(report)
}

// ───────────────────────────── build ────────────────────────────────────────

#[derive(Debug, Clone, sqlx::FromRow)]
struct Event {
    doc_id: String,
    act: String,
    office_kind: String,
    pcode: String,
    name: String,
    effective_date: NaiveDate,
    page: Option<i32>,
    quote: Option<String>,
    person_key: Option<String>,
}

/// One term of an office, as built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    pub name: String,
    pub person_key: Option<String>,
    pub valid_from: Option<NaiveDate>,
    pub valid_to: Option<NaiveDate>,
    pub end_known: bool,
    pub ended_by: Option<&'static str>,
    pub evidence: Option<(String, Option<i32>, Option<String>)>,
    pub end_evidence: Option<(String, Option<i32>, Option<String>)>,
}

#[derive(Debug, Default, Serialize)]
pub struct BuildReport {
    pub offices: usize,
    pub tenures: usize,
    pub in_office: usize,
    /// Terms whose start is not in the archive.
    pub start_unknown: usize,
    /// Terms that ended at a day the archive does not print.
    pub end_unknown: usize,
    /// `office pcode: name left on date` with no appointment to close.
    pub ends_without_start: Vec<String>,
    pub rows_waiting: i64,
}

fn same_person(a: &Event, name: &str, person_key: Option<&str>) -> bool {
    if let (Some(x), Some(y)) = (a.person_key.as_deref(), person_key) {
        return x == y;
    }
    exact_key(&a.name) == exact_key(name)
        || compare(&name_tokens(&a.name), &name_tokens(name)) == Some(Strength::Strong)
}

/// The terms of one office from its events in date order (ends before starts
/// on the same day). Pure.
fn terms_of(events: &[Event]) -> (Vec<Term>, Vec<String>) {
    let mut out: Vec<Term> = Vec::new();
    let mut open: Option<usize> = None;
    let mut loose = Vec::new();
    for e in events {
        let ev = (e.doc_id.clone(), e.page, e.quote.clone());
        if e.act == "appoint" {
            if let Some(i) = open {
                if same_person(e, &out[i].name, out[i].person_key.as_deref()) {
                    // appointed again while in office: the term goes on
                    continue;
                }
                out[i].valid_to = Some(e.effective_date);
                out[i].ended_by = Some("replaced");
            }
            out.push(Term {
                name: e.name.clone(),
                person_key: e.person_key.clone(),
                valid_from: Some(e.effective_date),
                valid_to: None,
                end_known: true,
                ended_by: None,
                evidence: Some(ev),
                end_evidence: None,
            });
            open = Some(out.len() - 1);
            continue;
        }
        let ended_by = if e.act == "remove" {
            "removed"
        } else {
            "resigned"
        };
        match open {
            Some(i) if same_person(e, &out[i].name, out[i].person_key.as_deref()) => {
                out[i].valid_to = Some(e.effective_date);
                out[i].ended_by = Some(ended_by);
                out[i].end_evidence = Some(ev);
                open = None;
            }
            other => {
                // someone else leaves the office: the open term had ended by
                // then, on a day the archive does not print
                if let Some(i) = other {
                    out[i].valid_to = Some(e.effective_date);
                    out[i].end_known = false;
                    out[i].ended_by = Some("unknown");
                    open = None;
                }
                loose.push(format!(
                    "{} {}: {} left on {} ({}), no appointment in the archive",
                    e.office_kind, e.pcode, e.name, e.effective_date, e.doc_id
                ));
                out.push(Term {
                    name: e.name.clone(),
                    person_key: e.person_key.clone(),
                    valid_from: None,
                    valid_to: Some(e.effective_date),
                    end_known: true,
                    ended_by: Some(ended_by),
                    evidence: None,
                    end_evidence: Some(ev),
                });
            }
        }
    }
    (out, loose)
}

/// Rebuilds `civic.place_tenures` from the validated and approved rows.
pub async fn build(pool: &PgPool) -> Result<BuildReport> {
    let events: Vec<Event> = sqlx::query_as(
        "SELECT doc_id, act, office_kind, pcode, name_printed AS name, effective_date, page, quote, person_key
           FROM civic.place_office_rows
          WHERE status IN ('validated', 'approved') AND name_printed IS NOT NULL AND pcode IS NOT NULL
          ORDER BY effective_date, (act = 'appoint'), doc_id, notice, seq",
    )
    .fetch_all(pool)
    .await?;
    let mut by_office: BTreeMap<(String, String), Vec<Event>> = BTreeMap::new();
    for e in events {
        by_office
            .entry((e.office_kind.clone(), e.pcode.clone()))
            .or_default()
            .push(e);
    }
    let mut report = BuildReport {
        offices: by_office.len(),
        ..BuildReport::default()
    };
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM civic.place_tenures")
        .execute(&mut *tx)
        .await?;
    for ((kind, pcode), evs) in &by_office {
        let (terms, loose) = terms_of(evs);
        report.ends_without_start.extend(loose);
        for (i, t) in terms.iter().enumerate() {
            report.tenures += 1;
            if t.valid_to.is_none() {
                report.in_office += 1;
            }
            if t.valid_from.is_none() {
                report.start_unknown += 1;
            }
            if !t.end_known {
                report.end_unknown += 1;
            }
            sqlx::query(
                "INSERT INTO civic.place_tenures
                   (office_kind, pcode, seq, name, person_key, valid_from, valid_to, end_known, ended_by,
                    evidence_doc, evidence_page, evidence_quote,
                    end_evidence_doc, end_evidence_page, end_evidence_quote)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)",
            )
            .bind(kind)
            .bind(pcode)
            .bind(i32::try_from(i + 1).unwrap_or(1))
            .bind(&t.name)
            .bind(&t.person_key)
            .bind(t.valid_from)
            .bind(t.valid_to)
            .bind(t.end_known)
            .bind(t.ended_by)
            .bind(t.evidence.as_ref().map(|e| e.0.clone()))
            .bind(t.evidence.as_ref().and_then(|e| e.1))
            .bind(t.evidence.as_ref().and_then(|e| e.2.clone()))
            .bind(t.end_evidence.as_ref().map(|e| e.0.clone()))
            .bind(t.end_evidence.as_ref().and_then(|e| e.1))
            .bind(t.end_evidence.as_ref().and_then(|e| e.2.clone()))
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    report.rows_waiting = sqlx::query_scalar(
        "SELECT count(*) FROM civic.place_office_rows WHERE status = 'needs_review'",
    )
    .fetch_one(pool)
    .await?;
    Ok(report)
}

// ───────────────────────────── issuers ──────────────────────────────────────

#[derive(Debug, Default, Serialize)]
pub struct IssuersReport {
    /// Gazettes whose row was derived in this run.
    pub derived: usize,
    pub with_issuer: usize,
    pub ministries: usize,
    /// Ministries matched to a heading of the structure in force.
    pub ministries_resolved: usize,
    /// Bodies matched to an institution of the civic record.
    pub entities_resolved: usize,
    pub by_kind: BTreeMap<String, usize>,
}

#[derive(sqlx::FromRow)]
struct TitleRow {
    doc_id: String,
    issued_on: NaiveDate,
    title: String,
    title_hash: String,
}

/// Derives `civic.gazette_issuers` for the gazettes that have no row yet or
/// whose title changed; `all` derives every gazette again (after the ministry
/// structures or the institutions changed).
pub async fn issuers(pool: &PgPool, all: bool) -> Result<IssuersReport> {
    let structures = Structures::load(pool).await?;
    let no_aliases = OfficeAliases::default();
    let families: HashMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT portfolio_key, family_key FROM civic.portfolio_families",
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    let entities: BTreeSet<String> = sqlx::query_scalar("SELECT entity_key FROM civic.entities")
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
    let rows: Vec<TitleRow> = sqlx::query_as(
        "SELECT d.doc_id, d.issued_on, d.title ->> 'en' AS title, md5(d.title ->> 'en') AS title_hash
           FROM docs.documents d
           LEFT JOIN civic.gazette_issuers g ON g.doc_id = d.doc_id
          WHERE d.collection = 'lk-gazette-extraordinary' AND d.title ->> 'en' IS NOT NULL
            AND ($1 OR g.doc_id IS NULL OR g.title_hash <> md5(d.title ->> 'en'))
          ORDER BY d.doc_id",
    )
    .bind(all)
    .fetch_all(pool)
    .await?;

    let mut report = IssuersReport::default();
    for chunk in rows.chunks(2000) {
        let (mut ids, mut hashes) = (Vec::new(), Vec::new());
        let (mut printed, mut keys, mut kinds) = (Vec::new(), Vec::new(), Vec::new());
        let (mut portfolios, mut fams, mut ents) = (Vec::new(), Vec::new(), Vec::new());
        for r in chunk {
            report.derived += 1;
            let issuer = issuer_of(&r.title);
            let mut portfolio: Option<String> = None;
            let mut entity: Option<String> = None;
            if let Some(i) = &issuer {
                report.with_issuer += 1;
                *report.by_kind.entry(i.kind.to_owned()).or_default() += 1;
                if i.kind == "ministry" {
                    report.ministries += 1;
                    if let Some(t) = minister_title(&i.printed) {
                        let m = structures.resolve(&t, r.issued_on, &no_aliases);
                        // the words of the heading, exactly; a close match is not taken
                        if m.how == Some("exact") {
                            portfolio = m.portfolio_key;
                            report.ministries_resolved += 1;
                        }
                    }
                } else {
                    // the institutions are listed as "Department of X"; the
                    // titles also print "X Department"
                    let k = if i.key == "land-title-settlement-department" {
                        "department-of-land-title-settlement".to_owned()
                    } else {
                        entity_key(
                            &i.printed
                                .replace("Dept.", "Department")
                                .replace("Dept ", "Department "),
                        )
                    };
                    let swapped = k
                        .strip_suffix("-department")
                        .map(|rest| format!("department-of-{rest}"));
                    if entities.contains(&k) {
                        entity = Some(k);
                    } else if let Some(sw) = swapped.filter(|sw| entities.contains(sw)) {
                        entity = Some(sw);
                    }
                    if entity.is_some() {
                        report.entities_resolved += 1;
                    }
                }
            }
            ids.push(r.doc_id.clone());
            hashes.push(r.title_hash.clone());
            printed.push(issuer.as_ref().map(|i| i.printed.clone()));
            keys.push(issuer.as_ref().map(|i| i.key.clone()));
            kinds.push(issuer.as_ref().map(|i| i.kind.to_owned()));
            fams.push(portfolio.as_ref().and_then(|p| families.get(p).cloned()));
            portfolios.push(portfolio);
            ents.push(entity);
        }
        sqlx::query(
            "INSERT INTO civic.gazette_issuers
               (doc_id, title_hash, issuer, issuer_key, body_kind, portfolio_key, family_key, entity_key)
             SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[],
                                  $7::text[], $8::text[])
             ON CONFLICT (doc_id) DO UPDATE SET
               title_hash = EXCLUDED.title_hash, issuer = EXCLUDED.issuer, issuer_key = EXCLUDED.issuer_key,
               body_kind = EXCLUDED.body_kind, portfolio_key = EXCLUDED.portfolio_key,
               family_key = EXCLUDED.family_key, entity_key = EXCLUDED.entity_key, derived_at = now()",
        )
        .bind(&ids)
        .bind(&hashes)
        .bind(&printed)
        .bind(&keys)
        .bind(&kinds)
        .bind(&portfolios)
        .bind(&fams)
        .bind(&ents)
        .execute(pool)
        .await?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(act: &str, name: &str, date: &str, doc: &str) -> Event {
        Event {
            doc_id: doc.to_owned(),
            act: act.to_owned(),
            office_kind: "governor".to_owned(),
            pcode: "LK6".to_owned(),
            name: name.to_owned(),
            effective_date: NaiveDate::parse_from_str(date, "%Y-%m-%d").expect("date"),
            page: Some(1),
            quote: None,
            person_key: None,
        }
    }

    fn d(s: &str) -> Option<NaiveDate> {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
    }

    #[test]
    fn a_resignation_closes_the_term_under_another_spelling() {
        let (t, loose) = terms_of(&[
            ev("appoint", "Jeevan Thiyagarajah", "2021-10-11", "a"),
            ev("remove", "Jeevan Thiagarajah", "2023-05-15", "b"),
            ev("appoint", "P. S. M. Charles", "2023-05-17", "c"),
        ]);
        assert!(loose.is_empty());
        assert_eq!(t.len(), 2);
        assert_eq!(
            (t[0].valid_from, t[0].valid_to, t[0].ended_by),
            (d("2021-10-11"), d("2023-05-15"), Some("removed"))
        );
        assert_eq!(t[0].end_evidence.as_ref().map(|e| e.0.as_str()), Some("b"));
        assert_eq!((t[1].valid_from, t[1].valid_to), (d("2023-05-17"), None));
    }

    #[test]
    fn an_appointment_ends_the_term_before_it() {
        let (t, _) = terms_of(&[
            ev("appoint", "A. B. Silva", "2012-01-01", "a"),
            ev("appoint", "C. D. Perera", "2014-01-01", "b"),
            ev("appoint", "C. D. Perera", "2015-01-01", "c"),
        ]);
        assert_eq!(t.len(), 2);
        assert_eq!(
            (t[0].valid_to, t[0].ended_by, t[0].end_known),
            (d("2014-01-01"), Some("replaced"), true)
        );
        assert_eq!(t[1].valid_from, d("2014-01-01"));
    }

    #[test]
    fn what_the_archive_does_not_print_is_not_filled_in() {
        // the 2015 appointment has no readable text: its holder only shows
        // when he resigns, and the term before him ended on an unknown day
        let (t, loose) = terms_of(&[
            ev("appoint", "Tissa R. Balalla", "2012-10-08", "a"),
            ev("resign", "Amara Piyaseeli Ratnayake", "2018-04-12", "b"),
            ev("appoint", "K. C. Logeswaran", "2018-04-12", "b"),
        ]);
        assert_eq!(loose.len(), 1);
        assert_eq!(t.len(), 3);
        assert_eq!(
            (t[0].valid_to, t[0].end_known, t[0].ended_by),
            (d("2018-04-12"), false, Some("unknown"))
        );
        assert_eq!(
            (t[1].valid_from, t[1].valid_to, t[1].ended_by),
            (None, d("2018-04-12"), Some("resigned"))
        );
        assert_eq!((t[2].valid_from, t[2].valid_to), (d("2018-04-12"), None));
    }

    #[test]
    fn province_names_fold_to_one_key() {
        assert_eq!(province_key("North Western Province"), "north western");
        assert_eq!(province_key("North-Western"), "north western");
    }
}

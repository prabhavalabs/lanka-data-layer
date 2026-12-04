//! Government linked to places (13 §2.5): who holds the offices of a place,
//! what the gazettes say about it, and which bodies issue them.
//!
//! Everything joins on p-codes: `civic.place_tenures.pcode`,
//! `docs.documents.place_codes` (the places a title names, with their
//! ancestors) and `geo.units.code`. Names are only ever shown.
//!
//! The privacy rule of §1.5 holds here by construction: a gazette is shown
//! with its title, number, date and kind, never with body text, and the
//! issuers are bodies (ministries, departments, councils), never people. The
//! only people are holders of public office (Provincial Governors and Chief
//! Secretaries), as the Presidential Secretariat gazettes print them.

use chrono::{Datelike, NaiveDate};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::civic_offices::Evidence;
use crate::docs_search::kind_label;
use crate::{CoreError, CoreResult};

const SCHEME: &str = "admin";
/// How many gazettes of each kind `recent` holds.
const RECENT_PER_KIND: i64 = 3;
/// How many issuing bodies are listed.
const ISSUERS: i64 = 12;

#[derive(Debug, Clone, Serialize, ToSchema, FromRow, PartialEq, Eq)]
pub struct PlaceRef {
    pub pcode: String,
    /// 1 province, 2 district, 3 divisional secretariat.
    pub level: i16,
    pub name: String,
    pub name_si: Option<String>,
    pub name_ta: Option<String>,
}

/// One term of a place-bound office.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceTerm {
    /// As the gazette prints it, honorifics dropped.
    pub name: String,
    /// Set when the name is a person of the civic record (`/v2/civic/persons/{key}`).
    pub person_key: Option<String>,
    /// null: the start is not in the archive (it begins in 2010, and a few
    /// gazettes have no readable text).
    pub from: Option<NaiveDate>,
    /// null: in office, as far as the gazettes say.
    pub to: Option<NaiveDate>,
    /// false: `to` is the day by which the term had ended, not the day it ended.
    pub end_known: bool,
    /// `resigned`, `removed`, `replaced` (the next appointment), `unknown`.
    pub ended_by: Option<String>,
    pub in_office: bool,
    pub evidence: Option<Evidence>,
    pub end_evidence: Option<Evidence>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceOffice {
    /// `governor` or `chief_secretary`.
    pub office_kind: String,
    /// The place the office is of: the place asked for, or its province.
    pub place: PlaceRef,
    /// `self` or `ancestor`.
    pub scope: String,
    /// The holder today, when the last gazetted term is still open.
    pub holder: Option<PlaceTerm>,
    /// Every term, newest first (the holder included).
    pub terms: Vec<PlaceTerm>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct KindCount {
    pub kind: String,
    pub label: String,
    pub count: i64,
    /// true: title, number, date and place only (13 §1.5).
    pub restricted: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct YearCount {
    pub year: i32,
    pub count: i64,
    /// Of `count`, the gazettes of the title-only kinds.
    pub restricted: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceGazette {
    pub doc_id: String,
    /// `2412/08`
    pub number: Option<String>,
    pub issued_on: NaiveDate,
    /// The English title as published; never body text.
    pub title: Option<String>,
    /// null when the publisher only repeated the English title.
    pub title_si: Option<String>,
    pub title_ta: Option<String>,
    pub kind: String,
    pub restricted: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceGazettes {
    pub total: i64,
    /// Of `total`, the gazettes found by title, number, date and place only.
    pub restricted: i64,
    pub by_kind: Vec<KindCount>,
    /// One entry per year from the first to the last gazette, gaps as zero.
    pub by_year: Vec<YearCount>,
    /// The newest gazettes of each kind (at most 3 per kind), newest first.
    pub recent: Vec<PlaceGazette>,
    /// The search for all of them: `/v2/gazettes?place=<pcode>`.
    pub search: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceIssuer {
    /// `family:<family_key>`, `entity:<entity_key>` or the folded name.
    pub key: String,
    /// The name as the newest gazette prints it (the ministry's current name
    /// when it is a ministry of the civic record).
    pub label: String,
    /// `ministry`, `department`, `presidential_secretariat`, `elections`, `provincial`,
    /// `district_secretariat`, `divisional_secretariat`, `local_authority`, `other`.
    pub body_kind: String,
    pub count: i64,
    pub last_issued: NaiveDate,
    /// The ministry over its renames, when the name matched a ministry exactly.
    pub family_key: Option<String>,
    /// The ministry's heading in the structure in force on `at` (the newest gazette).
    pub portfolio_key: Option<String>,
    pub at: Option<NaiveDate>,
    /// The institution of the civic record, when the name matched one exactly.
    pub entity_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceIssuers {
    /// Gazettes about the place whose title opens with a body.
    pub named: i64,
    /// The bodies with the most gazettes about the place.
    pub items: Vec<PlaceIssuer>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceGovernment {
    pub place: PlaceRef,
    /// The units above it, province first.
    pub ancestors: Vec<PlaceRef>,
    /// The offices of the place and of its province that are filled by gazette.
    pub offices: Vec<PlaceOffice>,
    /// Offices of this place that exist but are not appointed by gazette, so
    /// no holder can be shown: `district_secretary`, `divisional_secretary`.
    pub not_gazetted: Vec<String>,
    pub gazettes: PlaceGazettes,
    pub issuers: PlaceIssuers,
    /// The first day the gazette archive covers.
    pub archive_from: Option<NaiveDate>,
}

/// A p-code as stored, or `None` when it cannot be one.
#[must_use]
pub fn normalise_pcode(input: &str) -> Option<String> {
    let c = input.trim().to_ascii_uppercase();
    let ok = (3..=12).contains(&c.len())
        && c.starts_with("LK")
        && c[2..].bytes().all(|b| b.is_ascii_digit());
    ok.then_some(c)
}

async fn unit(pool: &PgPool, pcode: &str) -> CoreResult<(PlaceRef, Vec<PlaceRef>)> {
    let place: Option<PlaceRef> = sqlx::query_as(
        "SELECT code AS pcode, level, name_en AS name, name_si, name_ta FROM geo.units
          WHERE scheme_id = $1 AND code = $2",
    )
    .bind(SCHEME)
    .bind(pcode)
    .fetch_optional(pool)
    .await?;
    let Some(place) = place else {
        return Err(CoreError::not_found(format!("no admin unit {pcode:?}")));
    };
    if !(1..=3).contains(&place.level) {
        return Err(CoreError::not_found(format!(
            "government is linked to provinces, districts and divisional secretariats (levels 1 to 3); {pcode} is level {}",
            place.level
        )));
    }
    let ancestors: Vec<PlaceRef> = sqlx::query_as(
        "SELECT a.code AS pcode, a.level, a.name_en AS name, a.name_si, a.name_ta
           FROM geo.units u JOIN geo.units a ON a.key = ANY(u.anc_keys)
          WHERE u.scheme_id = $1 AND u.code = $2 AND a.level >= 1
          ORDER BY a.level",
    )
    .bind(SCHEME)
    .bind(pcode)
    .fetch_all(pool)
    .await?;
    Ok((place, ancestors))
}

#[derive(FromRow)]
struct TermRow {
    office_kind: String,
    pcode: String,
    name: String,
    person_key: Option<String>,
    valid_from: Option<NaiveDate>,
    valid_to: Option<NaiveDate>,
    end_known: bool,
    ended_by: Option<String>,
    evidence_doc: Option<String>,
    evidence_number: Option<String>,
    evidence_page: Option<i32>,
    evidence_quote: Option<String>,
    end_evidence_doc: Option<String>,
    end_evidence_number: Option<String>,
    end_evidence_page: Option<i32>,
    end_evidence_quote: Option<String>,
}

const TERM_SELECT: &str = "SELECT t.office_kind, t.pcode, t.name, t.person_key, t.valid_from, t.valid_to, t.end_known, t.ended_by,
        t.evidence_doc, e.number || COALESCE('/' || e.sub_number, '') AS evidence_number,
        t.evidence_page, t.evidence_quote,
        t.end_evidence_doc, x.number || COALESCE('/' || x.sub_number, '') AS end_evidence_number,
        t.end_evidence_page, t.end_evidence_quote
   FROM civic.place_tenures t
   LEFT JOIN docs.documents e ON e.doc_id = t.evidence_doc
   LEFT JOIN docs.documents x ON x.doc_id = t.end_evidence_doc";

fn term(r: TermRow) -> PlaceTerm {
    let ev = |doc: Option<String>, number: Option<String>, page, quote| {
        doc.map(|doc_id| Evidence {
            doc_id,
            number,
            page,
            quote,
        })
    };
    PlaceTerm {
        in_office: r.valid_to.is_none(),
        evidence: ev(
            r.evidence_doc,
            r.evidence_number,
            r.evidence_page,
            r.evidence_quote,
        ),
        end_evidence: ev(
            r.end_evidence_doc,
            r.end_evidence_number,
            r.end_evidence_page,
            r.end_evidence_quote,
        ),
        name: r.name,
        person_key: r.person_key,
        from: r.valid_from,
        to: r.valid_to,
        end_known: r.end_known,
        ended_by: r.ended_by,
    }
}

async fn offices(
    pool: &PgPool,
    place: &PlaceRef,
    ancestors: &[PlaceRef],
) -> CoreResult<Vec<PlaceOffice>> {
    // the offices filled by gazette are provincial: the place's own when it
    // is a province, else its province's
    let mut chain: Vec<&PlaceRef> = vec![place];
    chain.extend(ancestors.iter());
    let codes: Vec<String> = chain.iter().map(|p| p.pcode.clone()).collect();
    let rows: Vec<TermRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{TERM_SELECT} WHERE t.pcode = ANY($1)
          ORDER BY t.office_kind DESC, t.pcode, t.seq DESC"
    )))
    .bind(&codes)
    .fetch_all(pool)
    .await?;
    let mut out: Vec<PlaceOffice> = Vec::new();
    for r in rows {
        let Some(of) = chain.iter().find(|p| p.pcode == r.pcode) else {
            continue;
        };
        let (kind, pcode) = (r.office_kind.clone(), r.pcode.clone());
        let t = term(r);
        match out
            .iter_mut()
            .find(|o| o.office_kind == kind && o.place.pcode == pcode)
        {
            Some(o) => o.terms.push(t),
            None => out.push(PlaceOffice {
                office_kind: kind,
                place: (*of).clone(),
                scope: if pcode == place.pcode {
                    "self"
                } else {
                    "ancestor"
                }
                .to_owned(),
                holder: None,
                terms: vec![t],
            }),
        }
    }
    for o in &mut out {
        o.holder = o.terms.first().filter(|t| t.in_office).cloned();
    }
    Ok(out)
}

async fn gazettes(pool: &PgPool, pcode: &str) -> CoreResult<PlaceGazettes> {
    let codes = vec![pcode.to_owned()];
    let kinds: Vec<(String, i64, bool)> = sqlx::query_as(
        "SELECT COALESCE(d.kind, 'other'), count(*), NOT bool_or(d.body_searchable)
           FROM docs.documents d
          WHERE d.place_codes @> $1 AND d.withdrawn_at IS NULL
          GROUP BY 1 ORDER BY 2 DESC, 1",
    )
    .bind(&codes)
    .fetch_all(pool)
    .await?;
    let years: Vec<(i32, i64, i64)> = sqlx::query_as(
        "SELECT EXTRACT(YEAR FROM d.issued_on)::int, count(*), count(*) FILTER (WHERE NOT d.body_searchable)
           FROM docs.documents d
          WHERE d.place_codes @> $1 AND d.withdrawn_at IS NULL
          GROUP BY 1 ORDER BY 1",
    )
    .bind(&codes)
    .fetch_all(pool)
    .await?;
    #[derive(FromRow)]
    struct Recent {
        doc_id: String,
        number: Option<String>,
        issued_on: NaiveDate,
        title: Option<String>,
        title_si: Option<String>,
        title_ta: Option<String>,
        kind: String,
        restricted: bool,
    }
    let recent: Vec<Recent> = sqlx::query_as(
        "SELECT doc_id, number, issued_on, title, title_si, title_ta, kind, restricted FROM (
           SELECT d.doc_id, d.number || COALESCE('/' || d.sub_number, '') AS number, d.issued_on,
                  NULLIF(btrim(regexp_replace(d.title ->> 'en', '\\s+', ' ', 'g')), '') AS title,
                  NULLIF(btrim(regexp_replace(d.title ->> 'si', '\\s+', ' ', 'g')), '') AS title_si,
                  NULLIF(btrim(regexp_replace(d.title ->> 'ta', '\\s+', ' ', 'g')), '') AS title_ta,
                  COALESCE(d.kind, 'other') AS kind, NOT d.body_searchable AS restricted,
                  row_number() OVER (PARTITION BY COALESCE(d.kind, 'other') ORDER BY d.issued_on DESC, d.doc_id DESC) AS rn
             FROM docs.documents d
            WHERE d.place_codes @> $1 AND d.withdrawn_at IS NULL) x
          WHERE rn <= $2
          ORDER BY issued_on DESC, doc_id DESC",
    )
    .bind(&codes)
    .bind(RECENT_PER_KIND)
    .fetch_all(pool)
    .await?;

    let total: i64 = kinds.iter().map(|k| k.1).sum();
    let restricted: i64 = years.iter().map(|y| y.2).sum();
    let mut by_year = Vec::new();
    if let (Some(first), Some(last)) = (years.first(), years.last()) {
        for y in first.0..=last.0 {
            let hit = years.iter().find(|r| r.0 == y);
            by_year.push(YearCount {
                year: y,
                count: hit.map_or(0, |r| r.1),
                restricted: hit.map_or(0, |r| r.2),
            });
        }
    }
    Ok(PlaceGazettes {
        total,
        restricted,
        by_kind: kinds
            .into_iter()
            .map(|(kind, count, restricted)| KindCount {
                label: kind_label(&kind).to_owned(),
                kind,
                count,
                restricted,
            })
            .collect(),
        by_year,
        recent: recent
            .into_iter()
            .map(|r| PlaceGazette {
                // the publisher fills si and ta with the English title
                title_si: r.title_si.filter(|s| Some(s) != r.title.as_ref()),
                title_ta: r.title_ta.filter(|s| Some(s) != r.title.as_ref()),
                doc_id: r.doc_id,
                number: r.number,
                issued_on: r.issued_on,
                title: r.title,
                kind: r.kind,
                restricted: r.restricted,
            })
            .collect(),
        search: format!("/v2/gazettes?place={pcode}"),
    })
}

async fn issuers(pool: &PgPool, pcode: &str) -> CoreResult<PlaceIssuers> {
    let codes = vec![pcode.to_owned()];
    #[derive(FromRow)]
    struct Row {
        key: String,
        label: String,
        body_kind: String,
        count: i64,
        last_issued: NaiveDate,
        family_key: Option<String>,
        family_label: Option<String>,
        portfolio_key: Option<String>,
        entity_key: Option<String>,
        named: i64,
    }
    // one group per body: a ministry over its renames, an institution, or
    // the folded name; the label and the heading are those of the newest gazette
    let rows: Vec<Row> = sqlx::query_as(
        "WITH g AS (
           SELECT COALESCE('family:' || i.family_key, 'entity:' || i.entity_key, i.issuer_key) AS key,
                  i.issuer, i.body_kind, i.family_key, i.portfolio_key, i.entity_key, d.issued_on, d.doc_id
             FROM docs.documents d JOIN civic.gazette_issuers i ON i.doc_id = d.doc_id
            WHERE d.place_codes @> $1 AND d.withdrawn_at IS NULL AND i.issuer_key IS NOT NULL),
         agg AS (
           SELECT key, count(*) AS count, max(issued_on) AS last_issued FROM g GROUP BY key),
         newest AS (
           SELECT DISTINCT ON (key) key, issuer, body_kind, family_key, portfolio_key, entity_key
             FROM g ORDER BY key, issued_on DESC, doc_id DESC)
         SELECT a.key, n.issuer AS label, n.body_kind, a.count, a.last_issued, n.family_key,
                (SELECT f.label FROM civic.portfolio_families f
                  WHERE f.family_key = n.family_key ORDER BY f.first_seen DESC LIMIT 1) AS family_label,
                n.portfolio_key, n.entity_key, (SELECT count(*) FROM g) AS named
           FROM agg a JOIN newest n USING (key)
          ORDER BY a.count DESC, a.last_issued DESC, a.key
          LIMIT $2",
    )
    .bind(&codes)
    .bind(ISSUERS)
    .fetch_all(pool)
    .await?;
    Ok(PlaceIssuers {
        named: rows.first().map_or(0, |r| r.named),
        items: rows
            .into_iter()
            .map(|r| PlaceIssuer {
                label: r
                    .family_label
                    .map_or(r.label, |l| format!("Ministry of {l}")),
                at: r.portfolio_key.as_ref().map(|_| r.last_issued),
                key: r.key,
                body_kind: r.body_kind,
                count: r.count,
                last_issued: r.last_issued,
                family_key: r.family_key,
                portfolio_key: r.portfolio_key,
                entity_key: r.entity_key,
            })
            .collect(),
    })
}

/// Who governs a place and what the government has said about it.
pub async fn place_government(pool: &PgPool, pcode: &str) -> CoreResult<PlaceGovernment> {
    let (place, ancestors) = unit(pool, pcode).await?;
    let offices = offices(pool, &place, &ancestors).await?;
    let gazettes = gazettes(pool, &place.pcode).await?;
    let issuers = issuers(pool, &place.pcode).await?;
    let archive_from: Option<NaiveDate> = sqlx::query_scalar(
        "SELECT min(issued_on) FROM docs.documents WHERE collection = 'lk-gazette-extraordinary' AND withdrawn_at IS NULL",
    )
    .fetch_one(pool)
    .await?;
    let not_gazetted = match place.level {
        2 => vec!["district_secretary".to_owned()],
        3 => vec![
            "divisional_secretary".to_owned(),
            "district_secretary".to_owned(),
        ],
        _ => Vec::new(),
    };
    Ok(PlaceGovernment {
        place,
        ancestors,
        offices,
        not_gazetted,
        gazettes,
        issuers,
        archive_from,
    })
}

// ───────────────────────────── the reverse: a ministry's places ─────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct IssuerPlace {
    #[serde(flatten)]
    pub place: PlaceRef,
    pub count: i64,
    pub last_issued: NaiveDate,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FamilyPlaces {
    pub family_key: String,
    /// Gazettes whose title opens with this ministry (under any of its names).
    pub gazettes: i64,
    /// Of those, the gazettes whose title names a place.
    pub placed: i64,
    pub first_year: Option<i32>,
    pub last_year: Option<i32>,
    /// Provinces and districts by the number of this ministry's gazettes about
    /// them (a gazette about a division counts for its district and province).
    pub places: Vec<IssuerPlace>,
}

/// Where a ministry acts: the provinces and districts its gazettes name.
pub async fn family_places(pool: &PgPool, family: &str) -> CoreResult<FamilyPlaces> {
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM civic.portfolio_families WHERE family_key = $1)",
    )
    .bind(family)
    .fetch_one(pool)
    .await?;
    if !known {
        return Err(CoreError::not_found(format!(
            "no ministry family {family:?}"
        )));
    }
    let (gazettes, placed, first, last): (i64, i64, Option<NaiveDate>, Option<NaiveDate>) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE cardinality(d.place_codes) > 0), min(d.issued_on), max(d.issued_on)
           FROM civic.gazette_issuers i JOIN docs.documents d ON d.doc_id = i.doc_id
          WHERE i.family_key = $1 AND d.withdrawn_at IS NULL",
    )
    .bind(family)
    .fetch_one(pool)
    .await?;
    #[derive(FromRow)]
    struct Row {
        pcode: String,
        level: i16,
        name: String,
        name_si: Option<String>,
        name_ta: Option<String>,
        count: i64,
        last_issued: NaiveDate,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT u.code AS pcode, u.level, u.name_en AS name, u.name_si, u.name_ta, c.count, c.last_issued
           FROM (SELECT pc, count(*) AS count, max(d.issued_on) AS last_issued
                   FROM civic.gazette_issuers i JOIN docs.documents d ON d.doc_id = i.doc_id,
                        unnest(d.place_codes) AS pc
                  WHERE i.family_key = $1 AND d.withdrawn_at IS NULL
                  GROUP BY pc) c
           JOIN geo.units u ON u.scheme_id = $2 AND u.code = c.pc AND u.level IN (1, 2)
          ORDER BY u.level DESC, c.count DESC, u.code
          LIMIT 40",
    )
    .bind(family)
    .bind(SCHEME)
    .fetch_all(pool)
    .await?;
    Ok(FamilyPlaces {
        family_key: family.to_owned(),
        gazettes,
        placed,
        first_year: first.map(|d| d.year()),
        last_year: last.map(|d| d.year()),
        places: rows
            .into_iter()
            .map(|r| IssuerPlace {
                place: PlaceRef {
                    pcode: r.pcode,
                    level: r.level,
                    name: r.name,
                    name_si: r.name_si,
                    name_ta: r.name_ta,
                },
                count: r.count,
                last_issued: r.last_issued,
            })
            .collect(),
    })
}

// ───────────────────────────── the reverse: a person's places ───────────────

/// A place-bound office a person of the civic record held.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PersonPlaceOffice {
    pub office_kind: String,
    pub place: PlaceRef,
    #[serde(flatten)]
    pub term: PlaceTerm,
}

/// The place-bound offices of a person, oldest first (empty for most).
pub async fn person_places(pool: &PgPool, person_key: &str) -> CoreResult<Vec<PersonPlaceOffice>> {
    let rows: Vec<TermRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{TERM_SELECT} WHERE t.person_key = $1 ORDER BY COALESCE(t.valid_from, t.valid_to), t.pcode"
    )))
    .bind(person_key)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let codes: Vec<String> = rows.iter().map(|r| r.pcode.clone()).collect();
    let places: Vec<PlaceRef> = sqlx::query_as(
        "SELECT code AS pcode, level, name_en AS name, name_si, name_ta FROM geo.units
          WHERE scheme_id = $1 AND code = ANY($2)",
    )
    .bind(SCHEME)
    .bind(&codes)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let place = places.iter().find(|p| p.pcode == r.pcode)?.clone();
            Some(PersonPlaceOffice {
                office_kind: r.office_kind.clone(),
                place,
                term: term(r),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcodes_are_upper_cased_and_names_refused() {
        assert_eq!(normalise_pcode(" lk32 ").as_deref(), Some("LK32"));
        assert_eq!(normalise_pcode("Matara"), None);
        assert_eq!(normalise_pcode("LK"), None);
    }
}

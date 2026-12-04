//! `lanka civic appointments review` (13 §2.4): what a person has to look at,
//! as YAML. Everything here is a row or a tenure the software could not settle:
//! a name that matched nobody (or two people), a title no heading matched, a
//! notice whose names and offices did not pair, a resignation that closes
//! nothing, a tenure carried over a renamed ministry.

use anyhow::Result;
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Serialize)]
pub struct Summary {
    pub rows: i64,
    pub rows_validated: i64,
    pub rows_needs_review: i64,
    pub rows_rejected: i64,
    pub tenures: i64,
    pub tenures_validated: i64,
    pub tenures_needs_review: i64,
    pub tenures_contested: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct NameItem {
    pub name: String,
    pub rows: i64,
    pub first: NaiveDate,
    pub candidates: Vec<String>,
    pub seen_in: Vec<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TitleItem {
    pub title: String,
    pub rows: i64,
    pub first: NaiveDate,
    pub last: NaiveDate,
    pub seen_in: Vec<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct NoticeItem {
    pub doc_id: String,
    pub notice: i32,
    pub problem: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EndItem {
    pub doc_id: String,
    pub act: String,
    pub effective: NaiveDate,
    pub name: String,
    pub title: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TenureItem {
    pub office: String,
    pub person: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub why: String,
    pub evidence: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Review {
    pub summary: Summary,
    /// Names matching nobody, or more than one person (see `person-suggestions.yaml`).
    pub names_to_decide: Vec<NameItem>,
    /// Cabinet titles no heading of the structure in force matched (add them to `offices.yaml`).
    pub titles_to_map: Vec<TitleItem>,
    pub notices_not_paired: Vec<NoticeItem>,
    /// Resignations and removals that closed no open tenure.
    pub ends_without_a_tenure: Vec<EndItem>,
    pub tenures_to_check: Vec<TenureItem>,
}

pub async fn review(pool: &PgPool) -> Result<Review> {
    let one =
        |q: &'static str| async move { sqlx::query_scalar::<_, i64>(q).fetch_one(pool).await };
    let summary = Summary {
        rows: one("SELECT count(*) FROM civic.appointment_rows").await?,
        rows_validated: one("SELECT count(*) FROM civic.appointment_rows WHERE status = 'validated'").await?,
        rows_needs_review: one("SELECT count(*) FROM civic.appointment_rows WHERE status = 'needs_review'").await?,
        rows_rejected: one("SELECT count(*) FROM civic.appointment_rows WHERE status = 'rejected'").await?,
        tenures: one("SELECT count(*) FROM civic.tenures WHERE office_key ~ '^(minister|non-cabinet-minister|state-minister|deputy-minister):'").await?,
        tenures_validated: one("SELECT count(*) FROM civic.tenures WHERE office_key ~ '^(minister|non-cabinet-minister|state-minister|deputy-minister):' AND status IN ('validated','approved')").await?,
        tenures_needs_review: one("SELECT count(*) FROM civic.tenures WHERE office_key ~ '^(minister|non-cabinet-minister|state-minister|deputy-minister):' AND status = 'needs_review'").await?,
        tenures_contested: one("SELECT count(*) FROM civic.tenures WHERE office_key ~ '^(minister|non-cabinet-minister|state-minister|deputy-minister):' AND contested").await?,
    };
    let names_to_decide = sqlx::query_as::<_, NameItem>(
        "SELECT name_printed AS name, count(*) AS rows, min(effective_date) AS first,
                COALESCE(array_agg(DISTINCT c) FILTER (WHERE c IS NOT NULL), '{}') AS candidates,
                (array_agg(DISTINCT doc_id))[1:3] AS seen_in
         FROM civic.appointment_rows r LEFT JOIN LATERAL unnest(r.person_candidates) c ON true
         WHERE name_printed IS NOT NULL AND person_key IS NULL AND status <> 'rejected'
         GROUP BY name_printed ORDER BY count(*) DESC, name_printed",
    )
    .fetch_all(pool)
    .await?;
    let titles_to_map = sqlx::query_as::<_, TitleItem>(
        "SELECT title_printed AS title, count(*) AS rows, min(effective_date) AS first, max(effective_date) AS last,
                (array_agg(DISTINCT doc_id))[1:3] AS seen_in
         FROM civic.appointment_rows
         WHERE rank = 'cabinet_minister' AND office_key IS NULL AND act <> 'dissolve' AND status <> 'rejected'
         GROUP BY title_printed ORDER BY count(*) DESC, title_printed",
    )
    .fetch_all(pool)
    .await?;
    let notices_not_paired = sqlx::query_as::<_, NoticeItem>(
        "SELECT DISTINCT doc_id, notice, c ->> 'detail' AS problem
         FROM civic.appointment_rows r, jsonb_array_elements(r.checks) c
         WHERE c ->> 'check' = 'notice_complete' AND (c ->> 'ok')::boolean = false
         ORDER BY doc_id, notice",
    )
    .fetch_all(pool)
    .await?;
    let ends_without_a_tenure = sqlx::query_as::<_, EndItem>(
        "SELECT r.doc_id, r.act, r.effective_date AS effective, r.name_printed AS name, r.title_printed AS title
         FROM civic.appointment_rows r
         WHERE r.act IN ('resign', 'remove') AND r.person_key IS NOT NULL AND r.office_key IS NOT NULL
           AND r.status <> 'rejected'
           AND NOT EXISTS (SELECT 1 FROM civic.tenures t
                           WHERE t.person_key = r.person_key AND t.end_evidence_doc = r.doc_id)
         ORDER BY r.effective_date, r.doc_id",
    )
    .fetch_all(pool)
    .await?;
    let tenures_to_check = sqlx::query_as::<_, TenureItem>(
        "SELECT t.office_key AS office, t.person_key AS person, t.valid_from AS \"from\", t.valid_to AS \"to\",
                COALESCE((SELECT string_agg(c ->> 'check' || ': ' || (c ->> 'detail'), '; ')
                          FROM jsonb_array_elements(t.checks) c WHERE (c ->> 'ok')::boolean = false), 'review') AS why,
                t.evidence_doc AS evidence
         FROM civic.tenures t
         WHERE t.office_key ~ '^(minister|non-cabinet-minister|state-minister|deputy-minister):' AND t.status = 'needs_review'
         ORDER BY t.valid_from, t.office_key",
    )
    .fetch_all(pool)
    .await?;
    Ok(Review {
        summary,
        names_to_decide,
        titles_to_map,
        notices_not_paired,
        ends_without_a_tenure,
        tenures_to_check,
    })
}

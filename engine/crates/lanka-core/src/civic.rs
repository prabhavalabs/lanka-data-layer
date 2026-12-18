//! The civic record, read side (13 §2.1): ministries and the institutions in
//! their charge over time, and the archived gazettes they come from.
//!
//! Shared by the REST server (`/v2/civic/*`, `/v2/documents/{doc_id}`), the
//! `lanka civic show` command and the tests. Only `validated` and `approved`
//! instruments are served, except [`instruments`], which lists every kind and
//! status for the timeline.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::error::{CoreError, CoreResult};

/// Entities per page of [`entities`] at most.
pub const ENTITIES_MAX_LIMIT: i64 = 500;
pub const ENTITIES_DEFAULT_LIMIT: i64 = 50;

// ───────────────────────────── instruments ──────────────────────────────────

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct InstrumentRow {
    pub doc_id: String,
    /// `baseline` | `amendment`
    pub kind: String,
    pub effective_from: NaiveDate,
    /// The baseline an amendment amends.
    pub amends: Option<String>,
    pub head_of_state: Option<String>,
    /// The person behind `head_of_state` (`civic.persons`), set by `lanka civic seed`;
    /// null when the name is missing or matches nobody in `persons.yaml`.
    pub head_of_state_key: Option<String>,
    /// `validated` | `needs_review` | `approved` | `rejected`
    pub status: String,
    /// Ministers (headings) parsed; for an applied amendment, the headings
    /// of the structure as amended; 0 for an amendment not applied.
    pub portfolios: i64,
    /// Institutions listed in Column II (as amended, for an amendment).
    pub institutions: i64,
    /// Changes an amendment makes, as read (0 for other kinds).
    pub changes: i64,
    /// Of those, the ones applied to the English schedule.
    pub changes_applied: i64,
    pub title: Option<String>,
    /// Gazette number, `2412/08`.
    pub number: Option<String>,
}

/// Every instrument, newest first, all kinds and statuses (for the timeline).
pub async fn instruments(pool: &PgPool) -> CoreResult<Vec<InstrumentRow>> {
    Ok(sqlx::query_as::<_, InstrumentRow>(
        "SELECT i.doc_id, i.kind, i.effective_from, i.amends, i.head_of_state, i.head_of_state_key, i.status,
                (SELECT count(*) FROM civic.portfolios p WHERE p.doc_id = i.doc_id) AS portfolios,
                (SELECT count(*) FROM civic.items t WHERE t.doc_id = i.doc_id AND t.col = 'institution') AS institutions,
                (SELECT count(*) FROM civic.amendment_changes c WHERE c.doc_id = i.doc_id) AS changes,
                (SELECT count(*) FROM civic.amendment_changes c WHERE c.doc_id = i.doc_id AND c.applied) AS changes_applied,
                d.title ->> 'en' AS title,
                CASE WHEN d.number IS NULL THEN NULL ELSE d.number || COALESCE('/' || d.sub_number, '') END AS number
         FROM civic.instruments i JOIN docs.documents d ON d.doc_id = i.doc_id
         ORDER BY i.effective_from DESC, i.doc_id DESC",
    )
    .fetch_all(pool)
    .await?)
}

// ───────────────────────────── structure at a date ──────────────────────────

pub use crate::civic_timeline::{
    Added, DiffCounts, Kept, Moved, PortfolioDiff, PortfolioSide, Removed, short_title,
};
use crate::civic_timeline::{Changes, Heading, Instrument, Listing, Ministry, Side, Step};

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct InstrumentRef {
    pub doc_id: String,
    pub effective_from: NaiveDate,
    pub number: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ComposedRef {
    pub doc_id: String,
    pub effective_from: NaiveDate,
    /// `baseline` | `supplement` | `amendment`
    pub kind: String,
}

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct AmendmentRef {
    pub doc_id: String,
    pub effective_from: NaiveDate,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TextItem {
    pub item_no: i32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct InstitutionItem {
    pub item_no: i32,
    pub text: String,
    pub entity_key: Option<String>,
    /// From `civic.entities` (after `lanka civic build`).
    pub kind: Option<String>,
    /// The gazette the line is printed in (in an amended structure, the
    /// amendment that inserted or reworded it, or an earlier gazette).
    pub doc_id: String,
    pub page: Option<i32>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PortfolioOut {
    /// The gazette this heading's title is printed in (the evidence for its page).
    pub doc_id: String,
    pub seq: i32,
    /// As printed: `Minister of Defence`.
    pub title: String,
    /// Without `Minister of`: `Defence`.
    pub short_title: String,
    pub portfolio_key: String,
    pub page: Option<i32>,
    pub functions: Vec<TextItem>,
    pub institutions: Vec<InstitutionItem>,
    pub laws: Vec<TextItem>,
    /// Who held the ministry on the date: `holder_state`, `holder`, `deputies`, ...
    /// (13 §2.4). Absent from [`structure`], filled by [`structure_with_holders`].
    #[serde(flatten)]
    pub holders: Option<crate::civic_ministers::PortfolioHolders>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Structure {
    pub at: NaiveDate,
    /// The latest gazette the structure is made of.
    pub instrument: InstrumentRef,
    /// Every gazette it is made of: one baseline or a run of supplements,
    /// then the amendments applied to it, oldest first.
    pub composed_of: Vec<ComposedRef>,
    /// Amendments to it, in force by `at`, that are not applied (not read
    /// yet, or waiting for review).
    pub amendments_since: Vec<AmendmentRef>,
    pub portfolios: Vec<PortfolioOut>,
    /// How many headings have a holder (absent from [`structure`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holders_coverage: Option<crate::civic_ministers::HoldersCoverage>,
}

/// The served structures over time (baselines, runs of supplements, and
/// applied amendments).
async fn steps(pool: &PgPool) -> CoreResult<Vec<Step>> {
    let insts: Vec<(String, String, NaiveDate)> = sqlx::query_as(
        "SELECT i.doc_id, i.kind, i.effective_from FROM civic.instruments i
         WHERE i.status IN ('validated', 'approved')
           AND (i.kind IN ('baseline', 'supplement')
                OR (i.kind = 'amendment' AND EXISTS (SELECT 1 FROM civic.portfolios p WHERE p.doc_id = i.doc_id)))",
    )
    .fetch_all(pool)
    .await?;
    let ids: Vec<String> = insts.iter().map(|i| i.0.clone()).collect();
    let heads: Vec<(String, i32, String)> = sqlx::query_as(
        "SELECT doc_id, seq, portfolio_key FROM civic.portfolios WHERE doc_id = ANY($1) ORDER BY doc_id, seq",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let list: Vec<Instrument> = insts
        .into_iter()
        .map(|(doc_id, kind, effective_from)| Instrument {
            headings: heads
                .iter()
                .filter(|h| h.0 == doc_id)
                .map(|h| Heading {
                    doc_id: doc_id.clone(),
                    seq: h.1,
                    portfolio_key: h.2.clone(),
                })
                .collect(),
            doc_id,
            kind,
            effective_from,
        })
        .collect();
    Ok(crate::civic_timeline::compose(&list))
}

/// The served structures as `(effective_from, latest gazette)`, oldest first:
/// the dates on which the structure in force changes (for `civic.eras`).
pub async fn structure_dates(pool: &PgPool) -> CoreResult<Vec<(NaiveDate, String)>> {
    Ok(steps(pool)
        .await?
        .into_iter()
        .map(|s| (s.effective_from, s.latest))
        .collect())
}

/// One served structure with its minister headings, for matching what the
/// appointment gazettes print (13 §2.4). No institutions or functions.
#[derive(Debug, Clone)]
pub struct StepHeadings {
    pub effective_from: NaiveDate,
    /// The latest gazette the structure is made of.
    pub latest: String,
    /// `(portfolio_key, printed title)`, in the order of the gazette.
    pub headings: Vec<(String, String)>,
}

/// The served structures over time, oldest first, with their headings.
pub async fn step_headings(pool: &PgPool) -> CoreResult<Vec<StepHeadings>> {
    let all = steps(pool).await?;
    let docs: Vec<String> = all
        .iter()
        .flat_map(|s| s.headings.iter().map(|h| h.doc_id.clone()))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let titles: Vec<(String, i32, String)> =
        sqlx::query_as("SELECT doc_id, seq, title FROM civic.portfolios WHERE doc_id = ANY($1)")
            .bind(&docs)
            .fetch_all(pool)
            .await?;
    Ok(all
        .into_iter()
        .map(|s| StepHeadings {
            effective_from: s.effective_from,
            latest: s.latest,
            headings: s
                .headings
                .iter()
                .filter_map(|h| {
                    titles
                        .iter()
                        .find(|t| t.0 == h.doc_id && t.1 == h.seq)
                        .map(|t| (h.portfolio_key.clone(), t.2.clone()))
                })
                .collect(),
        })
        .collect())
}

/// The first date a structure is served for, if any.
pub async fn earliest(pool: &PgPool) -> CoreResult<Option<NaiveDate>> {
    Ok(steps(pool).await?.first().map(|s| s.effective_from))
}

fn in_force(steps: &[Step], at: NaiveDate) -> CoreResult<&Step> {
    crate::civic_timeline::step_at(steps, at).ok_or_else(|| {
        let first = steps.first().map_or_else(
            || "no ministry schedule has been parsed yet".to_owned(),
            |s| format!("the earliest schedule is from {}", s.effective_from),
        );
        CoreError::not_found(format!("no ministry schedule in force on {at}: {first}"))
    })
}

pub(crate) async fn number_of(pool: &PgPool, doc_id: &str) -> CoreResult<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT CASE WHEN number IS NULL THEN NULL ELSE number || COALESCE('/' || sub_number, '') END
         FROM docs.documents WHERE doc_id = $1",
    )
    .bind(doc_id)
    .fetch_optional(pool)
    .await?
    .flatten())
}

#[derive(FromRow)]
struct ItemRow {
    doc_id: String,
    seq: i32,
    col: String,
    item_no: i32,
    text: String,
    entity_key: Option<String>,
    kind: Option<String>,
    printed_in: String,
    page: Option<i32>,
}

/// The ministries, with their functions, institutions and laws, in force on `at`.
pub async fn structure(pool: &PgPool, at: NaiveDate) -> CoreResult<Structure> {
    let all = steps(pool).await?;
    let step = in_force(&all, at)?;
    let docs: Vec<String> = step.composed.iter().map(|c| c.0.clone()).collect();
    let ports = sqlx::query_as::<_, (String, i32, String, String, Option<i32>, String)>(
        "SELECT doc_id, seq, title, portfolio_key, first_page, COALESCE(source_doc, doc_id)
         FROM civic.portfolios WHERE doc_id = ANY($1)",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    let items = sqlx::query_as::<_, ItemRow>(
        "SELECT t.doc_id, t.seq, t.col, t.item_no, t.text, t.entity_key, e.kind,
                COALESCE(t.source_doc, t.doc_id) AS printed_in, t.page
         FROM civic.items t LEFT JOIN civic.entities e ON e.entity_key = t.entity_key
         WHERE t.doc_id = ANY($1) ORDER BY t.doc_id, t.seq, t.col, t.item_no",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    let mut portfolios: Vec<PortfolioOut> = Vec::new();
    let mut pos: BTreeMap<(String, i32), usize> = BTreeMap::new();
    for h in &step.headings {
        if let Some((_, _, title, key, page, printed_in)) =
            ports.iter().find(|p| p.0 == h.doc_id && p.1 == h.seq)
        {
            pos.insert((h.doc_id.clone(), h.seq), portfolios.len());
            portfolios.push(PortfolioOut {
                doc_id: printed_in.clone(),
                seq: h.seq,
                title: title.clone(),
                short_title: short_title(title),
                portfolio_key: key.clone(),
                page: *page,
                functions: Vec::new(),
                institutions: Vec::new(),
                laws: Vec::new(),
                holders: None,
            });
        }
    }
    for it in items {
        let Some(&i) = pos.get(&(it.doc_id.clone(), it.seq)) else {
            continue;
        };
        let p = &mut portfolios[i];
        match it.col.as_str() {
            "function" => p.functions.push(TextItem {
                item_no: it.item_no,
                text: it.text,
            }),
            "institution" => p.institutions.push(InstitutionItem {
                item_no: it.item_no,
                text: it.text,
                entity_key: it.entity_key,
                kind: it.kind,
                doc_id: it.printed_in,
                page: it.page,
            }),
            _ => p.laws.push(TextItem {
                item_no: it.item_no,
                text: it.text,
            }),
        }
    }
    let first = step.composed.first().map_or(step.effective_from, |c| c.1);
    let amendments_since = sqlx::query_as::<_, AmendmentRef>(
        "SELECT i.doc_id, i.effective_from, d.title ->> 'en' AS title
         FROM civic.instruments i JOIN docs.documents d ON d.doc_id = i.doc_id
         WHERE i.kind = 'amendment' AND i.status <> 'rejected'
           AND i.amends = ANY($1) AND NOT (i.doc_id = ANY($1))
           AND i.effective_from > $2 AND i.effective_from <= $3
         ORDER BY i.effective_from, i.doc_id",
    )
    .bind(&docs)
    .bind(first)
    .bind(at)
    .fetch_all(pool)
    .await?;
    let kinds: BTreeMap<String, String> = sqlx::query_as::<_, (String, String)>(
        "SELECT doc_id, kind FROM civic.instruments WHERE doc_id = ANY($1)",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();
    Ok(Structure {
        at,
        instrument: InstrumentRef {
            doc_id: step.latest.clone(),
            effective_from: step.effective_from,
            number: number_of(pool, &step.latest).await?,
        },
        composed_of: step
            .composed
            .iter()
            .map(|(doc_id, effective_from)| ComposedRef {
                kind: kinds.get(doc_id).cloned().unwrap_or_default(),
                doc_id: doc_id.clone(),
                effective_from: *effective_from,
            })
            .collect(),
        amendments_since,
        portfolios,
        holders_coverage: None,
    })
}

/// [`structure`] with, on each heading, who held the ministry that day (13 §2.4).
pub async fn structure_with_holders(pool: &PgPool, at: NaiveDate) -> CoreResult<Structure> {
    let mut s = structure(pool, at).await?;
    let headings: Vec<crate::civic_ministers::HeadingRef> = s
        .portfolios
        .iter()
        .map(|p| crate::civic_ministers::HeadingRef {
            portfolio_key: p.portfolio_key.clone(),
            title: p.title.clone(),
        })
        .collect();
    let (mut by, _unmatched, coverage) =
        crate::civic_ministers::holders(pool, at, &headings).await?;
    for p in &mut s.portfolios {
        p.holders = by.remove(&p.portfolio_key);
    }
    s.holders_coverage = Some(coverage);
    Ok(s)
}

// ───────────────────────────── an amendment's changes ──────────────────────

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct ChangeRow {
    pub change_no: i32,
    /// `(2) (f)`: the clause and sub-clause as printed.
    pub clause: String,
    /// The heading as the clause names it.
    pub heading_no: Option<i32>,
    pub heading_title: Option<String>,
    /// `omit` | `insert` | `substitute` | `renumber` | `replace_column` |
    /// `replace_columns` | `rename_heading` | `replace_heading` |
    /// `insert_heading` | `omit_heading` | `renumber_headings` | `unparsed`
    pub op: String,
    /// `function` | `institution` | `law`, for a change to one column.
    pub col: Option<String>,
    /// `si` | `ta`: made in that language's text only (not applied to English).
    pub lang_only: Option<String>,
    pub page: Option<i32>,
    /// The sentence as printed.
    pub text: String,
    /// Set by `lanka civic build`; null when the build did not reach it.
    pub applied: Option<bool>,
    pub ok: Option<bool>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CheckOut {
    pub check: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AmendmentChanges {
    pub doc_id: String,
    pub number: Option<String>,
    pub effective_from: NaiveDate,
    /// The gazette it amends.
    pub amends: Option<String>,
    pub status: String,
    pub checks: Vec<CheckOut>,
    pub changes: Vec<ChangeRow>,
}

/// What an amending gazette changes, change by change, and what happened
/// to each when it was applied.
pub async fn amendment_changes(pool: &PgPool, doc_id: &str) -> CoreResult<AmendmentChanges> {
    #[derive(FromRow)]
    struct Row {
        effective_from: NaiveDate,
        amends: Option<String>,
        status: String,
        checks: sqlx::types::Json<Vec<serde_json::Value>>,
    }
    let r = sqlx::query_as::<_, Row>(
        "SELECT effective_from, amends, status, checks FROM civic.instruments
         WHERE doc_id = $1 AND kind = 'amendment'",
    )
    .bind(doc_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::not_found(format!("{doc_id} is not an extracted amendment")))?;
    let changes = sqlx::query_as::<_, ChangeRow>(
        "SELECT change_no, clause, (heading ->> 'no')::int AS heading_no, heading ->> 'title' AS heading_title,
                op, col, lang_only, page, text, applied, ok, note
         FROM civic.amendment_changes WHERE doc_id = $1 ORDER BY change_no",
    )
    .bind(doc_id)
    .fetch_all(pool)
    .await?;
    let checks = r
        .checks
        .0
        .iter()
        .map(|c| CheckOut {
            check: c["check"].as_str().unwrap_or_default().to_owned(),
            ok: c["ok"].as_bool().unwrap_or(false),
            detail: c["detail"].as_str().unwrap_or_default().to_owned(),
        })
        .collect();
    Ok(AmendmentChanges {
        doc_id: doc_id.to_owned(),
        number: number_of(pool, doc_id).await?,
        effective_from: r.effective_from,
        amends: r.amends,
        status: r.status,
        checks,
        changes,
    })
}

// ───────────────────────────── diff ─────────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DiffInstrument {
    pub doc_id: String,
    pub effective_from: NaiveDate,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Diff {
    pub from: DiffInstrument,
    pub to: DiffInstrument,
    pub moved: Vec<Moved>,
    pub added: Vec<Added>,
    pub removed: Vec<Removed>,
    pub portfolios: PortfolioDiff,
    pub counts: DiffCounts,
}

#[derive(FromRow)]
struct ListingRow {
    doc_id: String,
    seq: i32,
    text: String,
    entity_key: Option<String>,
    printed_in: String,
    page: Option<i32>,
    name: Option<String>,
    kind: Option<String>,
    portfolio_key: String,
}

/// One structure for the comparison: its ministries and each institution
/// under the ministry that lists it first.
async fn side_of(pool: &PgPool, step: &Step) -> CoreResult<Side> {
    let docs: Vec<String> = step.composed.iter().map(|c| c.0.clone()).collect();
    let rows = sqlx::query_as::<_, ListingRow>(
        "SELECT t.doc_id, t.seq, t.text, t.entity_key, COALESCE(t.source_doc, t.doc_id) AS printed_in,
                t.page, e.name, e.kind, p.portfolio_key
         FROM civic.items t
         JOIN civic.portfolios p ON p.doc_id = t.doc_id AND p.seq = t.seq
         LEFT JOIN civic.entities e ON e.entity_key = t.entity_key
         WHERE t.col = 'institution' AND t.doc_id = ANY($1)
         ORDER BY t.doc_id, t.seq, t.item_no",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    let titles: Vec<(String, i32, String, String)> = sqlx::query_as(
        "SELECT doc_id, seq, title, portfolio_key FROM civic.portfolios WHERE doc_id = ANY($1)",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    let mut side = Side::default();
    for h in &step.headings {
        if let Some(t) = titles.iter().find(|t| t.0 == h.doc_id && t.1 == h.seq) {
            side.ministries.push(Ministry {
                key: t.3.clone(),
                title: t.2.clone(),
            });
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    // listings in the order of the step's headings
    for h in &step.headings {
        for r in rows
            .iter()
            .filter(|r| r.doc_id == h.doc_id && r.seq == h.seq)
        {
            let Some(key) = &r.entity_key else { continue };
            if seen.insert(key.clone()) {
                side.listings.push(Listing {
                    entity_key: key.clone(),
                    name: r.name.clone().unwrap_or_else(|| r.text.clone()),
                    kind: r.kind.clone().unwrap_or_else(|| "other".to_owned()),
                    doc_id: Some(r.printed_in.clone()),
                    page: r.page,
                    ministry_key: r.portfolio_key.clone(),
                });
            }
        }
    }
    Ok(side)
}

/// What changed between the structures in force on two dates: institutions
/// that moved ministry, were added or removed, and the ministries kept (with
/// renames recognised by overlap), added and removed.
pub async fn diff(pool: &PgPool, from: NaiveDate, to: NaiveDate) -> CoreResult<Diff> {
    if from > to {
        return Err(CoreError::bad_request("from must not be after to"));
    }
    let all = steps(pool).await?;
    let (sf, st) = (in_force(&all, from)?, in_force(&all, to)?);
    let (a, b) = (side_of(pool, sf).await?, side_of(pool, st).await?);
    let Changes {
        moved,
        added,
        removed,
        portfolios,
        counts,
    } = crate::civic_timeline::compare(&a, &b);
    Ok(Diff {
        from: DiffInstrument {
            doc_id: sf.latest.clone(),
            effective_from: sf.effective_from,
        },
        to: DiffInstrument {
            doc_id: st.latest.clone(),
            effective_from: st.effective_from,
        },
        moved,
        added,
        removed,
        portfolios,
        counts,
    })
}

// ───────────────────────────── lineage ──────────────────────────────────────

/// One ministry of a full list, with the institutions it lists.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LineagePortfolio {
    pub portfolio_key: String,
    /// Without `Minister of`: `Defence`.
    pub short_title: String,
    /// Institutions listed under it (each under the ministry that lists it first).
    pub institutions: usize,
}

/// One full list of ministries (a baseline gazette).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LineageColumn {
    pub doc_id: String,
    pub effective_from: NaiveDate,
    /// Gazette number as displayed elsewhere, `2412/08`.
    pub number: Option<String>,
    /// The person behind the printed head of state, when known.
    pub head_of_state_key: Option<String>,
    pub portfolios: Vec<LineagePortfolio>,
}

/// A ribbon between two consecutive columns.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LineageLink {
    pub from_doc: String,
    pub from_key: String,
    pub to_doc: String,
    pub to_key: String,
    /// Institutions listed under `from_key` in the older list and under
    /// `to_key` in the newer one.
    pub institutions: usize,
    /// `same`, `renamed`, `successor` (the ministry pairs `civic.diff` calls
    /// kept) or `moved` (institutions that changed ministry between ministries
    /// that are not a kept pair).
    pub relation: String,
}

/// A full list left out of the columns because the next full list replaced it
/// within [`LINEAGE_INTERIM_DAYS`] of its start.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LineageInterim {
    pub doc_id: String,
    pub effective_from: NaiveDate,
    /// Gazette number as displayed elsewhere, `1896/28`.
    pub number: Option<String>,
    pub head_of_state_key: Option<String>,
    /// Days until the next full list took effect.
    pub days_in_force: i64,
    /// How many ministries it lists.
    pub portfolios: usize,
}

/// A full list replaced by the next one within this many days is interim.
pub const LINEAGE_INTERIM_DAYS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Lineage {
    /// One per validated or approved baseline, oldest first, without the
    /// interim lists.
    pub columns: Vec<LineageColumn>,
    /// Only between consecutive columns; an interim list between two columns
    /// is bridged, so the older column links straight to the newer one.
    pub links: Vec<LineageLink>,
    /// Full lists left out because the next full list replaced them within 30
    /// days of their `effective_from`, oldest first.
    pub interim: Vec<LineageInterim>,
}

#[derive(FromRow)]
struct BaselineRow {
    doc_id: String,
    effective_from: NaiveDate,
    head_of_state_key: Option<String>,
    number: Option<String>,
}

/// Splits baselines (oldest first) into the kept ones and the interim ones
/// with their days in force: a list the next list replaces within
/// [`LINEAGE_INTERIM_DAYS`] days. The newest list is never interim.
fn split_interim(rows: Vec<BaselineRow>) -> (Vec<BaselineRow>, Vec<(BaselineRow, i64)>) {
    let next_dates: Vec<Option<NaiveDate>> = (0..rows.len())
        .map(|i| rows.get(i + 1).map(|n| n.effective_from))
        .collect();
    let (mut kept, mut interim) = (Vec::new(), Vec::new());
    for (r, next) in rows.into_iter().zip(next_dates) {
        match next.map(|n| (n - r.effective_from).num_days()) {
            Some(d) if d <= LINEAGE_INTERIM_DAYS => interim.push((r, d)),
            _ => kept.push(r),
        }
    }
    (kept, interim)
}

/// A cheap value that changes when the civic record is rebuilt or re-seeded:
/// the database, the instruments (id, status, date, person), the latest parse
/// time and the row counts of the schedules.
pub async fn lineage_signal(pool: &PgPool) -> CoreResult<String> {
    Ok(sqlx::query_scalar(
        "SELECT current_database() || '|' || count(*) || '|' || COALESCE(max(parsed_at)::text, '') || '|'
                || md5(COALESCE(string_agg(doc_id || status || effective_from::text || COALESCE(head_of_state_key, ''), ',' ORDER BY doc_id), ''))
                || '|' || (SELECT count(*) FROM civic.portfolios)
                || '|' || (SELECT count(*) FROM civic.items)
                || '|' || (SELECT count(*) FROM civic.entities)
         FROM civic.instruments",
    )
    .fetch_one(pool)
    .await?)
}

/// The full lists of ministries (validated or approved baselines), oldest
/// first, and how institutions flowed between consecutive lists. Each pair is
/// matched with the rule of [`diff`]: ministries that are `same`, `renamed` or
/// `successor` pairs, and institutions that moved between ministries that are
/// not such a pair (`moved`). Institutions added or removed carry no ribbon.
///
/// A full list that the next full list replaces within
/// [`LINEAGE_INTERIM_DAYS`] days is an interim list: it is not a column, the
/// neighbouring columns are linked across it, and it is reported in `interim`.
pub async fn lineage(pool: &PgPool) -> CoreResult<Lineage> {
    let rows = sqlx::query_as::<_, BaselineRow>(
        "SELECT i.doc_id, i.effective_from, i.head_of_state_key,
                CASE WHEN d.number IS NULL THEN NULL ELSE d.number || COALESCE('/' || d.sub_number, '') END AS number
         FROM civic.instruments i JOIN docs.documents d ON d.doc_id = i.doc_id
         WHERE i.kind = 'baseline' AND i.status IN ('validated', 'approved')
         ORDER BY i.effective_from, i.doc_id",
    )
    .fetch_all(pool)
    .await?;
    let ids: Vec<String> = rows.iter().map(|r| r.doc_id.clone()).collect();
    let (rows, interim_rows) = split_interim(rows);
    let heads: Vec<(String, i32, String)> = sqlx::query_as(
        "SELECT doc_id, seq, portfolio_key FROM civic.portfolios WHERE doc_id = ANY($1) ORDER BY doc_id, seq",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    let interim: Vec<LineageInterim> = interim_rows
        .into_iter()
        .map(|(r, days)| LineageInterim {
            portfolios: heads.iter().filter(|h| h.0 == r.doc_id).count(),
            doc_id: r.doc_id,
            effective_from: r.effective_from,
            number: r.number,
            head_of_state_key: r.head_of_state_key,
            days_in_force: days,
        })
        .collect();
    let mut sides: Vec<Side> = Vec::with_capacity(rows.len());
    let mut columns: Vec<LineageColumn> = Vec::with_capacity(rows.len());
    for r in &rows {
        let step = Step {
            effective_from: r.effective_from,
            latest: r.doc_id.clone(),
            composed: vec![(r.doc_id.clone(), r.effective_from)],
            headings: heads
                .iter()
                .filter(|h| h.0 == r.doc_id)
                .map(|h| Heading {
                    doc_id: r.doc_id.clone(),
                    seq: h.1,
                    portfolio_key: h.2.clone(),
                })
                .collect(),
        };
        let side = side_of(pool, &step).await?;
        columns.push(LineageColumn {
            doc_id: r.doc_id.clone(),
            effective_from: r.effective_from,
            number: r.number.clone(),
            head_of_state_key: r.head_of_state_key.clone(),
            portfolios: side
                .ministries
                .iter()
                .map(|m| LineagePortfolio {
                    portfolio_key: m.key.clone(),
                    short_title: short_title(&m.title),
                    institutions: side
                        .listings
                        .iter()
                        .filter(|l| l.ministry_key == m.key)
                        .count(),
                })
                .collect(),
        });
        sides.push(side);
    }
    let mut links = Vec::new();
    for (i, pair) in sides.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        let (from_doc, to_doc) = (&rows[i].doc_id, &rows[i + 1].doc_id);
        let kept = crate::civic_timeline::compare(a, b).portfolios.kept;
        // institutions carried, by (old ministry, new ministry)
        let mut carried: std::collections::BTreeMap<(&str, &str), usize> =
            std::collections::BTreeMap::new();
        for old in &a.listings {
            if let Some(new) = b.listings.iter().find(|l| l.entity_key == old.entity_key) {
                *carried
                    .entry((old.ministry_key.as_str(), new.ministry_key.as_str()))
                    .or_default() += 1;
            }
        }
        let mut out: Vec<LineageLink> = kept
            .iter()
            .map(|k| LineageLink {
                from_doc: from_doc.clone(),
                from_key: k.from_key.clone(),
                to_doc: to_doc.clone(),
                to_key: k.to_key.clone(),
                institutions: carried
                    .get(&(k.from_key.as_str(), k.to_key.as_str()))
                    .copied()
                    .unwrap_or(0),
                relation: k.relation.clone(),
            })
            .collect();
        for ((fk, tk), n) in &carried {
            if !kept.iter().any(|k| k.from_key == *fk && k.to_key == *tk) {
                out.push(LineageLink {
                    from_doc: from_doc.clone(),
                    from_key: (*fk).to_owned(),
                    to_doc: to_doc.clone(),
                    to_key: (*tk).to_owned(),
                    institutions: *n,
                    relation: "moved".to_owned(),
                });
            }
        }
        out.sort_by(|x, y| (&x.from_key, &x.to_key).cmp(&(&y.from_key, &y.to_key)));
        links.extend(out);
    }
    Ok(Lineage {
        columns,
        links,
        interim,
    })
}

// ───────────────────────────── entities ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CurrentPortfolio {
    pub portfolio_title: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EntityRow {
    pub entity_key: String,
    pub name: String,
    pub kind: String,
    /// The ministry the institution is in now; null when it is no longer listed.
    pub current: Option<CurrentPortfolio>,
}

#[derive(FromRow)]
struct EntityListRow {
    entity_key: String,
    name: String,
    kind: String,
    current_title: Option<String>,
}

/// Escapes `%`, `_` and `\` for a LIKE pattern.
fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Institutions by name, alias or key (`q`, case-insensitive substring), those
/// in a ministry now first.
pub async fn entities(
    pool: &PgPool,
    q: Option<&str>,
    limit: Option<i64>,
) -> CoreResult<Vec<EntityRow>> {
    let limit = limit.unwrap_or(ENTITIES_DEFAULT_LIMIT);
    if !(1..=ENTITIES_MAX_LIMIT).contains(&limit) {
        return Err(CoreError::bad_request(format!(
            "limit must be 1..={ENTITIES_MAX_LIMIT}"
        )));
    }
    entities_page(pool, q, 0, limit).await
}

/// [`entities`] from `offset`, at most `limit` rows (unchecked: the caller
/// bounds `limit`).
pub async fn entities_page(
    pool: &PgPool,
    q: Option<&str>,
    offset: i64,
    limit: i64,
) -> CoreResult<Vec<EntityRow>> {
    let pat = q
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", like_escape(s)));
    let rows = sqlx::query_as::<_, EntityListRow>(
        "SELECT e.entity_key, e.name, e.kind,
                (SELECT a.portfolio_title FROM civic.assignments a
                 WHERE a.entity_key = e.entity_key AND a.valid_to IS NULL LIMIT 1) AS current_title
         FROM civic.entities e
         WHERE $1::text IS NULL OR e.name ILIKE $1 OR e.entity_key ILIKE $1
            OR EXISTS (SELECT 1 FROM unnest(e.aliases) al WHERE al ILIKE $1)
         ORDER BY (EXISTS (SELECT 1 FROM civic.assignments a WHERE a.entity_key = e.entity_key AND a.valid_to IS NULL)) DESC,
                  e.name, e.entity_key
         LIMIT $2 OFFSET $3",
    )
    .bind(pat)
    .bind(limit)
    .bind(offset.max(0))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| EntityRow {
            entity_key: r.entity_key,
            name: r.name,
            kind: r.kind,
            current: r
                .current_title
                .map(|portfolio_title| CurrentPortfolio { portfolio_title }),
        })
        .collect())
}

#[derive(Debug, Clone, FromRow, Serialize, ToSchema)]
pub struct HistoryRow {
    pub portfolio_title: Option<String>,
    pub portfolio_key: Option<String>,
    pub valid_from: NaiveDate,
    /// Null while the assignment is in force.
    pub valid_to: Option<NaiveDate>,
    pub doc_id: Option<String>,
    pub page: Option<i32>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EntityDetail {
    pub entity_key: String,
    pub name: String,
    pub kind: String,
    pub aliases: Vec<String>,
    pub history: Vec<HistoryRow>,
}

/// One institution with every ministry it sat under, oldest first.
pub async fn entity(pool: &PgPool, key: &str) -> CoreResult<EntityDetail> {
    let (entity_key, name, kind, aliases) =
        sqlx::query_as::<_, (String, String, String, Vec<String>)>(
            "SELECT entity_key, name, kind, aliases FROM civic.entities WHERE entity_key = $1",
        )
        .bind(key)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::not_found(format!("no institution {key}")))?;
    let history = sqlx::query_as::<_, HistoryRow>(
        "SELECT portfolio_title, portfolio_key, valid_from, valid_to, doc_id, page
         FROM civic.assignments WHERE entity_key = $1 ORDER BY valid_from",
    )
    .bind(key)
    .fetch_all(pool)
    .await?;
    Ok(EntityDetail {
        entity_key,
        name,
        kind,
        aliases,
        history,
    })
}

// ───────────────────────────── documents ────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DocumentFile {
    pub lang: String,
    pub status: String,
    pub pages: Option<i32>,
    pub bytes: Option<i64>,
    pub sha256: Option<String>,
    /// The stable GitHub URL of the PDF (13 §1.4): present once GitHub's own
    /// digest matched `sha256`. Redirects to a time-limited download. For a
    /// designation or freezing-order list (its PDF is not published here) the
    /// publisher's URL of the file instead, or null when it is not known.
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Document {
    pub doc_id: String,
    pub number: Option<String>,
    pub issued_on: NaiveDate,
    /// `{"en": "…", "si": "…", "ta": "…"}`
    #[schema(value_type = Object)]
    pub title: serde_json::Value,
    pub files: Vec<DocumentFile>,
    /// Where the publisher serves the English file (else the first file).
    pub source_url: Option<String>,
}

/// Percent-encodes everything except the RFC 3986 unreserved characters.
pub fn percent_encode(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn source_url(proxy: Option<&str>, path: &str) -> Option<String> {
    proxy.map(|p| format!("{p}{}", percent_encode(path)))
}

#[derive(FromRow)]
struct DocRow {
    doc_id: String,
    number: Option<String>,
    issued_on: NaiveDate,
    title: serde_json::Value,
    proxy: Option<String>,
    kind: Option<String>,
}

#[derive(FromRow)]
struct FileRow {
    lang: String,
    status: String,
    pages: Option<i32>,
    bytes: Option<i64>,
    sha256: Option<String>,
    upstream_path: String,
    /// The GitHub URL, only when verified against the current `sha256`.
    mirror_url: Option<String>,
    /// Whether the blob is still in the store.
    local: bool,
}

/// `SELECT` of the columns `FileRow` reads from `docs.files`, followed by `$tail`.
macro_rules! select_files {
    ($tail:literal) => {
        concat!(
            "SELECT lang, status, pages, bytes, sha256, upstream_path,
                CASE WHEN mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256
                     THEN mirror_url END AS mirror_url,
                local FROM docs.files ",
            $tail
        )
    };
}

async fn doc_row(pool: &PgPool, doc_id: &str) -> CoreResult<DocRow> {
    sqlx::query_as::<_, DocRow>(
        "SELECT d.doc_id,
                CASE WHEN d.number IS NULL THEN NULL ELSE d.number || COALESCE('/' || d.sub_number, '') END AS number,
                d.issued_on, d.title, c.harvest ->> 'fileProxy' AS proxy, d.kind
         FROM docs.documents d JOIN docs.collections c ON c.id = d.collection
         WHERE d.doc_id = $1",
    )
    .bind(doc_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| CoreError::not_found(format!("no document {doc_id}")))
}

/// A document with its files and the publisher's URL.
pub async fn document(pool: &PgPool, doc_id: &str) -> CoreResult<Document> {
    let d = doc_row(pool, doc_id).await?;
    let files = sqlx::query_as::<_, FileRow>(select_files!(
        "WHERE doc_id = $1 ORDER BY CASE lang WHEN 'en' THEN 0 WHEN 'si' THEN 1 ELSE 2 END"
    ))
    .bind(doc_id)
    .fetch_all(pool)
    .await?;
    let src = files
        .first()
        .and_then(|f| source_url(d.proxy.as_deref(), &f.upstream_path));
    let restricted = d
        .kind
        .as_deref()
        .is_some_and(crate::docs_search::is_pdf_restricted);
    Ok(Document {
        doc_id: d.doc_id,
        number: d.number,
        issued_on: d.issued_on,
        title: d.title,
        files: files
            .into_iter()
            .map(|f| DocumentFile {
                lang: f.lang,
                status: f.status,
                pages: f.pages,
                bytes: f.bytes,
                sha256: f.sha256,
                // a restricted PDF is not ours to publish: the publisher's copy
                url: if restricted {
                    source_url(d.proxy.as_deref(), &f.upstream_path)
                } else {
                    f.mirror_url
                },
            })
            .collect(),
        source_url: src,
    })
}

/// The archived PDF of one language: its blob hash and the publisher's URL.
#[derive(Debug, Clone)]
pub struct PdfFile {
    pub sha256: String,
    pub bytes: Option<i64>,
    pub source_url: Option<String>,
    /// The verified GitHub URL (13 §1.4), the fallback when the blob is not in the store.
    pub mirror_url: Option<String>,
    /// The database's view of whether the blob is in the store.
    pub local: bool,
    /// A designation or freezing-order list ([`crate::docs_search::RESTRICTED_KINDS`]):
    /// served only as a redirect to `source_url`, never from the store or
    /// GitHub (`mirror_url` is then always `None`).
    pub restricted: bool,
}

pub async fn pdf_file(pool: &PgPool, doc_id: &str, lang: &str) -> CoreResult<PdfFile> {
    let d = doc_row(pool, doc_id).await?;
    let f = sqlx::query_as::<_, FileRow>(select_files!("WHERE doc_id = $1 AND lang = $2"))
        .bind(doc_id)
        .bind(lang)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| CoreError::not_found(format!("{doc_id} has no {lang} file")))?;
    let sha = match (f.status.as_str(), f.sha256) {
        ("ok", Some(s)) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => s,
        _ => {
            return Err(CoreError::not_found(format!(
                "{doc_id} {lang} file is not archived (status {})",
                f.status
            )));
        }
    };
    let restricted = d
        .kind
        .as_deref()
        .is_some_and(crate::docs_search::is_pdf_restricted);
    Ok(PdfFile {
        sha256: sha,
        bytes: f.bytes,
        source_url: source_url(d.proxy.as_deref(), &f.upstream_path),
        mirror_url: if restricted { None } else { f.mirror_url },
        local: f.local,
        restricted,
    })
}

/// Adds the source and licence of the gazettes behind every civic response.
pub fn gazette_meta(meta: &mut crate::Meta) {
    use crate::envelope::{LicenceRef, SourceRef};
    const ATTRIBUTION: &str =
        "Presidential Secretariat, Government of Sri Lanka (official gazette text)";
    meta.sources.push(SourceRef {
        id: "lk-gazette-extraordinary".to_owned(),
        publisher: "Government of Sri Lanka, Department of Government Printing".to_owned(),
        title: "Gazette Extraordinary of the Democratic Socialist Republic of Sri Lanka".to_owned(),
        url: "https://documents.gov.lk/web/extra_gazettes".to_owned(),
        licence: "public-domain-official-text".to_owned(),
        attribution: ATTRIBUTION.to_owned(),
    });
    meta.licences.push(LicenceRef {
        id: "public-domain-official-text".to_owned(),
        status: "open".to_owned(),
        url: None,
        attribution: Some(ATTRIBUTION.to_owned()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_urls_are_encoded() {
        assert_eq!(
            source_url(
                Some("https://documents.gov.lk/api/content-file-proxy?file="),
                "extra-gazette-content/G 48538 (E)_1.pdf"
            )
            .as_deref(),
            Some(
                "https://documents.gov.lk/api/content-file-proxy?file=extra-gazette-content%2FG%2048538%20%28E%29_1.pdf"
            )
        );
        assert_eq!(source_url(None, "x"), None);
    }

    #[test]
    fn like_patterns_are_escaped() {
        assert_eq!(like_escape("100%_a\\b"), "100\\%\\_a\\\\b");
    }
}

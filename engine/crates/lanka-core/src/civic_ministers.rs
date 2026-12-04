//! Who held each ministry (13 §2.4, track C3 phase 2), read side.
//!
//! Tenures of the minister offices (`minister:<portfolio_key>`,
//! `non-cabinet-minister:<slug>`, `state-minister:<slug>`,
//! `deputy-minister:<slug>`) come from `lanka civic appointments build`. This
//! module answers the questions the Government page asks:
//!
//! * [`holders`]: for each heading of a structure on a date, the holder, in one
//!   of six states (never a guess), its deputies and state ministers, and the
//!   coverage;
//! * [`offices`]: everyone in office on a date, by kind;
//! * [`counts`]: how many hold office, as a step series;
//! * [`tenures`] and [`family_tenures`]: the tenures of an office, a person or a
//!   ministry over time (a family of renamed ministries);
//! * [`families`]: the ministries that are one over time.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Duration, NaiveDate};
use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::civic_offices::{Evidence, Portrait, initials, media, portrait_of};
use crate::error::{CoreError, CoreResult};

/// A cabinet, non-cabinet, state or deputy ministry office, by key prefix.
pub const OFFICE_FILTER: &str = "(o.office_key LIKE 'minister:%' OR o.office_key LIKE 'non-cabinet-minister:%' OR o.office_key LIKE 'state-minister:%' OR o.office_key LIKE 'deputy-minister:%')";

// ───────────────────────────── words of a title ─────────────────────────────

const STOP: [&str; 9] = [
    "of", "and", "the", "for", "minister", "ministry", "state", "deputy", "cabinet",
];

fn stem(w: &str) -> String {
    let w = match w {
        "cooperative" | "co" | "operative" => "cooperative",
        "buddhasasana" | "sasana" => "buddhasasana",
        x => x,
    };
    if let Some(s) = w.strip_suffix("ies") {
        format!("{s}y")
    } else if w.len() > 4 {
        w.strip_suffix('s').unwrap_or(w).to_owned()
    } else {
        w.to_owned()
    }
}

/// The words of a title that carry its meaning (`Minister of Trade, Commerce
/// and Co-operative Development` and `Cooperative Development, Trade and
/// Commerce` have the same words).
#[must_use]
pub fn title_words(title: &str) -> BTreeSet<String> {
    let t = title
        .to_lowercase()
        .replace('&', " and ")
        .replace("buddha sasana", "buddhasasana")
        .replace("buddha-sasana", "buddhasasana")
        .replace(['\u{2019}', '\''], "")
        .replace("co-operative", "cooperative")
        .replace("co operative", "cooperative")
        .replace("non-cabinet", "noncabinet")
        .replace("non cabinet", "noncabinet");
    t.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP.contains(w) && *w != "noncabinet")
        .map(stem)
        .collect()
}

/// `State Minister of Health` is `Health`.
#[must_use]
pub fn title_subject(title: &str) -> String {
    let t = title.trim();
    let lower = t.to_lowercase();
    for p in [
        "non cabinet minister of ",
        "non-cabinet minister of ",
        "state minister of ",
        "deputy minister of ",
        "minister of ",
        "state minister for ",
        "deputy minister for ",
        "minister for ",
    ] {
        if let Some(rest) = lower.strip_prefix(p) {
            return t[t.len() - rest.len()..].trim().to_owned();
        }
    }
    t.to_owned()
}

// ───────────────────────────── shapes ───────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Holder {
    pub person_key: String,
    pub name: String,
    /// Unique among the people in office together.
    pub short_name: String,
    pub initials: String,
    pub portrait: Option<Portrait>,
    /// `minister:<portfolio_key>`, `state-minister:<slug>`, ...
    pub office_key: String,
    /// `cabinet_minister` | `non_cabinet_minister` | `state_minister` | `deputy_minister`
    pub office_kind: String,
    /// The office as the gazette prints it.
    pub title_printed: Option<String>,
    pub from: NaiveDate,
    /// Null while in office.
    pub to: Option<NaiveDate>,
    /// `appointed` | `acting` | `succession` (carried over a renamed ministry)
    pub basis: String,
    /// `resigned` | `removed` | `replaced` | `restructured` | `dissolved` | `term_end`
    pub ended_by: Option<String>,
    pub evidence: Option<Evidence>,
    pub end_evidence: Option<Evidence>,
    pub evidence_url: Option<String>,
    /// False when the row is `needs_review` or comes from a seed.
    pub verified: bool,
    /// `validated` | `needs_review` | `approved`
    pub status: String,
    pub contested: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum HolderState {
    /// One tenure covers the date.
    Known,
    /// No appointment gazette names this ministry on the date.
    NoneFound,
    /// The last holder left and no successor is gazetted.
    Vacant,
    /// Two or more non-acting tenures cover the date.
    Multiple,
    /// The President holds the ministry.
    HeldByPresident,
    /// The date is before appointments were read.
    NotCovered,
}

/// What the structure endpoint adds to a heading.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PortfolioHolders {
    pub holder_state: HolderState,
    /// The one to show; for `multiple`, the most recently gazetted.
    pub holder: Option<Holder>,
    /// Only for `multiple`.
    pub other_holders: Vec<Holder>,
    /// Only for `vacant`, with its `to` and `end_evidence`.
    pub last_holder: Option<Holder>,
    pub deputies: Vec<Holder>,
    pub state_ministers: Vec<Holder>,
    pub non_cabinet_ministers: Vec<Holder>,
    /// Secretaries are not read yet.
    pub secretary: Option<Holder>,
    /// Stable key of the ministry over renames, for "who was minister of X".
    pub family_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HoldersCoverage {
    /// The first day appointments were read from.
    pub from: Option<NaiveDate>,
    pub ministries: usize,
    /// Headings with a holder (`known`, `held_by_president` or `multiple`).
    pub with_holder: usize,
    /// Of those, holders that are not verified.
    pub needs_review: usize,
}

/// State and deputy ministers not matched to a heading by their words.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct UnmatchedHolders {
    pub deputy_ministers: Vec<Holder>,
    pub state_ministers: Vec<Holder>,
    pub non_cabinet_ministers: Vec<Holder>,
}

#[derive(FromRow, Clone)]
struct MRow {
    office_key: String,
    kind: String,
    o_title: String,
    portfolio_key: Option<String>,
    family_key: Option<String>,
    person_key: String,
    name: String,
    short_name: String,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
    basis: String,
    ended_by: Option<String>,
    title_printed: Option<String>,
    contested: bool,
    note: Option<String>,
    evidence_doc: Option<String>,
    evidence_page: Option<i32>,
    evidence_quote: Option<String>,
    end_evidence_doc: Option<String>,
    end_evidence_page: Option<i32>,
    end_evidence_quote: Option<String>,
    evidence_url: Option<String>,
    source: String,
    status: String,
}

const SELECT: &str = "SELECT t.office_key, o.kind, o.title AS o_title, o.portfolio_key, f.family_key,
        t.person_key, p.name, p.short_name, t.valid_from, t.valid_to, t.basis, t.ended_by, t.title_printed,
        t.contested, t.note, t.evidence_doc, t.evidence_page, t.evidence_quote,
        t.end_evidence_doc, t.end_evidence_page, t.end_evidence_quote, t.evidence_url, t.source, t.status
     FROM civic.tenures t
     JOIN civic.offices o ON o.office_key = t.office_key
     JOIN civic.persons p ON p.person_key = t.person_key
     LEFT JOIN civic.portfolio_families f ON f.portfolio_key = o.portfolio_key
     WHERE t.superseded_at IS NULL AND t.status <> 'rejected'";

/// Everything the module needs to turn rows into holders.
struct Ctx {
    numbers: BTreeMap<String, String>,
    portraits: BTreeMap<String, Portrait>,
}

async fn context(pool: &PgPool, rows: &[MRow]) -> CoreResult<Ctx> {
    let mut docs: BTreeSet<String> = BTreeSet::new();
    for r in rows {
        docs.extend(r.evidence_doc.clone());
        docs.extend(r.end_evidence_doc.clone());
    }
    let docs: Vec<String> = docs.into_iter().collect();
    let numbers: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT doc_id, CASE WHEN number IS NULL THEN NULL ELSE number || COALESCE('/' || sub_number, '') END
         FROM docs.documents WHERE doc_id = ANY($1)",
    )
    .bind(&docs)
    .fetch_all(pool)
    .await?;
    let people: Vec<String> = rows
        .iter()
        .map(|r| r.person_key.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let names: BTreeMap<&str, &str> = rows
        .iter()
        .map(|r| (r.person_key.as_str(), r.name.as_str()))
        .collect();
    let portraits = media(pool, &people)
        .await?
        .iter()
        .map(|m| {
            (
                m.person_key.clone(),
                portrait_of(m, names.get(m.person_key.as_str()).copied().unwrap_or("")),
            )
        })
        .collect();
    Ok(Ctx {
        numbers: numbers
            .into_iter()
            .filter_map(|(d, n)| n.map(|n| (d, n)))
            .collect(),
        portraits,
    })
}

fn ev(
    c: &Ctx,
    doc: Option<&String>,
    page: Option<i32>,
    quote: Option<&String>,
) -> Option<Evidence> {
    doc.map(|d| Evidence {
        doc_id: d.clone(),
        number: c.numbers.get(d).cloned(),
        page,
        quote: quote.cloned(),
    })
}

fn holder(c: &Ctx, r: &MRow) -> Holder {
    Holder {
        person_key: r.person_key.clone(),
        name: r.name.clone(),
        short_name: r.short_name.clone(),
        initials: initials(&r.name),
        portrait: c.portraits.get(&r.person_key).cloned(),
        office_key: r.office_key.clone(),
        office_kind: r.kind.clone(),
        title_printed: r.title_printed.clone(),
        from: r.valid_from,
        to: r.valid_to,
        basis: r.basis.clone(),
        ended_by: r.ended_by.clone(),
        evidence: ev(
            c,
            r.evidence_doc.as_ref(),
            r.evidence_page,
            r.evidence_quote.as_ref(),
        ),
        end_evidence: ev(
            c,
            r.end_evidence_doc.as_ref(),
            r.end_evidence_page,
            r.end_evidence_quote.as_ref(),
        ),
        evidence_url: r.evidence_url.clone(),
        verified: r.source == "gazette" && matches!(r.status.as_str(), "validated" | "approved"),
        status: r.status.clone(),
        contested: r.contested,
        note: r.note.clone(),
    }
}

async fn minister_rows(pool: &PgPool) -> CoreResult<Vec<MRow>> {
    Ok(sqlx::query_as::<_, MRow>(sqlx::AssertSqlSafe(format!(
        "{SELECT} AND {OFFICE_FILTER} ORDER BY t.valid_from, t.office_key, t.person_key"
    )))
    .fetch_all(pool)
    .await?)
}

fn covers(r: &MRow, at: NaiveDate) -> bool {
    r.valid_from <= at && r.valid_to.is_none_or(|t| at < t)
}

/// The first day the appointment gazettes were read from.
async fn coverage_from(pool: &PgPool) -> CoreResult<Option<NaiveDate>> {
    Ok(sqlx::query_scalar(
        "SELECT min(valid_from) FROM civic.tenures WHERE office_key LIKE 'minister:%' AND source = 'gazette'",
    )
    .fetch_one(pool)
    .await?)
}

/// The person who was President (or acting) on `at`.
async fn president_on(pool: &PgPool, at: NaiveDate) -> CoreResult<Option<String>> {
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

/// Which heading a state, deputy or non-cabinet office belongs to: the one
/// whose words contain the office's (the best and only such), else the unique
/// heading with at least 0.6 overlap.
fn parent_heading(
    subject_words: &BTreeSet<String>,
    headings: &[(String, BTreeSet<String>)],
) -> Option<String> {
    if subject_words.is_empty() {
        return None;
    }
    let sub: Vec<&str> = headings
        .iter()
        .filter(|(_, h)| subject_words.is_subset(h))
        .map(|(k, _)| k.as_str())
        .collect();
    match sub.as_slice() {
        [k] => return Some((*k).to_owned()),
        [] => {}
        // two ministries both hold every word: never a guess
        _ => return None,
    }
    let mut j: Vec<(&str, f64)> = headings
        .iter()
        .map(|(k, h)| {
            let i = subject_words.intersection(h).count() as f64;
            let u = subject_words.union(h).count() as f64;
            (k.as_str(), i / u)
        })
        .filter(|(_, s)| *s >= 0.6)
        .collect();
    j.sort_by(|a, b| b.1.total_cmp(&a.1));
    match j.as_slice() {
        [(k, _)] => Some((*k).to_owned()),
        [(k, s), (_, s2), ..] if s > s2 => Some((*k).to_owned()),
        _ => None,
    }
}

/// A heading of the structure the holders are matched to.
pub struct HeadingRef {
    pub portfolio_key: String,
    pub title: String,
}

/// The holders of each heading on `at`, the unmatched state and deputy
/// ministers, and the coverage.
pub async fn holders(
    pool: &PgPool,
    at: NaiveDate,
    headings: &[HeadingRef],
) -> CoreResult<(
    BTreeMap<String, PortfolioHolders>,
    UnmatchedHolders,
    HoldersCoverage,
)> {
    let rows = minister_rows(pool).await?;
    let ctx = context(pool, &rows).await?;
    let from = coverage_from(pool).await?;
    let president = president_on(pool, at).await?;
    let words: Vec<(String, BTreeSet<String>)> = headings
        .iter()
        .map(|h| (h.portfolio_key.clone(), title_words(&h.title)))
        .collect();
    let mut out: BTreeMap<String, PortfolioHolders> = BTreeMap::new();
    let mut unmatched = UnmatchedHolders::default();
    // sub-ministers by parent heading
    let mut subs: BTreeMap<String, Vec<(&MRow, Holder)>> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| covers(r, at) && r.kind != "cabinet_minister")
    {
        let h = holder(&ctx, r);
        let w = title_words(&title_subject(
            r.title_printed.as_deref().unwrap_or(&r.o_title),
        ));
        match parent_heading(&w, &words) {
            Some(k) => subs.entry(k).or_default().push((r, h)),
            None => match r.kind.as_str() {
                "deputy_minister" => unmatched.deputy_ministers.push(h),
                "state_minister" => unmatched.state_ministers.push(h),
                _ => unmatched.non_cabinet_ministers.push(h),
            },
        }
    }
    let mut with_holder = 0;
    let mut needs_review = 0;
    for hd in headings {
        let office = format!("minister:{}", hd.portfolio_key);
        let mine: Vec<&MRow> = rows
            .iter()
            .filter(|r| r.office_key == office && covers(r, at))
            .collect();
        let substantive: Vec<&&MRow> = mine.iter().filter(|r| r.basis != "acting").collect();
        let family_key = rows
            .iter()
            .find(|r| r.office_key == office)
            .and_then(|r| r.family_key.clone());
        let (state, main, others, last): (HolderState, Option<&MRow>, Vec<&MRow>, Option<&MRow>) =
            if from.is_none_or(|f| at < f) {
                (HolderState::NotCovered, None, Vec::new(), None)
            } else if substantive.len() >= 2 {
                let mut v: Vec<&MRow> = substantive.iter().map(|r| **r).collect();
                v.sort_by_key(|r| std::cmp::Reverse(r.valid_from));
                (HolderState::Multiple, Some(v[0]), v[1..].to_vec(), None)
            } else if let Some(r) = substantive
                .first()
                .map(|r| **r)
                .or_else(|| mine.first().copied())
            {
                let st = if president.as_deref() == Some(r.person_key.as_str()) {
                    HolderState::HeldByPresident
                } else {
                    HolderState::Known
                };
                (st, Some(r), Vec::new(), None)
            } else {
                // the last tenure of the office that ended
                let last = rows
                    .iter()
                    .filter(|r| r.office_key == office && r.valid_to.is_some_and(|t| t <= at))
                    .max_by_key(|r| r.valid_to);
                match last {
                    Some(l)
                        if matches!(
                            l.ended_by.as_deref(),
                            Some("resigned" | "removed" | "dissolved")
                        ) =>
                    {
                        (HolderState::Vacant, None, Vec::new(), Some(l))
                    }
                    _ => (HolderState::NoneFound, None, Vec::new(), None),
                }
            };
        let main_h = main.map(|r| holder(&ctx, r));
        if main_h.is_some() {
            with_holder += 1;
            if main_h.as_ref().is_some_and(|h| !h.verified) {
                needs_review += 1;
            }
        }
        let attach = |kind: &str| -> Vec<Holder> {
            subs.get(&hd.portfolio_key)
                .map(|v| {
                    v.iter()
                        .filter(|(r, _)| r.kind == kind)
                        .map(|(_, h)| h.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        out.insert(
            hd.portfolio_key.clone(),
            PortfolioHolders {
                holder_state: state,
                holder: main_h,
                other_holders: others.iter().map(|r| holder(&ctx, r)).collect(),
                last_holder: last.map(|r| holder(&ctx, r)),
                deputies: attach("deputy_minister"),
                state_ministers: attach("state_minister"),
                non_cabinet_ministers: attach("non_cabinet_minister"),
                secretary: None,
                family_key,
            },
        );
    }
    // the family key of a heading no tenure mentions
    let fams: Vec<(String, String)> =
        sqlx::query_as("SELECT portfolio_key, family_key FROM civic.portfolio_families")
            .fetch_all(pool)
            .await?;
    for (k, f) in fams {
        if let Some(p) = out.get_mut(&k)
            && p.family_key.is_none()
        {
            p.family_key = Some(f);
        }
    }
    Ok((
        out,
        unmatched,
        HoldersCoverage {
            from,
            ministries: headings.len(),
            with_holder,
            needs_review,
        },
    ))
}

// ───────────────────────────── offices on a date ────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CabinetSlot {
    pub office_key: String,
    pub title: String,
    pub short_title: String,
    pub portfolio_key: String,
    pub family_key: Option<String>,
    #[serde(flatten)]
    pub holders: PortfolioHolders,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct OfficesAt {
    pub at: NaiveDate,
    pub president: Option<Holder>,
    pub prime_minister: Option<Holder>,
    /// The Speaker is not read yet.
    pub speaker: Option<Holder>,
    /// One slot per heading of the structure in force, in the gazette's order.
    pub cabinet: Vec<CabinetSlot>,
    pub non_cabinet: Vec<Holder>,
    pub state_ministers: Vec<Holder>,
    pub deputy_ministers: Vec<Holder>,
    /// Ministry secretaries are not read yet.
    pub secretaries: Vec<Holder>,
    pub unmatched: UnmatchedHolders,
    pub coverage: HoldersCoverage,
    /// The gazette the headings come from.
    pub structure_doc: Option<String>,
}

pub async fn offices(pool: &PgPool, at: NaiveDate) -> CoreResult<OfficesAt> {
    let steps = crate::civic::step_headings(pool).await?;
    let step = steps.iter().rev().find(|s| s.effective_from <= at);
    let headings: Vec<HeadingRef> = step
        .map(|s| {
            s.headings
                .iter()
                .map(|(k, t)| HeadingRef {
                    portfolio_key: k.clone(),
                    title: t.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    let (by_key, unmatched, coverage) = holders(pool, at, &headings).await?;
    let rows = minister_rows(pool).await?;
    let ctx = context(pool, &rows).await?;
    let cabinet: Vec<CabinetSlot> = headings
        .iter()
        .filter_map(|h| {
            by_key.get(&h.portfolio_key).map(|p| CabinetSlot {
                office_key: format!("minister:{}", h.portfolio_key),
                title: h.title.clone(),
                short_title: crate::civic_timeline::short_title(&h.title),
                portfolio_key: h.portfolio_key.clone(),
                family_key: p.family_key.clone(),
                holders: p.clone(),
            })
        })
        .collect();
    let covering: Vec<&MRow> = rows.iter().filter(|r| covers(r, at)).collect();
    let of_kind = |k: &str| -> Vec<Holder> {
        covering
            .iter()
            .filter(|r| r.kind == k)
            .map(|r| holder(&ctx, r))
            .collect()
    };
    let mut head_rows: Vec<Option<MRow>> = Vec::new();
    for office in ["president", "prime-minister"] {
        head_rows.push(head_of(pool, office, at).await?);
    }
    let all: Vec<MRow> = head_rows.iter().flatten().cloned().collect();
    let hctx = context(pool, &all).await?;
    let mut it = head_rows.iter();
    let president = it.next().and_then(|r| r.as_ref()).map(|r| holder(&hctx, r));
    let prime_minister = it.next().and_then(|r| r.as_ref()).map(|r| holder(&hctx, r));
    Ok(OfficesAt {
        at,
        president,
        prime_minister,
        speaker: None,
        cabinet,
        non_cabinet: of_kind("non_cabinet_minister"),
        state_ministers: of_kind("state_minister"),
        deputy_ministers: of_kind("deputy_minister"),
        secretaries: Vec::new(),
        unmatched,
        coverage,
        structure_doc: step.map(|s| s.latest.clone()),
    })
}

/// The President or the Prime Minister on a date.
async fn head_of(pool: &PgPool, office: &str, at: NaiveDate) -> CoreResult<Option<MRow>> {
    Ok(sqlx::query_as::<_, MRow>(sqlx::AssertSqlSafe(format!(
        "{SELECT_TOP} AND t.office_key = $1 AND t.valid_from <= $2 AND (t.valid_to IS NULL OR t.valid_to > $2)
         ORDER BY (t.basis = 'acting') ASC, t.valid_from DESC LIMIT 1"
    )))
    .bind(office)
    .bind(at)
    .fetch_optional(pool)
    .await?)
}

/// The select of [`SELECT`] for offices that are not minister offices.
const SELECT_TOP: &str = "SELECT t.office_key, o.kind, o.title AS o_title, o.portfolio_key, NULL::text AS family_key,
        t.person_key, p.name, p.short_name, t.valid_from, t.valid_to, t.basis, t.ended_by, t.title_printed,
        t.contested, t.note, t.evidence_doc, t.evidence_page, t.evidence_quote,
        t.end_evidence_doc, t.end_evidence_page, t.end_evidence_quote, t.evidence_url, t.source, t.status
     FROM civic.tenures t
     JOIN civic.offices o ON o.office_key = t.office_key
     JOIN civic.persons p ON p.person_key = t.person_key
     WHERE t.superseded_at IS NULL AND t.status <> 'rejected'";

// ───────────────────────────── counts ───────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema, PartialEq, Eq)]
pub struct CountPoint {
    pub date: NaiveDate,
    /// People holding at least one Cabinet office.
    pub cabinet: usize,
    pub non_cabinet: usize,
    pub state: usize,
    pub deputy: usize,
}

/// How many people hold each kind of ministerial office, as a step series: one
/// point on each date the numbers change.
pub async fn counts(
    pool: &PgPool,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> CoreResult<Vec<CountPoint>> {
    let rows = minister_rows(pool).await?;
    let mut dates: BTreeSet<NaiveDate> = BTreeSet::new();
    for r in &rows {
        dates.insert(r.valid_from);
        dates.extend(r.valid_to);
    }
    let mut out: Vec<CountPoint> = Vec::new();
    for d in dates {
        let n = |k: &str| -> usize {
            rows.iter()
                .filter(|r| r.kind == k && r.basis != "acting" && covers(r, d))
                .map(|r| r.person_key.as_str())
                .collect::<BTreeSet<_>>()
                .len()
        };
        let p = CountPoint {
            date: d,
            cabinet: n("cabinet_minister"),
            non_cabinet: n("non_cabinet_minister"),
            state: n("state_minister"),
            deputy: n("deputy_minister"),
        };
        if out.last().is_none_or(|l| {
            (l.cabinet, l.non_cabinet, l.state, l.deputy)
                != (p.cabinet, p.non_cabinet, p.state, p.deputy)
        }) {
            out.push(p);
        }
    }
    // the series starts with the value in force on `from`
    let keep_from = from.unwrap_or(NaiveDate::MIN);
    let start = out.iter().rposition(|p| p.date <= keep_from);
    Ok(out
        .into_iter()
        .enumerate()
        .filter(|(i, p)| {
            (p.date >= keep_from || Some(*i) == start) && to.is_none_or(|t| p.date <= t)
        })
        .map(|(_, p)| p)
        .collect())
}

// ───────────────────────────── tenures ──────────────────────────────────────

/// One tenure of a ministerial office, with its person.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TenureItem {
    #[serde(flatten)]
    pub holder: Holder,
    pub portfolio_key: Option<String>,
    pub family_key: Option<String>,
    /// The office as the structure titles it (`Minister of Finance`).
    pub office_title: String,
}

fn item(c: &Ctx, r: &MRow) -> TenureItem {
    TenureItem {
        holder: holder(c, r),
        portfolio_key: r.portfolio_key.clone(),
        family_key: r.family_key.clone(),
        office_title: r.o_title.clone(),
    }
}

pub enum TenureQuery<'a> {
    Office(&'a str),
    Person(&'a str),
}

/// The tenures of one office or one person, oldest first.
pub async fn tenures(pool: &PgPool, q: TenureQuery<'_>) -> CoreResult<Vec<TenureItem>> {
    let (col, key) = match q {
        TenureQuery::Office(k) => ("t.office_key", k),
        TenureQuery::Person(k) => ("t.person_key", k),
    };
    let rows: Vec<MRow> = sqlx::query_as::<_, MRow>(sqlx::AssertSqlSafe(format!(
        "{SELECT} AND {OFFICE_FILTER} AND {col} = $1 ORDER BY t.valid_from, t.office_key"
    )))
    .bind(key)
    .fetch_all(pool)
    .await?;
    if rows.is_empty() {
        let exists: bool = match q {
            TenureQuery::Office(k) => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM civic.offices WHERE office_key = $1)",
                )
                .bind(k)
                .fetch_one(pool)
                .await?
            }
            TenureQuery::Person(k) => {
                sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM civic.persons WHERE person_key = $1)",
                )
                .bind(k)
                .fetch_one(pool)
                .await?
            }
        };
        if !exists {
            return Err(CoreError::not_found(format!(
                "no such office or person: {key}"
            )));
        }
    }
    let c = context(pool, &rows).await?;
    Ok(rows.iter().map(|r| item(&c, r)).collect())
}

// ───────────────────────────── families ─────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Family {
    pub family_key: String,
    /// The latest title, without `Minister of`.
    pub label: String,
    /// In the structure now.
    pub current: bool,
    /// Every printed title the ministry has had, oldest first.
    pub titles: Vec<String>,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
}

#[derive(FromRow)]
struct FamRow {
    portfolio_key: String,
    family_key: String,
    label: String,
    first_seen: NaiveDate,
    last_seen: Option<NaiveDate>,
}

async fn family_rows(pool: &PgPool) -> CoreResult<Vec<FamRow>> {
    Ok(sqlx::query_as::<_, FamRow>(
        "SELECT portfolio_key, family_key, label, first_seen, last_seen FROM civic.portfolio_families
         ORDER BY first_seen, portfolio_key",
    )
    .fetch_all(pool)
    .await?)
}

/// The ministries that are one over time (renamed, never split or merged).
pub async fn families(pool: &PgPool) -> CoreResult<Vec<Family>> {
    let rows = family_rows(pool).await?;
    let mut by: BTreeMap<String, Vec<&FamRow>> = BTreeMap::new();
    for r in &rows {
        by.entry(r.family_key.clone()).or_default().push(r);
    }
    let mut out: Vec<Family> = by
        .into_iter()
        .map(|(k, v)| {
            let mut titles: Vec<String> = Vec::new();
            for r in &v {
                if !titles.contains(&r.label) {
                    titles.push(r.label.clone());
                }
            }
            let latest = v
                .iter()
                .max_by_key(|r| r.last_seen.unwrap_or(NaiveDate::MAX))
                .map_or("", |r| r.label.as_str())
                .to_owned();
            Family {
                family_key: k,
                label: latest,
                current: v.iter().any(|r| r.last_seen.is_none()),
                titles,
                from: v
                    .iter()
                    .map(|r| r.first_seen)
                    .min()
                    .unwrap_or(NaiveDate::MIN),
                to: if v.iter().any(|r| r.last_seen.is_none()) {
                    None
                } else {
                    v.iter().filter_map(|r| r.last_seen).max()
                },
            }
        })
        .collect();
    out.sort_by(|a, b| (!a.current, &a.label).cmp(&(!b.current, &b.label)));
    Ok(out)
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FamilyPeriod {
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub title_printed: String,
    pub portfolio_key: String,
    /// The structure gazette that prints the title.
    pub doc_id: String,
    pub page: Option<i32>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FamilyGap {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub days: i64,
    pub office_kind: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FamilyTenures {
    pub family_key: String,
    pub label: String,
    /// The printed ministry title in each period (the bottom lane).
    pub periods: Vec<FamilyPeriod>,
    /// Every kind, oldest first.
    pub tenures: Vec<Holder>,
    /// Stretches of two days or more with no Cabinet minister on record.
    pub gaps: Vec<FamilyGap>,
}

/// Who held a ministry over time, following renames.
pub async fn family_tenures(pool: &PgPool, family_key: &str) -> CoreResult<FamilyTenures> {
    let fam = family_rows(pool).await?;
    let members: BTreeSet<&str> = fam
        .iter()
        .filter(|f| f.family_key == family_key)
        .map(|f| f.portfolio_key.as_str())
        .collect();
    if members.is_empty() {
        return Err(CoreError::not_found(format!(
            "no ministry family {family_key}"
        )));
    }
    let steps = crate::civic::step_headings(pool).await?;
    let mut periods: Vec<FamilyPeriod> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let here = s
            .headings
            .iter()
            .find(|(k, _)| members.contains(k.as_str()));
        let next_from = steps.get(i + 1).map(|n| n.effective_from);
        match here {
            Some((k, title)) => {
                let same = periods.last().is_some_and(|p| {
                    p.to.is_none() && p.portfolio_key == *k && p.title_printed == *title
                });
                if !same {
                    if let Some(p) = periods.last_mut()
                        && p.to.is_none()
                    {
                        p.to = Some(s.effective_from);
                    }
                    periods.push(FamilyPeriod {
                        from: s.effective_from,
                        to: None,
                        title_printed: title.clone(),
                        portfolio_key: k.clone(),
                        doc_id: s.latest.clone(),
                        page: None,
                    });
                }
            }
            None => {
                if let Some(p) = periods.last_mut()
                    && p.to.is_none()
                {
                    p.to = Some(s.effective_from);
                }
            }
        }
        let _ = next_from;
    }
    // the ministry's headings, to place sub-ministers
    let rows = minister_rows(pool).await?;
    let mut mine: Vec<MRow> = Vec::new();
    for r in &rows {
        if r.kind == "cabinet_minister" {
            if r.portfolio_key
                .as_deref()
                .is_some_and(|k| members.contains(k))
            {
                mine.push(r.clone());
            }
        } else {
            let step = steps
                .iter()
                .rev()
                .find(|s| s.effective_from <= r.valid_from);
            if let Some(s) = step {
                let hw: Vec<(String, BTreeSet<String>)> = s
                    .headings
                    .iter()
                    .map(|(k, t)| (k.clone(), title_words(t)))
                    .collect();
                let w = title_words(&title_subject(
                    r.title_printed.as_deref().unwrap_or(&r.o_title),
                ));
                if parent_heading(&w, &hw).is_some_and(|k| members.contains(k.as_str())) {
                    mine.push(r.clone());
                }
            }
        }
    }
    let c = context(pool, &mine).await?;
    let tenures: Vec<Holder> = mine.iter().map(|r| holder(&c, r)).collect();
    // gaps in the Cabinet lane
    let mut cab: Vec<&MRow> = mine
        .iter()
        .filter(|r| r.kind == "cabinet_minister" && r.basis != "acting")
        .collect();
    cab.sort_by_key(|r| r.valid_from);
    let mut gaps = Vec::new();
    let mut reach: Option<NaiveDate> = None;
    for r in cab {
        if let Some(end) = reach
            && r.valid_from - end >= Duration::days(2)
        {
            gaps.push(FamilyGap {
                from: end,
                to: r.valid_from,
                days: (r.valid_from - end).num_days(),
                office_kind: "cabinet_minister".to_owned(),
            });
        }
        reach = match (reach, r.valid_to) {
            (_, None) => Some(NaiveDate::MAX),
            (Some(e), Some(t)) => Some(e.max(t)),
            (None, Some(t)) => Some(t),
        };
    }
    let label = fam
        .iter()
        .filter(|f| f.family_key == family_key)
        .max_by_key(|f| f.last_seen.unwrap_or(NaiveDate::MAX))
        .map_or_else(String::new, |f| f.label.clone());
    Ok(FamilyTenures {
        family_key: family_key.to_owned(),
        label,
        periods,
        tenures,
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> BTreeSet<String> {
        title_words(s)
    }

    #[test]
    fn titles_compare_by_their_words() {
        assert_eq!(
            w("Minister of Trade, Commerce, Food Security and Co-operative Development"),
            w("Minister of Trade, Commerce, Food Security and Cooperative Development")
        );
        assert_eq!(
            title_subject("State Minister of Primary Industries"),
            "Primary Industries"
        );
        assert_eq!(
            title_subject("Deputy Minister Foreign Employment"),
            "Deputy Minister Foreign Employment"
        );
    }

    #[test]
    fn a_deputy_belongs_to_the_heading_that_holds_all_its_words() {
        let h = vec![
            (
                "urban-development-construction-and-housing".to_owned(),
                w("Minister of Urban Development, Construction and Housing"),
            ),
            (
                "health-and-mass-media".to_owned(),
                w("Minister of Health and Mass Media"),
            ),
            (
                "finance-planning-and-economic-development".to_owned(),
                w("Minister of Finance, Planning and Economic Development"),
            ),
        ];
        assert_eq!(
            parent_heading(&w("Housing"), &h).as_deref(),
            Some("urban-development-construction-and-housing")
        );
        assert_eq!(
            parent_heading(&w("Health"), &h).as_deref(),
            Some("health-and-mass-media")
        );
        // Economic Development: inside Finance, Planning and Economic Development
        assert_eq!(
            parent_heading(&w("Economic Development"), &h).as_deref(),
            Some("finance-planning-and-economic-development")
        );
        assert_eq!(parent_heading(&w("Fisheries"), &h), None);
        assert_eq!(parent_heading(&w(""), &h), None);
    }

    #[test]
    fn two_headings_that_both_hold_the_words_are_not_guessed() {
        let h = vec![
            ("a".to_owned(), w("Minister of Housing and Construction")),
            (
                "b".to_owned(),
                w("Minister of Housing and Urban Development"),
            ),
        ];
        assert_eq!(parent_heading(&w("Housing"), &h), None);
    }
}

/// `GET /v2/civic/tenures`: the tenures of an office or a person, or of a
/// ministry family over time.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(untagged)]
pub enum TenuresResponse {
    /// `?office=` or `?person=`: oldest first.
    Items(Vec<TenureItem>),
    /// `?family=`: the printed titles by period, every kind of minister, the gaps.
    Family(FamilyTenures),
}

/// Every portrait in a set of holders (for the attribution in `meta`).
#[must_use]
pub fn portraits_of<'a>(holders: impl IntoIterator<Item = &'a Holder>) -> Vec<&'a Portrait> {
    holders
        .into_iter()
        .filter_map(|h| h.portrait.as_ref())
        .collect()
}

/// Every holder an [`OfficesAt`] names.
#[must_use]
pub fn all_holders(o: &OfficesAt) -> Vec<&Holder> {
    let mut v: Vec<&Holder> = Vec::new();
    v.extend(o.president.iter());
    v.extend(o.prime_minister.iter());
    for c in &o.cabinet {
        v.extend(c.holders.holder.iter());
        v.extend(c.holders.other_holders.iter());
        v.extend(c.holders.deputies.iter());
        v.extend(c.holders.state_ministers.iter());
        v.extend(c.holders.non_cabinet_ministers.iter());
    }
    v.extend(o.non_cabinet.iter());
    v.extend(o.state_ministers.iter());
    v.extend(o.deputy_ministers.iter());
    v.extend(o.unmatched.deputy_ministers.iter());
    v.extend(o.unmatched.state_ministers.iter());
    v.extend(o.unmatched.non_cabinet_ministers.iter());
    v
}

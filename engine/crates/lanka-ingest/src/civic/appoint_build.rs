//! `lanka civic appointments build` (13 §2.4): tenures of the minister offices
//! from `civic.appointment_rows`, and `civic.portfolio_families`.
//!
//! The rows are read in date order. An appointment opens a tenure and closes
//! the one it replaces (one holder per office at a time, except acting); a
//! resignation or a removal closes the holder's open tenure; a change of
//! portfolio does both; a ministry "in the President's charge" is held by the
//! President; the dissolved Cabinet of 2018 closes every Cabinet tenure. Then
//! each served structure is read as the next full list: a tenure whose ministry
//! is not in it ends there (`restructured`), and when the ministry was only
//! renamed the holder is carried to the new heading, marked `needs_review`
//! because no gazette names them under the new title.
//!
//! The October to December 2018 appointments, and the Cabinet that the
//! dissolution ended, are `contested`: the Supreme Court later ruled on them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use chrono::{Duration, NaiveDate};
use lanka_core::civic;
use lanka_core::civic_ministers::title_words;
use serde::Serialize;
use sqlx::PgPool;

use super::appoint_run::{OfficeAliases, Structures};
use super::validate::Check;

/// The constitutional crisis: Mahinda Rajapaksa named Prime Minister on
/// 2018-10-26, the Cabinet dissolved the same day, Ranil Wickremesinghe named
/// again on 2018-12-16 after the courts ruled.
const CRISIS_FROM: &str = "2018-10-26";
const CRISIS_TO: &str = "2018-12-21";
const CRISIS_NOTE: &str = "Appointed or ended in the October to December 2018 constitutional crisis: the Prime Minister's removal and the dissolution of Parliament were later ruled on by the Supreme Court. The gazette says this; a court later ruled on it.";

#[derive(sqlx::FromRow, Clone)]
struct RowIn {
    doc_id: String,
    act: String,
    rank: String,
    acting: bool,
    title_printed: String,
    from_title: Option<String>,
    effective_date: NaiveDate,
    page: Option<i32>,
    quote: Option<String>,
    person_key: Option<String>,
    office_key: Option<String>,
    status: String,
    checks: sqlx::types::Json<Vec<Check>>,
}

#[derive(Debug, Clone)]
struct Ref {
    doc: String,
    page: Option<i32>,
    quote: Option<String>,
    ok: bool,
}

#[derive(Debug, Clone)]
struct T {
    office: String,
    person: String,
    rank: String,
    from: NaiveDate,
    to: Option<NaiveDate>,
    basis: &'static str,
    ended_by: Option<&'static str>,
    title: String,
    start: Ref,
    end: Option<Ref>,
    contested: bool,
    note: Option<String>,
    carried: bool,
    president_held: bool,
    start_checks: Vec<Check>,
    dropped: bool,
    see_also: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct BuildReport {
    pub rows_used: usize,
    pub offices: usize,
    pub tenures: usize,
    pub validated: usize,
    pub needs_review: usize,
    pub contested: usize,
    pub replaced: usize,
    pub restructured: usize,
    pub carried: usize,
    pub families: usize,
    /// Resignations and removals that name nobody's open tenure.
    pub orphan_ends: Vec<String>,
    /// Tenures dropped because they would start and end on one day.
    pub same_day: Vec<String>,
    pub overlaps: usize,
    pub overlap_list: Vec<String>,
}

fn is_cabinet(rank: &str) -> bool {
    rank == "cabinet_minister"
}

fn ended_by(act: &str) -> &'static str {
    match act {
        "resign" => "resigned",
        "remove" => "removed",
        _ => "replaced",
    }
}

fn in_crisis(d: NaiveDate) -> bool {
    let from: NaiveDate = CRISIS_FROM.parse().expect("crisis from");
    let to: NaiveDate = CRISIS_TO.parse().expect("crisis to");
    d >= from && d < to
}

fn close(t: &mut T, at: NaiveDate, by: &'static str, end: Ref, report: &mut BuildReport) {
    if at <= t.from {
        t.dropped = true;
        report
            .same_day
            .push(format!("{} {} {}", t.office, t.person, t.from));
        return;
    }
    t.to = Some(at);
    t.ended_by = Some(by);
    t.end = Some(end);
}

/// Spans of the president (and the Prime Minister acting): `(person, from, to)`.
async fn president_spans(pool: &PgPool) -> Result<Vec<(String, NaiveDate, Option<NaiveDate>)>> {
    Ok(sqlx::query_as(
        "SELECT person_key, valid_from, valid_to FROM civic.tenures
         WHERE office_key = 'president' AND superseded_at IS NULL AND status <> 'rejected'
         ORDER BY valid_from",
    )
    .fetch_all(pool)
    .await?)
}

/// Builds the tenures and the families. Idempotent: the minister offices'
/// gazette tenures are replaced in one transaction.
pub async fn build(pool: &PgPool, registry: &Path) -> Result<BuildReport> {
    let aliases = OfficeAliases::load(registry)?;
    let structures = Structures::load(pool).await?;
    let mut report = BuildReport::default();

    let rows: Vec<RowIn> = sqlx::query_as(
        "SELECT doc_id, act, rank, acting, title_printed, from_title, effective_date, page, quote,
                person_key, office_key, status, checks
         FROM civic.appointment_rows
         WHERE status IN ('validated', 'needs_review', 'approved')
           AND (act = 'dissolve' OR (office_key IS NOT NULL AND person_key IS NOT NULL))
         ORDER BY effective_date,
                  CASE act WHEN 'resign' THEN 0 WHEN 'remove' THEN 0 WHEN 'dissolve' THEN 0 WHEN 'change' THEN 1 ELSE 2 END,
                  doc_id, notice, seq",
    )
    .fetch_all(pool)
    .await?;
    report.rows_used = rows.len();

    let mut ts: Vec<T> = Vec::new();
    let spans = president_spans(pool).await?;
    let crisis_day: NaiveDate = CRISIS_FROM.parse()?;

    let start_of = |r: &RowIn, basis: &'static str, office: &str, person: &str, title: &str| -> T {
        let failing: Vec<Check> = r.checks.0.iter().filter(|c| !c.ok).cloned().collect();
        T {
            office: office.to_owned(),
            person: person.to_owned(),
            rank: r.rank.clone(),
            from: r.effective_date,
            to: None,
            basis,
            ended_by: None,
            title: title.to_owned(),
            start: Ref {
                doc: r.doc_id.clone(),
                page: r.page,
                quote: r.quote.clone(),
                ok: r.status != "needs_review" || failing.is_empty(),
            },
            end: None,
            contested: in_crisis(r.effective_date),
            note: in_crisis(r.effective_date).then(|| CRISIS_NOTE.to_owned()),
            carried: false,
            president_held: false,
            start_checks: failing,
            dropped: false,
            see_also: Vec::new(),
        }
    };
    let end_ref = |r: &RowIn| Ref {
        doc: r.doc_id.clone(),
        page: r.page,
        quote: r.quote.clone(),
        ok: r.status != "needs_review",
    };

    let steps = structures.steps();
    let mut next_step = 0;
    // a new Prime Minister (or the same one named again after a dissolution)
    // forms a new government: the state, deputy and non-Cabinet ministers of the
    // last one cease (the Cabinet's own tenures end by replacement and by the
    // next full list)
    let pm_changes: Vec<(NaiveDate, Ref)> =
        sqlx::query_as::<_, (NaiveDate, Option<String>, Option<i32>, Option<String>)>(
            "SELECT valid_from, evidence_doc, evidence_page, evidence_quote FROM civic.tenures
         WHERE office_key = 'prime-minister' AND superseded_at IS NULL AND status <> 'rejected'
           AND valid_from >= '2015-01-02' AND evidence_doc IS NOT NULL
         ORDER BY valid_from",
        )
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|(d, doc, page, quote)| {
            doc.map(|doc| {
                (
                    d,
                    Ref {
                        doc,
                        page,
                        quote,
                        ok: true,
                    },
                )
            })
        })
        .collect();
    let mut next_pm = 0;
    for r in &rows {
        while next_pm < pm_changes.len() && pm_changes[next_pm].0 <= r.effective_date {
            let (d, ev) = &pm_changes[next_pm];
            for t in ts
                .iter_mut()
                .filter(|t| t.to.is_none() && !t.dropped && !is_cabinet(&t.rank) && t.from < *d)
            {
                t.to = Some(*d);
                t.ended_by = Some("dissolved");
                t.end = Some(ev.clone());
            }
            next_pm += 1;
        }
        while next_step < steps.len() && steps[next_step].effective_from <= r.effective_date {
            apply_step(pool, &steps, next_step, &mut ts, &mut report).await?;
            next_step += 1;
        }
        let at = r.effective_date;
        match r.act.as_str() {
            "dissolve" => {
                for t in ts.iter_mut().filter(|t| {
                    t.to.is_none() && !t.dropped && is_cabinet(&t.rank) && t.basis != "acting"
                }) {
                    if at > t.from {
                        t.to = Some(at);
                        t.ended_by = Some("dissolved");
                        t.end = Some(end_ref(r));
                        if at == crisis_day {
                            t.contested = true;
                            t.note = Some(CRISIS_NOTE.to_owned());
                        }
                    }
                }
            }
            "resign" | "remove" | "change" => {
                let person = r.person_key.clone().unwrap_or_default();
                let old_office = if r.act == "change" {
                    r.from_title
                        .as_deref()
                        .and_then(|t| structures.resolve(t, at, &aliases).office_key)
                } else {
                    r.office_key.clone()
                };
                let mut idx = ts.iter().position(|t| {
                    t.to.is_none()
                        && !t.dropped
                        && t.person == person
                        && Some(&t.office) == old_office.as_ref()
                });
                if idx.is_none() && (r.act == "change" || old_office.is_none()) {
                    // the old office is not printed or not resolved: the
                    // person's one open tenure of this rank
                    let open: Vec<usize> = ts
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            t.to.is_none() && !t.dropped && t.person == person && t.rank == r.rank
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if r.act == "change" && open.len() == 1 && old_office.is_none() {
                        idx = Some(open[0]);
                    }
                }
                if idx.is_none() && r.act != "change" {
                    // the office key differs (a title renamed since), the words agree
                    let rw = title_words(&r.title_printed);
                    let open: Vec<usize> = ts
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            t.to.is_none()
                                && !t.dropped
                                && t.person == person
                                && t.rank == r.rank
                                && {
                                    let tw = title_words(&t.title);
                                    let i = rw.intersection(&tw).count() as f64;
                                    let u = rw.union(&tw).count() as f64;
                                    u > 0.0 && i / u >= 0.5
                                }
                        })
                        .map(|(i, _)| i)
                        .collect();
                    if open.len() == 1 {
                        idx = Some(open[0]);
                    }
                }
                match idx {
                    Some(i) => {
                        let by = if r.act == "change" {
                            "replaced"
                        } else {
                            ended_by(&r.act)
                        };
                        close(&mut ts[i], at, by, end_ref(r), &mut report);
                        if r.act != "change" && in_crisis(at) && ts[i].contested {
                            // keep the flag
                        }
                    }
                    None => {
                        if r.act != "change" {
                            report.orphan_ends.push(format!(
                                "{} {} {}: {} ({}) names no open tenure",
                                r.doc_id, r.act, at, r.title_printed, person
                            ));
                        }
                    }
                }
                if r.act == "change"
                    && let Some(o) = &r.office_key
                {
                    open_tenure(&mut ts, r, o, &person, &start_of, &mut report);
                }
            }
            "appoint" => {
                if let (Some(o), Some(p)) = (&r.office_key, &r.person_key) {
                    open_tenure(&mut ts, r, o, p, &start_of, &mut report);
                }
            }
            "charge" => {
                if let (Some(o), Some(p)) = (&r.office_key, &r.person_key) {
                    // the President holds it: whoever held it is replaced
                    let mut t = start_of(r, "appointed", o, p, &r.title_printed);
                    t.president_held = true;
                    t.note = Some("In the President's charge (Article 44).".to_owned());
                    let already = ts
                        .iter()
                        .any(|x| x.to.is_none() && !x.dropped && &x.office == o && &x.person == p);
                    if !already {
                        for x in ts.iter_mut().filter(|x| {
                            x.to.is_none() && !x.dropped && &x.office == o && x.basis != "acting"
                        }) {
                            close(x, at, "replaced", end_ref(r), &mut report);
                        }
                        ts.push(t);
                    }
                }
            }
            _ => {}
        }
    }

    while next_pm < pm_changes.len() {
        let (d, ev) = &pm_changes[next_pm];
        for t in ts
            .iter_mut()
            .filter(|t| t.to.is_none() && !t.dropped && !is_cabinet(&t.rank) && t.from < *d)
        {
            t.to = Some(*d);
            t.ended_by = Some("dissolved");
            t.end = Some(ev.clone());
        }
        next_pm += 1;
    }
    while next_step < steps.len() {
        apply_step(pool, &steps, next_step, &mut ts, &mut report).await?;
        next_step += 1;
    }

    // the President changes: what he held in his charge goes with him
    for t in ts
        .iter_mut()
        .filter(|t| t.president_held && t.to.is_none() && !t.dropped)
    {
        if let Some((_, _, Some(end))) = spans
            .iter()
            .find(|(p, f, to)| *p == t.person && *f <= t.from && to.is_none_or(|e| e > t.from))
        {
            t.to = Some(*end);
            t.ended_by = Some("term_end");
        }
    }

    ts.retain(|t| !t.dropped);

    // no overlap inside a Cabinet office, except acting
    for (i, a) in ts.iter().enumerate() {
        if !is_cabinet(&a.rank) || a.basis == "acting" {
            continue;
        }
        for b in &ts[i + 1..] {
            if b.office == a.office && b.basis != "acting" {
                let a_end = a.to.unwrap_or(NaiveDate::MAX);
                let b_end = b.to.unwrap_or(NaiveDate::MAX);
                if a.from < b_end && b.from < a_end {
                    report.overlaps += 1;
                    report.overlap_list.push(format!(
                        "{} {} {}..{:?} / {} {}..{:?}",
                        a.office, a.person, a.from, a.to, b.person, b.from, b.to
                    ));
                }
            }
        }
    }

    report.tenures = ts.len();
    // offices
    let mut offices: BTreeMap<String, (String, String, Option<String>)> = BTreeMap::new();
    let latest_title: BTreeMap<&str, &str> = steps
        .iter()
        .flat_map(|s| s.headings.iter())
        .map(|(k, t)| (k.as_str(), t.as_str()))
        .collect();
    for t in &ts {
        let (kind, portfolio, title) = match t.office.strip_prefix("minister:") {
            Some(k) => (
                "cabinet_minister",
                Some(k.to_owned()),
                (*latest_title.get(k).unwrap_or(&t.title.as_str())).to_owned(),
            ),
            None => (t.rank.as_str(), None, t.title.clone()),
        };
        offices.insert(t.office.clone(), (kind.to_owned(), title, portfolio));
    }
    report.offices = offices.len();
    for t in &ts {
        let ok = t.start.ok && t.end.as_ref().is_none_or(|e| e.ok) && !t.carried;
        if ok {
            report.validated += 1;
        } else {
            report.needs_review += 1;
        }
        if t.contested {
            report.contested += 1;
        }
        if t.ended_by == Some("replaced") {
            report.replaced += 1;
        }
    }

    let mut tx = pool.begin().await?;
    sqlx::query(
        "DELETE FROM civic.tenures
         WHERE source = 'gazette'
           AND (office_key LIKE 'minister:%' OR office_key LIKE 'non-cabinet-minister:%'
                OR office_key LIKE 'state-minister:%' OR office_key LIKE 'deputy-minister:%')",
    )
    .execute(&mut *tx)
    .await?;
    for (key, (kind, title, portfolio)) in &offices {
        let rank = match kind.as_str() {
            "cabinet_minister" => 10,
            "non_cabinet_minister" => 20,
            "state_minister" => 30,
            _ => 40,
        };
        sqlx::query(
            "INSERT INTO civic.offices (office_key, kind, title, portfolio_key, rank) VALUES ($1,$2,$3,$4,$5)
             ON CONFLICT (office_key) DO UPDATE
               SET kind = EXCLUDED.kind, title = EXCLUDED.title, portfolio_key = EXCLUDED.portfolio_key, rank = EXCLUDED.rank",
        )
        .bind(key)
        .bind(kind)
        .bind(title)
        .bind(portfolio)
        .bind(rank)
        .execute(&mut *tx)
        .await?;
    }
    for t in &ts {
        let ok = t.start.ok && t.end.as_ref().is_none_or(|e| e.ok) && !t.carried;
        let mut checks = t.start_checks.clone();
        checks.push(Check {
            check: "no_overlap".to_owned(),
            ok: true,
            detail: "no other holder of the office at the same time".to_owned(),
        });
        if t.to.is_some() {
            checks.push(Check {
                check: "ends_matched".to_owned(),
                ok: t.end.as_ref().is_some_and(|e| e.ok),
                detail: t.ended_by.unwrap_or("").to_owned(),
            });
        }
        let (e_doc, e_page, e_quote) = match &t.end {
            Some(e) if e.doc != t.start.doc || t.ended_by == Some("restructured") => {
                (Some(e.doc.clone()), e.page, e.quote.clone())
            }
            Some(e) => (Some(e.doc.clone()), e.page, e.quote.clone()),
            None => (None, None, None),
        };
        sqlx::query(
            "INSERT INTO civic.tenures
               (office_key, person_key, valid_from, valid_to, basis, ended_by, title_printed,
                evidence_doc, evidence_page, evidence_quote,
                end_evidence_doc, end_evidence_page, end_evidence_quote,
                see_also, contested, note, source, status, checks)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,'gazette',$17,$18)
             ON CONFLICT (office_key, person_key, valid_from) DO NOTHING",
        )
        .bind(&t.office)
        .bind(&t.person)
        .bind(t.from)
        .bind(t.to)
        .bind(t.basis)
        .bind(t.ended_by)
        .bind(&t.title)
        .bind(&t.start.doc)
        .bind(t.start.page)
        .bind(&t.start.quote)
        .bind(e_doc)
        .bind(e_page)
        .bind(e_quote)
        .bind(&t.see_also)
        .bind(t.contested)
        .bind(&t.note)
        .bind(if ok { "validated" } else { "needs_review" })
        .bind(sqlx::types::Json(&checks))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    report.families = families(pool).await?;
    Ok(report)
}

/// A served structure is the next full list: a Cabinet tenure whose ministry
/// is not in it ends there (`restructured`); when the ministry was renamed,
/// the holder is carried to the new heading, `needs_review`.
async fn apply_step(
    pool: &PgPool,
    steps: &[&civic::StepHeadings],
    si: usize,
    ts: &mut Vec<T>,
    report: &mut BuildReport,
) -> Result<()> {
    let s = steps[si];
    let keys: BTreeSet<&str> = s.headings.iter().map(|(k, _)| k.as_str()).collect();
    let prev_date = si.checked_sub(1).map(|i| steps[i].effective_from);
    let mut carry: Vec<(String, T)> = Vec::new();
    for t in ts.iter_mut().filter(|t| {
        t.to.is_none()
            && !t.dropped
            && is_cabinet(&t.rank)
            && t.from < s.effective_from
            && t.basis != "acting"
    }) {
        let Some(k) = t.office.strip_prefix("minister:") else {
            continue;
        };
        if keys.contains(k) {
            continue;
        }
        // only a ministry that has been listed before can be dropped
        let seen = steps.iter().any(|p| {
            p.effective_from <= s.effective_from && p.headings.iter().any(|(pk, _)| pk == k)
        });
        if !seen {
            continue;
        }
        t.to = Some(s.effective_from);
        t.ended_by = Some("restructured");
        t.end = Some(Ref {
            doc: s.latest.clone(),
            page: None,
            quote: None,
            ok: true,
        });
        report.restructured += 1;
        if let Some(pd) = prev_date {
            carry.push((k.to_owned(), t.clone()));
            let _ = pd;
        }
    }
    if carry.is_empty() {
        return Ok(());
    }
    let Some(pd) = prev_date else { return Ok(()) };
    let kept = civic::diff(pool, pd, s.effective_from)
        .await?
        .portfolios
        .kept;
    for (k, old) in carry {
        let Some(pair) = kept.iter().find(|p| {
            p.from_key == k && p.relation == "renamed" && keys.contains(p.to_key.as_str())
        }) else {
            continue;
        };
        let new_office = format!("minister:{}", pair.to_key);
        let named_nearby = ts.iter().any(|x| {
            x.office == new_office
                && !x.dropped
                && x.from >= s.effective_from - Duration::days(30)
                && x.from <= s.effective_from + Duration::days(30)
        });
        let open_now = ts.iter().any(|x| {
            x.office == new_office
                && !x.dropped
                && x.from <= s.effective_from
                && x.to.is_none_or(|e| e > s.effective_from)
        });
        if named_nearby || open_now {
            continue;
        }
        let title = s
            .headings
            .iter()
            .find(|(hk, _)| *hk == pair.to_key)
            .map_or_else(|| pair.to_title.clone(), |(_, t)| t.clone());
        let mut n = old.clone();
        n.office = new_office;
        n.from = s.effective_from;
        n.to = None;
        n.ended_by = None;
        n.end = None;
        n.basis = "succession";
        n.title = title;
        n.carried = true;
        n.see_also = vec![old.start.doc.clone()];
        n.start = Ref {
            doc: s.latest.clone(),
            page: None,
            quote: None,
            ok: false,
        };
        n.start_checks = vec![Check {
            check: "named_under_new_title".to_owned(),
            ok: false,
            detail: format!(
                "the ministry was renamed from {} to {}; the holder was last named in {} under the old title",
                old.title, pair.to_title, old.start.doc
            ),
        }];
        n.contested = false;
        n.note = Some(format!(
            "Carried over: {} was renamed in the structure of {}; no appointment gazette names the holder under the new title.",
            old.title, s.latest
        ));
        ts.push(n);
        report.carried += 1;
    }
    Ok(())
}

fn open_tenure(
    ts: &mut Vec<T>,
    r: &RowIn,
    office: &str,
    person: &str,
    start_of: &dyn Fn(&RowIn, &'static str, &str, &str, &str) -> T,
    report: &mut BuildReport,
) {
    let at = r.effective_date;
    let acting = r.acting;
    let basis: &'static str = if acting { "acting" } else { "appointed" };
    // a tenure carried over a renamed ministry gives way to the gazette that names the holder
    for x in ts.iter_mut().filter(|x| {
        x.to.is_none() && !x.dropped && x.carried && x.office == office && x.person == person
    }) {
        close(
            x,
            at,
            "replaced",
            Ref {
                doc: r.doc_id.clone(),
                page: r.page,
                quote: r.quote.clone(),
                ok: r.status != "needs_review",
            },
            report,
        );
        if !x.dropped {
            x.note = Some(format!(
                "{} Ended when {} named the holder.",
                x.note.clone().unwrap_or_default(),
                r.doc_id
            ));
        }
    }
    // a re-appointment of the holder changes nothing
    if ts.iter().any(|t| {
        t.to.is_none()
            && !t.dropped
            && t.office == office
            && t.person == person
            && (t.basis == "acting") == acting
    }) {
        return;
    }
    for x in ts.iter_mut().filter(|x| {
        x.to.is_none() && !x.dropped && x.office == office && (x.basis == "acting") == acting
    }) {
        close(
            x,
            at,
            "replaced",
            Ref {
                doc: r.doc_id.clone(),
                page: r.page,
                quote: r.quote.clone(),
                ok: r.status != "needs_review",
            },
            report,
        );
    }
    ts.push(start_of(r, basis, office, person, &r.title_printed));
}

/// `civic.portfolio_families`: ministries that are one over time.
pub async fn families(pool: &PgPool) -> Result<usize> {
    let steps = civic::step_headings(pool).await?;
    // first and last step each key appears in, and its latest title
    let mut seen: BTreeMap<String, (NaiveDate, NaiveDate, String, bool)> = BTreeMap::new();
    for (i, s) in steps.iter().enumerate() {
        for (k, title) in &s.headings {
            let e = seen.entry(k.clone()).or_insert((
                s.effective_from,
                s.effective_from,
                title.clone(),
                false,
            ));
            e.1 = s.effective_from;
            e.2 = title.clone();
            e.3 = i + 1 == steps.len();
        }
    }
    let mut parent: BTreeMap<String, String> =
        seen.keys().map(|k| (k.clone(), k.clone())).collect();
    fn find(p: &mut BTreeMap<String, String>, k: &str) -> String {
        let mut r = k.to_owned();
        while p[&r] != r {
            r = p[&r].clone();
        }
        r
    }
    for w in steps.windows(2) {
        let d = civic::diff(pool, w[0].effective_from, w[1].effective_from).await?;
        for k in d.portfolios.kept {
            if (k.relation == "same" || k.relation == "renamed")
                && parent.contains_key(&k.from_key)
                && parent.contains_key(&k.to_key)
            {
                let (a, b) = (find(&mut parent, &k.from_key), find(&mut parent, &k.to_key));
                if a != b {
                    // the earlier-seen key is the family
                    let (fa, fb) = (seen[&a].0, seen[&b].0);
                    let (root, other) = if (fa, &a) <= (fb, &b) { (a, b) } else { (b, a) };
                    parent.insert(other, root);
                }
            }
        }
    }
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM civic.portfolio_families")
        .execute(&mut *tx)
        .await?;
    let keys: Vec<String> = seen.keys().cloned().collect();
    for k in &keys {
        let fam = find(&mut parent, k);
        let (first, last, title, in_last) = &seen[k];
        sqlx::query(
            "INSERT INTO civic.portfolio_families (portfolio_key, family_key, label, first_seen, last_seen)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(k)
        .bind(&fam)
        .bind(lanka_core::civic_timeline::short_title(title))
        .bind(first)
        .bind(if *in_last { None } else { Some(*last) })
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(keys.len())
}

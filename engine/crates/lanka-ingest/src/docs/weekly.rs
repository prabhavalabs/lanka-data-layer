//! The weekly (ordinary) gazette (13 §1.6): `lk-gazette-weekly`.
//!
//! The site publishes one issue a Friday as a set of PDFs, one per part and
//! section and language (Part I Section (I) General, Section (IIA)
//! Advertising, Part II Legal, Part III Lands, Part IV(A) Provincial Councils,
//! …), not as one document with a number. So the unit of the archive is the
//! **section of one issue**: `gzw-2026-11-27-s1` is Part I Section (I) of the
//! issue of 27 November 2026 (`s<N>` is the site's own `sectionId`, which is
//! stable: 1 = I General, 2 = IIA, 3 = IIB, 4 = III Trade marks, 5 = Legal,
//! 6 = Lands, 7 = IV(A), 8 = IV(B)). Each language has one PDF; the EPUB copies
//! the site also lists are not archived.
//!
//! The listing is two calls:
//!
//! 1. the dates of all issues, newest first, from the server action
//!    `fetchDates` (resolved from the site's own JavaScript like the table
//!    action), in one request: `["<apiEndpoint>", 1, 5000, null]` answers
//!    `{"dates": ["2026-11-27T00:00:00.000Z", …], "total": 1067}`;
//! 2. one page per issue, `GET <issuePageUrl>?date=YYYY-MM-DD`, whose
//!    server-rendered React payload carries `partContentArray`:
//!    `{"<part>": {"<sectionId>": [{partNo, sectionId, section, language,
//!    uploadedFile, uploadedFileFormat}, …]}}`.
//!
//! The pages are polite-paced (`issueDelayMs`, 1 s). An incremental run
//! re-reads the newest four issues (the press uploads the sections over
//! several days) and goes on until an issue has nothing new or changed.
//!
//! **Privacy.** The kind of a section is fixed by the listing
//! ([`lanka_core::docs_search::weekly_section_kind`]) and is stored when the
//! row is created, so a title-only section is never indexed, not even before
//! `lanka docs excerpts` has run (13 §1.5, 13 §1.6).

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, NaiveDate, Utc};
use regex::Regex;
use serde_json::{Value, json};
use sqlx::PgPool;

use super::harvest::{
    Collection, Mode, Options, Report, persist_action_id, upsert_record, withdraw_docs,
};
use super::record::{self, DocRecord, FileRef, Kind};
use super::rsc::{Row, rows};
use super::{DocsError, action};

/// The newest issues an incremental run always re-reads.
pub const ALWAYS_REREAD: usize = 4;

/// Waits before a retry after a 429, a 5xx or a network error.
const BACKOFF: [u64; 3] = [5, 20, 60];

/// A section of an issue as the page lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub part_no: i64,
    pub section_id: i64,
    /// `SECTION (I) – GENERAL`
    pub name: String,
    /// One PDF per language, in the order the page lists them (`si`, `ta`, `en`).
    pub pdfs: Vec<(String, String)>,
    /// How many PDFs of a language the page listed beyond the first (not kept).
    pub extra_pdfs: usize,
}

/// `Part I, Section (I): General`
#[must_use]
pub fn section_label(part_no: i64, section_id: i64, upstream: &str) -> String {
    match section_id {
        1 => "Part I, Section (I): General".to_owned(),
        2 => "Part I, Section (IIA): Advertising".to_owned(),
        3 => "Part I, Section (IIB): Advertising".to_owned(),
        4 => "Part I, Section (III): Trade marks and patent notices".to_owned(),
        5 => "Part II: Legal".to_owned(),
        6 => "Part III: Lands".to_owned(),
        7 => "Part IV(A): Provincial councils".to_owned(),
        8 => "Part IV(B): Local government".to_owned(),
        _ => {
            let name = upstream.split_whitespace().collect::<Vec<_>>().join(" ");
            let part = match part_no {
                1 => "I",
                2 => "II",
                3 => "III",
                4 => "IV",
                5 => "V",
                6 => "VI",
                _ => "?",
            };
            if name.is_empty() {
                format!("Part {part}")
            } else {
                format!("Part {part}: {name}")
            }
        }
    }
}

/// `Weekly Gazette of 27 November 2026 - Part I, Section (I): General`
#[must_use]
pub fn section_title(date: NaiveDate, label: &str) -> String {
    format!("Weekly Gazette of {} - {label}", date.format("%-d %B %Y"))
}

/// The `doc_id` of a section: `gzw-2026-11-27-s1`.
#[must_use]
pub fn section_doc_id(prefix: &str, date: NaiveDate, section_id: i64) -> String {
    format!("{prefix}-{date}-s{section_id}")
}

/// A section as the stored record: its PDFs, its fixed kind, its hash.
pub fn section_record(prefix: &str, date: NaiveDate, s: &Section) -> Result<DocRecord> {
    let label = section_label(s.part_no, s.section_id, &s.name);
    let title = json!({ "en": section_title(date, &label), "si": null, "ta": null });
    let kind = lanka_core::docs_search::weekly_section_kind(s.section_id);
    let mut files: Vec<FileRef> = Vec::new();
    for (lang, path) in &s.pdfs {
        let Some(lang) = ["si", "ta", "en"].into_iter().find(|l| l == lang) else {
            continue;
        };
        if files.iter().any(|f| f.lang == lang) {
            continue;
        }
        files.push(FileRef {
            lang,
            path: path.clone(),
            name: None,
        });
    }
    files.sort_by_key(|f| f.lang);
    let upstream_id = format!("gz:{date}:s{}", s.section_id);
    let record = json!({
        "id": upstream_id,
        "issuedOn": date.to_string(),
        "partNo": s.part_no,
        "sectionId": s.section_id,
        "section": s.name,
        "title": title,
        "files": files.iter().map(|f| json!({"lang": f.lang, "path": f.path, "name": null})).collect::<Vec<_>>(),
    });
    let meta_hash = record::hash_record(&record);
    Ok(DocRecord {
        upstream_id,
        number: None,
        sub_number: None,
        doc_id_base: section_doc_id(prefix, date, s.section_id),
        issued_on: date,
        title,
        keywords: None,
        upstream_updated_at: None,
        files,
        record,
        meta_hash,
        kind: Some(kind.to_owned()),
    })
}

fn lang_of(language: &str) -> Option<&'static str> {
    record::lang_code(language)
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m
            .get(key)
            .or_else(|| m.values().find_map(|x| find_key(x, key))),
        Value::Array(a) => a.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

/// The dates of the `fetchDates` answer, newest first; `None` when the body
/// has no frame with `dates` (the signature of a rejected server action).
pub fn parse_dates(body: &str) -> Result<Option<(Vec<NaiveDate>, Option<i64>)>> {
    for (_, row) in rows(body.as_bytes()) {
        let Row::Json(Value::Object(obj)) = row else {
            continue;
        };
        let Some(Value::Array(dates)) = obj.get("dates") else {
            continue;
        };
        let mut out = Vec::with_capacity(dates.len());
        for d in dates {
            let s = d.as_str().context("a date that is not text")?;
            out.push(record::parse_date(s)?);
        }
        let total = obj.get("total").and_then(Value::as_i64);
        return Ok(Some((out, total)));
    }
    Ok(None)
}

/// Every `self.__next_f.push([1,"…"])` string of a server-rendered page, joined.
fn flight_payload(html: &str) -> Result<String> {
    let re = Regex::new(r#"self\.__next_f\.push\(\[1,("(?:[^"\\]|\\.)*")\]\)"#)
        .context("flight regex")?;
    let mut out = String::new();
    for c in re.captures_iter(html) {
        let s: String =
            serde_json::from_str(&c[1]).context("a React flight chunk is not a JSON string")?;
        out.push_str(&s);
    }
    Ok(out)
}

/// The sections of an issue page, in part and section order, and its
/// `selectedDate`.
pub fn parse_issue(html: &str) -> Result<(Option<NaiveDate>, Vec<Section>)> {
    let payload = flight_payload(html)?;
    let mut parts: Option<Value> = None;
    let mut selected: Option<NaiveDate> = None;
    for (_, row) in rows(payload.as_bytes()) {
        let Row::Json(v) = row else { continue };
        if parts.is_none()
            && let Some(p) = find_key(&v, "partContentArray")
        {
            parts = Some(p.clone());
        }
        if selected.is_none()
            && let Some(Value::String(s)) = find_key(&v, "selectedDate")
        {
            selected = record::parse_date(s).ok();
        }
    }
    let Some(Value::Object(parts)) = parts else {
        return Err(DocsError::UpstreamChanged(
            "the issue page has no partContentArray".to_owned(),
        )
        .into());
    };
    let mut by_key: BTreeMap<(i64, i64), Section> = BTreeMap::new();
    for (_, sections) in &parts {
        let Value::Object(sections) = sections else {
            continue;
        };
        for (_, entries) in sections {
            let Value::Array(entries) = entries else {
                continue;
            };
            for e in entries {
                let part_no = e.get("partNo").and_then(Value::as_i64).unwrap_or(0);
                let Some(section_id) = e.get("sectionId").and_then(Value::as_i64) else {
                    continue;
                };
                let is_pdf = e
                    .get("uploadedFileFormat")
                    .and_then(Value::as_str)
                    .is_some_and(|f| f.eq_ignore_ascii_case("pdf"));
                let sec = by_key
                    .entry((part_no, section_id))
                    .or_insert_with(|| Section {
                        part_no,
                        section_id,
                        name: e
                            .get("section")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_owned(),
                        pdfs: Vec::new(),
                        extra_pdfs: 0,
                    });
                if !is_pdf {
                    continue;
                }
                let (Some(lang), Some(path)) = (
                    e.get("language").and_then(Value::as_str).and_then(lang_of),
                    e.get("uploadedFile")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|p| !p.is_empty()),
                ) else {
                    continue;
                };
                if sec.pdfs.iter().any(|(l, _)| l == lang) {
                    sec.extra_pdfs += 1;
                } else {
                    sec.pdfs.push((lang.to_owned(), path.to_owned()));
                }
            }
        }
    }
    Ok((selected, by_key.into_values().collect()))
}

/// An incremental run stops after an issue when the always-re-read window is
/// behind it and the issue had nothing new or changed.
#[must_use]
pub const fn incremental_stop(issues_done: usize, new_or_changed: usize) -> bool {
    issues_done >= ALWAYS_REREAD && new_or_changed == 0
}

// ── the client ─────────────────────────────────────────────────────────────

struct Client {
    http: reqwest::Client,
    page_url: String,
    api_endpoint: String,
    issue_page_url: String,
    action_id: Option<String>,
    refreshed: bool,
}

enum Attempt {
    Rejected(String),
    Retry(anyhow::Error),
}

impl Client {
    fn new(col: &Collection) -> Result<Self> {
        let cfg = &col.cfg;
        Ok(Self {
            http: super::client(Duration::from_secs(cfg.list_timeout_secs))?,
            page_url: cfg.page_url.clone(),
            api_endpoint: cfg.api_endpoint.clone(),
            issue_page_url: cfg
                .issue_page_url
                .clone()
                .context("a weekly collection needs `issuePageUrl` in its harvest settings")?,
            action_id: cfg.action_id.clone(),
            refreshed: false,
        })
    }

    async fn once_dates(&self, id: &str) -> Result<(Vec<NaiveDate>, Option<i64>), Attempt> {
        let body = json!([self.api_endpoint, 1, 5000, null]);
        let resp = self
            .http
            .post(&self.page_url)
            .header("next-action", id)
            .header("accept", "text/x-component")
            .header("content-type", "text/plain;charset=UTF-8")
            .body(body.to_string())
            .send()
            .await
            .map_err(|e| Attempt::Retry(anyhow!(e).context("date list request")))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| Attempt::Retry(anyhow!(e).context("date list body")))?;
        if text.contains("Server action not found") {
            return Err(Attempt::Rejected(format!(
                "HTTP {status}: Server action not found"
            )));
        }
        if status.as_u16() == 429 || status.is_server_error() {
            return Err(Attempt::Retry(anyhow!("date list answered HTTP {status}")));
        }
        if !status.is_success() {
            return Err(Attempt::Rejected(format!("HTTP {status}")));
        }
        match parse_dates(&text) {
            Ok(Some(d)) => Ok(d),
            Ok(None) => Err(Attempt::Rejected(format!(
                "HTTP {status} without a dates frame ({} bytes)",
                text.len()
            ))),
            Err(e) => Err(Attempt::Retry(e)),
        }
    }

    /// Every issue date, newest first. Re-resolves the action id once when it
    /// is refused.
    async fn dates(&mut self) -> Result<Vec<NaiveDate>> {
        let mut reresolved = false;
        loop {
            let id = match &self.action_id {
                Some(id) => id.clone(),
                None => {
                    let id =
                        action::resolve_named(&self.http, &self.page_url, action::DATES_ACTION)
                            .await?;
                    self.refreshed = true;
                    self.action_id = Some(id.clone());
                    id
                }
            };
            let mut tries = 0usize;
            let outcome = loop {
                match self.once_dates(&id).await {
                    Err(Attempt::Retry(e)) if tries < BACKOFF.len() => {
                        tracing::warn!(error = %e, wait = BACKOFF[tries], "date list failed; backing off");
                        tokio::time::sleep(Duration::from_secs(BACKOFF[tries])).await;
                        tries += 1;
                    }
                    other => break other,
                }
            };
            match outcome {
                Ok((dates, total)) => {
                    if total.is_some_and(|t| t > i64::try_from(dates.len()).unwrap_or(i64::MAX)) {
                        return Err(DocsError::UpstreamChanged(format!(
                            "the date list has {} of {} dates",
                            dates.len(),
                            total.unwrap_or_default()
                        ))
                        .into());
                    }
                    return Ok(dates);
                }
                Err(Attempt::Retry(e)) => return Err(e),
                Err(Attempt::Rejected(why)) => {
                    self.action_id = None;
                    if reresolved {
                        return Err(DocsError::UpstreamChanged(format!(
                            "the date list action was rejected after re-resolving its id ({why})"
                        ))
                        .into());
                    }
                    tracing::warn!(why, "date list action rejected; re-resolving its id");
                    reresolved = true;
                }
            }
        }
    }

    /// The sections of one issue.
    async fn issue(&self, date: NaiveDate) -> Result<Vec<Section>> {
        let url = format!("{}?date={date}", self.issue_page_url);
        let mut tries = 0usize;
        loop {
            let res: Result<String, anyhow::Error> = async {
                let r = self.http.get(&url).send().await?;
                let status = r.status();
                if status.as_u16() == 429 || status.is_server_error() {
                    bail!("HTTP {status}");
                }
                if !status.is_success() {
                    return Err(
                        DocsError::UpstreamChanged(format!("GET {url}: HTTP {status}")).into(),
                    );
                }
                Ok(r.text().await?)
            }
            .await;
            match res {
                Ok(html) => {
                    let (selected, sections) = parse_issue(&html)?;
                    if selected.is_some_and(|s| s != date) {
                        return Err(DocsError::UpstreamChanged(format!(
                            "{url} answered the issue of {}",
                            selected.unwrap_or(date)
                        ))
                        .into());
                    }
                    return Ok(sections);
                }
                Err(e) if tries < BACKOFF.len() && e.downcast_ref::<DocsError>().is_none() => {
                    tracing::warn!(error = %e, %date, wait = BACKOFF[tries], "issue page failed; backing off");
                    tokio::time::sleep(Duration::from_secs(BACKOFF[tries])).await;
                    tries += 1;
                }
                Err(e) => return Err(e.context(format!("issue {date}"))),
            }
        }
    }
}

// ── the run ────────────────────────────────────────────────────────────────

/// Lists the weekly gazette: every issue date, then the issues newest first.
/// `incremental` stops at the first quiet issue past the newest
/// [`ALWAYS_REREAD`]; `sweep` reads them all and withdraws what is gone.
pub async fn list(
    pool: &PgPool,
    col: &Collection,
    opts: &Options,
    mode: Mode,
    started: DateTime<Utc>,
    report: &mut Report,
) -> Result<()> {
    let mut client = Client::new(col)?;
    let mut dates = client.dates().await?;
    if client.refreshed {
        persist_action_id(pool, &col.id, client.action_id.as_deref()).await;
    }
    dates.sort_by(|a, b| b.cmp(a));
    dates.dedup();
    let listed_dates = dates.len();
    if let Some(s) = opts.since {
        dates.retain(|d| *d >= s);
    }
    let delay = Duration::from_millis(col.cfg.issue_delay_ms);
    let mut remaining = opts.limit;
    let mut failed_dates = 0usize;
    let mut walked = 0usize;
    let mut complete = true;
    for (i, date) in dates.iter().enumerate() {
        if remaining == Some(0) || opts.max_pages.is_some_and(|m| i >= m as usize) {
            complete = false;
            break;
        }
        if i > 0 {
            tokio::time::sleep(delay).await;
        }
        let sections = match client.issue(*date).await {
            Ok(s) => s,
            Err(e) if e.downcast_ref::<DocsError>().is_some() => return Err(e),
            Err(e) => {
                tracing::warn!(%date, error = %format!("{e:#}"), "issue skipped");
                failed_dates += 1;
                report.skipped += 1;
                continue;
            }
        };
        report.pages += 1;
        walked += 1;
        let mut new_or_changed = 0usize;
        let mut tx = pool.begin().await?;
        for s in &sections {
            if remaining == Some(0) {
                complete = false;
                break;
            }
            if s.pdfs.is_empty() {
                continue;
            }
            let rec = match section_record(&col.cfg.doc_prefix, *date, s) {
                Ok(r) => r,
                Err(e) => {
                    tracing::warn!(%date, section = s.section_id, error = %e, "section skipped");
                    report.skipped += 1;
                    continue;
                }
            };
            let up = upsert_record(&mut tx, &col.id, &rec, Utc::now()).await?;
            report.listed += 1;
            match up.sighting.kind {
                Kind::New => {
                    report.new += 1;
                    new_or_changed += 1;
                }
                Kind::Changed => {
                    report.changed += 1;
                    new_or_changed += 1;
                }
                Kind::Unchanged => {}
            }
            if up.sighting.reappeared {
                report.reappeared += 1;
            }
            if let Some(r) = remaining.as_mut() {
                *r -= 1;
            }
        }
        tx.commit().await?;
        tracing::info!(%date, sections = sections.len(), new = report.new, changed = report.changed, "issue stored");
        if mode == Mode::Incremental && incremental_stop(i + 1, new_or_changed) {
            complete = false;
            break;
        }
    }
    if mode == Mode::Sweep {
        let whole = complete && opts.since.is_none() && failed_dates == 0 && walked == listed_dates;
        if record::may_withdraw(whole, i64::from(report.listed), None) {
            let gone: Vec<String> = sqlx::query_scalar(
                "SELECT doc_id FROM docs.documents
                  WHERE collection = $1 AND withdrawn_at IS NULL AND last_seen_at < $2",
            )
            .bind(&col.id)
            .bind(started)
            .fetch_all(pool)
            .await?;
            report.withdrawn = i32::try_from(withdraw_docs(pool, &gone).await?)?;
        } else {
            tracing::warn!(failed_dates, "partial sweep: nothing withdrawn");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUE: &str = include_str!("../../tests/fixtures/docs/weekly_issue.html");
    const DATES: &str = include_str!("../../tests/fixtures/docs/weekly_dates.txt");

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("date")
    }

    #[test]
    fn the_dates_frame_is_found() {
        let (dates, total) = parse_dates(DATES).expect("parse").expect("frame");
        assert_eq!(dates.len(), 10);
        assert_eq!(dates[0], d(2026, 11, 27));
        assert_eq!(dates[9], d(2026, 9, 25));
        assert_eq!(total, Some(1067));
        assert!(
            parse_dates("Server action not found.")
                .expect("parse")
                .is_none()
        );
        assert!(parse_dates("1:{\"a\":1}\n").expect("parse").is_none());
    }

    #[test]
    fn an_issue_page_lists_its_sections_with_one_pdf_a_language() {
        let (selected, sections) = parse_issue(ISSUE).expect("issue");
        assert_eq!(selected, Some(d(2026, 11, 27)));
        let ids: Vec<(i64, i64)> = sections.iter().map(|s| (s.part_no, s.section_id)).collect();
        assert_eq!(ids, vec![(1, 1), (1, 2), (2, 5), (4, 7), (4, 8)]);
        let general = &sections[0];
        assert_eq!(general.name, "SECTION (I) – GENERAL");
        // the EPUB copies are not kept: one PDF per language
        assert_eq!(
            general.pdfs,
            vec![
                (
                    "si".to_owned(),
                    "gazette-content/2026.11.27-I-I ---(S) press_1796037833.pdf".to_owned()
                ),
                (
                    "en".to_owned(),
                    "gazette-content/I-I (E) 27.11.2026_1796287038.pdf".to_owned()
                ),
            ]
        );
        // a section the page lists a PDF twice for keeps the first, and counts the other
        let legal = &sections[2];
        assert_eq!(legal.pdfs.len(), 2);
        assert_eq!(legal.extra_pdfs, 0);
    }

    #[test]
    fn a_section_is_a_document_with_a_fixed_kind() {
        let (_, sections) = parse_issue(ISSUE).expect("issue");
        let date = d(2026, 11, 27);
        let rec = section_record("gzw", date, &sections[0]).expect("record");
        assert_eq!(rec.doc_id_base, "gzw-2026-11-27-s1");
        assert_eq!(rec.upstream_id, "gz:2026-11-27:s1");
        assert_eq!(rec.number, None);
        assert_eq!(rec.kind.as_deref(), Some("weekly_general"));
        assert_eq!(
            rec.title["en"],
            "Weekly Gazette of 27 November 2026 - Part I, Section (I): General"
        );
        assert_eq!(
            rec.files.iter().map(|f| f.lang).collect::<Vec<_>>(),
            ["en", "si"]
        );
        // the same section again hashes the same; a changed file changes the hash
        let again = section_record("gzw", date, &sections[0]).expect("record");
        assert_eq!(rec.meta_hash, again.meta_hash);
        let mut moved = sections[0].clone();
        moved.pdfs[0].1.push('x');
        assert_ne!(
            section_record("gzw", date, &moved)
                .expect("record")
                .meta_hash,
            rec.meta_hash
        );
        // the kinds of the others: private-data sections are title only
        let kinds: Vec<(String, bool)> = sections
            .iter()
            .map(|s| {
                let k = section_record("gzw", date, s)
                    .expect("record")
                    .kind
                    .expect("kind");
                let open = lanka_core::docs_search::is_body_searchable(&k);
                (k, open)
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("weekly_general".to_owned(), true),
                ("weekly_advertising".to_owned(), false),
                ("weekly_legal".to_owned(), false),
                ("weekly_provincial".to_owned(), true),
                ("weekly_local".to_owned(), false),
            ]
        );
    }

    #[test]
    fn unknown_sections_are_title_only_and_still_named() {
        assert_eq!(
            section_label(5, 11, "Quarterly Book Statement"),
            "Part V: Quarterly Book Statement"
        );
        assert_eq!(section_label(6, 12, ""), "Part VI");
        let s = Section {
            part_no: 6,
            section_id: 12,
            name: "List of Jurors".to_owned(),
            pdfs: vec![("en".to_owned(), "gazette-content/j.pdf".to_owned())],
            extra_pdfs: 0,
        };
        let rec = section_record("gzw", d(2026, 3, 6), &s).expect("record");
        assert_eq!(rec.kind.as_deref(), Some("weekly_other"));
        assert!(!lanka_core::docs_search::is_body_searchable("weekly_other"));
        assert_eq!(rec.doc_id_base, "gzw-2026-03-06-s12");
    }

    #[test]
    fn a_page_without_sections_is_upstream_changed() {
        let err = parse_issue("<html>nothing</html>").expect_err("no payload");
        assert!(err.to_string().contains("upstream_changed"), "{err}");
    }

    #[test]
    fn the_walk_stops_at_the_first_quiet_issue_after_the_newest_four() {
        assert!(!incremental_stop(1, 0));
        assert!(!incremental_stop(3, 0));
        assert!(incremental_stop(4, 0));
        assert!(!incremental_stop(4, 2));
        assert!(incremental_stop(9, 0));
    }
}

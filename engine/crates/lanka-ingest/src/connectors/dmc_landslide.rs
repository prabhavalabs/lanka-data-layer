//! Landslide early warnings of the Disaster Management Centre, issued by the
//! National Building Research Organisation / Institute (NBRO / NBRI).
//!
//! The DMC site lists each message as a PDF ("Landslide Warning" report
//! type 5, newest first, with the issue date and time). A message is a
//! text-layer PDF: page 1 holds the message id, update number and validity
//! period, the following pages one table, "Locations for Potential Risk":
//! a row per district, and in the columns Level 1 (Yellow, watch), Level 2
//! (Amber, alert) and Level 3 (Red, evacuate) the Divisional Secretariat
//! (DS) divisions at that level, as a comma / "and" separated list that ends
//! with the fixed text "Divisional Secretariat Division(s) (DSD) and
//! surrounding areas." The level is the column, so the text alone does not say
//! it: the reader works on word boxes.
//!
//! - The column of a list is found from the column headers ("Level 1" …
//!   centred over their column, so a column's left edge lies between the
//!   centres of the headers before and after it) and from the left edge of the
//!   fixed closing text, which every list starts at.
//! - A list belongs to the district whose label is the first at or below the
//!   list's top (a label is centred in its row, lists are top-aligned).
//! - Names carry markers: `*` newly added with the last update, `↑` / `↓`
//!   (once or twice) shifted up or down a level; they are kept as printed.
//!
//! `extract` writes one record per (district, level, DS name); `standardise`
//! matches names to p-codes inside the district through the registry's name
//! crosswalk (`crosswalks/ds-name-aliases.csv`), keeps the last message of
//! each issue day and emits `dis.landslide_warning_level` (1, 2 or 3) per DS
//! division and day, with the message, issue time, validity period and
//! source URL in the observation's locator.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use lanka_core::Method;
use lanka_extractd::{Word, Words};
use regex::Regex;
use sha2::{Digest, Sha256};

use crate::connector::{
    Candidate, Connector, DiscoverCtx, Discovery, ExtractCtx, Fetched, ObsRow, OutputHeader,
    OutputKind, OutputSink, StdCtx,
};
use crate::connectors::dcs_census::{Match, NameIndex};
use crate::extract::{ExtractOut, ExtractRef, Record};

pub struct DmcLandslide;

/// Connector version (part of every extract and run record).
pub const VERSION: &str = "1.1.0";

pub const SOURCE: &str = "dmc";
const DATASET: &str = "dmc-landslide-warnings";
const INDICATOR: &str = "dis.landslide_warning_level";
const TABLE: &str = "warning";
/// DMC "Landslide Warning" reports, newest first: one page of `PAGE` rows.
const LISTING: &str = "https://www.dmc.gov.lk/index.php?option=com_dmcreports&view=reports&Itemid=276&report_type_id=5&lang=en&limit=100";
const PAGE: usize = 100;
/// Stops a listing that ignores `limitstart` (about 15 years of messages).
const MAX_PAGES: usize = 50;
/// The first day read. Every message since then is read on every run: the
/// dataset is the history of warnings, so a fixed start (not the newest N
/// messages) keeps an old day from dropping out when a new message arrives.
const FROM: &str = "2026-10-04";
/// The newest messages are requested again (the DMC may correct one); older
/// ones are reused from the archive.
const RECHECK: usize = 3;
const SITE: &str = "https://www.dmc.gov.lk";

// ───────────────────────────── the PDF reader ─────────────────────────────

/// One DS division named in a message.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub page: u32,
    /// Top of the list the name came from (points), for provenance.
    pub y: f32,
    pub district: String,
    /// 1 (yellow, watch), 2 (amber, alert) or 3 (red, evacuate).
    pub level: u8,
    /// The DS division as printed, without its marker.
    pub ds: String,
    /// `*` / `↑` / `↓…` as printed before the name, else empty.
    pub marker: String,
}

/// A parsed message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub message_id: String,
    pub update: Option<u32>,
    /// `YYYY-MM-DD` the first warning of the episode was issued.
    pub first_issued: Option<String>,
    /// `YYYY-MM-DDTHH:MM` (Sri Lanka time) the message was issued.
    pub issued_at: String,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub warnings: Vec<Warning>,
}

/// Words of one line (same page, similar vertical centre), left to right.
struct Line<'w> {
    words: Vec<&'w Word>,
    y0: f32,
}

fn lines_of<'w>(ws: &[&'w Word]) -> Vec<Line<'w>> {
    let mut v: Vec<&Word> = ws.to_vec();
    v.sort_by(|a, b| {
        a.cy()
            .total_cmp(&b.cy())
            .then(a.bbox[0].total_cmp(&b.bbox[0]))
    });
    let mut out: Vec<(f32, Vec<&Word>)> = Vec::new();
    for w in v {
        match out.last_mut() {
            Some((cy, l)) if (w.cy() - *cy).abs() <= 0.45 * w.height().max(1.0) => l.push(w),
            _ => out.push((w.cy(), vec![w])),
        }
    }
    out.into_iter()
        .map(|(_, mut l)| {
            l.sort_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]));
            let y0 = l.iter().map(|w| w.bbox[1]).fold(f32::MAX, f32::min);
            Line { words: l, y0 }
        })
        .collect()
}

fn is_marker_char(c: char) -> bool {
    matches!(c, '*' | '↑' | '↓' | '⇑' | '⇓' | '↟' | '↡')
}

/// `["* Pasbage Korale", "↓ Udadumbara", "Haldummulla"]` from the text of a
/// list: split at commas and "and", the leading markers split off the name.
fn split_names(text: &str) -> Vec<(String, String)> {
    // A marker always starts a name, so it ends the one before it even
    // where the comma is missing ("Warakapola * Bulathkohupitiya").
    let mut spaced = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if is_marker_char(c)
            && spaced
                .trim_end()
                .chars()
                .last()
                .is_some_and(|l| !is_marker_char(l) && l != ',')
        {
            spaced.push(',');
        }
        spaced.push(c);
    }
    let text = spaced
        .replace(" and ", ", ")
        .replace(" or ", ", ")
        .replace('\n', " ");
    text.split(',')
        .filter_map(|piece| {
            let piece = piece.trim();
            let marker: String = piece
                .chars()
                .take_while(|c| is_marker_char(*c) || c.is_whitespace())
                .filter(|c| !c.is_whitespace())
                .collect();
            let name = piece
                .trim_start_matches(|c: char| is_marker_char(c) || c.is_whitespace())
                .trim_end_matches('.')
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // "Rideemaliyadda and" at the end of a list whose last name is missing.
            let name = name.strip_suffix(" and").unwrap_or(&name).to_owned();
            (!name.is_empty()).then_some((marker, name))
        })
        .collect()
}

/// The DS divisions a printed name stands for: one, or two where the comma
/// between them is missing ("Passara Soranathota"). Both halves must be
/// divisions of the district; anything else is no match.
fn match_divisions(
    printed: &str,
    find: impl Fn(&str) -> Option<Match>,
) -> Vec<(String, &'static str)> {
    let code = |m: Match| match m {
        Match::Exact(p) => (p, "name_exact"),
        Match::Alias(p) => (p, "name_alias"),
    };
    if let Some(m) = find(printed) {
        return vec![code(m)];
    }
    printed
        .match_indices(' ')
        .find_map(|(i, _)| Some((find(&printed[..i])?, find(&printed[i + 1..])?)))
        .map(|(a, b)| vec![code(a), code(b)])
        .unwrap_or_default()
}

/// The first word on the line right of `w`, if it is within `gap` points.
fn next_on_line<'w>(ws: &[&'w Word], w: &Word, gap: f32) -> Option<&'w Word> {
    ws.iter()
        .copied()
        .filter(|o| {
            (o.cy() - w.cy()).abs() < 0.5 * w.height().max(1.0)
                && o.bbox[0] >= w.bbox[2] - 1.0
                && o.bbox[0] - w.bbox[2] <= gap
        })
        .min_by(|a, b| a.bbox[0].total_cmp(&b.bbox[0]))
}

/// Reads one message. `Ok(None)` when the document has no warning table
/// (the DMC also posts covering letters in this list).
pub fn parse_message(words: &Words) -> Result<Option<Message>> {
    let all: String = words
        .words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let Some(header_page) = words
        .words
        .iter()
        .find(|w| w.text == "Level")
        .map(|w| w.page)
    else {
        return Ok(None);
    };
    let re = |p: &str| Regex::new(p).context("regex");
    let mut m = Message::default();
    let id = re(r"Message ID\s*:?\s*(LEWM-[0-9-]+)")?
        .captures(&all)
        .context("no message id")?;
    id[1].trim_end_matches('-').clone_into(&mut m.message_id);
    m.update = re(r"Update\s*:?\s*(\d+)\s*(?:st|nd|rd|th)")?
        .captures(&all)
        .and_then(|c| c[1].parse().ok());
    m.first_issued = re(r"First warning issued date\s*:?\s*(\d{2})-(\d{2})-(\d{4})")?
        .captures(&all)
        .map(|c| format!("{}-{}-{}", &c[3], &c[2], &c[1]));
    if let Some(c) = re(
        r"From\s+(\d{2}:\d{2})\s*hrs\s+on\s+(\d{2})\.(\d{2})\.(\d{4})\s+To\s+(\d{2}:\d{2})\s*hrs\s+on\s+(\d{2})\.(\d{2})\.(\d{4})",
    )?
    .captures(&all)
    {
        m.valid_from = Some(format!("{}-{}-{}T{}", &c[4], &c[3], &c[2], &c[1]));
        m.valid_until = Some(format!("{}-{}-{}T{}", &c[8], &c[7], &c[6], &c[5]));
    }
    // "28-11-2026, 16:00 hrs" printed above "Date and time issued"; else the
    // time in the message id (LEWM-28-11-2026-1600-05).
    let issued = re(r"(\d{2})-(\d{2})-(\d{4}),?\s*(\d{2}):(\d{2})\s*hrs\s+Date and time issued")?
        .captures(&all)
        .map(|c| format!("{}-{}-{}T{}:{}", &c[3], &c[2], &c[1], &c[4], &c[5]))
        .or_else(|| {
            re(r"LEWM-(\d{2})-(\d{2})-(\d{4})-(\d{2})(\d{2})")
                .ok()?
                .captures(&m.message_id)
                .map(|c| format!("{}-{}-{}T{}:{}", &c[3], &c[2], &c[1], &c[4], &c[5]))
        })
        .context("no issue time")?;
    m.issued_at = issued;

    // Column headers on the first page of the table.
    let page_words = |p: u32| -> Vec<&Word> { words.on_page(p).collect() };
    let hp = page_words(header_page);
    let mut centres: Vec<(u8, f32)> = Vec::new();
    let mut header_bottom = 0f32;
    for w in hp.iter().filter(|w| w.text == "Level") {
        let Some(n) = next_on_line(&hp, w, 8.0) else {
            continue;
        };
        let Ok(level) = n.text.parse::<u8>() else {
            continue;
        };
        let Some(colour) = next_on_line(&hp, n, 8.0).filter(|c| c.text.starts_with('(')) else {
            continue;
        };
        centres.push((level, f32::midpoint(w.bbox[0], colour.bbox[2])));
        header_bottom = header_bottom.max(w.bbox[3]).max(colour.bbox[3]);
    }
    centres.sort_by(|a, b| a.1.total_cmp(&b.1));
    ensure!(
        centres.len() >= 2
            && centres
                .iter()
                .enumerate()
                .all(|(i, c)| usize::from(c.0) == i + 1),
        "{}: the Level column headers are not Level 1, 2 (, 3) in order: {centres:?}",
        m.message_id
    );
    let page_count = words
        .pages
        .iter()
        .map(|p| p.page)
        .max()
        .unwrap_or(header_page);
    // The table runs from below the headers to the note line, over as many
    // pages as it takes (a row, even its closing text, may be split by a page
    // break; the later pages repeat no header).
    let mut regions: Vec<(u32, Vec<&Word>)> = Vec::new();
    for page in header_page..=page_count {
        let ws = page_words(page);
        let y_start = if page == header_page {
            header_bottom
        } else {
            0.0
        };
        let y_end = ws
            .iter()
            .filter(|w| w.text == "Note:" && w.bbox[1] >= y_start)
            .map(|w| w.bbox[1])
            .fold(f32::MAX, f32::min);
        regions.push((
            page,
            ws.iter()
                .copied()
                .filter(|w| w.bbox[1] >= y_start - 0.5 && w.bbox[3] <= y_end + 0.5)
                .collect(),
        ));
        if y_end < f32::MAX {
            break;
        }
    }
    m.warnings = read_table(&regions, &centres, &m.message_id)?;
    Ok(Some(m))
}

/// A list being read: names from its top, until the closing text.
struct Pending {
    page: u32,
    top: f32,
    text: Vec<String>,
}

/// The warnings of the table over its pages.
fn read_table(
    regions: &[(u32, Vec<&Word>)],
    centres: &[(u8, f32)],
    message_id: &str,
) -> Result<Vec<Warning>> {
    // Left edges of the lists: where the closing "Divisional Secretariat …"
    // starts. The column grid is the same on every page.
    let mut edges: Vec<f32> = Vec::new();
    for w in regions
        .iter()
        .flat_map(|(_, r)| r.iter())
        .filter(|w| w.text == "Divisional")
    {
        if !edges.iter().any(|e| (e - w.bbox[0]).abs() < 3.0) {
            edges.push(w.bbox[0]);
        }
    }
    edges.sort_by(f32::total_cmp);
    let Some(&first_edge) = edges.first() else {
        return Ok(Vec::new());
    };
    // A column's left edge lies between the centres of the headers around it.
    let level_of = |edge: f32| -> u8 {
        let before = centres.iter().filter(|c| c.1 < edge).count();
        centres[before.min(centres.len() - 1)].0
    };
    // District labels: the column left of the first list, per page.
    let mut labels: Vec<(u32, f32, String)> = Vec::new(); // (page, centre y, text)
    for (page, region) in regions {
        let line_h = region
            .iter()
            .map(|w| w.height())
            .fold(0.0_f32, f32::max)
            .max(8.0);
        let mut sorted: Vec<&Word> = region
            .iter()
            .copied()
            .filter(|w| w.bbox[2] <= first_edge + 1.0 && w.bbox[0] < first_edge - 3.0)
            .collect();
        sorted.sort_by(|a, b| {
            a.cy()
                .total_cmp(&b.cy())
                .then(a.bbox[0].total_cmp(&b.bbox[0]))
        });
        let mut cur: Vec<&Word> = Vec::new();
        let mut flush = |cur: &mut Vec<&Word>| {
            if cur.is_empty() {
                return;
            }
            let cy = cur.iter().map(|w| w.cy()).sum::<f32>() / cur.len() as f32;
            let text = cur
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            labels.push((*page, cy, text));
            cur.clear();
        };
        for w in sorted {
            if let Some(last) = cur.last()
                && w.cy() - last.cy() > 2.2 * line_h
            {
                flush(&mut cur);
            }
            cur.push(w);
        }
        flush(&mut cur);
    }
    labels.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    // The first label at or below the top of a list, on its page or after it.
    let district_of = |page: u32, top: f32| -> Option<&str> {
        labels
            .iter()
            .find(|(p, cy, _)| *p > page || (*p == page && *cy >= top - 1.0))
            .map(|(_, _, t)| t.as_str())
    };

    let mut out = Vec::new();
    for (i, &edge) in edges.iter().enumerate() {
        let right = edges.get(i + 1).copied().unwrap_or(f32::MAX);
        let level = level_of(edge);
        let mut pending: Option<Pending> = None;
        let mut closing_lines = 0usize; // lines of closing text read so far; 0 = not in it
        for (page, region) in regions {
            let col: Vec<&Word> = region
                .iter()
                .copied()
                .filter(|w| w.bbox[0] >= edge - 4.0 && w.bbox[0] < right - 4.0)
                .collect();
            for l in lines_of(&col) {
                let text = |l: &Line| {
                    l.words
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                let ends_closing = l.words.last().is_some_and(|w| w.text == "areas.");
                if closing_lines > 0 {
                    closing_lines += 1;
                    ensure!(
                        closing_lines <= 5,
                        "{message_id}: page {page}: the closing text of a list does not end in 'surrounding areas.'"
                    );
                    if ends_closing {
                        closing_lines = 0;
                    }
                    continue;
                }
                if l.words.first().is_some_and(|w| w.text == "Divisional") {
                    // The list is complete.
                    if let Some(pd) = pending.take() {
                        let district = district_of(pd.page, pd.top).with_context(|| {
                            format!(
                                "{message_id}: page {}: a list at y={:.0} has no district label",
                                pd.page, pd.top
                            )
                        })?;
                        for (marker, ds) in split_names(&pd.text.join(" ")) {
                            out.push(Warning {
                                page: pd.page,
                                y: pd.top,
                                district: district.to_owned(),
                                level,
                                ds,
                                marker,
                            });
                        }
                    }
                    closing_lines = if ends_closing { 0 } else { 1 };
                    continue;
                }
                pending
                    .get_or_insert_with(|| Pending {
                        page: *page,
                        top: l.y0,
                        text: Vec::new(),
                    })
                    .text
                    .push(text(&l));
            }
        }
        ensure!(
            pending.is_none() && closing_lines == 0,
            "{message_id}: level {level}: the table ends inside a list"
        );
    }
    out.sort_by(|a, b| {
        a.page
            .cmp(&b.page)
            .then(a.y.total_cmp(&b.y))
            .then(a.level.cmp(&b.level))
    });
    Ok(out)
}

// ───────────────────────────── the listing ────────────────────────────────

/// (date `YYYY-MM-DD`, time `HH:MM`, absolute URL) of each listed message,
/// newest first as listed.
pub fn parse_listing(html: &str) -> Result<Vec<(String, String, String)>> {
    let base = reqwest::Url::parse(SITE)?;
    let doc = scraper::Html::parse_document(html);
    let row = scraper::Selector::parse("tr").map_err(|e| anyhow::anyhow!("selector: {e}"))?;
    let td = scraper::Selector::parse("td").map_err(|e| anyhow::anyhow!("selector: {e}"))?;
    let a = scraper::Selector::parse("a[href]").map_err(|e| anyhow::anyhow!("selector: {e}"))?;
    let date = Regex::new(r"^\d{4}-\d{2}-\d{2}$")?;
    let time = Regex::new(r"^\d{2}:\d{2}$")?;
    let mut out = Vec::new();
    for r in doc.select(&row) {
        let cells: Vec<String> = r
            .select(&td)
            .map(|c| c.text().collect::<String>().trim().to_owned())
            .collect();
        let Some(href) = r
            .select(&a)
            .filter_map(|l| l.value().attr("href"))
            .find(|h| h.to_ascii_lowercase().ends_with(".pdf"))
        else {
            continue;
        };
        let (Some(d), Some(t)) = (
            cells.iter().find(|c| date.is_match(c)),
            cells.iter().find(|c| time.is_match(c)),
        ) else {
            continue;
        };
        let url = base.join(href.trim())?.to_string();
        out.push((d.clone(), t.clone(), url));
    }
    Ok(out)
}

/// Adds the messages of one listing page (newest first) issued since `FROM`,
/// each once: a message published while the pages are read moves the others
/// down a row. Returns whether an older page may hold more.
fn add_page(rows: &mut Vec<(String, String, String)>, page: Vec<(String, String, String)>) -> bool {
    let full = page.len() >= PAGE;
    let reached_start = page.iter().any(|(d, _, _)| d.as_str() < FROM);
    let before = rows.len();
    for r in page {
        if r.0.as_str() >= FROM && !rows.iter().any(|(_, _, u)| *u == r.2) {
            rows.push(r);
        }
    }
    full && !reached_start && rows.len() > before
}

// ───────────────────────────── the connector ──────────────────────────────

#[async_trait]
impl Connector for DmcLandslide {
    fn source_id(&self) -> &str {
        SOURCE
    }

    fn version(&self) -> &str {
        VERSION
    }

    async fn discover(&self, ctx: &DiscoverCtx<'_>) -> Result<Discovery> {
        let mut candidates = Vec::new();
        if let Some(dir) = &ctx.opts.from_dir {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .with_context(|| format!("--from {}", dir.display()))?
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter(|n| n.to_ascii_lowercase().ends_with(".pdf"))
                .collect();
            names.sort();
            for n in names {
                candidates.push(Candidate {
                    key: n.trim_end_matches(".pdf").to_owned(),
                    url: format!("{SITE}/images/dmcreports/{n}"),
                    local_path: Some(dir.join(&n)),
                    media_type: Some("application/pdf".to_owned()),
                    ..Candidate::default()
                });
            }
            ensure!(!candidates.is_empty(), "--from {}: no PDFs", dir.display());
            return Ok(Discovery {
                candidates,
                fingerprint: None,
                ..Discovery::default()
            });
        }
        let mut rows = Vec::new();
        for page in 0..MAX_PAGES {
            let url = format!("{LISTING}&limitstart={}", page * PAGE);
            let html = ctx
                .http
                .get(&url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .with_context(|| format!("GET {url}"))?
                .text()
                .await
                .context("reading the DMC listing")?;
            let found = parse_listing(&html)?;
            ensure!(
                page > 0 || !found.is_empty(),
                "the DMC landslide warning listing has no messages (page layout changed?)"
            );
            if !add_page(&mut rows, found) {
                break;
            }
        }
        ensure!(
            !rows.is_empty(),
            "the DMC landslide warning listing has no message since {FROM}"
        );
        let mut seen: BTreeMap<String, u32> = BTreeMap::new();
        let mut h = Sha256::new();
        for (d, t, url) in rows {
            let base = format!("lewm-{}-{}", d.replace('-', ""), t.replace(':', ""));
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            let key = if *n == 1 { base } else { format!("{base}-{n}") };
            h.update(url.as_bytes());
            h.update([0]);
            candidates.push(Candidate {
                key,
                url,
                media_type: Some("application/pdf".to_owned()),
                edition: Some(format!("{d} {t}")),
                ..Candidate::default()
            });
        }
        let settled = candidates
            .iter()
            .skip(RECHECK)
            .map(|c| c.key.clone())
            .collect();
        Ok(Discovery {
            candidates,
            fingerprint: Some(h.finalize().into()),
            settled,
        })
    }

    async fn extract(&self, ctx: &ExtractCtx<'_>, fetched: &[Fetched]) -> Result<Vec<ExtractOut>> {
        let mut records: Vec<Record> = Vec::new();
        let mut first_error: Option<anyhow::Error> = None;
        let mut read_any = false;
        for (ai, f) in fetched.iter().enumerate() {
            let words = ctx
                .sandbox
                .pdf_words(&f.read()?, 0, 0)
                .await
                .with_context(|| format!("reading {}", f.url))?;
            match parse_message(&words).with_context(|| f.url.clone()) {
                Ok(Some(m)) => {
                    read_any = true;
                    for w in &m.warnings {
                        let mut fields = BTreeMap::new();
                        let mut put = |k: &str, v: &str| {
                            fields.insert(k.to_owned(), v.to_owned());
                        };
                        put("message_id", &m.message_id);
                        put("issued_at", &m.issued_at);
                        put("district", &w.district);
                        put("level", &w.level.to_string());
                        put("ds", &w.ds);
                        put("marker", &w.marker);
                        if let Some(u) = m.update {
                            put("update", &u.to_string());
                        }
                        if let Some(v) = &m.first_issued {
                            put("first_issued", v);
                        }
                        if let Some(v) = &m.valid_from {
                            put("valid_from", v);
                        }
                        if let Some(v) = &m.valid_until {
                            put("valid_until", v);
                        }
                        records.push(Record {
                            table_id: TABLE.to_owned(),
                            record_idx: u32::try_from(records.len())?,
                            path: format!("page:{};y:{:.0}", w.page, w.y),
                            fields,
                            artifact_idx: u32::try_from(ai)?,
                        });
                    }
                    if m.warnings.is_empty() {
                        // A message with the table and no names is a message
                        // of "no areas": keep its id so the day is not lost.
                        let mut fields = BTreeMap::new();
                        fields.insert("message_id".to_owned(), m.message_id.clone());
                        fields.insert("issued_at".to_owned(), m.issued_at.clone());
                        records.push(Record {
                            table_id: "message".to_owned(),
                            record_idx: u32::try_from(records.len())?,
                            path: "message".to_owned(),
                            fields,
                            artifact_idx: u32::try_from(ai)?,
                        });
                    }
                }
                Ok(None) => {
                    tracing::warn!(url = %f.url, "not a landslide warning message (no Level table); skipped");
                }
                // Only the newest message has to read; an older one that
                // does not is skipped with a warning.
                Err(e) if ai > 0 => {
                    tracing::warn!(url = %f.url, "skipping an older message that does not read: {e:#}");
                }
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        if let Some(e) = first_error {
            return Err(e);
        }
        ensure!(read_any, "no landslide warning message could be read");
        Ok(vec![ExtractOut::Records(records)])
    }

    fn standardise(
        &self,
        ctx: &StdCtx<'_>,
        extracts: &[ExtractRef],
        sink: &mut dyn OutputSink,
    ) -> Result<()> {
        let ds = ctx
            .registry
            .dataset(DATASET)
            .with_context(|| format!("registry has no dataset {DATASET}"))?;
        ensure!(
            ds.indicators.iter().any(|i| i.id == INDICATOR),
            "{DATASET} does not declare {INDICATOR}"
        );
        let aliases =
            std::fs::read_to_string(ctx.registry.root.join("crosswalks/ds-name-aliases.csv"))
                .unwrap_or_default();
        let units: Vec<_> = ctx
            .lookup
            .units
            .iter()
            .filter(|u| u.level >= 1)
            .cloned()
            .collect();
        ensure!(
            !units.is_empty(),
            "no admin units in geo.units: run `lanka ingest run hdx-cod-ab-lka` first"
        );
        let names = NameIndex::new(&units, &aliases)?;

        // message id → (issued_at, records); the last message of each issue
        // day is that day's warning.
        struct Msg<'a> {
            issued_at: &'a str,
            extract: usize,
            rows: Vec<&'a Record>,
        }
        let mut messages: BTreeMap<&str, Msg> = BTreeMap::new();
        for (ei, x) in extracts.iter().enumerate() {
            for r in x.data.records() {
                let (Some(id), Some(at)) = (r.fields.get("message_id"), r.fields.get("issued_at"))
                else {
                    continue;
                };
                let m = messages.entry(id.as_str()).or_insert_with(|| Msg {
                    issued_at: at.as_str(),
                    extract: ei,
                    rows: Vec::new(),
                });
                if r.table_id == TABLE {
                    m.rows.push(r);
                }
            }
        }
        let mut last_of_day: BTreeMap<&str, (&str, &Msg)> = BTreeMap::new();
        for (id, m) in &messages {
            let day = m.issued_at.get(..10).context("issued_at")?;
            match last_of_day.get(day) {
                Some((_, cur)) if cur.issued_at >= m.issued_at => {}
                _ => {
                    last_of_day.insert(day, (id, m));
                }
            }
        }
        let mut rows: Vec<ObsRow> = Vec::new();
        let mut unmatched: Vec<String> = Vec::new();
        for (day, (id, m)) in &last_of_day {
            // (ds p-code) → highest level of the day's last message
            let mut best: BTreeMap<String, (u8, &Record, &str)> = BTreeMap::new();
            for r in &m.rows {
                let f = |k: &str| r.fields.get(k).map_or("", String::as_str);
                let level: u8 = f("level").parse().context("level")?;
                let Some(dm) = names.district(f("district")) else {
                    unmatched.push(format!("{id}: district {:?}", f("district")));
                    continue;
                };
                let dcode = match dm {
                    Match::Exact(p) | Match::Alias(p) => p,
                };
                let matched = match_divisions(f("ds"), |n| names.ds(&dcode, n));
                if matched.is_empty() {
                    unmatched.push(format!("{id}: {} / {}", f("district"), f("ds")));
                }
                for (code, method) in matched {
                    let slot = best.entry(code).or_insert((0, r, method));
                    if level > slot.0 {
                        *slot = (level, r, method);
                    }
                }
            }
            for (code, (level, r, method)) in best {
                let f = |k: &str| r.fields.get(k).cloned();
                let art = &extracts[m.extract].artifact(r.artifact_idx)?;
                let mut row = ObsRow::reported(
                    INDICATOR,
                    code,
                    (*day).to_owned(),
                    String::new(),
                    Some(f64::from(level)),
                );
                row.artifact = r.artifact_idx as usize;
                row.method = Method::PdfText;
                row.verbatim = f("ds");
                row.locator = serde_json::json!({
                    "url": art.url,
                    "message_id": id,
                    "update": f("update"),
                    "issued_at": f("issued_at"),
                    "valid_from": f("valid_from"),
                    "valid_until": f("valid_until"),
                    "first_issued": f("first_issued"),
                    "district": f("district"),
                    "ds": f("ds"),
                    "marker": f("marker"),
                    "position": r.path,
                    "geo_match": { "name": f("ds"), "method": method },
                });
                rows.push(row);
            }
        }
        if !unmatched.is_empty() {
            unmatched.sort();
            unmatched.dedup();
            ctx.warn(format!(
                "{} warned area(s) not matched to a DS division (add a level-3 alias to crosswalks/ds-name-aliases.csv): {}",
                unmatched.len(),
                unmatched.join("; ")
            ));
        }
        ensure!(!messages.is_empty(), "dmc: no messages in the extract");
        if rows.is_empty() && !unmatched.is_empty() {
            bail!("dmc: no warned area matched a DS division");
        }
        sink.begin(OutputHeader {
            dataset_id: DATASET.to_owned(),
            kind: OutputKind::Observations,
            vintage: Some(format!(
                "DMC landslide early warnings, {} messages",
                messages.len()
            )),
        })?;
        for r in rows {
            sink.obs(r)?;
        }
        sink.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DMC list (trimmed): date, time and PDF of each message, newest first.
    #[test]
    fn the_listing_gives_date_time_and_pdf() {
        let html = include_str!("../../tests/fixtures/dmc-listing.html");
        let rows = parse_listing(html).expect("listing");
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].0, "2026-11-28");
        assert_eq!(rows[0].1, "16:00");
        assert_eq!(
            rows[0].2,
            "https://www.dmc.gov.lk/images/dmcreports/Landslide_EW_Report_at_1600hrs_on_2026__1795866659.pdf"
        );
        assert_eq!(
            (rows[1].0.as_str(), rows[1].1.as_str()),
            ("2026-11-27", "21:00")
        );
        assert_eq!(
            (rows[6].0.as_str(), rows[6].1.as_str()),
            ("2026-11-21", "05:00")
        );
        assert!(
            rows[6]
                .2
                .ends_with("LEWM_21-11-2026_05_00-1__1795220098.pdf")
        );
        assert!(parse_listing("<p>no table</p>").expect("empty").is_empty());
    }

    /// The Badulla list of 2026-12-13: a comma missing between two divisions
    /// and a closing "and" with no name after it.
    #[test]
    fn a_missing_comma_or_last_name_loses_no_division() {
        let names: Vec<String> = split_names("Haputhale, Passara Soranathota, Rideemaliyadda and")
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        assert_eq!(
            names,
            ["Haputhale", "Passara Soranathota", "Rideemaliyadda"]
        );
        let find = |n: &str| {
            ["Passara", "Soranathota", "Uva Paranagama"]
                .contains(&n)
                .then(|| Match::Exact(n.to_owned()))
        };
        let codes = |n: &str| -> Vec<String> {
            match_divisions(n, find)
                .into_iter()
                .map(|(c, _)| c)
                .collect()
        };
        assert_eq!(codes("Passara Soranathota"), ["Passara", "Soranathota"]);
        assert_eq!(codes("Uva Paranagama"), ["Uva Paranagama"]);
        assert!(codes("Passara Unknown").is_empty());
    }

    /// Every message since `FROM` is kept, over as many pages as it takes.
    #[test]
    fn listing_pages_are_read_back_to_the_first_day() {
        let msg = |day: &str, n: usize| (day.to_owned(), "16:00".to_owned(), format!("u{n}.pdf"));
        let mut rows = Vec::new();
        // A full page of newer messages: an older page may hold more.
        let first: Vec<_> = (0..PAGE).map(|n| msg("2026-12-01", n)).collect();
        assert!(add_page(&mut rows, first.clone()));
        // The last message again (the list moved a row), then the start day
        // and one before it: done, and the earlier one is left out.
        let second = vec![
            msg("2026-12-01", PAGE - 1),
            msg(FROM, PAGE),
            msg("2026-10-03", PAGE + 1),
        ];
        assert!(!add_page(&mut rows, second));
        assert_eq!(rows.len(), PAGE + 1);
        assert_eq!(rows.last().map(|r| r.0.as_str()), Some(FROM));
        // A site that ignores the page offset does not loop.
        assert!(!add_page(&mut rows, first));
        assert_eq!(rows.len(), PAGE + 1);
    }

    /// A covering letter (no Level table) is not a message.
    #[test]
    fn a_document_without_the_level_table_is_not_a_message() {
        let words = Words {
            pages: Vec::new(),
            words: vec![Word {
                page: 1,
                text: "Letter".to_owned(),
                bbox: [0.0, 0.0, 10.0, 10.0],
                conf: None,
            }],
        };
        assert_eq!(parse_message(&words).expect("parses"), None);
    }

    #[test]
    fn names_split_at_commas_and_or_and_markers() {
        let got = split_names(
            "Thumpane, * Udunuwara and Minipe ↓↓ Walapane Kandy Four Gravets or Gangawata Korale.",
        );
        let pairs: Vec<(&str, &str)> = got.iter().map(|(m, n)| (m.as_str(), n.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("", "Thumpane"),
                ("*", "Udunuwara"),
                ("", "Minipe"),
                ("↓↓", "Walapane Kandy Four Gravets"),
                ("", "Gangawata Korale"),
            ]
        );
        let got = split_names("Warakapola * Bulathkohupitiya");
        assert_eq!(got.len(), 2);
        assert_eq!(got[1], ("*".to_owned(), "Bulathkohupitiya".to_owned()));
    }
}

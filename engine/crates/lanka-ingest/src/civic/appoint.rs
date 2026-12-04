//! The appointment parser (13 §2.4, track C3, phase 2): the words of a
//! Presidential Secretariat gazette to **rows**, one per name and office, each
//! with the person as printed, the office title as printed, the effective date
//! and the words it was read from. Pure: no database, no registry.
//!
//! A gazette holds one or more *notices*, each opening with "It is hereby
//! notified" and closing at "By order of". A notice does one thing to one
//! kind of office: it appoints, accepts a resignation, removes, changes a
//! portfolio, or says a ministry is in the President's charge. The names and
//! the offices of a notice are read as two ordered lists and paired by
//! position; a printed table pairs them row by row, and a scrambled one (the
//! OCR sometimes reads a column at a time) still keeps the order. A notice
//! whose lists do not have the same length pairs nothing and says so.

use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use serde::Serialize;

/// What a notice does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Appoint,
    Resign,
    Remove,
    /// A portfolio changes: the old office ends, the new one begins.
    Change,
    /// The ministry is "in the President's charge".
    Charge,
    /// The Cabinet is dissolved (Article 46(2) removal of the Prime Minister).
    Dissolve,
}

impl Act {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Appoint => "appoint",
            Self::Resign => "resign",
            Self::Remove => "remove",
            Self::Change => "change",
            Self::Charge => "charge",
            Self::Dissolve => "dissolve",
        }
    }
}

/// Which office a title names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    Cabinet,
    NonCabinet,
    State,
    Deputy,
}

impl Rank {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cabinet => "cabinet_minister",
            Self::NonCabinet => "non_cabinet_minister",
            Self::State => "state_minister",
            Self::Deputy => "deputy_minister",
        }
    }
}

/// One name and one office, as printed.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Row {
    /// The person as printed, honorifics and "M.P." dropped. `None` for a
    /// notice that names no person (a ministry in the President's charge).
    pub name: Option<String>,
    /// The office as printed: `Minister of Finance`.
    pub title: String,
    pub rank: Rank,
    /// "to act as", "Acting Minister".
    pub acting: bool,
    /// For a change of portfolio: the office the person leaves. `title` is
    /// the new one.
    pub from_title: Option<String>,
    /// A date printed against this row (a "Date" column), when it differs
    /// from the notice's.
    pub effective: Option<NaiveDate>,
    /// 1-based page of the gazette's English text.
    pub page: i32,
    /// The words the row was read from (name and office, one line).
    pub quote: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Notice {
    pub act: Act,
    pub effective: NaiveDate,
    /// The date was printed in the notice; false = the gazette's own date.
    pub effective_printed: bool,
    pub page: i32,
    pub rows: Vec<Row>,
    /// Problems the reader saw: unequal lists, no date, no names.
    pub warnings: Vec<String>,
    /// Every name has an office and every office a name.
    pub complete: bool,
    /// How the lists were paired: `rows`, `columns`, `lines`, `sentence`.
    pub layout: &'static str,
}

// ───────────────────────────── cleaning ─────────────────────────────────────

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:\s*\d*[AB]?\s*I\s+fldgi\b.*$|GAZETTE EXTRAORDINARY OF THE.*$|^\s*\d{0,2}[AB]\s*-?\s*[GE]\s*\d+.*$|downloaded from www\.documents\.gov\.lk|This Gazette Extraordinary can be|\bP\s?ART\s+I\s*:\s*S\s?EC.*$|\bPart I\s*:\s*Sec.*$|^\s*\d{1,2}[AB]\s*$|^\s*(?:[A-Z]{0,3}\s*)?\d{2}\s*-\s*\d{3,4}(?:\s*/\s*\d+)?\s*$)").expect("header regex")
});
static CELL_HEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bName\s+(?:Subject|Office|Portfolio|Offi\s?ce)s?\b|^\s*(?:Name|Office|Offi ce|Portfolio|Subject)\s*$")
        .expect("cell head regex")
});

/// The lines of the text with page numbers, page furniture removed.
pub(super) fn lines(text: &str) -> Vec<(i32, String)> {
    let mut out = Vec::new();
    for (i, page) in text.split('\u{c}').enumerate() {
        let n = i32::try_from(i + 1).unwrap_or(i32::MAX);
        for line in page.lines() {
            let mut l = line.trim().to_owned();
            // the page furniture can be glued to the end of a content line
            if let Some(p) = l.find("I fldgi") {
                l.truncate(p);
            }
            let l = HEADER.replace_all(&l, "").trim().to_owned();
            if l.is_empty() || l.chars().all(|c| !c.is_alphanumeric()) {
                continue;
            }
            out.push((n, l));
        }
    }
    out
}

// ───────────────────────────── dates ────────────────────────────────────────

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

fn month_no(s: &str) -> Option<u32> {
    let s = s.to_lowercase();
    MONTHS
        .iter()
        .position(|m| s.len() >= 3 && m.starts_with(&s[..3.min(s.len())]) && m.starts_with(&s))
        .map(|p| u32::try_from(p + 1).unwrap_or(1))
}

static DATE_DMY_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d{1,2})\s*(?:st|nd|rd|th)?\s*(?:of\s+)?(January|February|March|April|May|June|July|August|September|October|November|December)[,.]?\s*(\d{4})")
        .expect("date regex 1")
});
static DATE_MDY_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(January|February|March|April|May|June|July|August|September|October|November|December)\s*(\d{1,2})\s*(?:st|nd|rd|th)?\s*[,.]?\s*(\d{4})")
        .expect("date regex 2")
});
static DATE_NUM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(\d{1,2})\s*[./]\s*(\d{1,2})\s*[./]\s*(\d{4})\b").expect("date regex 3")
});

/// The first date in a string, in any of the shapes the gazettes print:
/// `January 12, 2015`, `12th January 2015`, `12.01.2015`.
#[must_use]
pub fn first_date(s: &str) -> Option<NaiveDate> {
    let mut best: Option<(usize, NaiveDate)> = None;
    let mut take = |pos: usize, d: Option<NaiveDate>| {
        if let Some(d) = d
            && best.is_none_or(|(p, _)| pos < p)
        {
            best = Some((pos, d));
        }
    };
    if let Some(c) = DATE_DMY_WORD.captures(s) {
        take(
            c.get(0).map_or(0, |m| m.start()),
            NaiveDate::from_ymd_opt(c[3].parse().ok()?, month_no(&c[2])?, c[1].parse().ok()?),
        );
    }
    if let Some(c) = DATE_MDY_WORD.captures(s) {
        take(
            c.get(0).map_or(0, |m| m.start()),
            NaiveDate::from_ymd_opt(c[3].parse().ok()?, month_no(&c[1])?, c[2].parse().ok()?),
        );
    }
    if let Some(c) = DATE_NUM.captures(s) {
        take(
            c.get(0).map_or(0, |m| m.start()),
            NaiveDate::from_ymd_opt(c[3].parse().ok()?, c[2].parse().ok()?, c[1].parse().ok()?),
        );
    }
    best.map(|(_, d)| d)
}

static EFFECT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:with\s+effect\s+from|w\.?\s?e\.?\s?f\.?|effective\s+from|with\s+effect|effect\s+from|from)\s*:?\s*").expect("effect regex")
});

/// The effective date a notice prints: the first date after "with effect
/// from" (or just "from").
fn effective_date(body: &str) -> Option<NaiveDate> {
    for m in EFFECT.find_iter(body) {
        let rest = &body[m.end()..];
        // the date must follow at once
        let head: String = rest.chars().take(40).collect();
        if let Some(d) = first_date(&head) {
            return Some(d);
        }
    }
    None
}

// ───────────────────────────── names and offices ────────────────────────────

const MINISTER: &str = r"(?:(?:(?:State|Deputy|Non[- ]?Cabinet|Cabinet|Acting)\s+)*Minister\s+(?:of|for)\b|(?:State|Deputy|Non[- ]?Cabinet)\s+Minister\b\s+[A-Z])";

static NAME_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\bHon(?:ou?rable)?[.,]?\s*(?:Prime\s+Minister\s+)?(?:\(\s*(?:Mrs|Ms|Dr|Prof|Mr)\s*\.?\s*\)\s*)?(?:(?:Dr|Prof|Mrs|Ms|Mr|Field\s+Marshal|Admiral|Major\s+General|General)\.?\s+)?")
        .expect("name start regex")
});

/// Where a printed name stops: the Member of Parliament mark, a dash, the
/// start of an office or of the next name, or a verb.
static NAME_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?x)
          ,?\s*(?:M\s?\.\s?P\s?\.?|MP\b|Member\s+of\s+Parliament)
        | \s+-+\s | \s+–\s
        | {m}
        | \b(?:Foreign|Prime)\s+Minister\b
        | \bHon\b
        | \b(?:resigned|has\s+resigned|have\s+resigned|has\s+been|who|from|as\s+the|as\s+a|as\s+Minister|has\s+relinquished|relinquish)\b",
        m = MINISTER
    ))
    .expect("name end regex")
});

static OFFICE_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:(?:State|Deputy|Non[- ]?Cabinet|Cabinet|Acting)\s+)*Minister\s+(?:of|for)\b\s*|(?:State|Deputy|Non[- ]?Cabinet)\s+Minister\b\s+(?:[A-Z])")
        .expect("office start regex")
});

/// Where a printed office stops.
static OFFICE_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?x)
          \.\s | \.$ | [\x22;\u{{201d}}]
        | ,\s*(?:with|w\.e\.f|from)\b
        | \bHon\b
        | {m}
        | \b(?:State|Deputy)\s+Minister\b | \bNon[- ]?Cabinet\s+Minister\b | \bForeign\s+Minister\b
        | \bBy\s+[Oo]rder\b | \bName\b | \bPortfolio\b | \bSubject\b
        | \s-\s | \s–\s
        | \b[Ww]ith\s+effect\b | \bw\.e\.f\b
        | \bfrom\s+(?:\d|[A-Z][a-z]+\s+\d)
        | \bas\s+the\s+Minister
        | \s+and\s+(?:Hon|appoint)
        | \bby\s+(?:His|Her|the|Hon)\b | \bhas\b | \bhave\b | \bwho\b
        | \b\d{{1,2}}\s*\.\s*\d{{1,2}}\s*\.\s*\d{{4}}\b | \s\d{{1,2}}(?:\s|$) | \bField\s+Marshal\b
        | \bunder\s+Article\b | \bin\s+the\s+exercise\b | \bresigned\b | \bremoved\b",
        m = MINISTER
    ))
    .expect("office end regex")
});

static FOREIGN_MINISTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bForeign\s+Minister\b").expect("foreign regex"));

static NUMBERING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|\s)\(?\d{1,3}\)?\.(?:\s|$)").expect("numbering regex"));

/// A name as printed: honorifics and the Member of Parliament mark dropped,
/// whitespace collapsed.
#[must_use]
pub fn clean_name(s: &str) -> String {
    static TAIL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)[\s,.\-–]*(?:M\s?\.\s?P\s?\.?|MP|Member of Parliament|Esq(?:uire)?\.?)\s*$",
        )
        .expect("tail regex")
    });
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^[\s,.\-–]*(?:\(\s*(?:Mrs|Ms|Dr|Prof|Mr)\s*\.?\s*\)\s*|(?:Dr|Prof|Mrs|Ms|Mr)\.\s*)*")
            .expect("lead regex")
    });
    let s = s.replace(['\u{201c}', '\u{201d}', '"'], " ");
    let s = NUMBERING.replace_all(&s, " ").into_owned();
    let mut s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    for _ in 0..3 {
        s = TAIL.replace(&s, "").trim().to_owned();
    }
    let s = LEAD.replace(&s, "").trim().to_owned();
    s.trim_matches(|c: char| c == ',' || c == '.' && s.ends_with(".,") || c == '-' || c == ' ')
        .to_owned()
}

/// An office title as printed: quotes, a leading dash and the final full stop
/// dropped, whitespace collapsed.
#[must_use]
pub fn clean_title(s: &str) -> String {
    let s = s.replace(['\u{201c}', '\u{201d}', '"', '\u{2019}'], " ");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.trim_matches(|c: char| c == '-' || c == '–' || c == ' ' || c == ',' || c == ';')
        .trim_end_matches('.')
        .trim()
        .to_owned()
}

fn rank_of(title: &str) -> Rank {
    let t = title.to_lowercase();
    if t.starts_with("state") || t.contains("state minister") {
        Rank::State
    } else if t.starts_with("deputy") || t.contains("deputy minister") {
        Rank::Deputy
    } else if t.contains("non cabinet") || t.contains("non-cabinet") || t.contains("noncabinet") {
        Rank::NonCabinet
    } else {
        Rank::Cabinet
    }
}

/// A flat text and a way to say which page a position is on.
struct Flat {
    text: String,
    /// `(start offset, page)`
    pages: Vec<(usize, i32)>,
}

impl Flat {
    fn of(lines: &[(i32, String)]) -> Self {
        let mut text = String::new();
        let mut pages = Vec::new();
        for (p, l) in lines {
            if pages.last().is_none_or(|(_, q)| q != p) {
                pages.push((text.len(), *p));
            }
            text.push_str(l);
            text.push('\n');
        }
        Self { text, pages }
    }

    fn page_at(&self, pos: usize) -> i32 {
        self.pages
            .iter()
            .rev()
            .find(|(s, _)| *s <= pos)
            .map_or(1, |(_, p)| *p)
    }
}

static NOTIFIED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:it\s+is\s+)?hereby\s+notifi\s?ed|^\s*notification\s*$")
        .expect("notified regex")
});
static BY_ORDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bby\s+order\s+of\b").expect("by order regex"));

// ───────────────────────────── notices ──────────────────────────────────────

/// One notice's text, with where it starts.
struct Segment {
    start: usize,
    body: String,
}

fn segments(flat: &Flat) -> Vec<Segment> {
    let t = &flat.text;
    let mut starts: Vec<usize> = NOTIFIED.find_iter(t).map(|m| m.start()).collect();
    // "hereby notified" printed after "Notification" on its own line is one
    // notice, not two: keep the first of any pair less than 160 bytes apart
    starts.dedup_by(|b, a| *b - *a < 160);
    let mut out = Vec::new();
    for (i, s) in starts.iter().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(t.len());
        let seg = &t[*s..next];
        let end = BY_ORDER.find(seg).map_or(seg.len(), |m| m.start());
        out.push(Segment {
            start: *s,
            body: seg[..end].to_owned(),
        });
    }
    out
}

fn flatten(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn act_of(body: &str) -> Option<Act> {
    let b = body.to_lowercase();
    // the head of the notice: before the first name or the table
    let head: &str = {
        let cut = b
            .find("name")
            .into_iter()
            .chain(b.find("hon."))
            .min()
            .unwrap_or(b.len());
        &b[..cut.max(b.len().min(120))]
    };
    if b.contains("in his charge")
        || b.contains("in his excellency\u{2019}s charge")
        || b.contains("in his excellency's charge")
        || b.contains("should be in the charge")
        || b.contains("in the president's charge")
        || b.contains("should be in hon. president")
    {
        return Some(Act::Charge);
    }
    if b.contains("cabinet of ministers") && b.contains("dissol") {
        return Some(Act::Dissolve);
    }
    if b.contains("effected change") || b.contains("change in relation to the portfolio") {
        return Some(Act::Change);
    }
    let appoint = head.contains("to appoint")
        || head.contains("has appointed")
        || head.contains("have appointed")
        || head.contains("pleased")
        || head.contains("appointed the following")
        || head.contains("appointed following");
    if !appoint && (b.contains("resign") || b.contains("relinquish")) {
        return Some(Act::Resign);
    }
    if !appoint && b.contains("remov") {
        return Some(Act::Remove);
    }
    if b.contains("appoint") {
        return Some(Act::Appoint);
    }
    if b.contains("resign") || b.contains("relinquish") {
        return Some(Act::Resign);
    }
    if b.contains("remov") {
        return Some(Act::Remove);
    }
    None
}

#[derive(Debug, Clone)]
struct Hit {
    pos: usize,
    /// Where the name and its closing mark end.
    end: usize,
    text: String,
}

/// The longest stretch searched for the end of a name or an office.
fn head(s: &str, n: usize) -> &str {
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

const NOT_NAMES: [&str; 10] = [
    "minister",
    "ministers",
    "president",
    "prime",
    "speaker",
    "deputy",
    "state",
    "cabinet",
    "governor",
    "the",
];

fn names_in(body: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let Some(m) = NAME_START.find(&body[at..]) else {
            break;
        };
        let start = at + m.end();
        let rest = &body[start..];
        let first = rest
            .split(|c: char| !c.is_alphanumeric())
            .next()
            .unwrap_or("")
            .to_lowercase();
        let starts_ok = rest
            .chars()
            .next()
            .is_some_and(|c| c.is_uppercase() || c == '(' || c == '"' || c == '\'');
        if !starts_ok || NOT_NAMES.contains(&first.as_str()) {
            at = start.max(at + 1);
            continue;
        }
        // the end: the earliest terminator after at least two characters
        let window = head(rest, 110);
        let end = NAME_END
            .find_iter(window)
            .find(|e| e.start() >= 2)
            .map(|e| (e.start(), e.end()));
        let Some((es, ee)) = end else {
            at = start;
            continue;
        };
        let name = clean_name(&rest[..es]);
        let words = name.split_whitespace().count();
        if (1..=14).contains(&words) && name.len() >= 3 && name.chars().any(char::is_alphabetic) {
            out.push(Hit {
                pos: start,
                end: start + ee,
                text: name,
            });
        }
        // a following name or an office is seen next; a plain mark is skipped
        let term = &rest[es..ee];
        at = if term.trim_start().starts_with("Hon") || OFFICE_START.is_match(term) {
            start + es
        } else {
            start + ee
        };
    }
    out
}

fn offices_in(body: &str) -> Vec<(usize, String, bool)> {
    static AS_THE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\bas\s+(?:the\s+)?[\u201c\x22]?\s*$").expect("as regex"));
    let mut out = Vec::new();
    let mut at = 0;
    while at < body.len() {
        let Some(m) = OFFICE_START.find(&body[at..]) else {
            break;
        };
        let start = at + m.start();
        let after = at + m.end();
        if m.as_str().ends_with(|c: char| c.is_uppercase()) && body[after - 1..].starts_with("Hon")
        {
            at = after;
            continue;
        }
        let rest = &body[after..];
        let window = head(rest, 260);
        // a full stop after the "M.P." of a name printed over two lines is
        // not the end of the title
        let end = OFFICE_END
            .find_iter(window)
            .find(|e| {
                let before = window[..e.start()].trim_end();
                !(e.as_str().starts_with('.')
                    && (before.ends_with("M.P")
                        || before.ends_with("M. P")
                        || before.ends_with("M.P,")))
            })
            .map_or(window.len(), |e| e.start());
        // `Prime Minister of the Democratic Socialist Republic`: not an office of this build
        if body[..start].trim_end().to_lowercase().ends_with("prime") {
            at = (after + end).max(start + 1);
            continue;
        }
        let raw = &body[start..after + end];
        let new = AS_THE.is_match(&body[..start]);
        let title = clean_title(raw);
        if title.split_whitespace().count() >= 3 {
            out.push((start, title, new));
        }
        at = (after + end).max(start + 1);
    }
    // "Foreign Minister" is a printed title in 2020
    for m in FOREIGN_MINISTER.find_iter(body) {
        out.push((m.start(), "Foreign Minister".to_owned(), false));
    }
    out.sort_by_key(|o| o.0);
    out
}

/// Lines after the names that are bare offices ("Foreign Affairs"), for the
/// notices that print only the portfolio under an "Office" heading.
fn plain_lines(body_lines: &[(i32, String)], last_name_line: usize) -> Vec<String> {
    body_lines
        .iter()
        .skip(last_name_line + 1)
        .map(|(_, l)| clean_title(l))
        .filter(|l| !l.is_empty() && !l.to_lowercase().starts_with("by order"))
        .collect()
}

fn parse_segment(flat: &Flat, seg: &Segment, issued_on: NaiveDate) -> Option<Notice> {
    if !seg.body.contains("Minister") && !seg.body.contains("Cabinet") {
        return None;
    }
    let act = act_of(&seg.body)?;
    let page = flat.page_at(seg.start);
    let body = flatten(&CELL_HEAD.replace_all(&seg.body, " "));
    let body_for_lists = NUMBERING.replace_all(&body, " ").into_owned();
    let mut warnings = Vec::new();
    let (effective, printed) = match effective_date(&body).or_else(|| first_date(&body)) {
        Some(d) => (d, true),
        // a determination that a ministry is in the President's charge takes
        // effect on the day it is notified
        None if act == Act::Charge => (issued_on, true),
        None => {
            warnings.push("no effective date printed; the gazette's date is used".to_owned());
            (issued_on, false)
        }
    };
    if act == Act::Dissolve {
        return Some(Notice {
            act,
            effective,
            effective_printed: printed,
            page,
            rows: Vec::new(),
            warnings,
            complete: true,
            layout: "sentence",
        });
    }
    let names = names_in(&body_for_lists);
    let offices = offices_in(&body_for_lists);
    // page of a position in the flat body: the notice's page, plus the pages
    // crossed (the body is joined, so use the text's own offsets)
    let page_of = |needle: &str| -> i32 {
        let key: String = needle.chars().take(24).collect();
        flat.text
            .match_indices(&key)
            .map(|(i, _)| i)
            .find(|i| *i >= seg.start)
            .map_or(page, |i| flat.page_at(i))
    };
    let mut rows = Vec::new();
    let mut complete = true;
    let layout;
    match act {
        Act::Charge => {
            layout = "charge";
            for (_, t, _) in &offices {
                rows.push(Row {
                    name: None,
                    title: t.clone(),
                    rank: rank_of(t),
                    acting: false,
                    from_title: None,
                    effective: None,
                    page: page_of(t),
                    quote: t.clone(),
                });
            }
            // "Ministry of Defence" form
            if rows.is_empty() {
                static MINISTRY: LazyLock<Regex> = LazyLock::new(|| {
                    Regex::new(
                        r"Ministry\s+of\s+([A-Z][A-Za-z,&\s]{2,80}?)(?:\s+\d+\.|\s*$|\s+Ministry)",
                    )
                    .expect("ministry regex")
                });
                for c in MINISTRY.captures_iter(&body_for_lists) {
                    let t = format!("Minister of {}", clean_title(&c[1]));
                    rows.push(Row {
                        name: None,
                        title: t.clone(),
                        rank: Rank::Cabinet,
                        acting: false,
                        from_title: None,
                        effective: None,
                        page,
                        quote: t,
                    });
                }
            }
        }
        Act::Change => {
            let news: Vec<&(usize, String, bool)> = offices.iter().filter(|o| o.2).collect();
            let olds: Vec<&(usize, String, bool)> = offices.iter().filter(|o| !o.2).collect();
            layout = "change";
            if names.len() == news.len() && !names.is_empty() {
                for (i, n) in names.iter().enumerate() {
                    let new = &news[i].1;
                    let old = (olds.len() == news.len()).then(|| olds[i].1.clone());
                    rows.push(Row {
                        name: Some(n.text.clone()),
                        title: new.clone(),
                        rank: rank_of(new),
                        acting: false,
                        from_title: old,
                        effective: None,
                        page: page_of(&n.text),
                        quote: format!("{} as {}", n.text, new),
                    });
                }
            } else {
                warnings.push(format!(
                    "change of portfolio: {} names, {} new titles",
                    names.len(),
                    news.len()
                ));
            }
        }
        _ => {
            let acting = body.to_lowercase().contains("to act as")
                || body.to_lowercase().contains("acting minister");
            let mut offices = offices;
            // "appoint X, Prime Minister, Minister of A and B, as the Minister of C"
            if act == Act::Appoint && names.len() == 1 && offices.iter().any(|o| o.2) {
                offices.retain(|o| o.2);
            }
            let mut layout_kind = "rows";
            let intro_end = names.first().map_or(body_for_lists.len(), |n| n.pos);
            let intro = body_for_lists[..intro_end].to_lowercase();
            let bare_rank = if intro.contains("non cabinet") || intro.contains("non-cabinet") {
                Some("Non Cabinet Minister of")
            } else if intro.contains("state ministers") {
                Some("State Minister of")
            } else if intro.contains("deputy ministers") {
                Some("Deputy Minister of")
            } else if intro.contains("following ministers") || intro.contains("hon. ministers") {
                Some("Minister of")
            } else {
                None
            };
            if offices.is_empty()
                && !names.is_empty()
                && let Some(prefix) = bare_rank
            {
                // the subject is printed after each name, without "Minister of"
                let mut found = Vec::new();
                for (i, n) in names.iter().enumerate() {
                    let stop = names.get(i + 1).map_or(body_for_lists.len(), |m| m.pos);
                    let seg_end = body_for_lists[n.end.min(stop)..stop]
                        .find(" Hon")
                        .map_or(stop, |k| n.end.min(stop) + k);
                    let subject = clean_title(&body_for_lists[n.end.min(seg_end)..seg_end]);
                    if subject.split_whitespace().count() >= 1 && subject.len() >= 3 {
                        found.push((n.pos + 1, format!("{prefix} {subject}"), false));
                    }
                }
                if found.len() == names.len() {
                    offices = found;
                    layout_kind = "rows";
                }
            }
            if offices.is_empty() && !names.is_empty() {
                // a column of bare portfolios under an "Office" heading
                let low = body.to_lowercase();
                if low.contains("ministers") && !low.contains("governor") {
                    let ls = lines_of(&seg.body);
                    let last = ls
                        .iter()
                        .rposition(|(_, l)| NAME_START.is_match(l) || l.contains("Hon."))
                        .unwrap_or(0);
                    let bare = plain_lines(&ls, last);
                    if bare.len() == names.len() {
                        offices = bare
                            .into_iter()
                            .map(|b| {
                                let t = if b.to_lowercase().contains("minister") {
                                    b
                                } else {
                                    format!("Minister of {b}")
                                };
                                (0, t, false)
                            })
                            .collect();
                        layout_kind = "lines";
                    } else {
                        warnings.push(format!(
                            "{} names but {} bare office lines",
                            names.len(),
                            bare.len()
                        ));
                    }
                }
            }
            // pair in order: an office takes the oldest name still waiting;
            // an office with nobody waiting is a second office of the name
            // before it
            let mut tokens: Vec<(usize, bool, usize)> = Vec::new();
            for (i, n) in names.iter().enumerate() {
                tokens.push((n.pos, true, i));
            }
            for (i, o) in offices.iter().enumerate() {
                // bare lines carry no position: they follow every name
                let pos = if layout_kind == "lines" {
                    usize::MAX - offices.len() + i
                } else {
                    o.0
                };
                tokens.push((pos, false, i));
            }
            tokens.sort();
            let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
            let mut last: Option<usize> = None;
            let mut inline = true;
            let mut pairs: Vec<(usize, usize)> = Vec::new();
            for (_, is_name, i) in tokens {
                if is_name {
                    queue.push_back(i);
                } else if let Some(n) = queue.pop_front() {
                    if !queue.is_empty() {
                        inline = false;
                    }
                    pairs.push((n, i));
                    last = Some(n);
                } else if let Some(n) = last {
                    pairs.push((n, i));
                } else {
                    warnings.push(format!("office without a name: {}", offices[i].1));
                }
            }
            for n in &queue {
                warnings.push(format!("name without an office: {}", names[*n].text));
            }
            if !queue.is_empty() {
                complete = false;
            }
            if layout_kind == "rows" && !inline {
                layout_kind = "columns";
            }
            layout = layout_kind;
            // a "Date" column: one numeric date per row after the first name
            let table_dates: Vec<NaiveDate> = DATE_NUM
                .captures_iter(&body_for_lists[intro_end..])
                .filter_map(|c| {
                    NaiveDate::from_ymd_opt(
                        c[3].parse().ok()?,
                        c[2].parse().ok()?,
                        c[1].parse().ok()?,
                    )
                })
                .collect();
            let by_row = table_dates.len() == pairs.len() && table_dates.len() > 1;
            for (k, (n, o)) in pairs.into_iter().enumerate() {
                let (frag, t) = split_name_fragment(&offices[o].1);
                let t = &t;
                let name = match frag {
                    Some(f) => clean_name(&format!("{} {f}", names[n].text)),
                    None => names[n].text.clone(),
                };
                rows.push(Row {
                    name: Some(name.clone()),
                    title: t.clone(),
                    rank: rank_of(t),
                    acting,
                    from_title: None,
                    effective: by_row.then(|| table_dates[k]),
                    page: page_of(&names[n].text),
                    quote: format!("{name} - {t}"),
                });
            }
            rows.sort_by_key(|r| {
                names
                    .iter()
                    .position(|n| r.name.as_ref().is_some_and(|x| x.starts_with(&n.text)))
            });
        }
    }
    Some(Notice {
        act,
        effective,
        effective_printed: printed,
        page,
        rows,
        warnings,
        complete,
        layout,
    })
}

/// A name printed over two lines leaves its tail in the office column:
/// `Minister of Public Administration, Provincial Abayarathna, M.P. Councils`
/// is the office `... Provincial Councils` and the name's last word
/// `Abayarathna`. A bare `M.P.` after a connective is just dropped.
fn split_name_fragment(title: &str) -> (Option<String>, String) {
    static FRAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\s*(?P<w>[A-Z][A-Za-z.'-]+)?(?P<c>,)?\s*M\s?\.\s?P\.?(?:\s|$)")
            .expect("fragment regex")
    });
    let Some(c) = FRAG.captures(title) else {
        return (None, title.to_owned());
    };
    let whole = c.get(0).expect("whole");
    let word = c.name("w");
    let with_comma = c.name("c").is_some();
    let frag = if with_comma {
        word.map(|w| w.as_str().to_owned())
    } else {
        None
    };
    // a name fragment leaves the title; so does a bare "M.P." (keeping a
    // capitalised word that is part of the title)
    let cut_from = match (word, with_comma) {
        (Some(w), true) => w.start(),
        (Some(w), false) => w.end(),
        (None, _) => whole.start(),
    };
    let mut t = String::new();
    t.push_str(&title[..cut_from]);
    t.push(' ');
    t.push_str(&title[whole.end()..]);
    (frag, clean_title(&t))
}

fn lines_of(s: &str) -> Vec<(i32, String)> {
    s.lines()
        .map(|l| (0, l.trim().to_owned()))
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

/// Every notice in a gazette's English text. `issued_on` is the date the
/// gazette was published, used when a notice prints no effective date.
#[must_use]
pub fn parse(text: &str, issued_on: NaiveDate) -> Vec<Notice> {
    let ls = lines(text);
    let flat = Flat::of(&ls);
    let mut out: Vec<Notice> = segments(&flat)
        .iter()
        .filter_map(|s| parse_segment(&flat, s, issued_on))
        .collect();
    // a proclamation, not a notification: "I ... do hereby dissolve the Cabinet of Ministers"
    let low = flatten(&flat.text).to_lowercase();
    if low.contains("dissolve the cabinet of ministers")
        && !out.iter().any(|n| n.act == Act::Dissolve)
    {
        let at = low.find("dissolve the cabinet of ministers").unwrap_or(0);
        let immediate = low[at..].contains("immediate effect");
        out.push(Notice {
            act: Act::Dissolve,
            effective: issued_on,
            effective_printed: immediate,
            page: flat.page_at(
                flat.text
                    .to_lowercase()
                    .find("dissolve the cabinet")
                    .unwrap_or(0),
            ),
            rows: Vec::new(),
            warnings: if immediate {
                Vec::new()
            } else {
                vec!["no effective date printed; the gazette's date is used".to_owned()]
            },
            complete: true,
            layout: "sentence",
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).expect("date")
    }

    #[test]
    fn dates_in_every_printed_shape() {
        assert_eq!(first_date("from January 12, 2015."), Some(d(2015, 1, 12)));
        assert_eq!(first_date("w.e.f. 28.12.2014 and"), Some(d(2014, 12, 28)));
        assert_eq!(
            first_date("with effect from 12th June 2018"),
            Some(d(2018, 6, 12))
        );
        assert_eq!(first_date("from September 04, 2015"), Some(d(2015, 9, 4)));
        assert_eq!(first_date("no date here"), None);
    }

    #[test]
    fn a_printed_table_pairs_row_by_row() {
        let t = "IT is hereby notified that HIS EXCELLENCY THE PRESIDENT has been pleased, under Article 44(1)(b) of the Constitution, to appoint the following Ministers with effect from April 18, 2022.\nName Portfolio\n1. Hon. Dinesh Chandra Rupasingha Gunawardena, M.P. Minister of Public Administration, Home Affairs\nand Local Government & Provincial Councils\n2. Hon. Douglas Devananda, M.P. Minister of Fisheries\n3. Hon. Ramesh Pathirana, M.P. Minister of Education\nBy order of His Excellency,\n";
        let n = parse(t, d(2022, 4, 22));
        assert_eq!(n.len(), 1);
        let n = &n[0];
        assert_eq!(n.act, Act::Appoint);
        assert_eq!(n.effective, d(2022, 4, 18));
        assert_eq!(n.rows.len(), 3, "{:?}", n.warnings);
        assert_eq!(
            n.rows[0].name.as_deref(),
            Some("Dinesh Chandra Rupasingha Gunawardena")
        );
        assert_eq!(
            n.rows[0].title,
            "Minister of Public Administration, Home Affairs and Local Government & Provincial Councils"
        );
        assert_eq!(n.rows[2].title, "Minister of Education");
        assert_eq!(n.rows[1].rank, Rank::Cabinet);
    }

    #[test]
    fn a_scrambled_table_pairs_by_order() {
        let t = "It is hereby notified that the Honourable President has appointed the following Ministers with effect from November 18, 2024.\n1.\nName\nHon. Harini Amarasuriya, M.P.\n2. Hon. Kuragamage Don Lal Kantha, M.P.\nPortfolio\nMinister of Education, Higher Education and\nVocational Education.\nMinister of Agriculture, Livestock, Land and\nIrrigation.\nBy order of the Honourable President,";
        let n = parse(t, d(2024, 11, 18));
        let n = &n[0];
        assert_eq!(n.rows.len(), 2, "{:?}", n.warnings);
        assert_eq!(n.layout, "columns");
        assert_eq!(n.rows[1].name.as_deref(), Some("Kuragamage Don Lal Kantha"));
        assert_eq!(
            n.rows[1].title,
            "Minister of Agriculture, Livestock, Land and Irrigation"
        );
    }

    #[test]
    fn resignations_removals_and_state_ministers() {
        let t = "It is hereby notified that the under mentioned Hon. Ministers have resigned from their offices under Article 47(3)(b) of the Constitution, with effect from January 19, 2023.\nName Portfolio\n1. Hon. Keheliya Rambukwella, M.P. Minister of Water Supply\n2. Hon. Amaraweera Mahinda, M.P Minister of Wildlife and Forest Resources Conservation\nBy order of the Honourable President,\nIt is hereby notified that His Excellency the President has, under Article 47(2)(a), removed the below mentioned Ministers from their offices with effect from March 03, 2022.\nHon. Wimal Weerawansa, M.P. - Minister of Industries\nBy Order of His Excellency,\nIt is hereby notified that the President has appointed Hon. Ranjith Siyambalapitiya, Member of Parliament, as the Non Cabinet Minister of State Plantation Enterprises Reforms from October 23, 2023.\nBy order of";
        let n = parse(t, d(2023, 1, 19));
        assert_eq!(n.len(), 3, "{n:?}");
        assert_eq!(n[0].act, Act::Resign);
        assert_eq!(n[0].rows.len(), 2);
        assert_eq!(n[1].act, Act::Remove);
        assert_eq!(n[1].effective, d(2022, 3, 3));
        assert_eq!(n[2].act, Act::Appoint);
        assert_eq!(n[2].rows[0].rank, Rank::NonCabinet);
        assert_eq!(
            n[2].rows[0].name.as_deref(),
            Some("Ranjith Siyambalapitiya")
        );
    }

    #[test]
    fn a_ministry_in_the_presidents_charge_names_no_person() {
        let t = "It is hereby notified that the Hon. President has determined that the ministerial portfolios indicated below should be in his charge.\n1. Minister of Tourism and Lands\n2. Minister of Sports and Youth Affairs\nBy order of the Hon. President,";
        let n = parse(t, d(2024, 8, 14));
        assert_eq!(n[0].act, Act::Charge);
        assert_eq!(n[0].rows.len(), 2);
        assert!(n[0].rows[0].name.is_none());
    }

    #[test]
    fn a_date_missing_falls_back_to_the_gazette_date() {
        let t = "It is hereby notified that the President has appointed Hon. A. B. Perera, M.P. as the Minister of Health.\nBy order of";
        let n = parse(t, d(2020, 5, 5));
        assert_eq!(n[0].effective, d(2020, 5, 5));
        assert!(!n[0].effective_printed);
    }

    #[test]
    fn names_lose_honorifics() {
        assert_eq!(
            clean_name("(Mrs.) Thalatha Atukorala, MP"),
            "Thalatha Atukorala"
        );
        assert_eq!(clean_name("Dr. Sarath Amunugama,"), "Sarath Amunugama");
    }
}

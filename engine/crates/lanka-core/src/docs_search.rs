//! Gazette search (13 §1.5): one query over the archived gazettes, shared by
//! `GET /v2/gazettes`, the Atom/RSS feeds and the CLI.
//!
//! **Privacy rule.** Gazettes of the categories that carry private personal
//! data (land acquisition, land title settlement, designation lists) are
//! found by title, number, date and place only, never by body text. Their
//! body text is not in the search index at all (`lanka docs excerpts` removes
//! the rows), and the query is a second lock: body text is matched only where
//! `docs.documents.body_searchable` is true, a column the database refuses to
//! set for those kinds (migration 0024). A gazette that is not classified yet
//! is title-only. Serving never reads a text blob: snippets come from
//! `docs.files.search_excerpt`, and a restricted gazette has no snippet.
//!
//! **Matching.** `q` (`websearch_to_tsquery`, `simple` config: Sinhala and
//! Tamil have no stemmer) must be satisfied by the title alone or, for
//! body-searchable gazettes, by the full text of one language. `place` (a
//! p-code or a name) matches the districts and divisions a title names
//! (`place_codes`, ancestors included) and the si/ta/en names of the unit in
//! titles and excerpts. **Ranking** (`sort=best`): title hit, excerpt hit,
//! `ts_rank` of both and a recency term (a gazette loses about two thirds of
//! that term in 3 years). Sinhala and Tamil gazette text is mostly in legacy
//! font encodings, not Unicode, so it is not searchable yet: see
//! [`GazetteMeta::text_coverage`].

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::types::Json;
use utoipa::{IntoParams, ToSchema};

use crate::error::{CoreError, CoreResult};

/// The document kinds, in the order of `registry/docs/kinds.yaml`: the
/// extraordinary gazette kinds (derived from the title), `act` and `bill` (a
/// fixed kind of their collections) and the sections of the weekly gazette
/// (fixed by the listing, 13 §1.6).
pub const KINDS: &[&str] = &[
    "land_acquisition",
    "land_title_settlement",
    "designation_lists",
    "elections",
    "appointments",
    "regulations",
    "act",
    "bill",
    "weekly_general",
    "weekly_provincial",
    "weekly_local",
    "weekly_advertising",
    "weekly_trade_marks",
    "weekly_legal",
    "weekly_lands",
    "weekly_other",
    "other",
];

/// The kinds that are never searched by body text: they carry personal data
/// of private people (owners of land, listed persons, parties to court cases,
/// advertisers, applicants). The database refuses `body_searchable = true`
/// for exactly these (migration 0026, `documents_private_kinds_title_only`).
pub const TITLE_ONLY_KINDS: &[&str] = &[
    "land_acquisition",
    "land_title_settlement",
    "designation_lists",
    "weekly_local",
    "weekly_advertising",
    "weekly_trade_marks",
    "weekly_legal",
    "weekly_lands",
    "weekly_other",
];

/// The kinds whose PDFs we never publish ourselves (PDPA interim safeguard,
/// 13 §1.5): designation and freezing-order lists name individuals in
/// connection with offences. A gazette of such a kind is shown by its title
/// and metadata with the publisher's link (documents.gov.lk); its PDFs are
/// archived only in the private archive, never uploaded to the public one,
/// and the API never serves them from the store or GitHub. Every restricted
/// kind is also title-only ([`TITLE_ONLY_KINDS`]). Not to be confused with
/// the search API's `restricted` flag, which marks every title-only gazette.
pub const RESTRICTED_KINDS: &[&str] = &["designation_lists"];

/// [`RESTRICTED_KINDS`] as an SQL array literal (`ARRAY['designation_lists']::text[]`),
/// for queries built with `format!`. The kinds are compile-time constants of
/// `[a-z_]` (a test checks it), so the literal cannot inject anything.
#[must_use]
pub fn restricted_kinds_sql() -> String {
    let items: Vec<String> = RESTRICTED_KINDS.iter().map(|k| format!("'{k}'")).collect();
    format!("ARRAY[{}]::text[]", items.join(", "))
}

/// Whether the PDFs of gazettes of this kind are restricted ([`RESTRICTED_KINDS`]).
#[must_use]
pub fn is_pdf_restricted(kind: &str) -> bool {
    RESTRICTED_KINDS.contains(&kind)
}

/// Whether documents of this kind may be searched by body text. The kinds in
/// [`TITLE_ONLY_KINDS`] are title, number, date and place only; acts and bills
/// are public law and searchable.
#[must_use]
pub fn is_body_searchable(kind: &str) -> bool {
    !TITLE_ONLY_KINDS.contains(&kind)
}

/// The kind of a section of the weekly gazette, by the site's own
/// `sectionId`. Only Section (I) General and Part IV(A) Provincial Councils
/// are searchable by body text; every other section (and any section this
/// table does not know) is title-only. A new section id therefore starts
/// closed.
#[must_use]
pub fn weekly_section_kind(section_id: i64) -> &'static str {
    match section_id {
        1 => "weekly_general",
        2 | 3 => "weekly_advertising",
        4 => "weekly_trade_marks",
        5 => "weekly_legal",
        6 => "weekly_lands",
        7 => "weekly_provincial",
        8 => "weekly_local",
        _ => "weekly_other",
    }
}

/// English label of a kind.
#[must_use]
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "land_acquisition" => "Land acquisition",
        "land_title_settlement" => "Land title settlement",
        "designation_lists" => "Designation and proscription lists",
        "elections" => "Elections",
        "appointments" => "Appointments and ministerial functions",
        "regulations" => "Regulations, rules and orders",
        "act" => "Act of Parliament",
        "bill" => "Bill",
        "weekly_general" => "Weekly gazette: general notifications",
        "weekly_provincial" => "Weekly gazette: provincial councils",
        "weekly_local" => "Weekly gazette: local government",
        "weekly_advertising" => "Weekly gazette: advertising",
        "weekly_trade_marks" => "Weekly gazette: trade marks and patents",
        "weekly_legal" => "Weekly gazette: legal notices",
        "weekly_lands" => "Weekly gazette: lands",
        "weekly_other" => "Weekly gazette: other sections",
        _ => "Other notices",
    }
}

/// The type of a document: which of the four collections it is in. The
/// search takes `type=extraordinary,weekly,act,bill` (or `all`); without it a
/// search covers the extraordinary gazettes only, as it always did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DocType {
    Extraordinary,
    Weekly,
    Act,
    Bill,
}

impl DocType {
    pub const ALL: [Self; 4] = [Self::Extraordinary, Self::Weekly, Self::Act, Self::Bill];

    /// `extraordinary`, `weekly`, `act` or `bill`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Extraordinary => "extraordinary",
            Self::Weekly => "weekly",
            Self::Act => "act",
            Self::Bill => "bill",
        }
    }

    /// The `docs.collections.id` of the type.
    #[must_use]
    pub const fn collection(self) -> &'static str {
        match self {
            Self::Extraordinary => "lk-gazette-extraordinary",
            Self::Weekly => "lk-gazette-weekly",
            Self::Act => "lk-acts",
            Self::Bill => "lk-bills",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == s)
    }

    #[must_use]
    pub fn of_collection(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.collection() == id)
    }

    /// The type a kind belongs to.
    #[must_use]
    pub fn of_kind(kind: &str) -> Self {
        match kind {
            "act" => Self::Act,
            "bill" => Self::Bill,
            k if k.starts_with("weekly_") => Self::Weekly,
            _ => Self::Extraordinary,
        }
    }
}

pub const COLLECTION: &str = "lk-gazette-extraordinary";
pub const MAX_Q_CHARS: usize = 200;
pub const MAX_Q_WORDS: usize = 12;
pub const MAX_PLACE_CHARS: usize = 80;
pub const MAX_LIMIT: i64 = 50;
pub const DEFAULT_LIMIT: i64 = 20;
/// `offset + limit` may not pass this (deep paging is a scrape, not a search).
pub const MAX_WINDOW: i64 = 5000;
/// Items of a feed.
pub const FEED_ITEMS: i64 = 50;
/// Names a place expands to, at most.
const MAX_PLACE_TERMS: usize = 40;

/// Parameters of a search, as received, validated by [`validate`].
#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchParams {
    /// Words to find (`websearch` syntax: quotes for a phrase, `-` to exclude).
    /// In the title, or in the body of a gazette that is not title-only. At
    /// most 200 characters and 12 words. A bare `2412/08` is a number search.
    #[param(example = "electricity tariff")]
    pub q: Option<String>,
    /// A gazette number: `2412/08`, `gze-2412-08`, `2412`, or a part (`241`).
    #[serde(alias = "number")]
    #[param(example = "2412/08")]
    pub no: Option<String>,
    /// Issued on or after this date (YYYY-MM-DD).
    #[param(example = "2024-01-01")]
    pub from: Option<String>,
    /// Issued on or before this date (YYYY-MM-DD).
    #[param(example = "2024-12-31")]
    pub to: Option<String>,
    /// Comma list of kinds: `land_acquisition`, `land_title_settlement`,
    /// `designation_lists`, `elections`, `appointments`, `regulations`, `act`,
    /// `bill`, the `weekly_*` sections, `other`.
    #[param(example = "appointments,regulations")]
    pub kind: Option<String>,
    /// Comma list of document types: `extraordinary` (the default), `weekly`,
    /// `act`, `bill`; or `all`. Without it, a search that names kinds covers
    /// the types of those kinds, and any other search the extraordinary
    /// gazettes only.
    #[serde(rename = "type", alias = "types")]
    #[param(example = "extraordinary")]
    pub doc_type: Option<String>,
    /// A p-code (`LK21`) or a place name in English, Sinhala or Tamil.
    #[param(example = "LK21")]
    pub place: Option<String>,
    /// Language of the text to search: `en`, `si` or `ta`.
    #[serde(rename = "in", alias = "lang")]
    #[param(example = "en")]
    pub lang: Option<String>,
    /// `new`, `old` or `best` (default `best` with `q`, else `new`).
    #[param(example = "new")]
    pub sort: Option<String>,
    /// Opaque cursor from `links.next`. Only the first 5,000 results can be
    /// paged (deep paging is a scrape, not a search): narrow the search.
    #[param(example = "AAAAAAAAAAAiNDIi")]
    pub cursor: Option<String>,
    /// Page size, 1 to 50 (default 20).
    #[param(default = 20, minimum = 1, maximum = 50, example = 20)]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    New,
    Old,
    Best,
}

/// A validated search.
#[derive(Debug, Clone)]
pub struct Search {
    pub q: Option<String>,
    number: Option<NumberFilter>,
    /// The number search a bare `2412/08` in `q` turned into.
    pub detected_number: Option<String>,
    /// The place search a bare p-code (`LK21`) in `q` turned into.
    pub detected_place: Option<String>,
    pub from: Option<NaiveDate>,
    pub to: Option<NaiveDate>,
    pub lang: Option<&'static str>,
    pub kinds: Vec<&'static str>,
    /// The types searched (at least one).
    pub types: Vec<DocType>,
    pub place: Option<String>,
    pub sort: Sort,
    pub offset: i64,
    pub limit: i64,
}

#[derive(Debug, Clone)]
struct NumberFilter {
    /// exact gazette number
    exact: Option<String>,
    sub: Option<String>,
    /// `LIKE` pattern for a partial number
    like: Option<String>,
}

fn bad<T>(msg: impl Into<String>) -> CoreResult<T> {
    Err(CoreError::bad_request(msg.into()))
}

fn clean_opt(v: Option<&str>) -> Option<String> {
    v.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}

fn date(name: &str, v: Option<&str>) -> CoreResult<Option<NaiveDate>> {
    match v.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
            .map(Some)
            .or_else(|_| bad(format!("{name}: expected a date as YYYY-MM-DD, got {s:?}"))),
    }
}

/// `2412/08`, `2412-08`, `gze-2412-08`, `2412`, `241`: a gazette number; and
/// `28/2026`, `092/2026` (a number of 1 to 3 digits and a four-digit year): an
/// act or a bill. Leading zeros of the number are not significant.
fn parse_number(raw: &str) -> Option<NumberFilter> {
    let s = raw.trim().to_ascii_lowercase();
    let s = s.strip_prefix("gze-").unwrap_or(&s).trim();
    let (num, sub) = match s.split_once(['/', '-']) {
        Some((n, sub)) => (n.trim(), Some(sub.trim())),
        None => (s, None),
    };
    let digits = |x: &str, max: usize| {
        !x.is_empty() && x.len() <= max && x.bytes().all(|b| b.is_ascii_digit())
    };
    if !digits(num, 5) {
        return None;
    }
    let num = match num.trim_start_matches('0') {
        "" => "0",
        n => n,
    };
    let sub = match sub {
        Some(x) if digits(x, 3) || (digits(x, 4) && num.len() <= 3) => Some(x.to_owned()),
        Some(_) => return None,
        None => None,
    };
    Some(if num.len() >= 4 || sub.is_some() {
        NumberFilter {
            exact: Some(num.to_owned()),
            sub,
            like: None,
        }
    } else {
        NumberFilter {
            exact: None,
            sub: None,
            like: Some(format!("%{num}%")),
        }
    })
}

/// Checks every parameter. A `q` that is a bare gazette number with a sub
/// number (`2412/08`) is a number search.
pub fn validate(p: &SearchParams) -> CoreResult<Search> {
    let mut q = clean_opt(p.q.as_deref());
    if let Some(s) = &q {
        if s.chars().count() > MAX_Q_CHARS {
            return bad(format!("q is over {MAX_Q_CHARS} characters"));
        }
        if s.split_whitespace().count() > MAX_Q_WORDS {
            return bad(format!("q has more than {MAX_Q_WORDS} words"));
        }
    }
    let mut number = match clean_opt(p.no.as_deref()) {
        None => None,
        Some(n) => {
            if n.chars().count() > 20 {
                return bad("no is over 20 characters");
            }
            match parse_number(&n) {
                Some(f) => Some(f),
                None => {
                    return bad(format!(
                        "no: expected a gazette number such as 2412/08 or 2412, got {n:?}"
                    ));
                }
            }
        }
    };
    let mut detected_number = None;
    if number.is_none()
        && let Some(s) = &q
        && s.contains(['/', '-'])
        && let Some(f) = parse_number(s)
        && f.exact.is_some()
    {
        detected_number = Some(s.clone());
        number = Some(f);
        q = None;
    }
    let from = date("from", p.from.as_deref())?;
    let to = date("to", p.to.as_deref())?;
    if let (Some(f), Some(t)) = (from, to)
        && f > t
    {
        return bad("from is after to");
    }
    let lang = match clean_opt(p.lang.as_deref()).as_deref() {
        None => None,
        Some("en") => Some("en"),
        Some("si") => Some("si"),
        Some("ta") => Some("ta"),
        Some(o) => return bad(format!("in: expected en, si or ta, got {o:?}")),
    };
    let mut kinds: Vec<&'static str> = Vec::new();
    for k in clean_opt(p.kind.as_deref())
        .iter()
        .flat_map(|s| s.split(','))
    {
        let k = k.trim();
        if k.is_empty() {
            continue;
        }
        match KINDS.iter().find(|x| **x == k) {
            Some(x) => {
                if !kinds.contains(x) {
                    kinds.push(x);
                }
            }
            None => {
                return bad(format!(
                    "kind: expected a comma list of {}, got {k:?}",
                    KINDS.join(", ")
                ));
            }
        }
    }
    let types = parse_types(p.doc_type.as_deref(), &kinds)?;
    let mut place = clean_opt(p.place.as_deref());
    let mut detected_place = None;
    // a bare p-code in the words is a place search
    if place.is_none()
        && let Some(s) = &q
        && is_pcode(s)
    {
        detected_place = Some(s.to_ascii_uppercase());
        place.clone_from(&detected_place);
        q = None;
    }
    if place
        .as_deref()
        .is_some_and(|s| s.chars().count() > MAX_PLACE_CHARS)
    {
        return bad(format!("place is over {MAX_PLACE_CHARS} characters"));
    }
    let sort = match clean_opt(p.sort.as_deref()).as_deref() {
        None => {
            if q.is_some() {
                Sort::Best
            } else {
                Sort::New
            }
        }
        Some("new") => Sort::New,
        Some("old") => Sort::Old,
        Some("best") => Sort::Best,
        Some(o) => return bad(format!("sort: expected new, old or best, got {o:?}")),
    };
    let limit = p.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return bad(format!("limit {limit}: expected 1–{MAX_LIMIT}"));
    }
    let cursor = clean_opt(p.cursor.as_deref());
    let offset = match cursor {
        None => 0,
        Some(c) => c
            .strip_prefix('c')
            .and_then(|n| n.parse::<i64>().ok())
            .filter(|n| *n >= 0 && n.saturating_add(limit) <= MAX_WINDOW)
            .map_or_else(
                || {
                    bad(format!(
                        "cursor: not a cursor of this API (or past the first {MAX_WINDOW} results)"
                    ))
                },
                Ok,
            )?,
    };
    Ok(Search {
        q,
        number,
        detected_number,
        detected_place,
        from,
        to,
        lang,
        kinds,
        types,
        place,
        sort,
        offset,
        limit,
    })
}

/// `type=weekly,act`, `type=all`; none given: the types of the kinds asked
/// for, else the extraordinary gazettes (what a search always covered).
pub fn parse_types(raw: Option<&str>, kinds: &[&str]) -> CoreResult<Vec<DocType>> {
    let mut types: Vec<DocType> = Vec::new();
    for t in clean_opt(raw).iter().flat_map(|s| s.split(',')) {
        let t = t.trim().to_ascii_lowercase();
        if t.is_empty() {
            continue;
        }
        if t == "all" {
            return Ok(DocType::ALL.to_vec());
        }
        match DocType::parse(&t) {
            Some(x) => {
                if !types.contains(&x) {
                    types.push(x);
                }
            }
            None => {
                return bad(format!(
                    "type: expected a comma list of extraordinary, weekly, act, bill (or all), got {t:?}"
                ));
            }
        }
    }
    if types.is_empty() {
        types = kinds.iter().map(|k| DocType::of_kind(k)).collect();
        types.sort();
        types.dedup();
    }
    if types.is_empty() {
        types.push(DocType::Extraordinary);
    }
    types.sort();
    Ok(types)
}

/// The collection ids of a search's types.
fn collections(types: &[DocType]) -> Vec<&'static str> {
    types.iter().map(|t| t.collection()).collect()
}

/// `(pages, pages_capped)` of `total` results in pages of `limit`: at least
/// one page, and never more than fit in the first [`MAX_WINDOW`] results.
pub fn page_count(total: i64, limit: i64) -> (i64, bool) {
    let all = (total.max(0) + limit - 1) / limit;
    let reachable = MAX_WINDOW / limit;
    (all.clamp(1, reachable), all > reachable)
}

// ── place expansion ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceUnit {
    pub pcode: String,
    pub level: i16,
    pub name_en: String,
    pub name_si: Option<String>,
    pub name_ta: Option<String>,
}

/// What `place` was expanded to.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PlaceExpansion {
    /// The text as given.
    pub input: String,
    /// The administrative units it stands for (empty: matched as plain text).
    pub units: Vec<PlaceUnit>,
    /// The names searched for in titles and excerpts (si, ta and en).
    pub terms: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct UnitRow {
    code: String,
    level: i16,
    name_en: String,
    name_si: Option<String>,
    name_ta: Option<String>,
}

/// The generic last word of a unit name (`district`, `province` and their
/// Sinhala and Tamil words). The source cuts names at a fixed length, so the
/// Sinhala and Tamil words come truncated (`දිස්ත්‍රික`, `மாவட்ட`): they are
/// recognised by their first letters.
fn is_generic_word(w: &str) -> bool {
    let l = w.to_lowercase();
    matches!(l.as_str(), "district" | "province" | "පළාත")
        || l.starts_with("දිස්")
        || l.starts_with("மாவட்")
        || l.starts_with("மாகாண")
}

/// A unit name without its generic last word (`Kandy District` → `Kandy`).
fn core_name(name: &str) -> String {
    let n = name.trim();
    if let Some((head, last)) = n.rsplit_once(' ')
        && is_generic_word(last)
    {
        return head.trim().to_owned();
    }
    n.to_owned()
}

fn is_pcode(s: &str) -> bool {
    let u = s.trim().to_ascii_uppercase();
    u.len() >= 3
        && u.len() <= 12
        && u.starts_with("LK")
        && u[2..].bytes().all(|b| b.is_ascii_digit())
}

fn push_names(terms: &mut Vec<String>, u: &UnitRow) {
    for n in [Some(&u.name_en), u.name_si.as_ref(), u.name_ta.as_ref()]
        .into_iter()
        .flatten()
    {
        let c = core_name(n);
        if c.chars().count() >= 3 && !terms.iter().any(|t| t.eq_ignore_ascii_case(&c)) {
            terms.push(c);
        }
    }
}

fn unit_ref(u: &UnitRow) -> PlaceUnit {
    PlaceUnit {
        pcode: u.code.clone(),
        level: u.level,
        name_en: u.name_en.clone(),
        name_si: u.name_si.clone(),
        name_ta: u.name_ta.clone(),
    }
}

/// Expands a p-code or a place name (every unit of that name, in any
/// language) into the units it stands for and their names in the three
/// languages.
pub async fn expand_place(pool: &PgPool, scheme: &str, input: &str) -> CoreResult<PlaceExpansion> {
    let mut terms: Vec<String> = Vec::new();
    let mut units = Vec::new();
    if is_pcode(input) {
        let code = input.trim().to_ascii_uppercase();
        let u: Option<UnitRow> = sqlx::query_as(
            "SELECT code, level, name_en, name_si, name_ta FROM geo.units
              WHERE scheme_id = $1 AND code = $2 AND level BETWEEN 1 AND 4",
        )
        .bind(scheme)
        .bind(&code)
        .persistent(false)
        .fetch_optional(pool)
        .await?;
        let Some(u) = u else {
            return Err(CoreError::not_found(format!(
                "no admin unit {code:?} (levels 1 to 4)"
            )));
        };
        push_names(&mut terms, &u);
        units.push(unit_ref(&u));
    } else {
        let raw = input.trim();
        let lower = raw.to_lowercase();
        let en: Vec<String> = vec![
            lower.clone(),
            format!("{lower} district"),
            format!("{lower} province"),
        ];
        let found: Vec<UnitRow> = sqlx::query_as(
            "SELECT code, level, name_en, name_si, name_ta FROM geo.units
              WHERE scheme_id = $1 AND level BETWEEN 1 AND 4
                AND (lower(name_en) = ANY($2)
                     OR regexp_replace(name_si, '\\s+(දිස්\\S*|පළාත)$', '') = $3
                     OR regexp_replace(name_ta, '\\s+(மாவட்\\S*|மாகாண\\S*)$', '') = $3)
              ORDER BY level, code LIMIT 40",
        )
        .bind(scheme)
        .bind(&en)
        .bind(raw)
        .persistent(false)
        .fetch_all(pool)
        .await?;
        terms.push(raw.to_owned());
        for u in &found {
            push_names(&mut terms, u);
            units.push(unit_ref(u));
        }
    }
    terms.truncate(MAX_PLACE_TERMS);
    Ok(PlaceExpansion {
        input: input.to_owned(),
        units,
        terms,
    })
}

// ── the search ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GazetteFile {
    pub lang: String,
    /// `ok`, `pending`, `missing`, `corrupt` or `failed`. A PDF too large for
    /// the text extractor is still `ok` (see `text`).
    pub status: String,
    pub pages: Option<i32>,
    pub bytes: Option<i64>,
    /// Where the PDF is: `github` (verified, stable URL in `url`), `publisher`
    /// (a designation or freezing-order list: its PDF is not published here;
    /// `url` is the copy at documents.gov.lk), `local` (served by this API) or
    /// null (not archived).
    pub host: Option<String>,
    /// The stable GitHub URL of the PDF, once GitHub verified it (13 §1.4); for
    /// `host = publisher`, the publisher's URL (null when it is not known).
    pub url: Option<String>,
    /// How the text was read: `text`, `ocr`, `none`, or `too_large` (the PDF is
    /// archived but over the text extractor's size limit; its text is not read).
    pub text: String,
    /// The text of this file is searchable (a readable excerpt exists and the
    /// gazette is not title-only).
    pub searchable: bool,
    /// `/v2/documents/{doc_id}/{lang}.pdf` (always works for an `ok` file; redirects to GitHub,
    /// or to the publisher for `host = publisher`).
    #[serde(default)]
    pub href: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct GazettePlace {
    pub pcode: String,
    /// `adm1` province, `adm2` district, `adm3` divisional secretariat.
    pub level: String,
    pub name: String,
    pub name_si: Option<String>,
    pub name_ta: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CitedBy {
    /// `civic_instrument`
    #[serde(rename = "type")]
    pub kind: String,
    pub href: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawHit {
    doc_id: String,
    collection: Option<String>,
    number: Option<String>,
    sub_number: Option<String>,
    issued_on: NaiveDate,
    title: serde_json::Value,
    kind: Option<String>,
    body_searchable: bool,
    score: f64,
    th: bool,
    snippet: Option<String>,
    snippet_lang: Option<String>,
    title_headline: Option<String>,
    places: Option<Vec<GazettePlace>>,
    files: Vec<GazetteFile>,
    /// A restricted gazette only ([`RESTRICTED_KINDS`]): the collection's
    /// file proxy and each file's upstream path, to build the publisher's URL.
    #[serde(default)]
    file_proxy: Option<String>,
    #[serde(default)]
    source_paths: Option<std::collections::BTreeMap<String, String>>,
    cited_by: Vec<CitedBy>,
    first_seen_at: chrono::DateTime<chrono::Utc>,
    upstream_updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Segment {
    pub t: String,
    pub hit: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Snippet {
    /// Language of the text the segments come from.
    pub lang: String,
    /// `excerpt` (the start of the gazette's text) or `title`.
    pub source: String,
    /// The first page of the PDF, where the excerpt comes from.
    pub page: Option<i32>,
    /// Plain text, never markup: the words the query matched have `hit: true`.
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GazetteTitle {
    pub en: Option<String>,
    /// null when the publisher gave no Sinhala title (it repeats the English one).
    pub si: Option<String>,
    pub ta: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Gazette {
    pub doc_id: String,
    /// `extraordinary`, `weekly`, `act` or `bill`.
    #[serde(rename = "type")]
    pub doc_type: String,
    /// `2412/08` (a gazette), `28/2026` (an act or a bill: number and year);
    /// null for a section of the weekly gazette (it is named by its date).
    pub number: Option<String>,
    pub issued_on: NaiveDate,
    pub title: GazetteTitle,
    /// The title is only the gazette number (or empty).
    pub untitled: bool,
    pub kind: String,
    pub kind_label: String,
    /// true: found by title, number, date and place only (13 §1.5); no snippet.
    pub restricted: bool,
    /// Why: `private_data` (the kind carries personal data) or `unclassified` (not classified yet).
    pub restricted_reason: Option<String>,
    pub withdrawn: bool,
    /// Districts and divisions the title names (names only).
    pub places: Vec<GazettePlace>,
    /// Languages with an archived PDF, in file order.
    pub languages: Vec<String>,
    pub files: Vec<GazetteFile>,
    /// `body`, `title`, `number`, `place` or null.
    pub matched_in: Option<String>,
    /// Always null when `restricted`.
    pub snippet: Option<Snippet>,
    pub cited_by: Vec<CitedBy>,
    pub score: f64,
    #[serde(skip)]
    pub archived_at: chrono::DateTime<chrono::Utc>,
    #[serde(skip)]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct FacetCount {
    /// A kind key, a year or a language.
    #[schema(value_type = String)]
    pub id: serde_json::Value,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Facets {
    pub kind: Vec<FacetCount>,
    pub year: Vec<FacetCount>,
    pub language: Vec<FacetCount>,
    /// Matches per document type (`extraordinary`, `weekly`, `act`, `bill`)
    /// among the types searched.
    #[serde(rename = "type")]
    pub doc_type: Vec<FacetCount>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Detected {
    /// The gazette number a bare `2412/08` in `q` was read as.
    pub number: Option<String>,
    /// The p-code a bare `LK21` in `q` was read as (a place search).
    pub place: Option<String>,
    /// `latn`, `sinh` or `taml`: the script of `q`.
    pub script: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SearchPage {
    pub total: i64,
    pub total_is_estimate: bool,
    /// Title-only gazettes that were checked by title only for this query
    /// (0 without words).
    pub restricted_in_scope: i64,
    pub detected: Detected,
    /// The gazette when `no` names exactly one.
    pub exact: Option<Gazette>,
    pub items: Vec<Gazette>,
    /// The page these items are, from 1.
    pub page: i64,
    /// How many pages of `limit` there are (at least 1): what `page` accepts.
    pub pages: i64,
    /// True when there are more results than the first 5,000 that can be
    /// paged: `pages` stops there, `total` does not.
    pub pages_capped: bool,
    /// Results on a full page (the `limit` in use).
    pub page_size: i64,
    pub next_cursor: Option<String>,
    /// Counts over every match, not only this page.
    pub facets: Facets,
    pub place: Option<PlaceExpansion>,
}

#[derive(sqlx::FromRow)]
struct Row {
    total: i64,
    years: Json<Vec<FacetCount>>,
    kinds: Json<Vec<FacetCount>>,
    languages: Json<Vec<FacetCount>>,
    types: Json<Vec<FacetCount>>,
    hits: Json<Vec<RawHit>>,
}

const MARK_OPEN: char = '\u{E000}';
const MARK_CLOSE: char = '\u{E001}';

/// Segments of a headline: text outside the sentinels is plain, inside is a hit.
fn segments(s: &str) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    let mut cur = String::new();
    let mut hit = false;
    let flush = |cur: &mut String, hit: bool, out: &mut Vec<Segment>| {
        if !cur.is_empty() {
            out.push(Segment {
                t: std::mem::take(cur),
                hit,
            });
        }
    };
    for c in s.chars() {
        match c {
            MARK_OPEN => {
                flush(&mut cur, hit, &mut out);
                hit = true;
            }
            MARK_CLOSE => {
                flush(&mut cur, hit, &mut out);
                hit = false;
            }
            c if c.is_control() => cur.push(' '),
            c => cur.push(c),
        }
    }
    flush(&mut cur, hit, &mut out);
    out
}

fn title_of(title: &serde_json::Value, l: &str) -> Option<String> {
    title
        .get(l)
        .and_then(|v| v.as_str())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}

fn untitled(en: Option<&str>, number: Option<&str>) -> bool {
    match en {
        None => true,
        Some(t) => {
            let t = t.trim();
            t.chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '/' | '-' | ' ' | '.'))
                || number.is_some_and(|n| t.eq_ignore_ascii_case(n))
        }
    }
}

const TQ: &str = "websearch_to_tsquery('simple', $1::text)";
const PQ: &str = "to_tsquery('simple', $9::text)";

/// The title tsvector column of a language (any of the three when `None`).
fn title_hit(lang: Option<&str>, tq: &str) -> String {
    match lang {
        Some(l) => format!("d.title_tsv_{l} @@ {tq}"),
        None => {
            format!("(d.title_tsv_en @@ {tq} OR d.title_tsv_si @@ {tq} OR d.title_tsv_ta @@ {tq})")
        }
    }
}

fn lang_clause(lang: Option<&str>) -> &'static str {
    if lang.is_some() {
        " AND f.lang = $7::text"
    } else {
        ""
    }
}

/// `ranked`: the order is by score, so the score (title and excerpt ranks) is computed;
/// otherwise it is 0 and the date orders the results.
fn build_sql(s: &Search, has_place: bool, ranked: bool) -> String {
    let rk = restricted_kinds_sql();
    let lang = s.lang;
    let has_q = s.q.is_some();
    let rank_col = format!("d.title_tsv_{}", lang.unwrap_or("en"));
    let mut score = String::from(if ranked {
        "0.3 * exp(-((current_date - d.issued_on)::float8) / 1095.0)"
    } else {
        "0"
    });
    let mut join = String::new();
    let mut filters = String::new();
    let th_col = if has_q {
        format!("({})", title_hit(lang, TQ))
    } else {
        "false".to_owned()
    };
    if has_q {
        if ranked {
            join = format!(
                " LEFT JOIN LATERAL (SELECT max(ts_rank(f.excerpt_tsv, {TQ}, 32)) AS r FROM docs.files f \
                   WHERE f.doc_id = d.doc_id AND f.search_excerpt IS NOT NULL{}) ex ON d.body_searchable",
                lang_clause(lang)
            );
            score.push_str(&format!(
                " + 0.5 * ({th_col})::int + 0.25 * (coalesce(ex.r, 0) > 0)::int \
                  + 2 * ts_rank({rank_col}, {TQ}, 32) + coalesce(ex.r, 0)"
            ));
        }
        filters.push_str(&format!(
            " AND ({th_col} OR (d.body_searchable AND d.doc_id IN \
               (SELECT s.doc_id FROM docs.search s WHERE s.tsv @@ {TQ}{sl})))",
            sl = if lang.is_some() {
                " AND s.lang = $7::text"
            } else {
                ""
            }
        ));
    }
    if has_place {
        if ranked {
            score.push_str(&format!(
                " + 0.3 * (d.place_codes && $15::text[] OR {})::int",
                title_hit(lang, PQ)
            ));
        }
        filters.push_str(&format!(
            " AND (d.place_codes && $15::text[] OR {th} OR (d.body_searchable AND d.doc_id IN \
               (SELECT f.doc_id FROM docs.files f WHERE f.search_excerpt IS NOT NULL \
                  AND f.excerpt_tsv @@ {PQ}{lc})))",
            th = title_hit(lang, PQ),
            lc = lang_clause(lang)
        ));
    }
    if lang.is_some() {
        filters.push_str(
            " AND EXISTS (SELECT 1 FROM docs.files f WHERE f.doc_id = d.doc_id \
               AND f.lang = $7::text AND f.status = 'ok')",
        );
    }
    let headline_join = if has_q {
        format!(
            "LEFT JOIN LATERAL (SELECT f.lang AS xl, f.search_excerpt, ts_rank(f.excerpt_tsv, {TQ}, 32) AS r \
               FROM docs.files f WHERE f.doc_id = p.doc_id AND f.search_excerpt IS NOT NULL{lc} \
               ORDER BY r DESC, CASE f.lang WHEN 'en' THEN 0 WHEN 'si' THEN 1 ELSE 2 END LIMIT 1) ex \
               ON p.body_searchable",
            lc = lang_clause(lang)
        )
    } else {
        "LEFT JOIN LATERAL (SELECT NULL::text AS xl, NULL::text AS search_excerpt, 0::float8 AS r) ex ON false".to_owned()
    };
    let title_headline = if has_q {
        format!(
            "CASE WHEN p.th THEN ts_headline('simple', coalesce(d.title ->> 'en', d.title ->> 'si', d.title ->> 'ta', ''), {TQ}, $14::text) END"
        )
    } else {
        "NULL".to_owned()
    };
    format!(
        "WITH cand AS MATERIALIZED (
           SELECT d.doc_id, d.collection, d.issued_on, d.kind, d.body_searchable, {th_col} AS th,
                  ({score})::float8 AS score
             FROM docs.documents d{join}
            WHERE d.collection = ANY($12::text[]) AND d.withdrawn_at IS NULL
              AND ($2::text IS NULL OR d.number = $2::text)
              AND ($3::text IS NULL OR ltrim(d.sub_number, '0') = ltrim($3::text, '0'))
              AND ($4::text IS NULL OR d.number LIKE $4::text)
              AND ($5::date IS NULL OR d.issued_on >= $5::date)
              AND ($6::date IS NULL OR d.issued_on <= $6::date)
              AND ($8::text[] IS NULL OR d.kind = ANY($8::text[])){filters}
         ), top AS (
           SELECT c.* FROM cand c
            ORDER BY CASE $13::text WHEN 'new' THEN extract(epoch FROM c.issued_on)
                                    WHEN 'old' THEN -extract(epoch FROM c.issued_on)
                                    ELSE c.score END DESC,
                     c.issued_on DESC, c.doc_id DESC
            LIMIT $10::bigint OFFSET $11::bigint
         ), page AS (
           SELECT t.*, row_number() OVER (ORDER BY
                    CASE $13::text WHEN 'new' THEN extract(epoch FROM t.issued_on)
                                   WHEN 'old' THEN -extract(epoch FROM t.issued_on)
                                   ELSE t.score END DESC,
                    t.issued_on DESC, t.doc_id DESC) AS ord
             FROM top t
         )
         SELECT (SELECT count(*) FROM cand) AS total,
                (SELECT coalesce(jsonb_agg(jsonb_build_object('id', y, 'count', n) ORDER BY y DESC), '[]'::jsonb)
                   FROM (SELECT extract(year FROM issued_on)::int AS y, count(*) AS n FROM cand GROUP BY 1) a) AS years,
                (SELECT coalesce(jsonb_agg(jsonb_build_object('id', k, 'count', n) ORDER BY n DESC, k), '[]'::jsonb)
                   FROM (SELECT coalesce(kind, 'other') AS k, count(*) AS n FROM cand GROUP BY 1) a) AS kinds,
                (SELECT coalesce(jsonb_agg(jsonb_build_object('id', lang, 'count', n) ORDER BY lang), '[]'::jsonb)
                   FROM (SELECT f.lang, count(*) AS n FROM docs.files f
                          WHERE f.status = 'ok' AND f.doc_id IN (SELECT doc_id FROM cand) GROUP BY 1) a) AS languages,
                (SELECT coalesce(jsonb_agg(jsonb_build_object('id', t, 'count', n) ORDER BY n DESC, t), '[]'::jsonb)
                   FROM (SELECT collection AS t, count(*) AS n FROM cand GROUP BY 1) a) AS types,
                (SELECT coalesce(jsonb_agg(h.j ORDER BY h.ord), '[]'::jsonb) FROM (
                   SELECT p.ord, jsonb_build_object(
                      'doc_id', p.doc_id, 'collection', d.collection, 'number', d.number, 'sub_number', d.sub_number,
                      'issued_on', p.issued_on, 'title', d.title, 'kind', p.kind,
                      'body_searchable', p.body_searchable, 'score', p.score, 'th', p.th,
                      'places', d.places,
                      'first_seen_at', d.first_seen_at, 'upstream_updated_at', d.upstream_updated_at,
                      'snippet', CASE WHEN ex.r > 0 THEN ts_headline('simple', ex.search_excerpt, {TQ}, $14::text) END,
                      'snippet_lang', CASE WHEN ex.r > 0 THEN ex.xl END,
                      'title_headline', {title_headline},
                      'file_proxy', CASE WHEN d.kind = ANY({rk})
                                         THEN (SELECT c.harvest ->> 'fileProxy' FROM docs.collections c
                                                WHERE c.id = d.collection) END,
                      'source_paths', CASE WHEN d.kind = ANY({rk})
                                           THEN (SELECT jsonb_object_agg(f.lang, f.upstream_path)
                                                   FROM docs.files f WHERE f.doc_id = d.doc_id) END,
                      'files', (SELECT coalesce(jsonb_agg(jsonb_build_object(
                                  'lang', f.lang, 'status', f.status, 'pages', f.pages, 'bytes', f.bytes,
                                  'host', CASE WHEN d.kind = ANY({rk}) THEN 'publisher'
                                               WHEN f.mirror_verified_at IS NOT NULL THEN 'github'
                                               WHEN f.status = 'ok' AND f.local THEN 'local' END,
                                  'url', CASE WHEN d.kind = ANY({rk}) THEN NULL
                                              WHEN f.mirror_verified_at IS NOT NULL THEN f.mirror_url END,
                                  'text', CASE WHEN f.text_status IN ('text', 'ocr', 'too_large') THEN f.text_status ELSE 'none' END,
                                  'searchable', f.search_excerpt IS NOT NULL)
                                  ORDER BY CASE f.lang WHEN 'en' THEN 0 WHEN 'si' THEN 1 ELSE 2 END), '[]'::jsonb)
                                  FROM docs.files f WHERE f.doc_id = p.doc_id),
                      'cited_by', (SELECT coalesce(jsonb_agg(jsonb_build_object(
                                  'type', 'civic_instrument', 'href', '/government?at=' || i.effective_from)), '[]'::jsonb)
                                  FROM civic.instruments i
                                  WHERE i.doc_id = p.doc_id AND i.status IN ('validated', 'approved'))) AS j
                     FROM page p JOIN docs.documents d ON d.doc_id = p.doc_id {headline_join}) h) AS hits"
    )
}

/// Title-only gazettes that match the filters other than the words and the
/// place: the ones a search with words could look at by title only.
async fn restricted_in_scope(pool: &PgPool, s: &Search) -> CoreResult<i64> {
    if s.q.is_none() {
        return Ok(0);
    }
    let (num, sub, like) = match &s.number {
        Some(n) => (n.exact.as_deref(), n.sub.as_deref(), n.like.as_deref()),
        None => (None, None, None),
    };
    let kinds: Option<Vec<&str>> = (!s.kinds.is_empty()).then(|| s.kinds.clone());
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM docs.documents d
          WHERE d.collection = ANY($1::text[]) AND d.withdrawn_at IS NULL AND NOT d.body_searchable
            AND ($2::text IS NULL OR d.number = $2::text)
            AND ($3::text IS NULL OR ltrim(d.sub_number, '0') = ltrim($3::text, '0'))
            AND ($4::text IS NULL OR d.number LIKE $4::text)
            AND ($5::date IS NULL OR d.issued_on >= $5::date)
            AND ($6::date IS NULL OR d.issued_on <= $6::date)
            AND ($7::text[] IS NULL OR d.kind = ANY($7::text[]))
            AND ($8::text IS NULL OR EXISTS (SELECT 1 FROM docs.files f WHERE f.doc_id = d.doc_id
                                              AND f.lang = $8::text AND f.status = 'ok'))",
    )
    .bind(collections(&s.types))
    .bind(num)
    .bind(sub)
    .bind(like)
    .bind(s.from)
    .bind(s.to)
    .bind(kinds)
    .bind(s.lang)
    .persistent(false)
    .fetch_one(pool)
    .await?)
}

fn script_of(q: Option<&str>) -> &'static str {
    let mut script = "latn";
    for c in q.unwrap_or_default().chars() {
        match c as u32 {
            0x0D80..=0x0DFF => return "sinh",
            0x0B80..=0x0BFF => script = "taml",
            _ => {}
        }
    }
    script
}

fn gazette(h: RawHit, s: &Search, has_place: bool) -> Gazette {
    let doc_type = h
        .collection
        .as_deref()
        .and_then(DocType::of_collection)
        .unwrap_or(DocType::Extraordinary);
    let kind = h.kind.clone().unwrap_or_else(|| "other".to_owned());
    let restricted = !h.body_searchable;
    let en = title_of(&h.title, "en");
    let si = title_of(&h.title, "si").filter(|x| Some(x) != en.as_ref());
    let ta = title_of(&h.title, "ta").filter(|x| Some(x) != en.as_ref());
    let number = h.number.as_ref().map(|n| match &h.sub_number {
        Some(sub) if !sub.is_empty() => format!("{n}/{sub}"),
        _ => n.clone(),
    });
    let snippet = if restricted {
        None
    } else if let Some(x) = h.snippet.as_deref().filter(|x| !x.trim().is_empty()) {
        Some(Snippet {
            lang: h.snippet_lang.clone().unwrap_or_else(|| "en".to_owned()),
            source: "excerpt".to_owned(),
            page: Some(1),
            segments: segments(x),
        })
    } else {
        h.title_headline
            .as_deref()
            .filter(|x| !x.trim().is_empty())
            .map(|x| Snippet {
                lang: "en".to_owned(),
                source: "title".to_owned(),
                page: None,
                segments: segments(x),
            })
    };
    let matched_in = if s.q.is_some() {
        if h.th {
            Some("title")
        } else if h.body_searchable {
            Some("body")
        } else {
            None
        }
    } else if s.number.is_some() {
        Some("number")
    } else if has_place {
        Some("place")
    } else {
        None
    };
    // a restricted gazette's PDFs are not ours to publish: every file points
    // at the publisher (the SQL already withholds the mirror URL)
    let pdf_restricted = h.kind.as_deref().is_some_and(is_pdf_restricted);
    let files: Vec<GazetteFile> = h
        .files
        .into_iter()
        .map(|mut f| {
            f.href =
                (f.status == "ok").then(|| format!("/v2/documents/{}/{}.pdf", h.doc_id, f.lang));
            if pdf_restricted {
                f.host = Some("publisher".to_owned());
                f.url = h
                    .file_proxy
                    .as_deref()
                    .zip(h.source_paths.as_ref().and_then(|m| m.get(&f.lang)))
                    .map(|(proxy, path)| format!("{proxy}{}", crate::civic::percent_encode(path)));
            }
            f
        })
        .collect();
    Gazette {
        languages: files
            .iter()
            .filter(|f| f.status == "ok")
            .map(|f| f.lang.clone())
            .collect(),
        untitled: untitled(en.as_deref(), number.as_deref()),
        title: GazetteTitle { en, si, ta },
        kind_label: kind_label(&kind).to_owned(),
        restricted_reason: restricted.then(|| {
            if h.kind.as_deref().is_some_and(|k| !is_body_searchable(k)) {
                "private_data"
            } else {
                "unclassified"
            }
            .to_owned()
        }),
        kind,
        restricted,
        withdrawn: false,
        doc_type: doc_type.key().to_owned(),
        places: h.places.unwrap_or_default(),
        number,
        issued_on: h.issued_on,
        files,
        matched_in: matched_in.map(str::to_owned),
        snippet,
        cited_by: h.cited_by,
        score: (h.score * 1000.0).round() / 1000.0,
        archived_at: h.first_seen_at,
        updated_at: h.upstream_updated_at.unwrap_or(h.first_seen_at),
        doc_id: h.doc_id,
    }
}

/// Runs a validated search; `feed` orders by date, newest first, and ignores
/// the ranking and the paging.
pub async fn search(pool: &PgPool, scheme: &str, s: &Search, feed: bool) -> CoreResult<SearchPage> {
    if let Some(q) = &s.q {
        let n: Option<i32> =
            sqlx::query_scalar("SELECT numnode(websearch_to_tsquery('simple', $1::text))")
                .bind(q)
                .persistent(false)
                .fetch_one(pool)
                .await?;
        if n.unwrap_or(0) == 0 {
            return bad("q has no searchable words");
        }
    }
    let place = match &s.place {
        Some(p) => Some(expand_place(pool, scheme, p).await?),
        None => None,
    };
    let pq: Option<String> = match &place {
        Some(pl) => {
            let t: Option<String> = sqlx::query_scalar(
                "SELECT string_agg('(' || phraseto_tsquery('simple', t)::text || ')', ' | ')
                   FROM unnest($1::text[]) AS t WHERE numnode(phraseto_tsquery('simple', t)) > 0",
            )
            .bind(&pl.terms)
            .persistent(false)
            .fetch_one(pool)
            .await?;
            if t.is_none() {
                return bad("place has no searchable words");
            }
            t
        }
        None => None,
    };
    let codes: Vec<String> = place
        .as_ref()
        .map(|p| p.units.iter().map(|u| u.pcode.clone()).collect())
        .unwrap_or_default();
    let sql = build_sql(s, pq.is_some(), !feed && s.sort == Sort::Best);
    let (limit, offset) = if feed {
        (FEED_ITEMS, 0)
    } else {
        (s.limit, s.offset)
    };
    let sort = if feed {
        "new"
    } else {
        match s.sort {
            Sort::New => "new",
            Sort::Old => "old",
            Sort::Best => "best",
        }
    };
    let (num, sub, like) = match &s.number {
        Some(n) => (n.exact.as_deref(), n.sub.as_deref(), n.like.as_deref()),
        None => (None, None, None),
    };
    let kinds: Option<Vec<&str>> = (!s.kinds.is_empty()).then(|| s.kinds.clone());
    let opts = format!(
        "MaxFragments=2, MinWords=6, MaxWords=26, StartSel={MARK_OPEN}, StopSel={MARK_CLOSE}, FragmentDelimiter=\" … \""
    );
    let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(s.q.as_deref())
        .bind(num)
        .bind(sub)
        .bind(like)
        .bind(s.from)
        .bind(s.to)
        .bind(s.lang)
        .bind(kinds)
        .bind(pq.as_deref())
        .bind(limit)
        .bind(offset)
        .bind(collections(&s.types))
        .bind(sort)
        .bind(opts)
        .bind(&codes)
        .persistent(false)
        .fetch_one(pool)
        .await?;
    let has_place = pq.is_some();
    let items: Vec<Gazette> = row
        .hits
        .0
        .into_iter()
        .map(|h| gazette(h, s, has_place))
        .collect();
    let restricted_in_scope = restricted_in_scope(pool, s).await?;
    let exact = if s.number.as_ref().is_some_and(|n| n.exact.is_some()) && row.total == 1 {
        items.first().cloned()
    } else {
        None
    };
    let next = offset + limit;
    let (pages, pages_capped) = if feed {
        (1, false)
    } else {
        page_count(row.total, limit)
    };
    Ok(SearchPage {
        total: row.total,
        total_is_estimate: false,
        restricted_in_scope,
        detected: Detected {
            number: s.detected_number.clone(),
            place: s.detected_place.clone(),
            script: script_of(s.q.as_deref()).to_owned(),
        },
        exact,
        items,
        page: offset / limit + 1,
        pages,
        pages_capped,
        page_size: limit,
        next_cursor: (!feed && next < row.total && next < MAX_WINDOW).then(|| format!("c{next}")),
        facets: Facets {
            kind: row.kinds.0,
            year: row.years.0,
            language: row.languages.0,
            doc_type: row
                .types
                .0
                .into_iter()
                .filter_map(|f| {
                    let t = DocType::of_collection(f.id.as_str()?)?;
                    Some(FacetCount {
                        id: serde_json::Value::String(t.key().to_owned()),
                        count: f.count,
                    })
                })
                .collect(),
        },
        place,
    })
}

// ── one gazette ────────────────────────────────────────────────────────────

/// A file of one gazette: the search fields plus the SHA-256 of the PDF and
/// the plain-text excerpt (never for a title-only gazette).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GazetteFileDetail {
    #[serde(flatten)]
    pub file: GazetteFile,
    /// Hex SHA-256 of the PDF (null until it is fetched).
    pub sha256: Option<String>,
    /// About the first 1,500 characters of the text, plain text; null when
    /// the gazette is title-only or the text is not readable.
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RelatedGazette {
    /// `cited_by` (a civic instrument uses the gazette), or `bill` / `act`
    /// (the bill an act came from, the act a bill became: matched by title
    /// and date, see 13 §1.6).
    pub rel: String,
    /// `civic_instrument`, `bill` or `act`.
    #[serde(rename = "type")]
    pub kind: String,
    pub href: String,
    /// What the link is to, for a bill or an act: `Trusts (Amendment) - GS`.
    pub label: Option<String>,
    /// The linked document's `doc_id`.
    pub doc_id: Option<String>,
}

/// One gazette with its files in full (`GET /v2/gazettes/{doc_id}`).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GazetteDetail {
    pub doc_id: String,
    /// `extraordinary`, `weekly`, `act` or `bill`.
    #[serde(rename = "type")]
    pub doc_type: String,
    pub number: Option<String>,
    pub issued_on: NaiveDate,
    pub title: GazetteTitle,
    pub untitled: bool,
    pub kind: String,
    pub kind_label: String,
    pub restricted: bool,
    pub restricted_reason: Option<String>,
    pub withdrawn: bool,
    pub places: Vec<GazettePlace>,
    /// The p-codes of the places, and of their ancestors.
    pub place_codes: Vec<String>,
    pub languages: Vec<String>,
    pub files: Vec<GazetteFileDetail>,
    pub cited_by: Vec<CitedBy>,
    pub related: Vec<RelatedGazette>,
}

/// The id prefixes of the four collections.
const DOC_PREFIXES: [&str; 4] = ["gze-", "gzw-", "act-", "bill-"];

/// `gze-2412-08`, `2412/08` or `2412-08` (an extraordinary gazette), or the id
/// of any document (`gzw-2026-11-27-s1`, `act-2026-28`, `bill-2026-092`): the
/// doc id and the number parts.
fn parse_doc_ref(raw: &str) -> Option<(String, Option<(String, String)>)> {
    let t = raw.trim().to_ascii_lowercase();
    if t.is_empty() || t.chars().count() > 40 {
        return None;
    }
    if DOC_PREFIXES[1..].iter().any(|p| t.starts_with(p)) {
        return Some((t, None));
    }
    let bare = t.strip_prefix("gze-").unwrap_or(&t);
    let mut parts = bare.split(['/', '-']);
    let (a, b, rest) = (parts.next(), parts.next(), parts.next());
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    match (a, b, rest) {
        (Some(a), Some(b), None) if digits(a) && digits(b) => {
            Some((format!("gze-{a}-{b}"), Some((a.to_owned(), b.to_owned()))))
        }
        _ if t.starts_with("gze-") => Some((t, None)),
        _ => None,
    }
}

#[derive(sqlx::FromRow)]
struct DetailRow {
    hit: Json<RawHit>,
    place_codes: Option<Vec<String>>,
    excerpts: Json<Vec<DetailExcerpt>>,
}

#[derive(Debug, Clone, Deserialize)]
struct DetailExcerpt {
    lang: String,
    sha256: Option<String>,
    excerpt: Option<String>,
}

/// One gazette by id (`gze-2412-08`, or its number `2412/08`); `None` when it
/// is not in the archive or is withdrawn. Excerpts are read only for gazettes
/// that may be searched by body text.
pub async fn get_gazette(pool: &PgPool, raw: &str) -> CoreResult<Option<GazetteDetail>> {
    let Some((doc_id, num)) = parse_doc_ref(raw) else {
        return Ok(None);
    };
    let (n, sub) = match &num {
        Some((n, s)) => (Some(n.as_str()), Some(s.as_str())),
        None => (None, None),
    };
    let rk = restricted_kinds_sql();
    let row: Option<DetailRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT jsonb_build_object(
                  'doc_id', d.doc_id, 'collection', d.collection, 'number', d.number, 'sub_number', d.sub_number,
                  'issued_on', d.issued_on, 'title', d.title, 'kind', d.kind,
                  'body_searchable', d.body_searchable, 'score', 0, 'th', false,
                  'places', d.places,
                  'first_seen_at', d.first_seen_at, 'upstream_updated_at', d.upstream_updated_at,
                  'file_proxy', CASE WHEN d.kind = ANY({rk})
                                     THEN (SELECT c.harvest ->> 'fileProxy' FROM docs.collections c
                                            WHERE c.id = d.collection) END,
                  'source_paths', CASE WHEN d.kind = ANY({rk})
                                       THEN (SELECT jsonb_object_agg(f.lang, f.upstream_path)
                                               FROM docs.files f WHERE f.doc_id = d.doc_id) END,
                  'files', (SELECT coalesce(jsonb_agg(jsonb_build_object(
                              'lang', f.lang, 'status', f.status, 'pages', f.pages, 'bytes', f.bytes,
                              'host', CASE WHEN d.kind = ANY({rk}) THEN 'publisher'
                                           WHEN f.mirror_verified_at IS NOT NULL THEN 'github'
                                           WHEN f.status = 'ok' AND f.local THEN 'local' END,
                              'url', CASE WHEN d.kind = ANY({rk}) THEN NULL
                                          WHEN f.mirror_verified_at IS NOT NULL THEN f.mirror_url END,
                              'text', CASE WHEN f.text_status IN ('text', 'ocr') THEN f.text_status ELSE 'none' END,
                              'searchable', f.search_excerpt IS NOT NULL)
                              ORDER BY CASE f.lang WHEN 'en' THEN 0 WHEN 'si' THEN 1 ELSE 2 END), '[]'::jsonb)
                              FROM docs.files f WHERE f.doc_id = d.doc_id),
                  'cited_by', (SELECT coalesce(jsonb_agg(jsonb_build_object(
                              'type', 'civic_instrument', 'href', '/government?at=' || i.effective_from)), '[]'::jsonb)
                              FROM civic.instruments i
                              WHERE i.doc_id = d.doc_id AND i.status IN ('validated', 'approved'))
                ) AS hit,
                d.place_codes,
                (SELECT coalesce(jsonb_agg(jsonb_build_object(
                            'lang', f.lang, 'sha256', f.sha256,
                            'excerpt', CASE WHEN d.body_searchable THEN f.search_excerpt END)), '[]'::jsonb)
                   FROM docs.files f WHERE f.doc_id = d.doc_id) AS excerpts
           FROM docs.documents d
          WHERE d.withdrawn_at IS NULL
            AND (d.doc_id = $2
                 OR (d.collection = $1 AND d.number = $3::text AND ltrim(d.sub_number, '0') = ltrim($4::text, '0')))
          ORDER BY (d.doc_id = $2) DESC, d.doc_id
          LIMIT 1"
    )))
    .bind(COLLECTION)
    .bind(&doc_id)
    .bind(n)
    .bind(sub)
    .persistent(false)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let s = Search {
        q: None,
        number: None,
        detected_number: None,
        detected_place: None,
        from: None,
        to: None,
        lang: None,
        kinds: Vec::new(),
        types: Vec::new(),
        place: None,
        sort: Sort::New,
        offset: 0,
        limit: 1,
    };
    let g = gazette(row.hit.0, &s, false);
    let restricted = g.restricted;
    let files = g
        .files
        .into_iter()
        .map(|file| {
            let x = row.excerpts.0.iter().find(|x| x.lang == file.lang);
            GazetteFileDetail {
                sha256: x.and_then(|x| x.sha256.clone()),
                // belt and braces: the SQL already drops it for title-only gazettes
                excerpt: if restricted {
                    None
                } else {
                    x.and_then(|x| x.excerpt.as_deref())
                        .map(clean_excerpt)
                        .filter(|e| !e.is_empty())
                },
                file,
            }
        })
        .collect();
    let mut related: Vec<RelatedGazette> = g
        .cited_by
        .iter()
        .map(|c| RelatedGazette {
            rel: "cited_by".to_owned(),
            kind: c.kind.clone(),
            href: c.href.clone(),
            label: None,
            doc_id: None,
        })
        .collect();
    related.extend(law_links(pool, &g.doc_id, &g.doc_type).await?);
    Ok(Some(GazetteDetail {
        doc_type: g.doc_type.clone(),
        doc_id: g.doc_id,
        number: g.number,
        issued_on: g.issued_on,
        title: g.title,
        untitled: g.untitled,
        kind: g.kind,
        kind_label: g.kind_label,
        restricted,
        restricted_reason: g.restricted_reason,
        withdrawn: g.withdrawn,
        places: g.places,
        place_codes: row.place_codes.unwrap_or_default(),
        languages: g.languages,
        files,
        cited_by: g.cited_by,
        related,
    }))
}

/// The title of an act or a bill without the mark the Bills carry (`- GS`,
/// `- Bill`, `(Bill)`), lower-cased, white space collapsed: what an act and its
/// bill have in common.
const NORM_TITLE: &str = "regexp_replace(regexp_replace(lower(trim(regexp_replace(coalesce(x.title ->> 'en', ''), '\\s+', ' ', 'g'))), '\\s*[-–]\\s*(gs|pmb|bill)\\s*$', ''), '\\s*\\(bill\\)\\s*$', '')";

#[derive(sqlx::FromRow)]
struct LawLink {
    doc_id: String,
    title: Option<String>,
    number: Option<String>,
    sub_number: Option<String>,
}

/// Act and bill of one law (`GET /v2/gazettes/{doc_id}`): the bill an act was
/// passed from and the act a bill became. Matched by the title without the
/// Bills' mark, with the bill dated on or before the act and at most two years
/// before it, nearest first; the nearest match is the link, so a title that
/// comes back every year (`Appropriation`) links to the bill of that year.
/// A heuristic, and said so in the API (`rel` is `bill` or `act`; the match is
/// by title). Empty for any other type.
async fn law_links(pool: &PgPool, doc_id: &str, doc_type: &str) -> CoreResult<Vec<RelatedGazette>> {
    let (other_collection, rel) = match doc_type {
        "act" => (DocType::Bill.collection(), "bill"),
        "bill" => (DocType::Act.collection(), "act"),
        _ => return Ok(Vec::new()),
    };
    // the bill is dated on or before the act, at most two years before it
    let dir = "bill_date <= act_date AND act_date - bill_date <= 731";
    let sql = format!(
        "WITH me AS (SELECT x.doc_id, x.issued_on, {NORM_TITLE} AS t
                       FROM docs.documents x WHERE x.doc_id = $1),
              cand AS (SELECT x.doc_id, x.title ->> 'en' AS title, x.number, x.sub_number,
                              CASE WHEN $3 = 'bill' THEN x.issued_on ELSE me.issued_on END AS bill_date,
                              CASE WHEN $3 = 'bill' THEN me.issued_on ELSE x.issued_on END AS act_date,
                              abs(x.issued_on - me.issued_on) AS gap
                         FROM docs.documents x, me
                        WHERE x.collection = $2 AND x.withdrawn_at IS NULL
                          AND {NORM_TITLE} = me.t AND me.t <> '')
         SELECT doc_id, title, number, sub_number FROM cand WHERE {dir} ORDER BY gap, doc_id LIMIT 1"
    );
    let rows: Vec<LawLink> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(doc_id)
        .bind(other_collection)
        .bind(rel)
        .persistent(false)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(
            |LawLink {
                 doc_id: id,
                 title,
                 number,
                 sub_number: sub,
             }| {
                let num = match (number, sub) {
                    (Some(n), Some(s)) => Some(format!("{n}/{s}")),
                    (Some(n), None) => Some(n),
                    _ => None,
                };
                let name = title.map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "));
                RelatedGazette {
                    rel: rel.to_owned(),
                    kind: rel.to_owned(),
                    href: format!("/gazettes?doc={id}"),
                    label: match (name, num) {
                        (Some(n), Some(x)) => Some(format!("{n} ({x})")),
                        (Some(n), None) => Some(n),
                        (None, x) => x,
                    },
                    doc_id: Some(id),
                }
            },
        )
        .collect())
}

/// Plain text: control characters become spaces, runs of white space one space.
fn clean_excerpt(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

// ── the meta ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct KindMeta {
    pub id: String,
    pub label: String,
    /// The document type the kind belongs to.
    #[serde(rename = "type")]
    pub doc_type: String,
    pub count: i64,
    /// title, number, date and place only.
    pub restricted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Coverage {
    /// Files of this language in body-searchable gazettes.
    pub files: i64,
    /// … of which the text is readable and searchable (Sinhala and Tamil PDFs
    /// in legacy font encodings are not).
    pub searchable: i64,
    /// Files in title-only gazettes (never searched by body text).
    pub restricted_files: i64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TextCoverage {
    pub en: Coverage,
    pub si: Coverage,
    pub ta: Coverage,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TypeMeta {
    /// `extraordinary`, `weekly`, `act` or `bill`.
    pub id: String,
    /// Documents of the type in the archive (not withdrawn).
    pub count: i64,
    /// Newest issue date of the type.
    pub newest: Option<NaiveDate>,
    /// Oldest issue date of the type.
    pub from: Option<NaiveDate>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct GazetteMeta {
    /// The types the figures below are about (the `type` asked for).
    pub types_searched: Vec<String>,
    /// Every type with its own count and dates, whatever `type` asked for.
    pub types: Vec<TypeMeta>,
    pub total: i64,
    pub from: Option<NaiveDate>,
    pub newest: Option<NaiveDate>,
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub kinds: Vec<KindMeta>,
    pub text_coverage: TextCoverage,
    pub restricted_total: i64,
    /// Notices with no archived PDF in any language, including failed acquisitions.
    pub without_files: i64,
    /// PDFs verified on GitHub.
    pub mirrored_files: i64,
    pub files: i64,
}

#[derive(sqlx::FromRow)]
struct MetaRow {
    total: i64,
    first: Option<NaiveDate>,
    newest: Option<NaiveDate>,
    updated_at: Option<chrono::DateTime<chrono::Utc>>,
    kinds: Json<Vec<(Option<String>, i64)>>,
    coverage: Json<Vec<(String, Coverage)>>,
    restricted_total: i64,
    without_files: i64,
    mirrored_files: i64,
    files: i64,
}

/// Counts of the archive for the search page: kinds, text coverage per language,
/// for the given types (`[Extraordinary]` is what the page always showed).
pub async fn meta(pool: &PgPool, types: &[DocType]) -> CoreResult<GazetteMeta> {
    let per_type: Vec<(String, i64, Option<NaiveDate>, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT collection, count(*), max(issued_on), min(issued_on) FROM docs.documents
          WHERE withdrawn_at IS NULL GROUP BY 1",
    )
    .persistent(false)
    .fetch_all(pool)
    .await?;
    let types_meta: Vec<TypeMeta> = DocType::ALL
        .iter()
        .map(|t| {
            let row = per_type.iter().find(|(c, ..)| c == t.collection());
            TypeMeta {
                id: t.key().to_owned(),
                count: row.map_or(0, |r| r.1),
                newest: row.and_then(|r| r.2),
                from: row.and_then(|r| r.3),
            }
        })
        .collect();
    let r: MetaRow = sqlx::query_as(
        "SELECT dd.total, dd.first, dd.newest, dd.updated_at, dd.restricted_total, dd.without_files,
                (SELECT coalesce(jsonb_agg(jsonb_build_array(k, n)), '[]'::jsonb)
                   FROM (SELECT d.kind AS k, count(*) AS n FROM docs.documents d
                          WHERE d.collection = ANY($1::text[]) AND d.withdrawn_at IS NULL GROUP BY 1) a) AS kinds,
                coalesce(c.coverage, '[]'::jsonb) AS coverage,
                coalesce(c.mirrored, 0)::bigint AS mirrored_files,
                coalesce(c.files, 0)::bigint AS files
           FROM (SELECT count(*) AS total, min(issued_on) AS first, max(issued_on) AS newest,
                        max(first_seen_at) AS updated_at,
                        count(*) FILTER (WHERE NOT body_searchable) AS restricted_total,
                        count(*) FILTER (WHERE NOT EXISTS (
                            SELECT 1 FROM docs.files f WHERE f.doc_id = d.doc_id AND f.status = 'ok'
                        )) AS without_files
                   FROM docs.documents d WHERE collection = ANY($1::text[]) AND withdrawn_at IS NULL) dd
           LEFT JOIN (
             SELECT jsonb_agg(jsonb_build_array(lang, jsonb_build_object(
                      'files', open_files, 'searchable', searchable, 'restricted_files', restricted_files))) AS coverage,
                    sum(mirrored) AS mirrored, sum(open_files + restricted_files) AS files
               FROM (SELECT f.lang,
                            count(*) FILTER (WHERE d.body_searchable) AS open_files,
                            count(*) FILTER (WHERE d.body_searchable AND f.search_excerpt IS NOT NULL) AS searchable,
                            count(*) FILTER (WHERE NOT d.body_searchable) AS restricted_files,
                            count(*) FILTER (WHERE f.mirror_verified_at IS NOT NULL) AS mirrored
                       FROM docs.files f JOIN docs.documents d USING (doc_id)
                      WHERE f.status = 'ok' AND d.collection = ANY($1::text[]) AND d.withdrawn_at IS NULL
                      GROUP BY f.lang) per_lang) c ON true",
    )
    .bind(collections(types))
    .persistent(false)
    .fetch_one(pool)
    .await?;
    let cov = |l: &str| {
        r.coverage
            .0
            .iter()
            .find(|(k, _)| k == l)
            .map(|(_, c)| c.clone())
            .unwrap_or(Coverage {
                files: 0,
                searchable: 0,
                restricted_files: 0,
            })
    };
    let mut kinds: Vec<KindMeta> = KINDS
        .iter()
        .filter(|k| types.contains(&DocType::of_kind(k)))
        .map(|k| KindMeta {
            id: (*k).to_owned(),
            label: kind_label(k).to_owned(),
            doc_type: DocType::of_kind(k).key().to_owned(),
            count: r
                .kinds
                .0
                .iter()
                .filter(|(kk, _)| kk.as_deref().unwrap_or("other") == *k)
                .map(|(_, n)| n)
                .sum(),
            restricted: !is_body_searchable(k),
        })
        .collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.count));
    Ok(GazetteMeta {
        types_searched: types.iter().map(|t| t.key().to_owned()).collect(),
        types: types_meta,
        total: r.total,
        from: r.first,
        newest: r.newest,
        updated_at: r.updated_at,
        kinds,
        text_coverage: TextCoverage {
            en: cov("en"),
            si: cov("si"),
            ta: cov("ta"),
        },
        restricted_total: r.restricted_total,
        without_files: r.without_files,
        mirrored_files: r.mirrored_files,
        files: r.files,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn gazette_references_are_read_in_three_forms() {
        let id = |r: &str| parse_doc_ref(r).map(|x| x.0);
        assert_eq!(id("gze-2412-08").as_deref(), Some("gze-2412-08"));
        assert_eq!(id("2412/08").as_deref(), Some("gze-2412-08"));
        assert_eq!(id(" 2412-08 ").as_deref(), Some("gze-2412-08"));
        assert_eq!(id("GZE-2412-08").as_deref(), Some("gze-2412-08"));
        for bad in ["", "abc", "2412", "2412/08/1", "x/y", "gze-"] {
            assert!(
                bad == "gze-" && id(bad).is_some() || id(bad).is_none(),
                "{bad}"
            );
        }
    }

    use super::*;

    fn p(f: impl FnOnce(&mut SearchParams)) -> CoreResult<Search> {
        let mut x = SearchParams::default();
        f(&mut x);
        validate(&x)
    }

    #[test]
    fn numbers_are_parsed() {
        let n = parse_number("2412/08").expect("number");
        assert_eq!(
            (n.exact.as_deref(), n.sub.as_deref()),
            (Some("2412"), Some("08"))
        );
        let n = parse_number("gze-2412-08").expect("number");
        assert_eq!(
            (n.exact.as_deref(), n.sub.as_deref()),
            (Some("2412"), Some("08"))
        );
        assert_eq!(
            parse_number("2412").expect("n").exact.as_deref(),
            Some("2412")
        );
        assert_eq!(
            parse_number("241").expect("n").like.as_deref(),
            Some("%241%")
        );
        assert!(parse_number("abc").is_none() && parse_number("2412/x").is_none());
        assert!(parse_number("123456").is_none());
    }

    #[test]
    fn a_bare_gazette_number_in_q_is_a_number_search() {
        let s = p(|x| x.q = Some(" 2412/08 ".into())).expect("valid");
        assert!(s.q.is_none() && s.number.is_some());
        assert_eq!(s.detected_number.as_deref(), Some("2412/08"));
        let s = p(|x| x.q = Some("health 2024".into())).expect("valid");
        assert!(s.q.is_some() && s.number.is_none());
        let s = p(|x| x.q = Some("2024".into())).expect("valid");
        assert!(s.q.is_some());
        let s = p(|x| x.q = Some("lk21".into())).expect("valid");
        assert!(s.q.is_none() && s.place.as_deref() == Some("LK21"));
        assert_eq!(s.detected_place.as_deref(), Some("LK21"));
    }

    #[test]
    fn parameters_are_limited() {
        for bad in [
            p(|x| x.q = Some("a".repeat(201))),
            p(|x| x.q = Some("w ".repeat(13))),
            p(|x| x.no = Some("x".into())),
            p(|x| x.from = Some("yesterday".into())),
            p(|x| {
                x.from = Some("2024-02-01".into());
                x.to = Some("2024-01-01".into());
            }),
            p(|x| x.lang = Some("fr".into())),
            p(|x| x.kind = Some("elections,secret".into())),
            p(|x| x.place = Some("p".repeat(81))),
            p(|x| x.sort = Some("random".into())),
            p(|x| x.limit = Some(0)),
            p(|x| x.limit = Some(51)),
            p(|x| x.cursor = Some("zzz".into())),
            p(|x| x.cursor = Some("c-5".into())),
            p(|x| {
                x.limit = Some(50);
                x.cursor = Some("c4960".into());
            }),
        ] {
            assert!(matches!(bad, Err(CoreError::BadRequest(_))));
        }
        let ok = p(|x| {
            x.q = Some("health".into());
            x.lang = Some("si".into());
            x.kind = Some("elections, appointments,elections".into());
            x.limit = Some(50);
            x.cursor = Some("c4950".into());
        })
        .expect("valid");
        assert_eq!(
            (ok.lang, ok.kinds, ok.offset, ok.sort),
            (
                Some("si"),
                vec!["elections", "appointments"],
                4950,
                Sort::Best
            )
        );
        assert_eq!(p(|_| {}).expect("valid").sort, Sort::New);
    }

    #[test]
    fn a_cursor_is_an_offset_inside_the_window() {
        let s = p(|x| x.cursor = Some("c40".into())).expect("valid");
        assert_eq!((s.offset, s.limit), (40, 20));
        assert_eq!(p(|_| {}).expect("valid").offset, 0);
    }

    #[test]
    fn pages_are_counted_and_capped_at_the_window() {
        assert_eq!(page_count(0, 20), (1, false));
        assert_eq!(page_count(1, 20), (1, false));
        assert_eq!(page_count(20, 20), (1, false));
        assert_eq!(page_count(21, 20), (2, false));
        assert_eq!(page_count(203, 20), (11, false));
        assert_eq!(page_count(5000, 20), (250, false));
        assert_eq!(page_count(5001, 20), (250, true));
        assert_eq!(page_count(12_000, 50), (100, true));
        // 5,000 results in pages of 30: the 167th page would pass the window
        assert_eq!(page_count(5000, 30), (166, true));
        assert_eq!(page_count(4980, 30), (166, false));
    }

    #[test]
    fn only_the_private_kinds_are_title_only() {
        // the extraordinary gazettes: land and designation notices
        for k in [
            "land_acquisition",
            "land_title_settlement",
            "designation_lists",
        ] {
            assert!(!is_body_searchable(k), "{k}");
        }
        for k in ["elections", "appointments", "regulations", "other"] {
            assert!(is_body_searchable(k), "{k}");
        }
        // acts and bills are public law
        assert!(is_body_searchable("act") && is_body_searchable("bill"));
        // the weekly gazette: only General and the provincial councils are searchable
        let open: Vec<&str> = KINDS
            .iter()
            .copied()
            .filter(|k| k.starts_with("weekly_") && is_body_searchable(k))
            .collect();
        assert_eq!(open, ["weekly_general", "weekly_provincial"]);
        // every title-only kind is a known kind, and nothing else is title-only
        for k in TITLE_ONLY_KINDS {
            assert!(KINDS.contains(k), "{k}");
        }
        for k in KINDS {
            assert_eq!(is_body_searchable(k), !TITLE_ONLY_KINDS.contains(k), "{k}");
        }
    }

    #[test]
    fn every_restricted_kind_is_a_known_title_only_kind() {
        assert!(!RESTRICTED_KINDS.is_empty());
        for k in RESTRICTED_KINDS {
            assert!(KINDS.contains(k), "{k}");
            assert!(
                TITLE_ONLY_KINDS.contains(k),
                "{k} is restricted but searchable"
            );
            assert!(is_pdf_restricted(k) && !is_body_searchable(k), "{k}");
        }
        assert!(is_pdf_restricted("designation_lists"));
        for k in RESTRICTED_KINDS {
            assert!(
                k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{k}"
            );
        }
        assert_eq!(restricted_kinds_sql(), "ARRAY['designation_lists']::text[]");
        for k in ["land_acquisition", "appointments", "weekly_legal", "act"] {
            assert!(!is_pdf_restricted(k), "{k}");
        }
    }

    #[test]
    fn a_weekly_section_starts_closed_unless_it_is_known_to_be_public() {
        let kind = |id| weekly_section_kind(id);
        assert_eq!(kind(1), "weekly_general");
        assert_eq!(
            (kind(2), kind(3)),
            ("weekly_advertising", "weekly_advertising")
        );
        assert_eq!(kind(4), "weekly_trade_marks");
        assert_eq!((kind(5), kind(6)), ("weekly_legal", "weekly_lands"));
        assert_eq!((kind(7), kind(8)), ("weekly_provincial", "weekly_local"));
        // a section id the table does not know (parts V and VI, a new one)
        for id in [0, 9, 10, 11, 99, -1] {
            assert_eq!(kind(id), "weekly_other");
            assert!(!is_body_searchable(kind(id)));
        }
        for id in 1..=12 {
            assert!(KINDS.contains(&kind(id)));
            assert_eq!(DocType::of_kind(kind(id)), DocType::Weekly);
        }
    }

    #[test]
    fn types_are_parsed_and_default_to_the_extraordinary_gazettes() {
        let t = |x: Option<&str>, k: &[&str]| parse_types(x, k).expect("valid");
        assert_eq!(t(None, &[]), [DocType::Extraordinary]);
        assert_eq!(t(Some(""), &[]), [DocType::Extraordinary]);
        assert_eq!(t(Some("all"), &[]), DocType::ALL);
        assert_eq!(
            t(Some("bill, act,bill"), &[]),
            [DocType::Act, DocType::Bill]
        );
        // kinds without a type: the types of those kinds
        assert_eq!(
            t(None, &["weekly_legal", "act"]),
            [DocType::Weekly, DocType::Act]
        );
        assert_eq!(t(None, &["elections"]), [DocType::Extraordinary]);
        // an explicit type wins over the kinds
        assert_eq!(t(Some("bill"), &["act"]), [DocType::Bill]);
        assert!(matches!(
            parse_types(Some("laws"), &[]),
            Err(CoreError::BadRequest(_))
        ));
        assert_eq!(
            p(|x| x.doc_type = Some("weekly".into()))
                .expect("valid")
                .types,
            [DocType::Weekly]
        );
        assert_eq!(p(|_| {}).expect("valid").types, [DocType::Extraordinary]);
        for t in DocType::ALL {
            assert_eq!(DocType::parse(t.key()), Some(t));
            assert_eq!(DocType::of_collection(t.collection()), Some(t));
        }
    }

    #[test]
    fn act_and_bill_numbers_have_a_year() {
        let n = parse_number("28/2026").expect("act");
        assert_eq!(
            (n.exact.as_deref(), n.sub.as_deref()),
            (Some("28"), Some("2026"))
        );
        // leading zeros of the number are not significant: the site prints 092/2026
        let n = parse_number("092/2026").expect("bill");
        assert_eq!(
            (n.exact.as_deref(), n.sub.as_deref()),
            (Some("92"), Some("2026"))
        );
        // a four-digit sub number only follows a short number: a range of years is words
        assert!(parse_number("2020-2024").is_none());
        assert!(parse_number("2412/08").is_some());
        let s = p(|x| x.q = Some("5/2026".into())).expect("valid");
        assert!(s.q.is_none() && s.number.is_some());
    }

    #[test]
    fn a_document_reference_is_an_id_or_an_extraordinary_gazette_number() {
        let id = |r: &str| parse_doc_ref(r).map(|x| x.0);
        assert_eq!(
            id("gzw-2026-11-27-s1").as_deref(),
            Some("gzw-2026-11-27-s1")
        );
        assert_eq!(id("ACT-2026-28").as_deref(), Some("act-2026-28"));
        assert_eq!(id("bill-2026-092").as_deref(), Some("bill-2026-092"));
        assert_eq!(id("2412/08").as_deref(), Some("gze-2412-08"));
    }

    #[test]
    fn place_names_lose_their_generic_word() {
        assert_eq!(core_name("Kandy District"), "Kandy");
        assert_eq!(core_name("Central Province"), "Central");
        assert_eq!(core_name("මහනුවර දිස්ත්‍රික"), "මහනුවර");
        assert_eq!(core_name("මාතර දිස්ත්‍රික්ක"), "මාතර");
        assert_eq!(core_name("தென் மாகாணம்"), "தென்");
        assert_eq!(core_name("மாத்தறை மாவட்ட"), "மாத்தறை");
        assert_eq!(core_name("Weligama"), "Weligama");
        assert_eq!(core_name("District"), "District");
        assert!(is_pcode("lk21") && is_pcode("LK2151065") && !is_pcode("Kandy") && !is_pcode("LK"));
    }

    #[test]
    fn headlines_become_plain_segments() {
        let s = format!("a <b> & {MARK_OPEN}health{MARK_CLOSE} care\n{MARK_OPEN}x{MARK_CLOSE}");
        let seg = segments(&s);
        let flat: Vec<(&str, bool)> = seg.iter().map(|x| (x.t.as_str(), x.hit)).collect();
        assert_eq!(
            flat,
            [
                ("a <b> & ", false),
                ("health", true),
                (" care ", false),
                ("x", true)
            ]
        );
    }

    #[test]
    fn untitled_means_only_a_number() {
        assert!(
            untitled(None, None)
                && untitled(Some("2517/41"), Some("2517/41"))
                && untitled(Some("2517"), None)
        );
        assert!(!untitled(Some("Land Acquisition"), None));
        assert_eq!(script_of(Some("මැතිවරණ")), "sinh");
        assert_eq!(script_of(Some("தேர்தல்")), "taml");
        assert_eq!(script_of(Some("health")), "latn");
    }

    #[test]
    fn the_sql_never_reaches_body_text_of_a_title_only_gazette() {
        // every body-text source in the statement is gated on body_searchable
        let s = p(|x| {
            x.q = Some("health".into());
            x.place = Some("Kandy".into());
        })
        .expect("valid");
        let sql = build_sql(&s, true, true);
        assert_eq!(sql.matches("docs.search s").count(), 1);
        assert!(
            sql.contains("d.body_searchable AND d.doc_id IN (SELECT s.doc_id FROM docs.search s")
        );
        assert!(
            sql.contains("d.body_searchable AND d.doc_id IN (SELECT f.doc_id FROM docs.files f")
        );
        assert!(sql.contains("ON d.body_searchable") && sql.contains("ON p.body_searchable"));
    }
}

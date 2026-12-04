//! The parser of the place-bound offices (13 §2.5): the words of a
//! Presidential Secretariat gazette to **rows**, one per name and province,
//! for the two offices of a province the President fills by gazette:
//!
//! - the **Governor** (Article 154B of the Constitution): appointed, resigned
//!   (154B(3)) or removed (154B(2));
//! - the **Chief Secretary** (section 31 of the Provincial Councils Act,
//!   No. 42 of 1987): appointed.
//!
//! Pure: no database, no registry. A gazette holds one or more notices, each
//! opening with "It is hereby notified" and closing at "By order of". The
//! names, the provinces and the dates of a notice are read as ordered lists
//! and paired by position: a printed table pairs them row by row, and one the
//! text layer read a column at a time still keeps the order. A notice whose
//! lists do not have the same length pairs nothing and says so; nothing is
//! guessed. District and divisional secretaries are not appointed by gazette,
//! so there is nothing to read for them.

use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use serde::Serialize;

use super::appoint::{clean_name, lines};

/// What a notice does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Appoint,
    Resign,
    Remove,
}

impl Act {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Appoint => "appoint",
            Self::Resign => "resign",
            Self::Remove => "remove",
        }
    }
}

/// The office of a province a notice is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Office {
    Governor,
    ChiefSecretary,
}

impl Office {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Governor => "governor",
            Self::ChiefSecretary => "chief_secretary",
        }
    }
}

/// One name and the province it holds the office of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    /// As printed, honorifics dropped.
    pub name: String,
    /// The province as printed, without "Province": `North Western`.
    pub place: String,
    pub effective: NaiveDate,
    /// False: the notice prints no date for the row and the gazette's own date is used.
    pub effective_printed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub act: Act,
    pub office: Office,
    /// `sentence` | `rows` | `columns` | `unpaired`
    pub layout: &'static str,
    pub page: i32,
    /// The start of the notice, for the evidence stamp.
    pub quote: String,
    /// Empty when the notice did not pair.
    pub rows: Vec<Row>,
    /// Why a person has to look: the lists did not pair, a fixed period.
    pub warnings: Vec<String>,
}

static NOTIFIED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:it\s+is\s+)?hereby\s+notifi\s?ed").expect("notified regex")
});
static BY_ORDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bby\s+order\s+of\b").expect("by order regex"));

/// Where a name starts: an honorific or a rank.
static NAME_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:\bHon\.|\bMrs\.|\bMr\.|\bMs\.|\bDr\.|\bProf\.|\bRear Admiral\b|\bVice Admiral\b|\bAdmiral of the Fleet\b|\bMajor General\b|\bLieutenant General\b|\bAir Chief Marshal\b|\bField Marshal\b)",
    )
    .expect("name start regex")
});

/// What ends a name.
static NAME_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:,?\s+as\b|,?\s+Hon\.|\bEsq(?:uire)?\b|\bChief\s+Secretar|\bGovernor|\bhas\s+resigned|\bProvince\b|\bName\b|\bSerial\b|\bPost\b|\bPortfolio\b|\bDesignation\b|\s[-–—]\s|\d|\bNorth[\s-]*Western\b|\bNorth[\s-]*Central\b|\bWestern\b|\bCentral\b|\bSouthern\b|\bNorthern\b|\bEastern\b|\bUva\b|\bSabaragamuwa\b)",
    )
    .expect("name end regex")
});

static PROVINCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(North[\s-]*Western|North[\s-]*Central|Western|Central|Southern|Northern|Eastern|Uva|Sabaragamuwa)\b",
    )
    .expect("province regex")
});

const MONTH: &str =
    "January|February|March|April|May|June|July|August|September|October|November|December";

static DATE_NUM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(\d{1,2})\s?[./]\s?(\d{1,2})\s?[./]\s?(\d{4})\b").expect("date regex")
});
static DATE_MDY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b({MONTH})\s*,?\s*(\d{{1,2}})\s*(?:st|nd|rd|th)?\s*[,.]?\s*(\d{{4}})\b"
    ))
    .expect("date regex")
});
static DATE_DMY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)\b(\d{{1,2}})\s*(?:st|nd|rd|th)?\s*(?:of\s+)?({MONTH})\s*[,.]?\s*(\d{{4}})\b"
    ))
    .expect("date regex")
});

fn month_no(s: &str) -> Option<u32> {
    let s = s.to_lowercase();
    MONTH
        .split('|')
        .position(|m| m.to_lowercase() == s)
        .and_then(|p| u32::try_from(p + 1).ok())
}

/// Every date of a string with where it starts, in order.
fn dates_in(s: &str) -> Vec<(usize, NaiveDate)> {
    let mut out: Vec<(usize, usize, NaiveDate)> = Vec::new();
    let num = |x: &str| x.parse::<u32>().ok();
    for c in DATE_NUM.captures_iter(s) {
        let m = c.get(0).expect("match");
        if let (Some(d), Some(mo), Ok(y)) = (num(&c[1]), num(&c[2]), c[3].parse::<i32>())
            && let Some(date) = NaiveDate::from_ymd_opt(y, mo, d)
        {
            out.push((m.start(), m.end(), date));
        }
    }
    for c in DATE_MDY.captures_iter(s) {
        let m = c.get(0).expect("match");
        if let (Some(mo), Some(d), Ok(y)) = (month_no(&c[1]), num(&c[2]), c[3].parse::<i32>())
            && let Some(date) = NaiveDate::from_ymd_opt(y, mo, d)
        {
            out.push((m.start(), m.end(), date));
        }
    }
    for c in DATE_DMY.captures_iter(s) {
        let m = c.get(0).expect("match");
        if let (Some(d), Some(mo), Ok(y)) = (num(&c[1]), month_no(&c[2]), c[3].parse::<i32>())
            && let Some(date) = NaiveDate::from_ymd_opt(y, mo, d)
        {
            out.push((m.start(), m.end(), date));
        }
    }
    out.sort_by_key(|d| d.0);
    // "04 May 02, 2024" can match two shapes: keep the first of an overlap
    let mut kept: Vec<(usize, usize, NaiveDate)> = Vec::new();
    for d in out {
        if kept.last().is_none_or(|k| d.0 >= k.1) {
            kept.push(d);
        }
    }
    kept.into_iter().map(|d| (d.0, d.2)).collect()
}

/// The province as stored: one space between the words.
fn clean_place(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A printed name: small capitals the text layer split (`J ayalath`,
/// `M ATHEW`) joined, capitals in title case, honorifics and "(Rtd.)" dropped.
fn tidy_name(s: &str) -> String {
    static SPLIT_CAPS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b([A-Z]) ([A-Z]{2,}|[a-z]{3,})\b").expect("caps regex"));
    static RETIRED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\(\s*(?:rtd|retd|retired)\s*\.?\s*\)").expect("retired regex")
    });
    static HON: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:\s*Hon\.\s*)+").expect("hon regex"));
    static GLUED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-z]{4,})([A-Z][a-z]{3,})").expect("glued regex"));
    let s = SPLIT_CAPS.replace_all(s, "$1$2");
    // two names printed with no space between them: `NagalingamVethanayahan`
    let s = GLUED.replace_all(&s, "$1 $2");
    let s = RETIRED.replace_all(&s, " ");
    let s = HON.replace(&s, "");
    let words: Vec<String> = clean_name(&s)
        .split_whitespace()
        .map(|w| {
            let letters = w.chars().filter(|c| c.is_alphabetic()).count();
            if letters >= 3 && w.chars().all(|c| !c.is_lowercase()) {
                let mut cs = w.chars();
                cs.next()
                    .map_or_else(String::new, |f| f.to_string() + &cs.as_str().to_lowercase())
            } else {
                w.to_owned()
            }
        })
        .collect();
    words
        .join(" ")
        .trim_matches(|c: char| c == ',' || c == ' ' || c == '-')
        .to_owned()
}

fn head(s: &str, n: usize) -> String {
    let mut end = s.len().min(n);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].trim().to_owned()
}

/// Where the names of a notice start and end.
fn names_in(body: &str) -> Vec<(usize, String)> {
    // honorifics printed together ("Hon. Dr.", "Hon. (Ms.)") are one start
    let mut starts: Vec<(usize, usize)> = Vec::new();
    for m in NAME_START.find_iter(body) {
        if let Some(last) = starts.last_mut()
            && body[last.1..m.start()]
                .chars()
                .all(|c| !c.is_alphanumeric())
        {
            last.1 = m.end();
            continue;
        }
        starts.push((m.start(), m.end()));
    }
    // "Hon. President", "Hon. Provincial Governors", "Hon. Governor" are not names
    starts.retain(|(_, e)| {
        let rest = body[*e..].trim_start();
        !["President", "Provincial", "Governor", "Prime", "Chief"]
            .iter()
            .any(|w| rest.starts_with(w))
    });
    let mut out = Vec::new();
    for (i, (s, e)) in starts.iter().enumerate() {
        let limit = starts.get(i + 1).map_or(body.len(), |n| n.0);
        let tail = &body[*e..limit];
        let end = NAME_END.find(tail).map_or(tail.len(), |m| m.start());
        let name = tidy_name(&body[*s..*e + end]);
        if name.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
            out.push((*s, name));
        }
    }
    out
}

fn parse_notice(body: &str, page: i32, issued_on: NaiveDate) -> Option<Notice> {
    let lower = body.to_lowercase();
    let office = if lower.contains("chief secretar") {
        Office::ChiefSecretary
    } else if lower.contains("governor")
        && !lower.contains("central bank")
        && (lower.contains("154")
            || lower.contains("provincial governor")
            || lower.contains("province"))
    {
        Office::Governor
    } else {
        return None;
    };
    let act = if lower.contains("resign") {
        Act::Resign
    } else if lower.contains("removed") {
        Act::Remove
    } else if lower.contains("appoint") {
        Act::Appoint
    } else {
        return None;
    };
    // a Chief Secretary is only appointed by gazette
    if office == Office::ChiefSecretary && act != Act::Appoint {
        return None;
    }
    let names = names_in(body);
    let first = names.first()?.0;
    // the provinces after the first name; the same province twice with no
    // name between ("Governor of the Uva Province has resigned from the
    // office of the Governor of the Uva Province") is one
    let mut places: Vec<(usize, String)> = Vec::new();
    for m in PROVINCE.find_iter(&body[first..]) {
        let pos = first + m.start();
        let place = clean_place(m.as_str());
        if let Some((last_pos, last)) = places.last()
            && *last == place
            && !names.iter().any(|(n, _)| *n > *last_pos && *n < pos)
        {
            continue;
        }
        places.push((pos, place));
    }
    let all_dates = dates_in(body);
    let row_dates: Vec<NaiveDate> = all_dates
        .iter()
        .filter(|d| d.0 >= first)
        .map(|d| d.1)
        .collect();
    let intro_date = all_dates.iter().find(|d| d.0 < first).map(|d| d.1);

    let mut warnings = Vec::new();
    if lower.contains("for the period") {
        warnings.push("the appointment is for a fixed period".to_owned());
    }
    let quote = head(body, 300);
    if names.len() != places.len() {
        warnings.push(format!(
            "{} names and {} provinces: not paired",
            names.len(),
            places.len()
        ));
        return Some(Notice {
            act,
            office,
            layout: "unpaired",
            page,
            quote,
            rows: Vec::new(),
            warnings,
        });
    }
    let n = names.len();
    // a date per row, one date for the notice, or the gazette's own date
    let date_of = |i: usize| -> Option<(NaiveDate, bool)> {
        if row_dates.len() == n {
            Some((row_dates[i], true))
        } else if row_dates.is_empty() {
            Some(intro_date.map_or((issued_on, false), |d| (d, true)))
        } else if row_dates.len() == 1 && intro_date.is_none() {
            Some((row_dates[0], true))
        } else {
            None
        }
    };
    if date_of(0).is_none() {
        warnings.push(format!(
            "{n} names and {} dates: not paired",
            row_dates.len()
        ));
        return Some(Notice {
            act,
            office,
            layout: "unpaired",
            page,
            quote,
            rows: Vec::new(),
            warnings,
        });
    }
    let layout = if n == 1 {
        "sentence"
    } else if names.iter().all(|(p, _)| *p < places[0].0) {
        "columns"
    } else {
        "rows"
    };
    let rows = names
        .iter()
        .zip(&places)
        .enumerate()
        .filter_map(|(i, ((_, name), (_, place)))| {
            let (effective, effective_printed) = date_of(i)?;
            Some(Row {
                name: name.clone(),
                place: place.clone(),
                effective,
                effective_printed,
            })
        })
        .collect();
    Some(Notice {
        act,
        office,
        layout,
        page,
        quote,
        rows,
        warnings,
    })
}

/// The notices of a gazette about a Governor or a Chief Secretary.
#[must_use]
pub fn parse(text: &str, issued_on: NaiveDate) -> Vec<Notice> {
    // page furniture dropped, one line per content line, with its page
    let mut flat = String::new();
    let mut pages: Vec<(usize, i32)> = Vec::new();
    for (p, l) in lines(text) {
        if pages.last().is_none_or(|(_, q)| *q != p) {
            pages.push((flat.len(), p));
        }
        flat.push_str(&l);
        flat.push('\n');
    }
    let starts: Vec<usize> = NOTIFIED.find_iter(&flat).map(|m| m.start()).collect();
    let mut out = Vec::new();
    for (i, s) in starts.iter().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(flat.len());
        let seg = &flat[*s..next];
        let end = BY_ORDER.find(seg).map_or(seg.len(), |m| m.start());
        let body = seg[..end].split_whitespace().collect::<Vec<_>>().join(" ");
        let page = pages
            .iter()
            .rev()
            .find(|(o, _)| o <= s)
            .map_or(1, |(_, p)| *p);
        if let Some(n) = parse_notice(&body, page, issued_on) {
            out.push(n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("date")
    }

    fn pairs(n: &Notice) -> Vec<(String, String, String)> {
        n.rows
            .iter()
            .map(|r| (r.name.clone(), r.place.clone(), r.effective.to_string()))
            .collect()
    }

    #[test]
    fn a_sentence_appoints_one_governor() {
        let t = "IT is hereby notified that His Excellency the President has been pleased, under Article 154B of the\nConstitution of the Democratic Socialist Republic of Sri Lanka, to appoint Mr. Tissa R. Balalla, as Governor of the North\nWestern Province, with effect from October 08, 2012.\nBy Order of His Excellency,\nSecretary to the President.\nOctober 24, 2012.";
        let n = parse(t, d("2012-10-24"));
        assert_eq!(n.len(), 1);
        assert_eq!(
            (n[0].act, n[0].office, n[0].layout),
            (Act::Appoint, Office::Governor, "sentence")
        );
        assert_eq!(
            pairs(&n[0]),
            vec![(
                "Tissa R. Balalla".to_owned(),
                "North Western".to_owned(),
                "2012-10-08".to_owned()
            )]
        );
        assert!(n[0].rows[0].effective_printed);
    }

    #[test]
    fn a_resignation_sentence_names_the_province_twice() {
        let t = "It is hereby notified that, in terms of Article 154B. (3) of the Constitution, Mr. A. J. M. Muzammil, Hon. Governor of the Uva Province has resigned from the office of the Governor of the Uva Province on September, 05, 2024.\nBy Order of the Honourable President,";
        let n = parse(t, d("2024-09-07"));
        assert_eq!(n[0].act, Act::Resign);
        assert_eq!(
            pairs(&n[0]),
            vec![(
                "A. J. M. Muzammil".to_owned(),
                "Uva".to_owned(),
                "2024-09-05".to_owned()
            )]
        );
    }

    #[test]
    fn a_numbered_list_shares_the_date_of_the_notice() {
        let t = "It is hereby notified that, the Hon. President has, by virtue of powers vested in him under the Article 154B (2) of the\nConstitution, removed the below mentioned Governors from their offices\nwith effect from May 15, 2023.\n01. Mrs. Anuradha Yahampath\nHon. Governor of the Eastern Province\n02. Admiral of the Fleet Wasantha Kumar Jayadewa Karannagoda\nHon. Governor of the North Western Province\n03. Mr. Jeevan Thiagarajah\nHon. Governor of the Northern Province\nBy Order of the Honourable President,";
        let n = parse(t, d("2023-05-18"));
        assert_eq!((n[0].act, n[0].layout), (Act::Remove, "rows"));
        assert_eq!(
            pairs(&n[0]),
            vec![
                (
                    "Anuradha Yahampath".to_owned(),
                    "Eastern".to_owned(),
                    "2023-05-15".to_owned()
                ),
                (
                    "Admiral of the Fleet Wasantha Kumar Jayadewa Karannagoda".to_owned(),
                    "North Western".to_owned(),
                    "2023-05-15".to_owned()
                ),
                (
                    "Jeevan Thiagarajah".to_owned(),
                    "Northern".to_owned(),
                    "2023-05-15".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_table_read_a_column_at_a_time_pairs_by_position() {
        let t = "IT is hereby notified that His Excellency the President has been pleased, under Article 154B of the Constitution, to appoint the following persons as Honourable Provincial Governors.\nSerial\nNo.\n01\n02\n03\nName\nMr. Sathendra Maithtri Gunaratne, PC\nMr. Tennakoon Mudiyanselage Rajith Keerthi Tennakoon\nMr. Hemal Gunasekera\nProvince Date of\nappointment\nUva\nCentral\nSouthern\n05.08.2019\n05.08.2019\n06.08.2019\nBy Order of His Excellency,";
        let n = parse(t, d("2019-08-27"));
        assert_eq!(n[0].layout, "columns");
        assert_eq!(
            pairs(&n[0]),
            vec![
                (
                    "Sathendra Maithtri Gunaratne, PC".to_owned(),
                    "Uva".to_owned(),
                    "2019-08-05".to_owned()
                ),
                (
                    "Tennakoon Mudiyanselage Rajith Keerthi Tennakoon".to_owned(),
                    "Central".to_owned(),
                    "2019-08-05".to_owned()
                ),
                (
                    "Hemal Gunasekera".to_owned(),
                    "Southern".to_owned(),
                    "2019-08-06".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn lists_of_different_length_pair_nothing() {
        let t = "IT is hereby notified that the under mentioned Hon. Provincial Governors have resigned their offices under Article 154B(3).\nSerial No. Name Province Resigned date\n01 Hon. Reginald Cooray Esquire\nHon. Marappullige Jayasinghe Esquire\nNorthern 29.12.2018\nNorth Central\n31.12.2018 31.12.2018\nBy Order of His Excellency,";
        let n = parse(t, d("2019-02-12"));
        assert_eq!(n[0].layout, "unpaired");
        assert!(n[0].rows.is_empty());
        assert!(n[0].warnings[0].contains("not paired"));
    }

    #[test]
    fn chief_secretaries_in_a_table_with_split_small_capitals() {
        let t = "IT is hereby notified that H is E xcellency the P resident has been pleased, under Section 31 of the Provincial Councils Act, No. 42 of 1987, to make the following appointments of Chief Secretaries with immediate effect.\nName Portfolio Appointment Date\n1.\tMr. J. P. S. J ayalath Chief Secretary Sabaragamuwa Province 17.11.2021\n2.\tMr. D. M. L. B andaranayaka Chief Secretary Eastern Province 30.11.2021\nBy Order of His Excellency,";
        let n = parse(t, d("2021-12-10"));
        assert_eq!(
            (n[0].act, n[0].office),
            (Act::Appoint, Office::ChiefSecretary)
        );
        assert_eq!(
            pairs(&n[0]),
            vec![
                (
                    "J. P. S. Jayalath".to_owned(),
                    "Sabaragamuwa".to_owned(),
                    "2021-11-17".to_owned()
                ),
                (
                    "D. M. L. Bandaranayaka".to_owned(),
                    "Eastern".to_owned(),
                    "2021-11-30".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn other_notices_are_not_read() {
        // a ministry secretary, and the Governor of the Central Bank
        let t = "IT is hereby notified that His Excellency the President has been pleased, under Article 52(1), to appoint Mr. Jagath Wijeweera, as Secretary to the Ministry of Law and Order and Southern Development, from November 19, 2015.\nBy Order of His Excellency,\nIT is hereby notified that the President has appointed Dr. A. B. Perera as Governor of the Central Bank of Sri Lanka.\nBy Order of His Excellency,";
        assert!(parse(t, d("2015-11-20")).is_empty());
    }

    #[test]
    fn a_fixed_period_is_marked_for_review() {
        let t = "It is hereby notified that the Honourable President, in terms of Section 31 of the Provincial Councils Act, No. 42 of 1987, has appointed Mr. L. J. M. G. Chandrasiri Bandara, as the Chief Secretary of the North Central Province, for the period of October 26 to December 31, 2023.\nBy Order";
        let n = parse(t, d("2023-10-27"));
        assert!(n[0].warnings.iter().any(|w| w.contains("fixed period")));
    }

    #[test]
    fn capitals_names_are_put_in_title_case() {
        assert_eq!(
            tidy_name("Hon. C ALUWADEVAGE N ANDA M ATHEW ,"),
            "Caluwadevage Nanda Mathew"
        );
        assert_eq!(
            tidy_name("Hon. (Ms.) Seetha Arambepola"),
            "Seetha Arambepola"
        );
        assert_eq!(
            tidy_name("Mr. NagalingamVethanayahan"),
            "Nagalingam Vethanayahan"
        );
        assert_eq!(tidy_name("Mr. Ronald McDonald"), "Ronald McDonald");
        assert_eq!(
            tidy_name("Rear Admiral (retired) Don Sarath Mohan Wijewickrama"),
            "Rear Admiral Don Sarath Mohan Wijewickrama"
        );
    }
}

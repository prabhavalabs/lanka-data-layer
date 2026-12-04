//! The body a gazette's title opens with (13 §2.5).
//!
//! The publisher titles a gazette `<body> - <what it does>`:
//! `Ministry of Lands - Vesting Order ...`, `Dept. of Elections - ...`,
//! `District Secretariat - Jaffna - ...`. The part before the first separator
//! is read as the issuing body, classified by its words, and given a key that
//! folds the spellings the titles use (`Dept.`, `&`, a missing `the`). Titles
//! that open with what the notice does and not with who issued it
//! (`Land Acquisition - Mirissa ...`) name no body. Pure: no database.
//! Bodies only, never people.

use std::sync::LazyLock;

use regex::Regex;

/// The kinds of `civic.gazette_issuers.body_kind`.
pub const KINDS: [&str; 9] = [
    "ministry",
    "department",
    "presidential_secretariat",
    "elections",
    "provincial",
    "district_secretariat",
    "divisional_secretariat",
    "local_authority",
    "other",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issuer {
    /// As printed, whitespace collapsed: `Ministry of Lands`.
    pub printed: String,
    /// Spelling variants folded: `ministry-of-lands`.
    pub key: String,
    /// One of [`KINDS`].
    pub kind: &'static str,
}

static SEPARATOR: LazyLock<Regex> = LazyLock::new(|| {
    // a dash with a space on at least one side, a long dash, or a colon
    Regex::new(r"\s+[-–—]+\s*|[-–—]+\s+|[–—]|\s*:\s+").expect("separator regex")
});

/// The words of a body's name, lower case, abbreviations written out.
fn words(printed: &str) -> Vec<String> {
    let s = printed.to_lowercase().replace('&', " and ");
    let mut out: Vec<String> = Vec::new();
    for w in s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        let w = match w {
            "dept" | "deparment" | "departmet" | "depatment" => "department",
            "min" => "ministry",
            "govt" => "government",
            "secretariate" | "secretarial" | "secretary" => "secretariat",
            "prersidential" | "president" | "presidents" => "presidential",
            "elections" => "election",
            "tittle" | "tile" => "title",
            "settleemnt" => "settlement",
            x => x,
        };
        if w == "the" {
            continue;
        }
        out.push(w.to_owned());
    }
    out
}

/// The body a title opens with, if it names one.
#[must_use]
pub fn issuer_of(title: &str) -> Option<Issuer> {
    // the mojibake of a long dash in some upstream titles
    let title = title.replace("â€“", " - ").replace("â€”", " - ");
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let m = SEPARATOR.find(&title)?;
    let printed = title[..m.start()]
        .trim_matches(|c: char| !c.is_alphanumeric() && c != ')' && c != '.')
        .to_owned();
    if printed.chars().count() > 90 || !printed.chars().next()?.is_alphabetic() {
        return None;
    }
    let w = words(&printed);
    if w.iter().filter(|x| x.len() >= 3).count() == 0 {
        return None;
    }
    let has = |x: &str| w.iter().any(|y| y == x);
    let starts = |x: &str| w.first().is_some_and(|y| y == x);
    // what the notice does, not who issued it
    if starts("land")
        && w.get(1)
            .is_some_and(|x| x.starts_with("ac") || x.starts_with("aq"))
    {
        return None;
    }
    if starts("acquisition") || starts("notice") || starts("order") || starts("amendment") {
        return None;
    }
    // the Land Title Settlement Department under its many spellings
    if starts("land") && w.iter().any(|x| x.starts_with("settl") || x == "title") {
        return Some(Issuer {
            printed,
            key: "land-title-settlement-department".to_owned(),
            kind: "department",
        });
    }
    let kind = if starts("presidential") && (has("secretariat") || has("office")) {
        return Some(Issuer {
            printed,
            key: "presidential-secretariat".to_owned(),
            kind: "presidential_secretariat",
        });
    } else if has("ministry") {
        "ministry"
    } else if has("election") {
        "elections"
    } else if has("district") && has("secretariat") {
        "district_secretariat"
    } else if has("divisional") && has("secretariat")
        || w.windows(2).any(|p| p[0] == "d" && p[1] == "s")
    {
        "divisional_secretariat"
    } else if has("province") || has("provincial") || has("governor") || has("governors") {
        "provincial"
    } else if (has("municipal") || has("urban")) && has("council")
        || has("pradeshiya") && has("sabha")
    {
        "local_authority"
    } else if has("department") {
        "department"
    } else {
        "other"
    };
    Some(Issuer {
        printed,
        key: w.join("-"),
        kind,
    })
}

/// The title of the minister a ministry's name stands for, to match against
/// the headings of a structure: `Ministry of Lands` → `Minister of Lands`.
#[must_use]
pub fn minister_title(printed: &str) -> Option<String> {
    static MINISTRY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:the\s+)?(?:min\.|ministry)\s+(?:of|for)\s+(.+)$")
            .expect("ministry regex")
    });
    MINISTRY
        .captures(printed)
        .map(|c| format!("Minister of {}", c[1].trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(t: &str) -> Option<(String, String, &'static str)> {
        issuer_of(t).map(|i| (i.printed, i.key, i.kind))
    }

    #[test]
    fn the_body_before_the_first_separator() {
        assert_eq!(
            of("Ministry of Lands - Vesting Order under the State Lands Ordinance"),
            Some((
                "Ministry of Lands".into(),
                "ministry-of-lands".into(),
                "ministry"
            ))
        );
        assert_eq!(
            of("Ministry of Labour & Trade Union Relations – Wages Board"),
            Some((
                "Ministry of Labour & Trade Union Relations".into(),
                "ministry-of-labour-and-trade-union-relations".into(),
                "ministry"
            ))
        );
        assert_eq!(
            of("Dept. of Elections - Local Authorities Election Ordinance"),
            Some((
                "Dept. of Elections".into(),
                "department-of-election".into(),
                "elections"
            ))
        );
        assert_eq!(
            of("District Secretariat-Gampaha : Annual Feast"),
            Some((
                "District Secretariat-Gampaha".into(),
                "district-secretariat-gampaha".into(),
                "district_secretariat"
            ))
        );
        assert_eq!(
            of("District Secretariat - Jaffna - The Pilgrimages Regulation"),
            Some((
                "District Secretariat".into(),
                "district-secretariat".into(),
                "district_secretariat"
            ))
        );
    }

    #[test]
    fn spellings_of_one_body_share_a_key() {
        for t in [
            "Land Title Settlement Department - Notice under section 12",
            "Land Title Settlement Dept. - Notice",
            "Land Tittle Settlement Deparment - Notice",
            "Land Settlement Dept. - Notice",
            "Land Title Settlmenet Dept - Notice",
        ] {
            assert_eq!(
                of(t).map(|x| x.1).as_deref(),
                Some("land-title-settlement-department"),
                "{t}"
            );
        }
        for t in [
            "Presidential Secretariat - Appointments",
            "Presidential Secretariate - Resigned",
            "President Secretariat - Appoint the Persons",
            "Prersidential Secretariat - Appointments",
        ] {
            assert_eq!(of(t).map(|x| x.2), Some("presidential_secretariat"), "{t}");
        }
    }

    #[test]
    fn a_title_that_opens_with_the_notice_names_no_body() {
        assert_eq!(
            of("Land Acquisition - Mirissa South, Weligama D/S Division, Matara District"),
            None
        );
        assert_eq!(of("Land Aquisition - Kandy District"), None);
        assert_eq!(of("A title with no separator at all"), None);
        assert_eq!(of("/ - nothing"), None);
    }

    #[test]
    fn the_other_kinds() {
        assert_eq!(
            of("Western Province - Statute").map(|x| x.2),
            Some("provincial")
        );
        assert_eq!(
            of("Uva Provincial Council - Appointments").map(|x| x.2),
            Some("provincial")
        );
        assert_eq!(
            of("Colombo Municipal Council - Budget 2022").map(|x| x.2),
            Some("local_authority")
        );
        assert_eq!(
            of("Divisional Secretariat of Mahiyanganaya - Esala Festival").map(|x| x.2),
            Some("divisional_secretariat")
        );
        assert_eq!(
            of("Department of Forest Conservation - Declaration").map(|x| x.2),
            Some("department")
        );
        assert_eq!(
            of("Kamburupitiya D/S - Annual Esala Festival").map(|x| x.2),
            Some("divisional_secretariat")
        );
        assert_eq!(
            of("Sri Lanka Customs - Seizure").map(|x| x.2),
            Some("other")
        );
    }

    #[test]
    fn a_ministry_is_matched_as_its_minister() {
        assert_eq!(
            minister_title("Ministry of Lands").as_deref(),
            Some("Minister of Lands")
        );
        assert_eq!(minister_title("Department of Lands"), None);
    }
}

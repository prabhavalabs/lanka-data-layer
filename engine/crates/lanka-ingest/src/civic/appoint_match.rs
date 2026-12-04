//! Matching what an appointment gazette prints to keys (13 §2.4): a printed
//! name to a `person_key`, a printed title to an `office_key`. Pure.
//!
//! **Names.** A name matches a person in two steps. An exact match (honorifics
//! and punctuation ignored) on a name or alias of the registry settles it.
//! Otherwise the name is compared with every name and alias by a *skeleton*
//! (the consonants, so Wickremesinghe and Wickramasinghe are one word) and by
//! its given names, where an initial stands for any name that begins with it.
//! A candidate needs the surname skeleton **and** at least one given name
//! that is a full name on both sides, or two initials that agree. The surname
//! alone never matches. More than one candidate, or only a weak one (one
//! initial), is `Ambiguous`: it goes to review, never to a guess.
//!
//! **Offices.** A printed title matches a heading of the structure in force by
//! its normalised words: the same words are exact, a word overlap of at least
//! 0.8 is fuzzy, and the alias file maps the rest.

use std::collections::{BTreeMap, BTreeSet};

/// Honorifics and marks dropped from a name before it is compared.
const NOISE: [&str; 21] = [
    "hon",
    "dr",
    "mr",
    "mrs",
    "ms",
    "prof",
    "professor",
    "his",
    "excellency",
    "mp",
    "m",
    "p",
    "esq",
    "esquire",
    "pc",
    "retd",
    "rtd",
    "admiral",
    "general",
    "field",
    "marshal",
];

/// The tokens of a name: lower case, alphanumeric, honorifics dropped. The
/// letters "m" and "p" are dropped only as the closing "M.P.".
#[must_use]
pub fn name_tokens(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    let mut toks: Vec<String> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    // a closing "M.P."
    while toks.len() > 2 && toks[toks.len() - 2] == "m" && toks[toks.len() - 1] == "p" {
        toks.truncate(toks.len() - 2);
    }
    toks.retain(|t| !NOISE.contains(&t.as_str()) || (t.len() == 1 && (t == "m" || t == "p")));
    toks
}

/// A name as stored for exact comparison.
#[must_use]
pub fn exact_key(s: &str) -> String {
    name_tokens(s).join(" ")
}

/// The consonant skeleton of a word.
#[must_use]
pub fn skeleton(w: &str) -> String {
    let mut out = String::new();
    for c in w.chars() {
        let c = match c {
            'w' => 'v',
            'c' | 'q' => 'k',
            'z' => 's',
            'y' => 'i',
            x => x,
        };
        if matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'h') || !c.is_alphabetic() {
            continue;
        }
        if out.ends_with(c) {
            continue;
        }
        out.push(c);
    }
    out
}

fn is_initial(t: &str) -> bool {
    t.chars().count() == 1
}

/// How well two names agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    /// One initial, nothing more.
    Weak,
    /// A full given name, or two initials, and the surname.
    Strong,
}

/// Compares two names; `None` when they cannot be the same person.
#[must_use]
pub fn compare(a: &[String], b: &[String]) -> Option<Strength> {
    if a.len() < 2 || b.len() < 2 {
        return None;
    }
    let (sa, sb) = (a.last()?, b.last()?);
    if is_initial(sa) || is_initial(sb) || skeleton(sa) != skeleton(sb) {
        return None;
    }
    let (ga, gb) = (&a[..a.len() - 1], &b[..b.len() - 1]);
    let (short, long) = if ga.len() <= gb.len() {
        (ga, gb)
    } else {
        (gb, ga)
    };
    let mut used = vec![false; long.len()];
    let (mut full, mut initials) = (0, 0);
    // full names first, then initials
    let mut matched = vec![false; short.len()];
    for (i, s) in short.iter().enumerate() {
        if is_initial(s) {
            continue;
        }
        if let Some(j) = long
            .iter()
            .enumerate()
            .position(|(j, l)| !used[j] && !is_initial(l) && skeleton(l) == skeleton(s))
        {
            used[j] = true;
            matched[i] = true;
            full += 1;
        }
    }
    for (i, s) in short.iter().enumerate() {
        if matched[i] {
            continue;
        }
        let init = s.chars().next()?;
        let found = long
            .iter()
            .enumerate()
            .position(|(j, l)| !used[j] && l.starts_with(init) && (is_initial(s) || is_initial(l)));
        match found {
            Some(j) => {
                used[j] = true;
                matched[i] = true;
                initials += 1;
            }
            None => return None,
        }
    }
    if full >= 1 || initials >= 2 {
        Some(Strength::Strong)
    } else {
        Some(Strength::Weak)
    }
}

/// What a printed name matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonMatch {
    /// The registry has exactly one person it can be.
    One {
        key: String,
        exact: bool,
    },
    /// More than one person, or only a weak match: review.
    Ambiguous(Vec<String>),
    None,
}

/// The names of the registry, ready to compare.
#[derive(Debug, Default, Clone)]
pub struct PersonIndex {
    /// exact key -> person keys that print it (more than one = a clash)
    exact: BTreeMap<String, BTreeSet<String>>,
    names: Vec<(String, Vec<String>)>,
}

impl PersonIndex {
    /// `entries`: `(person_key, [name and aliases])`.
    #[must_use]
    pub fn new(entries: &[(String, Vec<String>)]) -> Self {
        let mut idx = Self::default();
        for (key, names) in entries {
            for n in names {
                idx.exact
                    .entry(exact_key(n))
                    .or_default()
                    .insert(key.clone());
                idx.names.push((key.clone(), name_tokens(n)));
            }
        }
        idx
    }

    #[must_use]
    pub fn lookup(&self, printed: &str) -> PersonMatch {
        let ek = exact_key(printed);
        if let Some(keys) = self.exact.get(&ek) {
            return match keys.len() {
                1 => PersonMatch::One {
                    key: keys.iter().next().cloned().unwrap_or_default(),
                    exact: true,
                },
                _ => PersonMatch::Ambiguous(keys.iter().cloned().collect()),
            };
        }
        let toks = name_tokens(printed);
        let mut best: BTreeMap<&str, Strength> = BTreeMap::new();
        for (key, t) in &self.names {
            if let Some(s) = compare(&toks, t) {
                let e = best.entry(key.as_str()).or_insert(s);
                if s > *e {
                    *e = s;
                }
            }
        }
        match best.len() {
            0 => PersonMatch::None,
            1 => {
                let (k, s) = best.into_iter().next().expect("one");
                if s == Strength::Strong {
                    PersonMatch::One {
                        key: k.to_owned(),
                        exact: false,
                    }
                } else {
                    PersonMatch::Ambiguous(vec![k.to_owned()])
                }
            }
            _ => PersonMatch::Ambiguous(best.keys().map(|k| (*k).to_owned()).collect()),
        }
    }
}

// ───────────────────────────── offices ──────────────────────────────────────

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

/// The words of a title that carry its meaning.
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

/// A slug of the words of a title, for the keys of offices with no heading.
#[must_use]
pub fn title_slug(title: &str) -> String {
    let t = title.to_lowercase().replace('&', " and ");
    let mut s = String::new();
    for w in t
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !s.is_empty() {
            s.push('-');
        }
        s.push_str(w);
    }
    s
}

/// The title of an office without its rank: `State Minister of Health` is
/// `Health`.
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

/// How a title matched a heading.
#[derive(Debug, Clone, PartialEq)]
pub enum OfficeMatch {
    Exact(String),
    Fuzzy(String, f64),
    Alias(String),
    None,
}

impl OfficeMatch {
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Exact(k) | Self::Fuzzy(k, _) | Self::Alias(k) => Some(k),
            Self::None => None,
        }
    }
}

/// The headings of one structure.
#[derive(Debug, Clone, Default)]
pub struct HeadingIndex {
    /// `(portfolio_key, words)`
    headings: Vec<(String, BTreeSet<String>)>,
}

impl HeadingIndex {
    /// `headings`: `(portfolio_key, printed title)`.
    #[must_use]
    pub fn new(headings: &[(String, String)]) -> Self {
        Self {
            headings: headings
                .iter()
                .map(|(k, t)| (k.clone(), title_words(t)))
                .collect(),
        }
    }

    #[must_use]
    pub fn keys(&self) -> BTreeSet<&str> {
        self.headings.iter().map(|(k, _)| k.as_str()).collect()
    }

    /// Exact by words, then the best overlap of at least 0.8 when it is
    /// unique; `aliases` maps normalised words to a portfolio key.
    #[must_use]
    pub fn lookup(&self, printed: &str, aliases: &BTreeMap<String, String>) -> OfficeMatch {
        let w = title_words(printed);
        if w.is_empty() {
            return OfficeMatch::None;
        }
        let exact: Vec<&str> = self
            .headings
            .iter()
            .filter(|(_, h)| *h == w)
            .map(|(k, _)| k.as_str())
            .collect();
        if exact.len() == 1 {
            return OfficeMatch::Exact(exact[0].to_owned());
        }
        let akey = w.iter().cloned().collect::<Vec<_>>().join(" ");
        if let Some(k) = aliases.get(&akey)
            && self.headings.iter().any(|(h, _)| h == k)
        {
            return OfficeMatch::Alias(k.clone());
        }
        let mut scored: Vec<(&str, f64)> = self
            .headings
            .iter()
            .map(|(k, h)| {
                let inter = w.intersection(h).count() as f64;
                let uni = w.union(h).count() as f64;
                (k.as_str(), inter / uni)
            })
            .filter(|(_, s)| *s >= 0.8)
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        match scored.as_slice() {
            [(k, s)] => OfficeMatch::Fuzzy((*k).to_owned(), *s),
            [(k, s), (_, s2), ..] if s > s2 => OfficeMatch::Fuzzy((*k).to_owned(), *s),
            _ => OfficeMatch::None,
        }
    }
}

/// The key of an office that has no heading: `state-minister:health`.
#[must_use]
pub fn other_office_key(kind: &str, title: &str) -> String {
    format!("{kind}:{}", title_slug(&title_subject(title)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx() -> PersonIndex {
        PersonIndex::new(&[
            (
                "ranil-wickremesinghe".to_owned(),
                vec![
                    "Ranil Wickremesinghe".to_owned(),
                    "R. Wickremasinghe".to_owned(),
                ],
            ),
            (
                "mahinda-rajapaksa".to_owned(),
                vec!["Mahinda Rajapaksa".to_owned(), "M. Rajapaksa".to_owned()],
            ),
            (
                "namal-rajapaksa".to_owned(),
                vec!["Namal Rajapaksa".to_owned()],
            ),
            (
                "gotabaya-rajapaksa".to_owned(),
                vec!["Gotabaya Rajapaksa".to_owned(), "G. Rajapaksa".to_owned()],
            ),
            (
                "mk-gunawardena".to_owned(),
                vec!["Mallawaarachchige Karunasena Gunawardena".to_owned()],
            ),
        ])
    }

    #[test]
    fn spelling_variants_are_one_person() {
        let i = idx();
        for n in [
            "Hon. Ranil Wickramasinghe, MP",
            "Ranil Wickremasinghe",
            "Ranil Wickramesinghe",
        ] {
            assert_eq!(
                i.lookup(n),
                PersonMatch::One {
                    key: "ranil-wickremesinghe".to_owned(),
                    exact: false
                },
                "{n}"
            );
        }
        // one initial and the surname is only a weak match: review, not a guess
        assert!(matches!(
            i.lookup("R. Wickramasinghe"),
            PersonMatch::Ambiguous(ref c) if c == &["ranil-wickremesinghe".to_owned()]
        ));
    }

    #[test]
    fn the_rajapaksas_stay_apart() {
        let i = idx();
        assert!(matches!(
            i.lookup("Mahinda Rajapaksa"),
            PersonMatch::One { ref key, .. } if key == "mahinda-rajapaksa"
        ));
        assert!(matches!(
            i.lookup("Namal Rajapaksa"),
            PersonMatch::One { ref key, .. } if key == "namal-rajapaksa"
        ));
        // a surname alone, or a stranger with the surname, matches nobody
        assert_eq!(i.lookup("Rajapaksa"), PersonMatch::None);
        assert_eq!(i.lookup("Chamal Rajapaksa"), PersonMatch::None);
        // an initial that two people share is not a match
        assert!(matches!(
            i.lookup("N. Rajapaksa"),
            PersonMatch::Ambiguous(_)
        ));
        assert!(matches!(i.lookup("M. Rajapaksa"), PersonMatch::One { .. }));
    }

    #[test]
    fn initials_agree_with_full_names() {
        let i = idx();
        assert!(matches!(
            i.lookup("M. K. Gunawardena"),
            PersonMatch::One { ref key, .. } if key == "mk-gunawardena"
        ));
        // one initial is weak: review
        assert!(matches!(
            i.lookup("M. Gunawardana"),
            PersonMatch::Ambiguous(_)
        ));
        assert!(matches!(i.lookup("S. Gunawardena"), PersonMatch::None));
    }

    #[test]
    fn titles_match_headings_by_words() {
        let h = HeadingIndex::new(&[
            ("finance".to_owned(), "Minister of Finance".to_owned()),
            (
                "buddhasasana-religious-and-cultural-affairs".to_owned(),
                "Minister of Buddhasasana, Religious and Cultural Affairs".to_owned(),
            ),
            (
                "trade-commerce".to_owned(),
                "Minister of Trade, Commerce, Food Security and Co-operative Development"
                    .to_owned(),
            ),
        ]);
        let none = BTreeMap::new();
        assert_eq!(
            h.lookup("Minister of Finance", &none),
            OfficeMatch::Exact("finance".to_owned())
        );
        assert!(matches!(
            h.lookup(
                "Minister of Buddha Sasana, Religious & Cultural Affairs",
                &none
            ),
            OfficeMatch::Exact(_)
        ));
        assert!(matches!(
            h.lookup(
                "Minister of Trade, Commerce, Food Security and Cooperative Development",
                &none
            ),
            OfficeMatch::Exact(_)
        ));
        assert_eq!(h.lookup("Minister of Fisheries", &none), OfficeMatch::None);
        let mut al = BTreeMap::new();
        al.insert("fishery".to_owned(), "finance".to_owned());
        assert_eq!(
            h.lookup("Minister of Fisheries", &al),
            OfficeMatch::Alias("finance".to_owned())
        );
    }

    #[test]
    fn other_offices_get_a_slug_key() {
        assert_eq!(
            other_office_key(
                "state-minister",
                "State Minister of Primary Industries & Co-operatives"
            ),
            "state-minister:primary-industries-and-co-operatives"
        );
    }
}

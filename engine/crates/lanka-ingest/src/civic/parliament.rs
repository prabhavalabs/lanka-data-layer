//! The member directory of parliament.lk, matched to our people (13 §2.3).
//!
//! `lanka civic portraits parliament-review` reads the current Parliament's
//! members from the public directory (name, office, party, district and the
//! member id that names the official photo), matches each to a person of
//! `persons.yaml` or an approved suggestion, and writes
//! `registry/civic/parliament-members.yaml` for a person to check. With
//! `--apply` it pins the confident matches in `portraits.yaml` (never over a
//! Commons file) and adds the members we hold no person for to
//! `person-suggestions.yaml` as `pending`.
//!
//! **Never a guess.** A member is matched confidently only when
//! - the directory's office line names an office the person holds today in
//!   our record (same rank, the same ministry words) and every word of the
//!   printed name is in the person's name (or starts a longer word of it, or
//!   stands for one of its initials: [`fits_loosely`]), or
//! - the printed name is exactly a name or alias of one person, and fits
//!   no other person's name, or
//! - it matches one person by surname and a full given name (not initials
//!   alone, and not a given name too common to tell people apart, such as
//!   Muhammad or Kumara), and that person holds no office today that the
//!   directory does not print.
//!
//! Everything else with a candidate goes to review. We hold no district or
//! party per person, so the directory's are printed for the reviewer, not
//! used to decide.
//!
//! **Politeness.** robots.txt is read first and a disallowed path is refused;
//! pages are fetched one at a time, a second apart, and cached for a day.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Serialize;

use super::appoint_match::{
    PersonIndex, PersonMatch, name_tokens, skeleton, title_subject, title_words,
};
use super::appoint_run::{PersonSet, SUGGESTIONS_FILE, Suggestion, Suggestions};
use super::persons::Registry;
use super::portraits::plain;

const HOST: &str = "https://www.parliament.lk";
const LISTING: &str = "/en/members-of-parliament/mp-listing";
const PHOTOS: &str = "/uploads/images/members/profile_images/";
const PER_PAGE: usize = 64;
/// The file this writes, under `registry/civic/`.
pub const REVIEW_FILE: &str = "parliament-members.yaml";

/// One member as the directory prints them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Member {
    pub member_id: u32,
    /// `Hon. (Prof.) A.H.M.H. Abayarathna, M.P.`
    pub printed: String,
    /// `A.H.M.H. Abayarathna`: titles and post-nominals dropped.
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub office: Option<String>,
    pub party: String,
    pub district: String,
}

static CARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?s)mp-profile/(\d+)['\x22]>.*?<b>(.*?)</b>\s*</p>\s*<p class=['\x22]fst-italic['\x22]>(.*?)</p>.*?Political Party\s*</b>\s*</p>\s*<p>(.*?)</p>.*?District\s*</b>\s*</p>\s*<p[^>]*>(.*?)</p>",
    )
    .expect("regex")
});
static PARENS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\([^)]*\)").expect("regex"));
/// Military and police ranks printed before a name.
static RANKS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:(?:major|lieutenant|lt\.?|brigadier|colonel|col\.?|rear|vice|air|field|general|admiral|marshal|commodore|captain|capt\.?)\s+)+",
    )
    .expect("regex")
});
static RANK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(prime minister|deputy minister of|state minister of|minister of)\b")
        .expect("regex")
});

/// The printed name without the honorific, bracketed titles and the
/// post-nominals after the first comma (`M.P.`, `Attorney at Law`).
#[must_use]
pub fn clean_name(printed: &str) -> String {
    let s = PARENS.replace_all(printed, " ");
    let s = s.trim();
    let s = s
        .strip_prefix("Hon.")
        .or_else(|| s.strip_prefix("Hon "))
        .unwrap_or(s);
    let s = s.split(',').next().unwrap_or_default().trim();
    let s = RANKS.replace(s, "");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every member card of one directory page (pure).
#[must_use]
pub fn parse_directory(html: &str) -> Vec<Member> {
    CARD.captures_iter(html)
        .filter_map(|c| {
            let printed = plain(&c[2]);
            let office = plain(&c[3]);
            Some(Member {
                member_id: c[1].parse().ok()?,
                name: clean_name(&printed),
                printed,
                office: Some(office).filter(|o| !o.is_empty()),
                party: plain(&c[4]),
                district: plain(&c[5]),
            })
        })
        .collect()
}

/// The rank of an office line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    Prime,
    Cabinet,
    Deputy,
    State,
}

/// The ministerial offices an office line prints: `Minister of Labour and
/// Deputy Minister of Finance and Planning` is a Cabinet office (Labour) and a
/// deputy one (Finance and Planning). Other offices (Speaker, Chief Government
/// Whip) stay in the words of the subject before them.
#[must_use]
pub fn split_offices(line: &str) -> Vec<(Rank, String)> {
    let hits: Vec<_> = RANK.find_iter(line).collect();
    let mut out = Vec::new();
    for (i, m) in hits.iter().enumerate() {
        let rank = match m.as_str().to_lowercase().as_str() {
            "prime minister" => Rank::Prime,
            "deputy minister of" => Rank::Deputy,
            "state minister of" => Rank::State,
            _ => Rank::Cabinet,
        };
        let end = hits.get(i + 1).map_or(line.len(), regex::Match::start);
        let mut subject = line[m.end()..end].trim();
        for tail in [" and", ","] {
            subject = subject.strip_suffix(tail).unwrap_or(subject).trim();
        }
        let subject = if rank == Rank::Prime {
            String::new()
        } else {
            subject.to_owned()
        };
        out.push((rank, subject));
    }
    out
}

fn words(subject: &str) -> BTreeSet<String> {
    title_words(subject)
        .into_iter()
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .collect()
}

/// Whether an office we hold (`kind`, the title as printed) is one the
/// directory's office line prints: the same rank and every word of our
/// ministry in theirs, or words that agree for at least 80 %.
#[must_use]
pub fn office_printed(kind: &str, title: &str, line: &str) -> bool {
    let rank = match kind {
        "head_of_government" => Rank::Prime,
        "cabinet_minister" | "non_cabinet_minister" => Rank::Cabinet,
        "deputy_minister" => Rank::Deputy,
        "state_minister" => Rank::State,
        _ => return false,
    };
    let ours = words(&title_subject(title));
    split_offices(line).into_iter().any(|(r, subject)| {
        if r != rank {
            return false;
        }
        if r == Rank::Prime {
            return true;
        }
        let theirs = words(&subject);
        if ours.is_empty() || theirs.is_empty() {
            return false;
        }
        let common = ours.intersection(&theirs).count();
        ours.is_subset(&theirs) || common * 5 >= ours.len().max(theirs.len()) * 4
    })
}

/// How well a printed name sits inside a person's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Every word and initial is in the person's name, initials only.
    Initials,
    /// Every word and initial is in the person's name, with a full word.
    Words,
}

/// Whether every word of `printed` is a word of `full` (by skeleton, so
/// Jayakody is Jayakodi) and every initial the first letter of another word.
/// Order does not matter: Tamil and Muslim names are printed in either order,
/// and the directory often leaves out the family name (`Anil Jayantha` is
/// `Anthonige Anil Jayantha Fernando`).
#[must_use]
pub fn fits(printed: &[String], full: &[String]) -> Option<Fit> {
    if printed.len() < 2 {
        return None;
    }
    let mut used = vec![false; full.len()];
    let mut words = 0;
    for p in printed.iter().filter(|p| p.chars().count() > 1) {
        let j = full
            .iter()
            .enumerate()
            .position(|(j, f)| !used[j] && f.chars().count() > 1 && skeleton(f) == skeleton(p))?;
        used[j] = true;
        words += 1;
    }
    for p in printed.iter().filter(|p| p.chars().count() == 1) {
        let c = p.chars().next()?;
        let j = full
            .iter()
            .enumerate()
            .position(|(j, f)| !used[j] && f.starts_with(c))?;
        used[j] = true;
    }
    Some(if words > 0 { Fit::Words } else { Fit::Initials })
}

/// Given names too common to tell two people apart on their own.
const COMMON_GIVEN: [&str; 22] = [
    "muhammad",
    "muhammadu",
    "mohamed",
    "mohammed",
    "mohomed",
    "mohamad",
    "mohammad",
    "mohomad",
    "mohideen",
    "abdul",
    "abdhul",
    "ahamed",
    "ahmed",
    "kumara",
    "kumar",
    "bandara",
    "sri",
    "lal",
    "sampath",
    "priyantha",
    "chaminda",
    "nishantha",
];

/// Whether a printed name has a given name (not the last word) that is a
/// full word and not one of [`COMMON_GIVEN`].
#[must_use]
pub fn distinctive_given(printed: &[String]) -> bool {
    printed.len() >= 2
        && printed[..printed.len() - 1]
            .iter()
            .any(|t| t.chars().count() > 1 && !COMMON_GIVEN.contains(&t.as_str()))
}

/// A looser [`fits`], used only when an office already ties the member to the
/// person: a printed word may also be the start of a longer word of the full
/// name (`Patabendi` of `Patabendige`, `Mahinda` of `Mahindawansha`, five
/// letters at least) or stand for one of its initials (`Hennayake` for the
/// `H.` of `H.M. Dinindu Saman Kumara`). At least one word must match whole.
#[must_use]
pub fn fits_loosely(printed: &[String], full: &[String]) -> bool {
    if fits(printed, full).is_some() {
        return true;
    }
    if printed.len() < 2 {
        return false;
    }
    let long = |t: &str| t.chars().count() > 1;
    let mut used = vec![false; full.len()];
    let mut whole = 0;
    let mut rest: Vec<&String> = Vec::new();
    for p in printed.iter().filter(|p| long(p)) {
        match full
            .iter()
            .enumerate()
            .position(|(j, f)| !used[j] && long(f) && skeleton(f) == skeleton(p))
        {
            Some(j) => {
                used[j] = true;
                whole += 1;
            }
            None => rest.push(p),
        }
    }
    for p in rest {
        let prefix = |a: &str, b: &str| a.chars().count() >= 5 && b.starts_with(a);
        let j = full
            .iter()
            .enumerate()
            .position(|(j, f)| !used[j] && long(f) && (prefix(p, f) || prefix(f, p)))
            .or_else(|| {
                let c = p.chars().next()?;
                full.iter()
                    .enumerate()
                    .position(|(j, f)| !used[j] && !long(f) && f.starts_with(c))
            });
        match j {
            Some(j) => used[j] = true,
            None => return false,
        }
    }
    for p in printed.iter().filter(|p| !long(p)) {
        let Some(c) = p.chars().next() else {
            return false;
        };
        match full
            .iter()
            .enumerate()
            .position(|(j, f)| !used[j] && f.starts_with(c))
        {
            Some(j) => used[j] = true,
            None => return false,
        }
    }
    whole > 0
}

/// An office a person holds today in our record.
#[derive(Debug, Clone)]
pub struct HeldOffice {
    pub person_key: String,
    pub kind: String,
    pub title: String,
}

/// What a member came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Matched {
        person_key: String,
        basis: String,
    },
    Review {
        candidates: Vec<String>,
        why: String,
    },
    NoPerson,
}

/// Matches every member (pure). `people` are `(person_key, [name, aliases…])`.
#[must_use]
pub fn match_members(
    members: &[Member],
    people: &[(String, Vec<String>)],
    held: &[HeldOffice],
) -> Vec<Outcome> {
    let index = PersonIndex::new(people);
    let tokens: Vec<(&str, Vec<Vec<String>>)> = people
        .iter()
        .map(|(k, ns)| (k.as_str(), ns.iter().map(|n| name_tokens(n)).collect()))
        .collect();
    let best_fit = |printed: &[String], key: &str| -> Option<Fit> {
        tokens
            .iter()
            .filter(|(k, _)| *k == key)
            .flat_map(|(_, ns)| ns.iter().filter_map(|n| fits(printed, n)))
            .max()
    };
    let mut out: Vec<Outcome> = members
        .iter()
        .map(|m| {
            let printed = name_tokens(&m.name);
            let line = m.office.as_deref().unwrap_or_default();
            // 1. an office we hold that the directory prints, and the name fits
            let loose = |key: &str| {
                tokens
                    .iter()
                    .filter(|(k, _)| *k == key)
                    .any(|(_, ns)| ns.iter().any(|n| fits_loosely(&printed, n)))
            };
            let by_office: BTreeSet<&str> = held
                .iter()
                .filter(|h| office_printed(&h.kind, &h.title, line))
                .filter(|h| loose(&h.person_key))
                .map(|h| h.person_key.as_str())
                .collect();
            if by_office.len() == 1 {
                let key = by_office.iter().next().copied().unwrap_or_default();
                return Outcome::Matched {
                    person_key: key.to_owned(),
                    basis: "office".to_owned(),
                };
            }
            if by_office.len() > 1 {
                return Outcome::Review {
                    candidates: by_office.iter().map(|k| (*k).to_owned()).collect(),
                    why: "the office and the name fit more than one person".to_owned(),
                };
            }
            // every person the name could be, for the reviewer
            let mut candidates: BTreeSet<String> = tokens
                .iter()
                .filter(|(_, ns)| ns.iter().any(|n| fits(&printed, n) == Some(Fit::Words)))
                .map(|(k, _)| (*k).to_owned())
                .collect();
            let lookup = index.lookup(&m.name);
            match &lookup {
                PersonMatch::One { key, .. } => {
                    candidates.insert(key.clone());
                }
                PersonMatch::Ambiguous(v) => candidates.extend(v.iter().cloned()),
                PersonMatch::None => {}
            }
            // 2. the name alone
            if let PersonMatch::One { key, exact } = lookup {
                let unheld: Vec<&HeldOffice> = held
                    .iter()
                    .filter(|h| h.person_key == key && h.kind != "head_of_state")
                    .filter(|h| !office_printed(&h.kind, &h.title, line))
                    .collect();
                let fit = best_fit(&printed, &key);
                if !unheld.is_empty() {
                    return Outcome::Review {
                        candidates: candidates.into_iter().collect(),
                        why: format!(
                            "the name matches {key}, whom we hold as {}; the directory does not print that office",
                            unheld[0].title
                        ),
                    };
                }
                if exact && candidates.len() == 1 {
                    return Outcome::Matched {
                        person_key: key,
                        basis: "exact name".to_owned(),
                    };
                }
                if fit == Some(Fit::Words) && candidates.len() == 1 && distinctive_given(&printed) {
                    return Outcome::Matched {
                        person_key: key,
                        basis: "surname and given name".to_owned(),
                    };
                }
                return Outcome::Review {
                    candidates: candidates.into_iter().collect(),
                    why: "the name matches by initials or a common given name only, or fits more than one person"
                        .to_owned(),
                };
            }
            if candidates.is_empty() {
                Outcome::NoPerson
            } else {
                Outcome::Review {
                    candidates: candidates.into_iter().collect(),
                    why: "the printed name fits these people, but not uniquely by surname and given name"
                        .to_owned(),
                }
            }
        })
        .collect();
    // a person matched by two members is matched by neither
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for o in &out {
        if let Outcome::Matched { person_key, .. } = o {
            *count.entry(person_key.clone()).or_default() += 1;
        }
    }
    for o in &mut out {
        if let Outcome::Matched { person_key, .. } = o
            && count.get(person_key.as_str()).copied().unwrap_or(0) > 1
        {
            *o = Outcome::Review {
                candidates: vec![person_key.clone()],
                why: "two members of the directory match this person".to_owned(),
            };
        }
    }
    out
}

// ───────────────────────────── fetching ─────────────────────────────────────

/// The `Disallow` prefixes for every agent (`User-agent: *`) of a robots.txt.
#[must_use]
pub fn disallowed(robots: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut star = false;
    let mut in_rules = false;
    for line in robots.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_lowercase(), v.trim());
        match k.as_str() {
            "user-agent" => {
                if in_rules {
                    star = false;
                    in_rules = false;
                }
                star |= v == "*";
            }
            "disallow" | "allow" => {
                in_rules = true;
                if star && k == "disallow" && !v.is_empty() {
                    out.push(v.to_owned());
                }
            }
            _ => {}
        }
    }
    out
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(crate::http::USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .build()?)
}

/// Reads a page, from `cache` when it is younger than a day (unless `refresh`).
async fn cached_get(
    client: &reqwest::Client,
    url: &str,
    cache: &Path,
    name: &str,
    refresh: bool,
) -> Result<(String, bool)> {
    let p = cache.join(name);
    if !refresh
        && let Ok(meta) = std::fs::metadata(&p)
        && meta
            .modified()
            .ok()
            .and_then(|m| SystemTime::now().duration_since(m).ok())
            .is_some_and(|age| age < Duration::from_secs(86_400))
    {
        return Ok((std::fs::read_to_string(&p)?, true));
    }
    let text = client
        .get(url)
        .send()
        .await?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?
        .text()
        .await?;
    std::fs::create_dir_all(cache)?;
    std::fs::write(&p, &text)?;
    Ok((text, false))
}

/// Every member of the current Parliament, in directory order.
pub async fn fetch_directory(cache: &Path, refresh: bool) -> Result<Vec<Member>> {
    let client = client()?;
    let (robots, _) = cached_get(
        &client,
        &format!("{HOST}/robots.txt"),
        cache,
        "robots.txt",
        refresh,
    )
    .await?;
    for path in [LISTING, PHOTOS] {
        if let Some(rule) = disallowed(&robots)
            .iter()
            .find(|d| path.starts_with(d.as_str()))
        {
            bail!("robots.txt of parliament.lk disallows {path} ({rule}); not fetching");
        }
    }
    let mut out: Vec<Member> = Vec::new();
    let mut seen = BTreeSet::new();
    for page in 1..=20 {
        let url = format!("{HOST}{LISTING}?itemCount={PER_PAGE}&page={page}");
        let (html, from_cache) = cached_get(
            &client,
            &url,
            cache,
            &format!("listing-{page}.html"),
            refresh,
        )
        .await?;
        let found = parse_directory(&html);
        let fresh: Vec<Member> = found
            .into_iter()
            .filter(|m| seen.insert(m.member_id))
            .collect();
        let n = fresh.len();
        out.extend(fresh);
        if n < PER_PAGE {
            break;
        }
        if !from_cache {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    if out.is_empty() {
        bail!("the parliament.lk directory listed no members (has the page changed?)");
    }
    Ok(out)
}

/// The default cache of the directory pages.
#[must_use]
pub fn default_cache() -> PathBuf {
    std::env::temp_dir().join("lanka-parliament-directory")
}

// ───────────────────────────── the review file ──────────────────────────────

#[derive(Debug, Serialize)]
struct Row<'a> {
    member_id: u32,
    printed: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    office: Option<&'a str>,
    party: &'a str,
    district: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    person_key: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    basis: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    suggestion_key: Option<String>,
}

#[derive(Debug, Serialize)]
struct ReviewFile<'a> {
    source: String,
    read_on: String,
    members: usize,
    matched: Vec<Row<'a>>,
    review: Vec<Row<'a>>,
    no_person: Vec<Row<'a>>,
}

/// What the review came to.
#[derive(Debug, Default, Serialize)]
pub struct ReviewReport {
    pub members: usize,
    pub matched: usize,
    pub review: usize,
    pub no_person: usize,
    /// Portraits pinned in `portraits.yaml` by `--apply`.
    pub pinned: Vec<String>,
    /// Matched people kept on their Commons file.
    pub kept_commons: Vec<String>,
    /// Pending suggestions added by `--apply`.
    pub suggested: usize,
}

/// A person key from a printed name, not yet taken.
fn new_key(name: &str, taken: &BTreeSet<String>) -> String {
    let base = name_tokens(name).join("-");
    let mut key = base.clone();
    let mut n = 2;
    while taken.contains(&key) {
        key = format!("{base}-{n}");
        n += 1;
    }
    key
}

/// Pins `member_id` for `person_key` in the text of `portraits.yaml`: a `skip`
/// becomes the member id, a missing entry is appended, a Commons file is kept.
/// Returns the new text and whether a Commons file was kept.
#[must_use]
pub fn pin_official(yaml: &str, person_key: &str, member_id: u32, basis: &str) -> (String, bool) {
    let head = format!("  - person_key: {person_key}");
    let lines: Vec<&str> = yaml.lines().collect();
    let note = format!(
        "    note: \"Official parliament.lk photo (member {member_id}, matched by {basis}); © Parliament of Sri Lanka, all rights reserved.\""
    );
    let Some(start) = lines.iter().position(|l| l.trim_end() == head) else {
        let mut s = yaml.trim_end().to_owned();
        s.push_str(&format!(
            "\n{head}\n    parliament_member_id: {member_id}\n{note}\n"
        ));
        return (s, false);
    };
    let end = lines[start + 1..]
        .iter()
        .position(|l| !l.starts_with("    "))
        .map_or(lines.len(), |i| start + 1 + i);
    let body = &lines[start + 1..end];
    if body
        .iter()
        .any(|l| l.trim_start().starts_with("commons_file:"))
    {
        return (yaml.to_owned(), true);
    }
    // pinned to the same member already: nothing to do (pinning again is stable)
    if body
        .iter()
        .any(|l| l.trim() == format!("parliament_member_id: {member_id}"))
    {
        return (yaml.to_owned(), false);
    }
    // why there is no Commons photo stays on record, inside the new note
    let why = body
        .iter()
        .find_map(|l| l.trim_start().strip_prefix("skip: \""))
        .and_then(|r| r.strip_suffix('"'));
    let note = match why {
        Some(w) => format!(
            "{}. No Commons photo: {w}\"",
            note.trim_end_matches('"').trim_end_matches('.')
        ),
        None => note,
    };
    let mut out: Vec<String> = lines[..=start].iter().map(|l| (*l).to_owned()).collect();
    out.push(format!("    parliament_member_id: {member_id}"));
    for l in body {
        let t = l.trim_start();
        if t.starts_with("skip:")
            || t.starts_with("parliament_member_id:")
            || t.starts_with("note:")
        {
            continue;
        }
        out.push((*l).to_owned());
    }
    out.push(note);
    out.extend(lines[end..].iter().map(|l| (*l).to_owned()));
    let mut s = out.join("\n");
    if yaml.ends_with('\n') {
        s.push('\n');
    }
    (s, false)
}

/// Writes the review file and, with `apply`, the pins and the pending
/// suggestions. `held` are the offices held today in the database.
pub fn write_review(
    registry: &Path,
    members: &[Member],
    held: &[HeldOffice],
    apply: bool,
) -> Result<ReviewReport> {
    let reg = Registry::load(registry)?;
    let sugg = Suggestions::load(registry)?;
    let set = PersonSet::new(&reg, &sugg);
    let people: Vec<(String, Vec<String>)> = set
        .defs
        .iter()
        .map(|d| {
            let mut v = vec![d.name.clone()];
            v.extend(d.aliases.iter().cloned());
            (d.person_key.clone(), v)
        })
        .collect();
    let outcomes = match_members(members, &people, held);
    let mut taken: BTreeSet<String> = people.iter().map(|(k, _)| k.clone()).collect();
    taken.extend(sugg.0.iter().map(|s| s.key.clone()));
    let pending: BTreeMap<String, &Suggestion> = sugg
        .0
        .iter()
        .filter(|s| s.decision != "approve")
        .map(|s| (super::appoint_match::exact_key(&s.name), s))
        .collect();
    let mut file = ReviewFile {
        source: format!("{HOST}{LISTING}"),
        read_on: chrono::Utc::now().date_naive().to_string(),
        members: members.len(),
        matched: Vec::new(),
        review: Vec::new(),
        no_person: Vec::new(),
    };
    let mut report = ReviewReport {
        members: members.len(),
        ..ReviewReport::default()
    };
    let mut new_sugg: Vec<Suggestion> = Vec::new();
    for (m, o) in members.iter().zip(&outcomes) {
        let mut row = Row {
            member_id: m.member_id,
            printed: &m.printed,
            office: m.office.as_deref(),
            party: &m.party,
            district: &m.district,
            person_key: None,
            basis: None,
            candidates: Vec::new(),
            why: None,
            suggestion_key: None,
        };
        match o {
            Outcome::Matched { person_key, basis } => {
                row.person_key = Some(person_key);
                row.basis = Some(basis);
                file.matched.push(row);
            }
            Outcome::Review { candidates, why } => {
                row.candidates = candidates.iter().map(String::as_str).collect();
                row.why = Some(why);
                file.review.push(row);
            }
            Outcome::NoPerson => {
                let key = match pending.get(&super::appoint_match::exact_key(&m.name)) {
                    Some(s) => s.key.clone(),
                    None => {
                        let k = new_key(&m.name, &taken);
                        taken.insert(k.clone());
                        new_sugg.push(Suggestion {
                            key: k.clone(),
                            name: m.name.clone(),
                            aliases: Vec::new(),
                            short_name: None,
                            seen_in: Vec::new(),
                            rows: 0,
                            candidates: Vec::new(),
                            decision: "pending".to_owned(),
                            alias_of: None,
                            note: Some(format!(
                                "Member of Parliament: parliament.lk member {} ({}, {}); we hold no person record for them yet",
                                m.member_id, m.party, m.district
                            )),
                        });
                        k
                    }
                };
                row.suggestion_key = Some(key);
                file.no_person.push(row);
            }
        }
    }
    report.matched = file.matched.len();
    report.review = file.review.len();
    report.no_person = file.no_person.len();
    let header = format!(
        "# The members of the current Parliament on parliament.lk, matched to our people (13 §2.3).\n#\n# `lanka civic portraits parliament-review` writes this file; it is a record of the\n# match, not an input. `matched` were pinned in portraits.yaml by `--apply`\n# (a Commons file is kept); `review` need a person to decide (pin by hand, or\n# add an alias to the person); `no_person` are members we hold no person for:\n# they are `pending` in {SUGGESTIONS_FILE}.\n#\n# The directory's party and district are printed for the reviewer; we hold\n# neither per person, so they decide nothing.\n"
    );
    std::fs::write(
        registry.join("civic").join(REVIEW_FILE),
        format!("{header}{}", lanka_core::yaml::to_string(&file)?),
    )?;
    if apply {
        let path = registry.join("civic").join("portraits.yaml");
        let mut yaml = std::fs::read_to_string(&path)?;
        for (m, o) in members.iter().zip(&outcomes) {
            if let Outcome::Matched { person_key, basis } = o {
                let (next, commons) = pin_official(&yaml, person_key, m.member_id, basis);
                if commons {
                    report.kept_commons.push(person_key.clone());
                } else if next != yaml {
                    report.pinned.push(person_key.clone());
                }
                yaml = next;
            }
        }
        std::fs::write(&path, &yaml)?;
        Registry::load(registry).context("portraits.yaml after pinning")?;
        report.suggested = new_sugg.len();
        let mut all = sugg;
        all.0.extend(new_sugg);
        all.save(registry)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civic::portraits::parliament;

    fn toks(s: &str) -> Vec<String> {
        name_tokens(s)
    }

    const CARDS: &str = r"
      <a href='https://www.parliament.lk/en/members-of-parliament/mp-profile/3560'>
        <div class='white_box mb-3 text-center'>
          <img src='https://www.parliament.lk/uploads/images/members/profile_images/thumbs/3560.jpg'>
          <div class='mp_name_div'>
            <p class='mb-0'><b>Hon. (Prof.) A.H.M.H. Abayarathna, M.P.</b></p>
            <p class='fst-italic'>Minister of Public Administration, Provincial Councils and Local Government</p>
          </div>
          <div class='mp_party_div mb-3'>
            <p class='mb-0'><b>Political Party</b></p>
            <p>Jathika Jana balawegaya</p>
            <p class='mb-0'><b>District</b></p>
            <p class='mb-0'>Puttalam</p>
          </div></div></a>
      <a href='https://www.parliament.lk/en/members-of-parliament/mp-profile/3618'>
        <div><img src='x'>
          <div class='mp_name_div'>
            <p class='mb-0'><b>Hon. (Mrs.) Anushka Thilakarathne,  Attorney at Law, M.P.</b></p>
            <p class='fst-italic'></p>
          </div>
          <div class='mp_party_div mb-3'>
            <p class='mb-0'><b>Political Party</b></p>
            <p>Samagi Jana Balawegaya</p>
            <p class='mb-0'><b>District</b></p>
            <p class='mb-0'>National List</p>
          </div></div></a>";

    #[test]
    fn the_directory_cards_are_read() {
        let v = parse_directory(CARDS);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].member_id, 3560);
        assert_eq!(v[0].name, "A.H.M.H. Abayarathna");
        assert_eq!(v[0].district, "Puttalam");
        assert!(
            v[0].office
                .as_deref()
                .is_some_and(|o| o.contains("Public Administration"))
        );
        assert_eq!(v[1].name, "Anushka Thilakarathne");
        assert_eq!(v[1].office, None);
        assert_eq!(v[1].party, "Samagi Jana Balawegaya");
    }

    #[test]
    fn office_lines_split_by_rank() {
        let v = split_offices("Minister of Labour and Deputy Minister of Finance and Planning");
        assert_eq!(
            v,
            vec![
                (Rank::Cabinet, "Labour".to_owned()),
                (Rank::Deputy, "Finance and Planning".to_owned())
            ]
        );
        let v = split_offices(
            "Prime Minister and Minister of Education, Higher Education and Vocational Education",
        );
        assert_eq!(v[0].0, Rank::Prime);
        assert_eq!(v[1].0, Rank::Cabinet);
        assert!(split_offices("Speaker").is_empty());
    }

    #[test]
    fn our_offices_are_found_in_the_line() {
        let line = "Minister of Ports and Civil Aviation and Minister of Energy";
        assert!(office_printed(
            "cabinet_minister",
            "Minister of Energy",
            line
        ));
        assert!(!office_printed(
            "deputy_minister",
            "Deputy Minister of Energy",
            line
        ));
        assert!(office_printed(
            "cabinet_minister",
            "Minister of Health and Mass Media",
            "Minister of Health and Mass Media and Chief Government Whip"
        ));
        // gazette noise (a trailing paragraph number) is ignored
        assert!(office_printed(
            "deputy_minister",
            "Deputy Minister of Foreign Affairs and Foreign Employment 13",
            "Deputy Minister of Foreign Affairs and Foreign Employment"
        ));
        // a deputy is not the cabinet minister of the same ministry
        assert!(!office_printed(
            "cabinet_minister",
            "Minister of Environment",
            "Deputy Minister of Environment"
        ));
        assert!(!office_printed(
            "cabinet_minister",
            "Minister of Labour",
            ""
        ));
    }

    #[test]
    fn printed_names_fit_inside_full_names() {
        let full = toks("Anthonige Anil Jayantha Fernando");
        assert_eq!(fits(&toks("Anil Jayantha"), &full), Some(Fit::Words));
        assert_eq!(fits(&toks("A. Anil Fernando"), &full), Some(Fit::Words));
        assert_eq!(fits(&toks("Anil Perera"), &full), None);
        // order does not matter, spellings by skeleton
        assert_eq!(
            fits(
                &toks("Arkam Ilyas"),
                &toks("Muhammadu Ilyas Muhammadu Arkam")
            ),
            Some(Fit::Words)
        );
        assert_eq!(
            fits(&toks("Anton Jayakody"), &toks("Anton Sarath Jayakodi")),
            Some(Fit::Words)
        );
        assert_eq!(
            fits(
                &toks("A.H.M.H. Abayarathna"),
                &toks("Abayarathna Herath Mudiyanselage Harischandra Abayarathna")
            ),
            Some(Fit::Words)
        );
        assert_eq!(
            fits(&toks("A. B."), &toks("Anil Bandara")),
            Some(Fit::Initials)
        );
        // one word is never enough
        assert_eq!(fits(&toks("Fernando"), &full), None);
    }

    #[test]
    fn loose_fits_take_prefixes_and_initials_but_need_a_whole_word() {
        assert!(fits_loosely(
            &toks("Dammika Patabendi"),
            &toks("Hettithanthri Patabendige Dammika")
        ));
        assert!(fits_loosely(
            &toks("Mahinda Jayasinghe"),
            &toks("S.P.S. Mahindawansha Jayasinghe")
        ));
        assert!(fits_loosely(
            &toks("Dinindu Saman Hennayake"),
            &toks("H.M. Dinindu Saman Kumara")
        ));
        assert!(fits_loosely(
            &toks("Muneer Mulaffer"),
            &toks("M.M. Mohamad Muneer")
        ));
        // no whole word in common
        assert!(!fits_loosely(
            &toks("Mahin Jayas"),
            &toks("Mahindawansha Jayasinghe")
        ));
        // a word that is in neither form
        assert!(!fits_loosely(
            &toks("Dammika Perera"),
            &toks("Hettithanthri Patabendige Dammika")
        ));
    }

    fn people() -> Vec<(String, Vec<String>)> {
        vec![
            (
                "anthonige-anil-jayantha-fernando".to_owned(),
                vec!["Anthonige Anil Jayantha Fernando".to_owned()],
            ),
            (
                "abayarathna-abayarathna".to_owned(),
                vec!["Abayarathna Herath Mudiyanselage Harischandra Abayarathna".to_owned()],
            ),
            (
                "sajith-premadasa".to_owned(),
                vec!["Sajith Premadasa".to_owned()],
            ),
            (
                "ranjith-perera".to_owned(),
                vec!["Ranjith Perera".to_owned()],
            ),
            (
                "ranjith-s-perera".to_owned(),
                vec!["Ranjith Sumith Perera".to_owned()],
            ),
            ("w-d-bandara".to_owned(), vec!["W. D. Bandara".to_owned()]),
            (
                "harshana-rajakaruna".to_owned(),
                vec!["Harshana Rajakaruna".to_owned()],
            ),
        ]
    }

    fn member(id: u32, name: &str, office: Option<&str>) -> Member {
        Member {
            member_id: id,
            printed: format!("Hon. {name}, M.P."),
            name: name.to_owned(),
            office: office.map(str::to_owned),
            party: "P".to_owned(),
            district: "D".to_owned(),
        }
    }

    fn held(key: &str, kind: &str, title: &str) -> HeldOffice {
        HeldOffice {
            person_key: key.to_owned(),
            kind: kind.to_owned(),
            title: title.to_owned(),
        }
    }

    #[test]
    fn members_match_by_office_by_name_or_go_to_review() {
        let members = vec![
            member(
                1,
                "Anil Jayantha",
                Some("Minister of Labour and Deputy Minister of Finance and Planning"),
            ),
            member(
                2,
                "A.H.M.H. Abayarathna",
                Some("Minister of Public Administration, Provincial Councils and Local Government"),
            ),
            member(
                3,
                "Sajith Premadasa",
                Some("Leader of the Opposition in Parliament"),
            ),
            member(4, "Ranjith Perera", None),
            member(5, "W. D. Bandara", None),
            member(6, "Kamal Gunaratne", None),
            member(7, "Harshana Rajakaruna", None),
        ];
        let offices = vec![
            held(
                "anthonige-anil-jayantha-fernando",
                "cabinet_minister",
                "Minister of Labour",
            ),
            held(
                "abayarathna-abayarathna",
                "cabinet_minister",
                "Minister of Public Administration, Provincial Councils and Local Government",
            ),
            // held by us but not printed by the directory for member 7
            held(
                "harshana-rajakaruna",
                "deputy_minister",
                "Deputy Minister of Finance",
            ),
        ];
        let out = match_members(&members, &people(), &offices);
        fn matched(o: &Outcome) -> Option<(&str, &str)> {
            match o {
                Outcome::Matched { person_key, basis } => {
                    Some((person_key.as_str(), basis.as_str()))
                }
                _ => None,
            }
        }
        assert_eq!(
            matched(&out[0]),
            Some(("anthonige-anil-jayantha-fernando", "office"))
        );
        assert_eq!(
            matched(&out[1]),
            Some(("abayarathna-abayarathna", "office"))
        );
        assert_eq!(matched(&out[2]), Some(("sajith-premadasa", "exact name")));
        // "Ranjith Perera" is exactly one person's name, but it also fits "Ranjith Sumith Perera"
        assert!(matches!(&out[3], Outcome::Review { candidates, .. } if candidates.len() == 2));
        // exact on initials is still exact
        assert_eq!(matched(&out[4]), Some(("w-d-bandara", "exact name")));
        assert_eq!(out[5], Outcome::NoPerson);
        assert!(matches!(&out[6], Outcome::Review { why, .. } if why.contains("does not print")));
    }

    #[test]
    fn initials_alone_or_two_members_for_one_person_go_to_review() {
        let members = vec![member(1, "S. Premadasa", None)];
        let out = match_members(&members, &people(), &[]);
        assert!(matches!(&out[0], Outcome::Review { .. }), "{out:?}");
        // a common given name and the surname are not enough (two different Faizals)
        let faizal = vec![(
            "mohomed-casim-mohomed-faizal".to_owned(),
            vec!["Mohomed Casim Mohomed Faizal".to_owned()],
        )];
        let out = match_members(&[member(1, "Muhammad Faizal", None)], &faizal, &[]);
        assert!(matches!(&out[0], Outcome::Review { .. }), "{out:?}");
        let hakeem = vec![(
            "abathul-rauf-hakeem".to_owned(),
            vec!["Abathul Rauf Hakeem".to_owned()],
        )];
        let out = match_members(&[member(1, "Rauff Hakeem", None)], &hakeem, &[]);
        assert!(
            matches!(&out[0], Outcome::Matched { basis, .. } if basis == "surname and given name"),
            "{out:?}"
        );
        let members = vec![
            member(1, "Sajith Premadasa", None),
            member(2, "Sajith Premadasa", None),
        ];
        let out = match_members(&members, &people(), &[]);
        assert!(
            out.iter().all(|o| matches!(o, Outcome::Review { .. })),
            "{out:?}"
        );
    }

    #[test]
    fn robots_rules_for_every_agent_are_read() {
        let r = "User-agent: *\n\nDisallow: /adminpanel\nDisallow: /api\nAllow: /\n\nUser-agent: BadBot\nDisallow: /\n";
        assert_eq!(
            disallowed(r),
            vec!["/adminpanel".to_owned(), "/api".to_owned()]
        );
        assert!(
            !disallowed(r)
                .iter()
                .any(|d| LISTING.starts_with(d.as_str()))
        );
        let r = "User-agent: *\nDisallow: /en/members-of-parliament\n";
        assert!(
            disallowed(r)
                .iter()
                .any(|d| LISTING.starts_with(d.as_str()))
        );
    }

    #[test]
    fn pins_replace_a_skip_and_keep_a_commons_file() {
        let yaml = "portraits:\n  - person_key: a\n    commons_file: \"A.jpg\"\n  - person_key: b\n    skip: \"none on Commons\"\n  - person_key: c\n    skip: \"x\"\n";
        let (s, kept) = pin_official(yaml, "a", 1, "office");
        assert!(kept);
        assert_eq!(s, yaml);
        let (s, kept) = pin_official(yaml, "b", 3560, "office");
        assert!(!kept);
        assert!(s.contains("  - person_key: b\n    parliament_member_id: 3560\n    note: \"Official parliament.lk photo (member 3560"));
        assert!(
            s.contains("all rights reserved. No Commons photo: none on Commons\"\n"),
            "{s}"
        );
        assert!(s.contains("  - person_key: c\n    skip: \"x\"\n"));
        // pinning again is stable
        let (again, _) = pin_official(&s, "b", 3560, "office");
        assert_eq!(again, s);
        let (s, _) = pin_official(yaml, "d", 9, "exact name");
        assert!(s.ends_with("  - person_key: d\n    parliament_member_id: 9\n    note: \"Official parliament.lk photo (member 9, matched by exact name); © Parliament of Sri Lanka, all rights reserved.\"\n"));
    }

    #[test]
    fn titles_and_post_nominals_are_dropped() {
        assert_eq!(
            clean_name("Hon. (Dr.) Anil Jayantha, M.P."),
            "Anil Jayantha"
        );
        assert_eq!(
            clean_name("Hon. Anuradha Jayaratne, Attorney at Law, M.P."),
            "Anuradha Jayaratne"
        );
        assert_eq!(clean_name("Hon. Ajith P. Perera, M.P."), "Ajith P. Perera");
        assert_eq!(
            clean_name("Hon. Major General (Rtd.) Aruna Jayasekera, M.P."),
            "Aruna Jayasekera"
        );
    }

    #[test]
    fn new_keys_do_not_collide() {
        let mut taken = BTreeSet::new();
        taken.insert("ajith-gihan".to_owned());
        assert_eq!(new_key("Ajith Gihan", &taken), "ajith-gihan-2");
        assert_eq!(new_key("B. Ariyawansha", &taken), "b-ariyawansha");
    }

    #[test]
    fn photos_come_from_the_uploads_path() {
        assert!(parliament::photo_url(1).contains(PHOTOS));
    }
}

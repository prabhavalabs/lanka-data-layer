//! The places a gazette's title names (13 §1.5).
//!
//! Land notices, which are more than half the archive and are searchable by
//! title, number, date and place only, say little in their titles:
//! `Land Acquisition - Mirissa South, Weligama D/S Division, Matara District`.
//! The district, divisional secretariat and province named there are matched
//! to the admin units (names only, never people), so a place filter works on
//! p-codes and a result can show where it is. Spelling variants of a name
//! (`Hambanthota`, `Hambantota`) match; an ambiguous name is skipped, never
//! guessed.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use regex::Regex;
use serde_json::{Value, json};
use sqlx::PgPool;

/// The scheme of the admin units (bare p-codes).
const SCHEME: &str = "admin";

#[derive(Debug, Clone)]
pub struct Unit {
    pub code: String,
    pub level: i16,
    pub name_en: String,
    pub name_si: Option<String>,
    pub name_ta: Option<String>,
    pub parent: Option<String>,
    /// p-codes of the ancestors below the country (levels 1 and up), root first.
    pub anc: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct UnitRow {
    code: String,
    level: i16,
    name_en: String,
    name_si: Option<String>,
    name_ta: Option<String>,
    parent: Option<String>,
    anc: Vec<String>,
}

/// Provinces, districts and divisional secretariats by normalised name.
pub struct PlaceIndex {
    units: Vec<Unit>,
    by_key: HashMap<(i16, String), Vec<usize>>,
    children: HashMap<String, Vec<usize>>,
    district_re: Regex,
    ds_re: Regex,
    province_re: Regex,
}

/// Lower-case letters only, with the spelling variants of Sri Lankan place
/// names folded: `th`→`t`, `dh`→`d`, doubled letters once, `w`→`v`.
#[must_use]
pub fn key(name: &str) -> String {
    let lower: String = name
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_lowercase)
        .collect();
    let lower = lower
        .replace("th", "t")
        .replace("dh", "d")
        .replace('w', "v");
    let mut out = String::with_capacity(lower.len());
    for c in lower.chars() {
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

fn within_one_edit(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Greater => i += 1,
            std::cmp::Ordering::Less => j += 1,
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
        }
    }
    edits + (a.len() - i) + (b.len() - j) <= 1
}

impl PlaceIndex {
    /// From the admin units of the database (provinces to divisional secretariats).
    pub async fn load(pool: &PgPool) -> Result<Self> {
        let rows: Vec<UnitRow> = sqlx::query_as(
            "SELECT u.code, u.level, u.name_en, u.name_si, u.name_ta, p.code AS parent,
                    ARRAY(SELECT a.code FROM geo.units a WHERE a.key = ANY(u.anc_keys) AND a.level >= 1
                           ORDER BY a.level) AS anc
               FROM geo.units u LEFT JOIN geo.units p ON p.key = u.parent_key
              WHERE u.scheme_id = $1 AND u.level BETWEEN 1 AND 3
              ORDER BY u.code",
        )
        .bind(SCHEME)
        .fetch_all(pool)
        .await?;
        Ok(Self::new(
            rows.into_iter()
                .map(|r| Unit {
                    code: r.code,
                    level: r.level,
                    name_en: r.name_en,
                    name_si: r.name_si,
                    name_ta: r.name_ta,
                    parent: r.parent,
                    anc: r.anc,
                })
                .collect(),
        ))
    }

    #[must_use]
    pub fn new(units: Vec<Unit>) -> Self {
        let mut by_key: HashMap<(i16, String), Vec<usize>> = HashMap::new();
        let mut children: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, u) in units.iter().enumerate() {
            let name = strip_generic(&u.name_en);
            by_key.entry((u.level, key(&name))).or_default().push(i);
            if let Some(p) = &u.parent {
                children.entry(p.clone()).or_default().push(i);
            }
        }
        Self {
            units,
            by_key,
            children,
            district_re: Regex::new(r"(?i)^(.*?)\s*\bdist(?:rict|\.|rit)?\s*$").expect("regex"),
            ds_re: Regex::new(r"(?i)^(.*?)\s*\bd\s*/\s*s\b[\s/.]*(?:div\w*)?").expect("regex"),
            province_re: Regex::new(r"(?i)^(.*?)\s*\bprovince\s*$").expect("regex"),
        }
    }

    fn pick(&self, level: i16, name: &str, among: Option<&[usize]>) -> Option<usize> {
        let k = key(&strip_generic(name));
        if k.len() < 3 {
            return None;
        }
        let ok = |i: &usize| among.is_none_or(|a| a.contains(i));
        if let Some(c) = self.by_key.get(&(level, k.clone())) {
            let c: Vec<usize> = c.iter().copied().filter(ok).collect();
            return match c.as_slice() {
                [one] => Some(*one),
                _ => None,
            };
        }
        if k.len() < 6 {
            return None;
        }
        let near: Vec<usize> = self
            .by_key
            .iter()
            .filter(|((l, kk), _)| *l == level && within_one_edit(&k, kk))
            .flat_map(|(_, v)| v.iter().copied())
            .filter(ok)
            .collect();
        match near.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    /// The units a title names: provinces, districts and divisional
    /// secretariats, each resolved only when unambiguous.
    #[must_use]
    pub fn derive(&self, title: &str) -> Vec<&Unit> {
        let mut found: Vec<usize> = Vec::new();
        let flat = title.split_whitespace().collect::<Vec<_>>().join(" ");
        for segment in flat.split(" - ") {
            let parts: Vec<&str> = segment.split(',').map(str::trim).collect();
            let mut district: Option<usize> = None;
            let mut ds_names: Vec<&str> = Vec::new();
            let mut province: Option<usize> = None;
            for part in &parts {
                if let Some(c) = self.ds_re.captures(part) {
                    let n = c.get(1).map_or("", |m| m.as_str()).trim();
                    if !n.is_empty() {
                        ds_names.push(n);
                    }
                } else if let Some(c) = self.district_re.captures(part) {
                    let n = c.get(1).map_or("", |m| m.as_str()).trim();
                    let n = n.rsplit(" & ").next().unwrap_or(n).trim();
                    if district.is_none() {
                        district = self.pick(2, n, None);
                    }
                } else if let Some(c) = self.province_re.captures(part) {
                    let n = c.get(1).map_or("", |m| m.as_str()).trim();
                    province = self.pick(1, n, None);
                }
            }
            if let Some(p) = province {
                found.push(p);
            }
            if let Some(d) = district {
                found.push(d);
            }
            let kids: Option<&[usize]> = district
                .and_then(|d| self.children.get(&self.units[d].code))
                .map(Vec::as_slice);
            for n in ds_names {
                if let Some(i) = self.pick(3, n, kids) {
                    found.push(i);
                }
            }
        }
        let mut seen = BTreeSet::new();
        found
            .into_iter()
            .filter(|i| seen.insert(*i))
            .map(|i| &self.units[i])
            .collect()
    }
}

/// `Kandy District` → `Kandy` (and the Sinhala and Tamil words for them).
fn strip_generic(name: &str) -> String {
    let n = name.trim();
    if let Some((head, last)) = n.rsplit_once(' ')
        && matches!(
            last.to_lowercase().as_str(),
            "district" | "province" | "ds" | "division"
        )
    {
        return head.trim().to_owned();
    }
    n.to_owned()
}

/// The `places` JSON of a gazette and its `place_codes` (the units and all
/// their ancestors).
#[must_use]
pub fn render(units: &[&Unit]) -> (Value, Vec<String>) {
    let mut codes: BTreeSet<String> = BTreeSet::new();
    let places: Vec<Value> = units
        .iter()
        .map(|u| {
            codes.insert(u.code.clone());
            codes.extend(u.anc.iter().cloned());
            json!({
                "pcode": u.code,
                "level": format!("adm{}", u.level),
                "name": strip_generic(&u.name_en),
                "name_si": u.name_si,
                "name_ta": u.name_ta,
            })
        })
        .collect();
    (Value::Array(places), codes.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(code: &str, level: i16, name: &str, parent: Option<&str>, anc: &[&str]) -> Unit {
        Unit {
            code: code.to_owned(),
            level,
            name_en: name.to_owned(),
            name_si: None,
            name_ta: None,
            parent: parent.map(str::to_owned),
            anc: anc.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn index() -> PlaceIndex {
        PlaceIndex::new(vec![
            u("LK3", 1, "Southern Province", None, &[]),
            u("LK2", 1, "Central Province", None, &[]),
            u("LK32", 2, "Matara District", Some("LK3"), &["LK3"]),
            u("LK33", 2, "Hambantota District", Some("LK3"), &["LK3"]),
            u("LK21", 2, "Kandy District", Some("LK2"), &["LK2"]),
            u("LK3205", 3, "Weligama", Some("LK32"), &["LK3", "LK32"]),
            u("LK3310", 3, "Tissamaharama", Some("LK33"), &["LK3", "LK33"]),
            u("LK2110", 3, "Pathadumbara", Some("LK21"), &["LK2", "LK21"]),
            u("LK2199", 3, "Doluwa", Some("LK21"), &["LK2", "LK21"]),
            u("LK3299", 3, "Doluwa", Some("LK32"), &["LK3", "LK32"]),
        ])
    }

    fn codes(i: &PlaceIndex, t: &str) -> Vec<String> {
        i.derive(t).iter().map(|u| u.code.clone()).collect()
    }

    #[test]
    fn a_land_notice_names_its_division_and_district() {
        let i = index();
        assert_eq!(
            codes(
                &i,
                "Land Acquisition - Mirissa South, Weligama D/S Division, Matara District"
            ),
            ["LK32", "LK3205"]
        );
        assert_eq!(
            codes(
                &i,
                "Land Aquisition - Girakaduwa, Pathadumbara D/S Division, Kandy District"
            ),
            ["LK21", "LK2110"]
        );
        assert_eq!(
            codes(
                &i,
                "Land Acquisition - Mirissa, Weligama D/S/ Division, Matara Dist."
            ),
            ["LK32", "LK3205"]
        );
    }

    #[test]
    fn several_places_and_spelling_variants() {
        let i = index();
        assert_eq!(
            codes(
                &i,
                "Land Title Settlement Department - Vilamulla, Tissamaharama D/S Division, Hambanthota District - Cad. Map No. 830084"
            ),
            ["LK33", "LK3310"]
        );
        assert_eq!(
            codes(
                &i,
                "Land Acquisition - A, Weligama D/S Division, Matara District - B, Pathadumbara D/S Division, Kandy District"
            ),
            ["LK32", "LK3205", "LK21", "LK2110"]
        );
        assert_eq!(
            codes(&i, "Western Province - Appointment"),
            Vec::<String>::new()
        );
        assert_eq!(codes(&i, "Central Province - Appointment"), ["LK2"]);
    }

    #[test]
    fn an_ambiguous_name_is_skipped_not_guessed() {
        let i = index();
        assert!(codes(&i, "Land Acquisition - Doluwa D/S Division").is_empty());
        assert_eq!(
            codes(&i, "Land Acquisition - Doluwa D/S Division, Kandy District"),
            ["LK21", "LK2199"]
        );
        assert!(codes(&i, "Ministry of Health - Order").is_empty());
    }

    #[test]
    fn places_render_with_their_ancestors() {
        let i = index();
        let d = i.derive("Land Acquisition - Weligama D/S Division, Matara District");
        let (json, codes) = render(&d);
        assert_eq!(codes, ["LK3", "LK32", "LK3205"]);
        assert_eq!(json[1]["pcode"], "LK3205");
        assert_eq!(json[1]["level"], "adm3");
        assert_eq!(json[0]["name"], "Matara");
    }

    #[test]
    fn keys_fold_spelling() {
        assert_eq!(key("Hambanthota"), key("Hambantota"));
        assert_eq!(key("Kandy District"), "kandydistrict");
        assert!(within_one_edit("kegale", "kegalle") && !within_one_edit("kegale", "kandy"));
    }
}

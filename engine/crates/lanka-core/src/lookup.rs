//! Universal lookup (06 §2.1 `GET /v2/lookup`, `lanka lookup`; the `/v1`
//! semantics): the query is classified before anything is searched —
//!
//! 1. a coordinate pair (`6.9271,79.8612`, `6.9271 79.8612`,
//!    `6.93° N, 79.84° E`) → reverse geocode ([`crate::query::reverse`]);
//!    404 `not_in_coverage` outside the country;
//! 2. exactly five digits → the points of the postal-code features dataset
//!    ([`POSTAL_DATASET`]) with that code, each with its unit;
//! 3. a p-code (the profile's root, e.g. `LK`, then digits) → that unit;
//!    404 `unknown_area` when there is none;
//! 4. anything else → fuzzy name search over admin units in English, Sinhala
//!    and Tamil ([`crate::places::place_search`]).
//!
//! A postal code or a name with no match is an empty result, not an error.
//! `suggest` trims the answer for type-ahead: at most 10 items, no ancestors.

use serde::Serialize;
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

use crate::catalog::Catalog;
use crate::error::{CoreError, CoreResult};
use crate::places::{PlaceQuery, place_search};
use crate::problem::{ProblemCode, ProblemItem};
use crate::query::{self, AreaRef};

/// The postal-code features dataset (GeoNames).
pub const POSTAL_DATASET: &str = "geonames-postal-codes";
pub const DEFAULT_LOOKUP: i64 = 8;
pub const MAX_LOOKUP: i64 = 25;
pub const MAX_SUGGEST: i64 = 10;

/// What a lookup query is.
#[derive(Debug, Clone, PartialEq)]
pub enum Query {
    Coordinates {
        lat: f64,
        lon: f64,
    },
    /// Exactly five digits.
    Postal(String),
    /// The admin root followed by digits (upper-cased).
    Pcode(String),
    Name(String),
}

impl Query {
    /// `coordinate` | `postal` | `pcode` | `name`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Coordinates { .. } => "coordinate",
            Self::Postal(_) => "postal",
            Self::Pcode(_) => "pcode",
            Self::Name(_) => "name",
        }
    }
}

/// One number of a coordinate pair: `-?d{1,3}(.d+)?`, with an optional
/// hemisphere letter (`N S E W`) that sets the sign.
fn coord_number(tok: &str) -> Option<(f64, Option<char>)> {
    let (digits, hemi) = match tok.chars().last() {
        Some(c) if "NSEWnsew".contains(c) => (&tok[..tok.len() - 1], Some(c.to_ascii_uppercase())),
        _ => (tok, None),
    };
    let digits = digits.trim_end();
    let body = digits.strip_prefix('-').unwrap_or(digits);
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let ok_int = (1..=3).contains(&int.len()) && int.bytes().all(|b| b.is_ascii_digit());
    let ok_frac = body.contains('.') != frac.is_empty() && frac.bytes().all(|b| b.is_ascii_digit());
    if !(ok_int && ok_frac) {
        return None;
    }
    let mut x: f64 = digits.parse().ok()?;
    match hemi {
        Some('S' | 'W') => x = -x.abs(),
        Some(_) => x = x.abs(),
        None => {}
    }
    Some((x, hemi))
}

/// `"6.9271,79.8612"`, `"6.9271 79.8612"`, `"6.93° N, 79.84° E"`.
#[must_use]
pub fn parse_coordinates(q: &str) -> Option<(f64, f64)> {
    let cleaned = q.replace('°', " ");
    let mut toks: Vec<String> = Vec::new();
    for t in cleaned.split(|c: char| c == ',' || c.is_whitespace()) {
        if t.is_empty() {
            continue;
        }
        let lone_hemi = t.len() == 1 && "NSEWnsew".contains(t);
        match toks.last_mut() {
            Some(prev) if lone_hemi && !prev.ends_with(|c: char| c.is_ascii_alphabetic()) => {
                prev.push_str(t);
            }
            _ => toks.push(t.to_owned()),
        }
    }
    if toks.len() != 2 || q.matches(',').count() > 1 {
        return None;
    }
    let (lat, h1) = coord_number(&toks[0])?;
    let (lon, h2) = coord_number(&toks[1])?;
    if matches!(h1, Some('E' | 'W')) || matches!(h2, Some('N' | 'S')) {
        return None;
    }
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

/// The classifier: coordinates, a 5-digit postal code, a p-code (`root`
/// followed by digits, any case), else a name.
#[must_use]
pub fn classify(q: &str, root: &str) -> Query {
    let q = q.trim();
    if let Some((lat, lon)) = parse_coordinates(q) {
        return Query::Coordinates { lat, lon };
    }
    if q.len() == 5 && q.bytes().all(|b| b.is_ascii_digit()) {
        return Query::Postal(q.to_owned());
    }
    let r = root.len();
    if r > 0
        && q.len() >= r
        && q.is_char_boundary(r)
        && q[..r].eq_ignore_ascii_case(root)
        && q[r..].bytes().all(|b| b.is_ascii_digit())
    {
        return Query::Pcode(q.to_ascii_uppercase());
    }
    Query::Name(q.to_owned())
}

/// One candidate.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LookupItem {
    /// `coordinate` | `postal` | `pcode` | `name`.
    #[schema(example = "name")]
    pub kind: String,
    /// The unit's p-code (null for a postal point outside every unit).
    #[schema(example = "LK11")]
    pub pcode: Option<String>,
    #[schema(example = 2)]
    pub level: Option<i16>,
    #[schema(example = "Colombo")]
    pub name_en: Option<String>,
    pub name_si: Option<String>,
    pub name_ta: Option<String>,
    /// Display label (the unit's name in `lang`; the code for a postal code).
    #[schema(example = "Colombo")]
    pub label: String,
    /// Context: the ancestors' names, or the postal place name.
    #[schema(example = "Western, Sri Lanka")]
    pub sublabel: String,
    /// Root first; empty in suggest mode.
    pub ancestors: Vec<AreaRef>,
    /// 0–1, best first (coordinate, postal and p-code matches are 1).
    #[schema(example = 1.0)]
    pub score: f64,
    /// `contains` | `nearest` (coordinates), `exact` (postal, p-code),
    /// `code` | `exact` | `prefix` | `word` | `contains` (names).
    #[schema(example = "exact")]
    pub match_kind: String,
    #[schema(example = "00100")]
    pub postal_code: Option<String>,
    /// The postal point's place name.
    pub place: Option<String>,
    /// The query point (coordinates), the postal point, or the unit's centroid; 6 decimals.
    #[schema(example = 6.9271)]
    pub lat: Option<f64>,
    #[schema(example = 79.8612)]
    pub lon: Option<f64>,
    /// Canonical grid cell (coordinates only).
    pub cell_id: Option<u32>,
    /// Distance to the unit for a `nearest` coordinate match, metres.
    pub distance_m: Option<f64>,
}

/// A lookup answer.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LookupResult {
    /// The query as given.
    #[schema(example = "colombo")]
    pub query: String,
    /// How the query was classified: `coordinate` | `postal` | `pcode` | `name`.
    #[schema(example = "name")]
    pub kind: String,
    pub results: Vec<LookupItem>,
    /// Datasets read (boundaries; the postal dataset for postal codes).
    #[serde(skip)]
    pub datasets: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LookupQuery {
    pub q: String,
    pub limit: Option<i64>,
    pub suggest: bool,
    /// `en` | `si` | `ta` for `label` / `sublabel`.
    pub lang: Option<String>,
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn pick<'a>(lang: &str, en: &'a str, si: Option<&'a str>, ta: Option<&'a str>) -> &'a str {
    match lang {
        "si" => si.unwrap_or(en),
        "ta" => ta.unwrap_or(en),
        _ => en,
    }
}

fn chain(lang: &str, anc: &[AreaRef]) -> String {
    anc.iter()
        .rev()
        .map(|a| pick(lang, &a.name_en, a.name_si.as_deref(), a.name_ta.as_deref()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn unit_item(
    kind: &str,
    lang: &str,
    unit: &AreaRef,
    ancestors: &[AreaRef],
    score: f64,
    m: &str,
) -> LookupItem {
    LookupItem {
        kind: kind.to_owned(),
        pcode: Some(unit.pcode.clone()),
        level: Some(unit.level),
        name_en: Some(unit.name_en.clone()),
        name_si: unit.name_si.clone(),
        name_ta: unit.name_ta.clone(),
        label: pick(
            lang,
            &unit.name_en,
            unit.name_si.as_deref(),
            unit.name_ta.as_deref(),
        )
        .to_owned(),
        sublabel: chain(lang, ancestors),
        ancestors: ancestors.to_vec(),
        score,
        match_kind: m.to_owned(),
        postal_code: None,
        place: None,
        lat: None,
        lon: None,
        cell_id: None,
        distance_m: None,
    }
}

#[derive(FromRow)]
struct PostalRow {
    postal_code: String,
    place: Option<String>,
    lat: f64,
    lon: f64,
    pcode: Option<String>,
    level: Option<i16>,
    name_en: Option<String>,
    name_si: Option<String>,
    name_ta: Option<String>,
    anc_keys: Option<Vec<i32>>,
}

async fn ancestors_of(pool: &PgPool, keys: &[i32]) -> CoreResult<Vec<AreaRef>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    Ok(sqlx::query_as(
        "SELECT code AS pcode, level, name_en, name_si, name_ta FROM geo.units
         WHERE key = ANY($1) ORDER BY level",
    )
    .bind(keys)
    .fetch_all(pool)
    .await?)
}

/// Centroids (`[lat, lon]`, reference boundary set) of units by code.
async fn centroids(
    pool: &PgPool,
    cat: &Catalog,
    codes: &[String],
) -> CoreResult<std::collections::HashMap<String, (f64, f64)>> {
    let Some(set) = cat.reference_set.as_deref() else {
        return Ok(std::collections::HashMap::new());
    };
    if codes.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows: Vec<(String, Option<f64>, Option<f64>)> = sqlx::query_as(
        "SELECT u.code, ST_Y(g.centroid), ST_X(g.centroid)
         FROM geo.units u JOIN geo.unit_geoms g ON g.unit_key = u.key AND g.boundary_set = $2
         WHERE u.code = ANY($1)",
    )
    .bind(codes)
    .bind(set)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(c, la, lo)| la.zip(lo).map(|(a, b)| (c, (round6(a), round6(b)))))
        .collect())
}

/// Runs a lookup.
#[allow(clippy::too_many_lines)]
pub async fn lookup(pool: &PgPool, cat: &Catalog, q: &LookupQuery) -> CoreResult<LookupResult> {
    let raw = q.q.trim();
    if raw.is_empty() {
        return Err(CoreError::coded(
            ProblemCode::MissingParameter,
            "`q` is required: a place name, a postal code, a p-code or \"lat,lon\".",
        )
        .with_item(ProblemItem::new("q", "required")));
    }
    let max = if q.suggest { MAX_SUGGEST } else { MAX_LOOKUP };
    let limit = match q.limit {
        None if q.suggest => MAX_SUGGEST,
        None => DEFAULT_LOOKUP,
        Some(n) if (1..=max).contains(&n) => n,
        Some(n) => {
            return Err(CoreError::coded(
                ProblemCode::InvalidParameter,
                format!("`limit={n}`: must be 1–{max}."),
            )
            .with_item(
                ProblemItem::new("limit", format!("must be between 1 and {max}"))
                    .extra("maximum", serde_json::json!(max)),
            ));
        }
    };
    let profile = cat.profile()?;
    let lang = q.lang.as_deref().unwrap_or("en");
    let class = classify(raw, profile.admin.root());
    let boundary: Vec<String> = cat
        .boundary_dataset()
        .map(str::to_owned)
        .into_iter()
        .collect();
    let mut datasets = boundary.clone();
    let mut results: Vec<LookupItem> = match &class {
        Query::Coordinates { lat, lon } => {
            let r = query::reverse(pool, cat, *lat, *lon).await?;
            let mut it = unit_item(
                "coordinate",
                lang,
                &r.unit,
                &r.ancestors,
                1.0,
                &r.match_kind,
            );
            it.lat = Some(round6(*lat));
            it.lon = Some(round6(*lon));
            it.cell_id = Some(r.cell_id);
            it.distance_m = r.distance_m;
            vec![it]
        }
        Query::Postal(code) => {
            datasets.push(POSTAL_DATASET.to_owned());
            let ver = cat
                .datasets
                .get(POSTAL_DATASET)
                .and_then(|d| d.current.as_ref().map(|c| (d.key, c.seq)));
            let rows: Vec<PostalRow> = match ver {
                None => Vec::new(),
                Some((key, seq)) => {
                    sqlx::query_as(
                        "SELECT f.attrs->>'postal_code' AS postal_code, f.name_en AS place,
                                ST_Y(f.rep) AS lat, ST_X(f.rep) AS lon,
                                u.code AS pcode, u.level, u.name_en, u.name_si, u.name_ta, u.anc_keys
                         FROM geo.features f LEFT JOIN geo.units u ON u.key = f.unit_key
                         WHERE f.dataset_key = $1 AND f.vfrom <= $2 AND f.vto = 2147483647
                           AND f.attrs->>'postal_code' = $3
                         ORDER BY f.name_en, f.feature_id LIMIT $4",
                    )
                    .bind(key)
                    .bind(seq)
                    .bind(code)
                    .bind(limit)
                    .fetch_all(pool)
                    .await?
                }
            };
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                let anc = ancestors_of(pool, r.anc_keys.as_deref().unwrap_or_default()).await?;
                let mut it = match (&r.pcode, r.level, &r.name_en) {
                    (Some(p), Some(l), Some(n)) => unit_item(
                        "postal",
                        lang,
                        &AreaRef {
                            pcode: p.clone(),
                            level: l,
                            name_en: n.clone(),
                            name_si: r.name_si.clone(),
                            name_ta: r.name_ta.clone(),
                        },
                        &anc,
                        1.0,
                        "exact",
                    ),
                    _ => LookupItem {
                        kind: "postal".to_owned(),
                        pcode: None,
                        level: None,
                        name_en: None,
                        name_si: None,
                        name_ta: None,
                        label: String::new(),
                        sublabel: String::new(),
                        ancestors: Vec::new(),
                        score: 1.0,
                        match_kind: "exact".to_owned(),
                        postal_code: None,
                        place: None,
                        lat: None,
                        lon: None,
                        cell_id: None,
                        distance_m: None,
                    },
                };
                it.label.clone_from(&r.postal_code);
                it.sublabel = r.place.clone().unwrap_or_default();
                it.postal_code = Some(r.postal_code);
                it.place = r.place;
                it.lat = Some(round6(r.lat));
                it.lon = Some(round6(r.lon));
                out.push(it);
            }
            out
        }
        Query::Pcode(code) | Query::Name(code) => {
            let is_code = matches!(class, Query::Pcode(_));
            let hits = place_search(
                pool,
                cat,
                &PlaceQuery {
                    q: code.clone(),
                    limit: Some(if is_code { MAX_LOOKUP } else { limit }),
                    ..PlaceQuery::default()
                },
            )
            .await?;
            let items: Vec<LookupItem> = hits
                .iter()
                .filter(|h| !is_code || h.match_kind == "code")
                .map(|h| {
                    let (kind, m) = if is_code {
                        ("pcode", "exact")
                    } else {
                        ("name", h.match_kind.as_str())
                    };
                    unit_item(kind, lang, &h.unit, &h.ancestors, h.confidence, m)
                })
                .collect();
            if is_code && items.is_empty() {
                return Err(
                    CoreError::coded(ProblemCode::UnknownArea, format!("No unit {code}."))
                        .with_item(ProblemItem::new("q", format!("no unit {code}"))),
                );
            }
            let codes: Vec<String> = items.iter().filter_map(|i| i.pcode.clone()).collect();
            let c = centroids(pool, cat, &codes).await?;
            items
                .into_iter()
                .map(|mut i| {
                    if let Some((la, lo)) = i.pcode.as_ref().and_then(|p| c.get(p)) {
                        i.lat = Some(*la);
                        i.lon = Some(*lo);
                    }
                    i
                })
                .collect()
        }
    };
    results.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    if q.suggest {
        for r in &mut results {
            r.ancestors.clear();
        }
    }
    datasets.dedup();
    Ok(LookupResult {
        query: raw.to_owned(),
        kind: class.kind().to_owned(),
        results,
        datasets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifier_follows_v1() {
        assert_eq!(
            classify("6.9271,79.8612", "LK"),
            Query::Coordinates {
                lat: 6.9271,
                lon: 79.8612
            }
        );
        assert_eq!(
            classify("6.93° N, 79.84° E", "LK"),
            Query::Coordinates {
                lat: 6.93,
                lon: 79.84
            }
        );
        assert_eq!(classify("10350", "LK"), Query::Postal("10350".into()));
        assert_eq!(classify("lk1103", "LK"), Query::Pcode("LK1103".into()));
        assert_eq!(classify("ZZ12", "ZZ"), Query::Pcode("ZZ12".into()));
        assert_eq!(classify("Nugegoda", "LK"), Query::Name("Nugegoda".into()));
        assert_eq!(classify("1035", "LK"), Query::Name("1035".into()));
        assert_eq!(classify("LK 11", "LK"), Query::Name("LK 11".into()));
        assert_eq!(
            classify("6.9, 79.8, 1", "LK"),
            Query::Name("6.9, 79.8, 1".into())
        );
        assert_eq!(classify("91,79", "LK"), Query::Name("91,79".into()));
        assert_eq!(classify("colombo", "LK").kind(), "name");
    }
}

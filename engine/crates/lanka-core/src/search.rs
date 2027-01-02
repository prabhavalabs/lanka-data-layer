//! Finding data by everyday words (`GET /v2/search`, MCP `search_catalog`,
//! `lanka search`).
//!
//! The words are looked for in the labels and ids of indicators, the titles
//! and descriptions of their datasets and, above all, the names of the
//! dimension codes: "potato" is the name of one commodity of a price
//! indicator, not of the indicator. So the answer lists single **series**
//! next to the indicators and datasets that hold them.
//!
//! Every word is compared by its stem and by a short list of words that mean
//! the same here ("dollar" is USD, a "forecast" is an outlook). Rare words
//! count more than common ones. When nothing has all the words, the nearest
//! matches are listed and `exact` is false; words found nowhere are named in
//! `not_found`, so a caller can say that there is no data on them.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use serde::Serialize;
use utoipa::ToSchema;

use crate::catalog::{Catalog, IndicatorInfo, SeriesInfo};
use crate::catalogue::{
    self, CatalogEntry, DatasetFilter, IndicatorFilter, IndicatorSummary, Published,
};
use crate::series_key::{SeriesRef, series_ref};

/// Results per list, by default and at most.
pub const DEFAULT_LIMIT: usize = 15;
pub const MAX_LIMIT: usize = 50;
/// Series listed per indicator: an indicator can hold thousands.
const PER_INDICATOR: usize = 4;
/// Words of a question looked at.
const MAX_WORDS: usize = 12;

/// Words that say nothing about the data.
const STOP: &[&str] = &[
    "a",
    "about",
    "all",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "become",
    "best",
    "better",
    "between",
    "buy",
    "buying",
    "by",
    "can",
    "data",
    "did",
    "do",
    "does",
    "figure",
    "figures",
    "find",
    "for",
    "from",
    "give",
    "go",
    "going",
    "good",
    "happen",
    "happening",
    "has",
    "have",
    "how",
    "i",
    "idea",
    "if",
    "in",
    "is",
    "it",
    "its",
    "lanka",
    "lankan",
    "many",
    "me",
    "more",
    "most",
    "much",
    "my",
    "near",
    "need",
    "next",
    "now",
    "of",
    "on",
    "or",
    "over",
    "per",
    "should",
    "show",
    "sri",
    "start",
    "statistic",
    "statistics",
    "tell",
    "than",
    "that",
    "the",
    "their",
    "there",
    "this",
    "to",
    "today",
    "top",
    "vs",
    "want",
    "was",
    "what",
    "when",
    "where",
    "which",
    "why",
    "will",
    "with",
    "year",
    "years",
    "you",
];

/// Words of measurement, as stems: on their own they do not say of what.
const MEASURE: &[&str] = &[
    "amount",
    "average",
    "change",
    "cost",
    "count",
    "index",
    "level",
    "number",
    "percentage",
    "price",
    "rate",
    "share",
    "total",
    "value",
];

/// Words that mean the same in this catalogue, as stems: what people say,
/// and what the publishers print.
const SAME: &[(&str, &[&str])] = &[
    ("aubergine", &["eggplant"]),
    ("bill", &["tbill", "tariff"]),
    ("brinjal", &["eggplant"]),
    ("bus", &["transport"]),
    ("car", &["vehicle"]),
    ("chilli", &["chili"]),
    ("cinnamon", &["spice"]),
    ("clothe", &["garment", "apparel"]),
    ("cost", &["price", "cpi"]),
    ("crop", &["harvest", "production"]),
    ("currency", &["exchange", "fx"]),
    ("dhal", &["lentil"]),
    ("diesel", &["fuel", "petroleum"]),
    ("dollar", &["usd"]),
    ("electricity", &["power", "energy"]),
    ("expense", &["expenditure", "cost"]),
    ("forecast", &["outlook", "projection", "projected"]),
    ("fuel", &["petroleum", "petrol"]),
    ("future", &["forecast", "outlook", "projection"]),
    ("gdp", &["gva"]),
    ("home", &["house", "housing", "condominium"]),
    ("hospital", &["health", "inpatient"]),
    ("house", &["housing", "home", "condominium"]),
    ("income", &["earning", "wage", "salary", "pay"]),
    ("industry", &["activity", "sector", "manufacturing"]),
    ("inflation", &["cpi", "consumer"]),
    ("job", &["employment", "labour", "occupation"]),
    ("living", &["consumer", "expenditure"]),
    ("loan", &["credit", "awnlr"]),
    ("mortgage", &["loan", "awnlr"]),
    ("paddy", &["rice"]),
    ("pay", &["salary", "wage", "earning"]),
    ("people", &["population", "person"]),
    ("petrol", &["fuel", "petroleum"]),
    ("poor", &["poverty"]),
    ("power", &["electricity", "energy"]),
    ("prediction", &["forecast", "outlook", "projection"]),
    ("property", &["house", "land", "condominium"]),
    ("rain", &["rainfall", "precipitation"]),
    ("rent", &["rental"]),
    ("rice", &["paddy"]),
    ("rupee", &["lkr", "exchange"]),
    ("salary", &["wage", "pay", "earning", "income"]),
    ("saving", &["deposit"]),
    ("school", &["education"]),
    ("sector", &["activity", "industry"]),
    ("tourism", &["tourist", "arrival"]),
    ("tourist", &["tourism", "arrival"]),
    ("unemployed", &["unemployment"]),
    ("vehicle", &["car", "motor"]),
    ("wage", &["salary", "pay", "earning"]),
    ("worker", &["employment", "labour"]),
];

/// What to look for.
#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    pub q: String,
    /// EU DCAT theme code.
    pub theme: Option<String>,
    pub level: Option<i16>,
    /// Indicator class.
    pub class: Option<String>,
    pub published: Published,
    pub limit: Option<usize>,
}

/// A district named in the question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PlaceNamed {
    #[schema(example = "LK11")]
    pub geo: String,
    #[schema(example = "Colombo")]
    pub name: String,
}

/// Matches before `limit`.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
pub struct SearchTotals {
    pub series: usize,
    pub indicators: usize,
    pub datasets: usize,
}

/// What a search found, each list best match first.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SearchResult {
    #[schema(example = "potato price")]
    pub query: String,
    /// Everything listed has all the words. False: the nearest matches.
    pub exact: bool,
    /// Words that occur nowhere in the catalogue: there is no data on them.
    pub not_found: Vec<String>,
    /// Districts the question names: the areas to read the figures for.
    pub places: Vec<PlaceNamed>,
    /// Single series, ready for `/v2/series/compare`; at most 4 of an indicator.
    pub series: Vec<SeriesRef>,
    pub indicators: Vec<IndicatorSummary>,
    pub datasets: Vec<CatalogEntry>,
    pub totals: SearchTotals,
}

/// The stem of a lower-case word: enough for English plurals.
fn stem(w: &str) -> String {
    let cut = |n: usize| w[..w.len() - n].to_owned();
    if !w.is_ascii() || w.len() < 4 {
        return w.to_owned();
    }
    if w.ends_with("ies") && w.len() > 4 {
        return cut(3) + "y";
    }
    if ["oes", "ses", "xes", "ches", "shes"]
        .iter()
        .any(|e| w.ends_with(e))
    {
        // "houses", "prices" and "expenses" keep their e
        return if w.ends_with("ses") && !w.ends_with("sses") {
            cut(1)
        } else {
            cut(2)
        };
    }
    if w.ends_with('s') && !["ss", "us", "is"].iter().any(|e| w.ends_with(e)) {
        return cut(1);
    }
    w.to_owned()
}

fn stems(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(stem)
        .collect()
}

/// The stems of a district's name: "Nuwara Eliya District" is asked for
/// without its last word.
fn place_stems(name: &str) -> HashSet<String> {
    let mut s = stems(name);
    s.remove("district");
    s
}

/// One word of the question: its stem and the stems that mean the same.
struct Word {
    given: String,
    stem: String,
    /// Part of the name of a district: where, not what. It helps the order
    /// and is never missing.
    place: bool,
    same: &'static [&'static str],
}

impl Word {
    /// How well the word is met by a text, 0 to 1.
    fn hit(&self, text: &HashSet<String>) -> f64 {
        if text.contains(&self.stem) {
            return 1.0;
        }
        if self.same.iter().any(|s| text.contains(*s)) {
            return 0.85;
        }
        if self.stem.len() >= 4 && text.iter().any(|t| t.starts_with(&self.stem)) {
            return 0.7;
        }
        0.0
    }
}

fn words(q: &str) -> Vec<Word> {
    let mut seen = HashSet::new();
    let split = |keep_all: bool| -> Vec<String> {
        q.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            // a year is a time, not a thing
            .filter(|w| {
                !w.is_empty()
                    && (keep_all
                        || !STOP.contains(w)
                            && !(w.len() == 4
                                && (w.starts_with("19") || w.starts_with("20"))
                                && w.bytes().all(|b| b.is_ascii_digit())))
            })
            .map(str::to_owned)
            .collect()
    };
    let mut given = split(false);
    if given.is_empty() {
        given = split(true);
    }
    given
        .into_iter()
        .filter_map(|given| {
            let stem = stem(&given);
            seen.insert(stem.clone()).then(|| Word {
                same: SAME
                    .iter()
                    .find(|(w, _)| *w == stem)
                    .map_or(&[], |(_, s)| *s),
                given,
                stem,
                place: false,
            })
        })
        .take(MAX_WORDS)
        .collect()
}

/// The best of the places a word was met in, and a little for each other one.
fn best(hits: &[f64]) -> f64 {
    let top = hits.iter().copied().fold(0.0, f64::max);
    top + 0.1 * (hits.iter().sum::<f64>() - top)
}

/// Long names match more words by chance.
fn brevity(words: usize) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let w = words as f64;
    1.0 - (0.008 * w).min(0.25)
}

/// A scored item: every word met, its score, and the item.
struct Hit<T> {
    all: bool,
    score: f64,
    item: T,
}

/// Keeps the items with every word, or the nearest ones when there are none.
fn keep<T>(hits: &mut Vec<Hit<T>>, exact: bool) {
    if exact {
        hits.retain(|h| h.all);
    } else {
        let top = hits.iter().map(|h| h.score).fold(0.0, f64::max);
        hits.retain(|h| h.score > 0.0 && h.score >= top * 0.6);
    }
}

fn order<T, K: Ord>(hits: &mut [Hit<T>], tie: impl Fn(&T) -> K) {
    hits.sort_by(|a, b| {
        // scores that differ by rounding only are ties
        let r = |s: f64| (s * 1e6).round();
        r(b.score)
            .total_cmp(&r(a.score))
            .then_with(|| tie(&a.item).cmp(&tie(&b.item)))
    });
}

/// Searches the catalogue. An empty question lists everything in id order.
#[must_use]
pub fn search(cat: &Catalog, f: &SearchQuery) -> SearchResult {
    let limit = f.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let mut words = words(&f.q);
    // a district is named when every word of its name is there
    let places: Vec<PlaceNamed> = cat
        .districts
        .iter()
        .filter(|(_, name)| {
            let n = place_stems(name);
            !n.is_empty() && n.iter().all(|s| words.iter().any(|w| w.stem == *s))
        })
        .map(|(geo, name)| PlaceNamed {
            geo: geo.clone(),
            name: name.clone(),
        })
        .collect();
    if words.iter().any(|w| {
        !places
            .iter()
            .any(|p| place_stems(&p.name).contains(&w.stem))
    }) {
        for w in &mut words {
            w.place = places
                .iter()
                .any(|p| place_stems(&p.name).contains(&w.stem));
        }
    }
    let words = words;
    let indicators = catalogue::indicators(
        cat,
        &IndicatorFilter {
            theme: f.theme.clone(),
            level: f.level,
            class: f.class.clone(),
            published: f.published,
            ..IndicatorFilter::default()
        },
    );
    let datasets = catalogue::datasets(
        cat,
        &DatasetFilter {
            theme: f.theme.clone(),
            level: f.level,
            indicator_class: f.class.clone(),
            published: f.published,
            ..DatasetFilter::default()
        },
    );
    if words.is_empty() {
        return SearchResult {
            query: f.q.clone(),
            exact: true,
            not_found: Vec::new(),
            places,
            series: Vec::new(),
            totals: SearchTotals {
                series: 0,
                indicators: indicators.len(),
                datasets: datasets.len(),
            },
            indicators: indicators
                .into_iter()
                .take(limit)
                .map(|i| catalogue::indicator_summary(cat, i))
                .collect(),
            datasets: datasets.into_iter().take(limit).collect(),
        };
    }

    // what each dataset says of itself
    let about: HashMap<String, (HashSet<String>, HashSet<String>)> = datasets
        .iter()
        .map(|d| {
            (
                d.id.clone(),
                (
                    stems(&format!("{} {}", d.title, d.id)),
                    stems(&d.description),
                ),
            )
        })
        .collect();
    let none = (HashSet::new(), HashSet::new());

    // each word against the indicator itself, and against the names of its codes
    let mut names: HashMap<(&str, &str), (Vec<f64>, usize)> = HashMap::new();
    let mut code_hits = |list: &'_ str, code: &'_ str| -> (Vec<f64>, usize) {
        let Some((list, codes)) = cat.series.codes.get_key_value(list) else {
            let t = stems(code);
            return (words.iter().map(|w| 0.8 * w.hit(&t)).collect(), t.len());
        };
        let Some((code, label)) = codes.get_key_value(code) else {
            let t = stems(code);
            return (words.iter().map(|w| 0.8 * w.hit(&t)).collect(), t.len());
        };
        names
            .entry((list.as_str(), code.as_str()))
            .or_insert_with(|| {
                let (l, c) = (stems(label), stems(code));
                (
                    words
                        .iter()
                        .map(|w| best(&[w.hit(&l), 0.8 * w.hit(&c)]))
                        .collect(),
                    l.len(),
                )
            })
            .clone()
    };

    struct Found<'a> {
        i: &'a IndicatorInfo,
        base: Vec<f64>,
        size: usize,
        /// Its series: how they met each word, the length of the name, and
        /// how many of their codes nobody asked for.
        series: Vec<(&'a SeriesInfo, Vec<f64>, usize, usize)>,
    }
    let found: Vec<Found> = indicators
        .iter()
        .map(|&i| {
            let (label, id) = (stems(&i.label), stems(&i.id));
            let (title, text) = about.get(i.dataset_id.as_str()).unwrap_or(&none);
            let base: Vec<f64> = words
                .iter()
                .map(|w| {
                    best(&[
                        w.hit(&label),
                        0.7 * w.hit(&id),
                        0.6 * w.hit(title),
                        0.25 * w.hit(text),
                    ])
                })
                .collect();
            let lists = cat.series.lists.get(&i.id);
            let series = cat
                .series
                .of
                .get(&i.id)
                .into_iter()
                .flatten()
                .map(|s| {
                    let mut met = vec![0.0_f64; words.len()];
                    let mut size = label.len();
                    let mut extra = 0;
                    for (d, c) in cat
                        .dims
                        .text(s.dims_key)
                        .unwrap_or_default()
                        .split(';')
                        .filter_map(|p| p.split_once('='))
                    {
                        let list = lists.and_then(|l| l.get(d)).map_or(d, String::as_str);
                        let (mut hits, n) = code_hits(list, c);
                        // "current prices" says how GDP is counted, not what a thing costs
                        if d == "price_basis" {
                            for (h, w) in hits.iter_mut().zip(&words) {
                                if w.stem == "price" {
                                    *h = 0.0;
                                }
                            }
                        }
                        size += n;
                        if c != "total" && c != "all" && hits.iter().all(|h| *h <= 0.0) {
                            extra += 1;
                        }
                        for (m, h) in met.iter_mut().zip(hits) {
                            *m = m.max(h);
                        }
                    }
                    (s, met, size, extra)
                })
                .collect();
            Found {
                i,
                base,
                size: label.len(),
                series,
            }
        })
        .collect();

    // a word few indicators know weighs more than one that half of them know
    #[allow(clippy::cast_precision_loss)]
    let weights: Vec<f64> = (0..words.len())
        .map(|k| {
            let df = found
                .iter()
                .filter(|f| f.base[k] >= 0.3 || f.series.iter().any(|s| s.1[k] > 0.0))
                .count();
            let rare = (1.0 + (1.0 + found.len() as f64) / (1.0 + df as f64)).ln();
            if words[k].place || MEASURE.contains(&words[k].stem.as_str()) {
                0.3 * rare
            } else {
                rare
            }
        })
        .collect();
    let score = |met: &[f64], size: usize| {
        met.iter().zip(&weights).map(|(m, w)| m * w).sum::<f64>() * brevity(size)
    };
    let all = |met: &[f64]| met.iter().zip(&words).all(|(m, w)| *m > 0.0 || w.place);

    let mut series: Vec<Hit<(&IndicatorInfo, &SeriesInfo)>> = Vec::new();
    let root = cat.profile.as_deref().map(|p| p.admin.root().to_owned());
    let mut inds: Vec<Hit<&IndicatorInfo>> = Vec::new();
    let mut of_dataset: HashMap<&str, Vec<f64>> = HashMap::new();
    for f in &found {
        // the indicator as a whole: every word met by it or by any of its codes
        let mut met = f.base.clone();
        for (s, codes, size, extra) in &f.series {
            for (m, c) in met.iter_mut().zip(codes) {
                *m = m.max(0.9 * c);
            }
            let both: Vec<f64> = f
                .base
                .iter()
                .zip(codes)
                .map(|(b, c)| best(&[*b, *c]))
                .collect();
            // one market or one country of many is not what "price" asks for
            #[allow(clippy::cast_precision_loss)]
            let wide = (1.0 - 0.06 * *extra as f64).max(0.7)
                * if root.as_deref() == Some(s.geo.as_str()) {
                    1.0
                } else {
                    0.95
                };
            series.push(Hit {
                all: all(&both),
                score: score(&both, *size) * wide,
                item: (f.i, s),
            });
        }
        let d = of_dataset
            .entry(f.i.dataset_id.as_str())
            .or_insert_with(|| vec![0.0; words.len()]);
        for (x, m) in d.iter_mut().zip(&met) {
            *x = x.max(0.8 * m);
        }
        inds.push(Hit {
            all: all(&met),
            score: score(&met, f.size),
            item: f.i,
        });
    }
    let mut sets: Vec<Hit<CatalogEntry>> = datasets
        .into_iter()
        .map(|d| {
            let (title, text) = about.get(d.id.as_str()).unwrap_or(&none);
            let inner = of_dataset.get(d.id.as_str());
            let met: Vec<f64> = words
                .iter()
                .enumerate()
                .map(|(k, w)| best(&[w.hit(title), 0.4 * w.hit(text), inner.map_or(0.0, |v| v[k])]))
                .collect();
            (met, title.len(), d)
        })
        .map(|(met, size, item)| Hit {
            all: all(&met),
            score: score(&met, size),
            item,
        })
        .collect();

    let not_found: Vec<String> = words
        .iter()
        .enumerate()
        .filter(|(k, w)| {
            !w.place
                && found
                    .iter()
                    .all(|f| f.base[*k] <= 0.0 && f.series.iter().all(|s| s.1[*k] <= 0.0))
                && !about
                    .values()
                    .any(|(t, d)| w.hit(t) > 0.0 || w.hit(d) > 0.0)
        })
        .map(|(_, w)| w.given.clone())
        .collect();
    // "crime rate" without data on crime: every rate would be the wrong one
    if !not_found.is_empty()
        && words
            .iter()
            .all(|w| w.place || not_found.contains(&w.given) || MEASURE.contains(&w.stem.as_str()))
    {
        series.clear();
        inds.clear();
        sets.clear();
    }
    let exact =
        series.iter().any(|h| h.all) || inds.iter().any(|h| h.all) || sets.iter().any(|h| h.all);
    keep(&mut series, exact);
    keep(&mut inds, exact);
    keep(&mut sets, exact);
    let published = |d: &str| cat.datasets.get(d).is_some_and(|d| d.current.is_some());
    // equal matches: what is still updated before what stopped, official
    // first, the newest edition of a forecast before the ones it replaces
    order(&mut series, |(i, s)| {
        let text = cat.dims.text(s.dims_key).unwrap_or_default();
        let edition = text
            .split(';')
            .find_map(|p| {
                p.strip_prefix("edition=")
                    .or_else(|| p.strip_prefix("vintage="))
            })
            .unwrap_or_default()
            .to_owned();
        (
            Reverse(s.last),
            i.class != "official",
            Reverse(edition),
            i.id.clone(),
            s.dims_key,
        )
    });
    order(&mut inds, |i| {
        (
            !published(&i.dataset_id),
            i.class != "official",
            i.id.clone(),
        )
    });
    order(&mut sets, |d| (!d.published, d.id.clone()));

    let totals = SearchTotals {
        series: series.len(),
        indicators: inds.len(),
        datasets: sets.len(),
    };
    let mut listed: HashMap<&str, usize> = HashMap::new();
    SearchResult {
        query: f.q.clone(),
        exact,
        not_found,
        places,
        series: series
            .iter()
            .filter(|h| {
                let n = listed.entry(h.item.0.id.as_str()).or_default();
                *n += 1;
                *n <= PER_INDICATOR
            })
            .take(limit)
            .map(|h| series_ref(cat, h.item.0, h.item.1))
            .collect(),
        indicators: inds
            .iter()
            .take(limit)
            .map(|h| catalogue::indicator_summary(cat, h.item))
            .collect(),
        datasets: sets.into_iter().take(limit).map(|h| h.item).collect(),
        totals,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_of_what_people_type() {
        for (w, s) in [
            ("potatoes", "potato"),
            ("prices", "price"),
            ("houses", "house"),
            ("expenses", "expense"),
            ("currencies", "currency"),
            ("taxes", "tax"),
            ("rates", "rate"),
            ("gas", "gas"),
            ("census", "census"),
            ("business", "business"),
            ("usd", "usd"),
        ] {
            assert_eq!(stem(w), s, "{w}");
        }
    }

    #[test]
    fn a_question_keeps_its_telling_words() {
        let w: Vec<String> = words("What is the price of potatoes in Sri Lanka?")
            .into_iter()
            .map(|w| w.stem)
            .collect();
        assert_eq!(w, ["price", "potato"]);
        // nothing but small words: they are what is asked
        assert_eq!(words("all data").len(), 2);
    }

    #[test]
    fn measures_and_small_words_are_stems() {
        for w in MEASURE {
            assert_eq!(&stem(w), w);
        }
        let w: Vec<String> = words("What will happen to inflation in 2027?")
            .into_iter()
            .map(|w| w.stem)
            .collect();
        assert_eq!(w, ["inflation"]);
    }

    #[test]
    fn same_words_are_stems() {
        for (w, same) in SAME {
            assert_eq!(&stem(w), w);
            for s in *same {
                assert_eq!(&stem(s), s, "{w}");
            }
        }
    }

    #[test]
    fn rent_is_not_in_current() {
        let w = words("rent");
        assert!(w[0].hit(&stems("GDP, current prices")) <= 0.0);
        assert!(w[0].hit(&stems("House rents")) > 0.9);
    }
}

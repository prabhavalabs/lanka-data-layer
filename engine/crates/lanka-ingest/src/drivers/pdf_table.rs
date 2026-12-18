//! `pdf_table`: text-layer PDF tables read through registry templates
//! (03 §2.2, §3). Class B: every version goes to review with an evidence
//! sheet.
//!
//! ```yaml
//! source: dcs-statistical-abstract
//! driver: pdf_table
//! version: 1.0.0
//! discover:
//!   files:
//!     - { key: abstract-2025-2.1a, url: https://www.statistics.gov.lk/abstract2025/CHAP2/2.1a.pdf, edition: "2025" }
//! extract:
//!   tables:
//!     - { id: t2_1a, file: abstract-2025-2.1a, template: dcs-statistical-abstract/table-2.1a-midyear-population-district }
//! standardise:
//!   dataset: dcs-midyear-population-district
//!   vintage: "Statistical Abstract {edition}"
//!   outputs:
//!     - table: t2_1a
//!       indicator: pop.midyear_district
//!       geo: { from_label: { level: 2, root: ["Sri Lanka"] } }
//!       period: { from_header: year }
//!       columns: { total_2024: { sex: total }, male_2024: { sex: male } }
//!       scale: 1000
//!       status: { header_markers: { "(1)": provisional } }
//! ```
//!
//! A publication that issues a new file every week is found from its listing
//! page instead of a fixed URL:
//!
//! ```yaml
//! discover:
//!   kind: listing_page
//!   page: https://www.dengue.health.gov.lk/weekly-report/
//!   links:
//!     - key: weekly
//!       pattern: 'Weekly-Dengue-Update-(\d{4})-Week-(\d{1,2})[^/]*\.pdf$'   # regex on the absolute URL
//!       edition: "{1}-W{2:02}"                                              # numbered capture groups; {n:02} zero-pads
//!       latest: 4                                                           # newest editions kept (default 1)
//! extract:
//!   tables:
//!     - { id: t1, file: weekly, template: ndcu-dengue/weekly-update-table-1-district-cases }
//! ```
//!
//! Each kept link is a file keyed `<key>-<edition>` (a reissue of the same
//! edition under another name keeps the greatest URL). A table whose `file` is
//! a link key is read from every such file; its cells carry the table id
//! `<id>@<edition>`, and the edition selects the template edition and, with
//! `period: { from_edition: true }`, the period. The newest file must read
//! cleanly; an older one whose layout the template does not read is skipped
//! with a warning. With `--from DIR` the files are `DIR/<key>-<edition>.pdf`.
//!
//! An output may name its own `dataset` (default `standardise.dataset`), so one
//! publication feeds several datasets; each dataset is one output of the run.
//! `geo.from_label.level` 2 uses the census district index, any other level the
//! registry's unit names (+ reviewed aliases); `skip` drops labels that are not units.
//!
//! Extract: the sandbox reads the text layer (`pdftotext -bbox-layout`),
//! the template locates and reads the table, the template checks run and a
//! failure fails the extract. One `cells` extract holds every table: per
//! table a header row (`r = 0`: header text as printed, `col_header` = the
//! column key) and one row per data line (`c = 0` the label, then one cell
//! per printed token with page and bbox, reader `pdftotext`).
//!
//! Standardise maps (row, column) cells to observations: geography from the
//! row label (name → p-code through `geo.units` and the reviewed alias list)
//! or fixed; period from the column header, the row label or fixed; dims from
//! the column and row maps; `scale` applies the table's unit multiplier.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use lanka_core::{Basis, Flags, Method, Status};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::connector::{
    Candidate, CellProv, Connector, DiscoverCtx, Discovery, ExtractCtx, Fetched, ObsRow,
    OutputHeader, OutputKind, OutputSink, StdCtx, UnitRef, dims_key,
};
use crate::connectors::dcs_census::NameIndex;
use crate::extract::{Cell, CellType, ExtractOut, ExtractRef};
use crate::registry::{ConnectorSpec, Loaded};
use crate::template::{self, Template, Value, failed_summary, norm};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub source: String,
    pub driver: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    pub discover: DiscoverSpec,
    pub extract: ExtractSpec,
    pub standardise: StdSpec,
    #[serde(default)]
    pub expect: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverSpec {
    /// `listing_page` when the files are found from a page; absent = `static`.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub files: Vec<FileSpec>,
    /// The listing page (`kind: listing_page`).
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub links: Vec<ListingLink>,
}

/// One kind of file linked from a listing page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListingLink {
    pub key: String,
    /// Regex on the absolute link URL; numbered capture groups feed `edition`.
    pub pattern: String,
    /// Edition label from the capture groups: `{1}`, `{2:02}` (zero-padded).
    pub edition: String,
    /// How many of the newest editions to keep.
    #[serde(default = "one_usize")]
    pub latest: usize,
}

const fn one_usize() -> usize {
    1
}

/// `{1}-W{2:02}` with the capture groups of a match.
fn render_edition(tpl: &str, group: &dyn Fn(usize) -> Option<String>) -> Result<String> {
    let mut out = String::new();
    let mut rest = tpl;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let j = rest[i..]
            .find('}')
            .with_context(|| format!("edition {tpl:?}: unclosed {{"))?;
        let spec = &rest[i + 1..i + j];
        let (n, pad) = match spec.split_once(':') {
            Some((n, p)) => (n, p.trim_start_matches('0').parse::<usize>().ok()),
            None => (spec, None),
        };
        let n: usize = n
            .parse()
            .with_context(|| format!("edition {tpl:?}: {{{spec}}} is not a group number"))?;
        let g =
            group(n).with_context(|| format!("edition {tpl:?}: the pattern has no group {n}"))?;
        match pad {
            Some(w) => out.push_str(&format!("{g:0>w$}")),
            None => out.push_str(&g),
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSpec {
    pub key: String,
    pub url: String,
    /// Edition label (selects the template edition).
    #[serde(default)]
    pub edition: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtractSpec {
    pub tables: Vec<TableSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableSpec {
    pub id: String,
    /// `discover.files[].key`.
    pub file: String,
    /// `registry/templates/<template>.yaml`.
    pub template: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StdSpec {
    pub dataset: String,
    #[serde(default)]
    pub vintage: Option<String>,
    pub outputs: Vec<OutSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelGeo {
    /// Admin level of the printed names.
    pub level: i16,
    /// Labels meaning the whole country.
    #[serde(default)]
    pub root: Vec<String>,
    /// Labels that are not units (reporting areas, notes): rows dropped.
    #[serde(default)]
    pub skip: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeoSel {
    /// `root` or a code.
    #[serde(default)]
    pub fixed: Option<String>,
    #[serde(default)]
    pub from_label: Option<LabelGeo>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PeriodParse {
    /// The first four-digit year in the text.
    Year,
    /// "End June 2026" → `2026-Q2` (the quarter a month falls in).
    QuarterEnd,
    /// "2026 January" → `2026-01`; a label with only a month name takes the
    /// year of the nearest row above that printed one (from_label only).
    Month,
    /// "2024Q2" / "2024 Q2" → `2024-Q2`.
    Quarter,
    /// "2025 H2" or "second half of 2025" → `2025-H2`.
    HalfYear,
    /// `from_label` only: rows labelled by month name alone, in calendar
    /// order and ending in the month the file's edition ends (`2026-Q2` →
    /// June 2026): years are assigned walking up from the last row.
    RollingMonth,
}

/// Months of rows labelled by month name only ("October", "November", …),
/// ending in the last month of `edition` (`YYYY-Qn`, `YYYY-Hn`, `YYYY-MM`).
pub fn rolling_months(labels: &[&str], edition: &str) -> Result<Vec<String>> {
    let e = edition.trim();
    let year: i32 = e
        .get(..4)
        .and_then(|y| y.parse().ok())
        .with_context(|| format!("edition {e:?} has no leading year"))?;
    let rest = e.get(4..).unwrap_or("").trim_start_matches('-');
    let end_month: usize = match rest.chars().next() {
        Some('Q') => rest[1..].parse::<usize>().map(|q| q * 3).ok(),
        Some('H') => rest[1..].parse::<usize>().map(|h| h * 6).ok(),
        Some(c) if c.is_ascii_digit() => rest.parse().ok(),
        _ => None,
    }
    .filter(|m| (1..=12).contains(m))
    .with_context(|| format!("edition {e:?}: expected YYYY-Qn, YYYY-Hn or YYYY-MM"))?;
    let month_of = |l: &str| {
        let lower = l.to_ascii_lowercase();
        lower
            .split(|c: char| !c.is_ascii_alphabetic())
            .find_map(|w| MONTHS.iter().position(|m| w.len() >= 3 && w.starts_with(m)))
            .map(|i| i + 1)
            .with_context(|| format!("row label {l:?} is not a month"))
    };
    let months: Vec<usize> = labels.iter().map(|l| month_of(l)).collect::<Result<_>>()?;
    let Some(&last) = months.last() else {
        return Ok(Vec::new());
    };
    ensure!(
        last == end_month,
        "the last row is month {last}, the edition {e:?} ends in month {end_month}"
    );
    let mut out = vec![String::new(); months.len()];
    let mut y = year;
    for i in (0..months.len()).rev() {
        if i + 1 < months.len() && months[i] >= months[i + 1] {
            y -= 1;
        }
        out[i] = format!("{y:04}-{:02}", months[i]);
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeriodSel {
    #[serde(default)]
    pub from_header: Option<PeriodParse>,
    #[serde(default)]
    pub from_label: Option<PeriodParse>,
    #[serde(default)]
    pub fixed: Option<String>,
    /// The file's edition label is the period (`edition: "2026-Q2"` for a
    /// quarterly bulletin whose table prints no date).
    #[serde(default)]
    pub from_edition: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusSel {
    #[serde(default)]
    pub default: Option<Status>,
    /// Marker in the column header text → status.
    #[serde(default)]
    pub header_markers: BTreeMap<String, Status>,
    /// Marker in the row label → status.
    #[serde(default)]
    pub label_markers: BTreeMap<String, Status>,
}

pub type DimMap = BTreeMap<String, String>;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutSpec {
    pub table: String,
    /// Default: `standardise.dataset`.
    #[serde(default)]
    pub dataset: Option<String>,
    pub indicator: String,
    pub geo: GeoSel,
    pub period: PeriodSel,
    /// Column key → dims (`{}` for none).
    pub columns: BTreeMap<String, DimMap>,
    /// Row reference (`"Label"`, `"Label#2"`) → dims; absent = every row.
    #[serde(default)]
    pub rows: Option<BTreeMap<String, DimMap>>,
    /// Dims read from the row labels themselves, for a long table whose rows
    /// are numbered heads under section and block rows (excludes `rows`).
    #[serde(default)]
    pub rows_from_label: Option<RowRules>,
    /// Multiplier from the printed unit to the indicator's unit.
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub status: StatusSel,
}

const fn one() -> f64 {
    1.0
}

/// How the label of a row gives its dims (`rows_from_label`).
///
/// A row whose label (letters and digits only, case-insensitive) equals one
/// of a `lines` rule's `labels` is a section or block row: its `set` dims
/// hold for the rows that follow, until another rule sets them again, and
/// the row itself carries `set` plus `dims`. Any other row must match
/// `head.pattern` (the head number is its first capture group, zero-padded
/// to `pad` digits) and carries the current `set` plus `{head.dim: number}`.
/// A label that is neither is an error: no row is dropped unseen.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowRules {
    pub head: HeadRule,
    #[serde(default)]
    pub lines: Vec<LineRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadRule {
    /// Regex on the label; group 1 is the head number.
    pub pattern: String,
    pub dim: String,
    /// Zero-pad the number (after stripping its leading zeros) to this many digits.
    #[serde(default)]
    pub pad: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineRule {
    pub labels: Vec<String>,
    #[serde(default)]
    pub set: DimMap,
    #[serde(default)]
    pub dims: DimMap,
}

impl RowRules {
    /// Dims of each row of a table, in order.
    pub fn dims_of(&self, labels: &[&str]) -> Result<Vec<DimMap>> {
        let head = regex::Regex::new(&self.head.pattern).context("rows_from_label.head.pattern")?;
        let mut set = DimMap::new();
        let mut out = Vec::with_capacity(labels.len());
        for label in labels {
            let n = norm(label);
            if let Some(rule) = self
                .lines
                .iter()
                .find(|r| r.labels.iter().any(|l| norm(l) == n))
            {
                for (k, v) in &rule.set {
                    set.insert(k.clone(), v.clone());
                }
                let mut dims = set.clone();
                dims.extend(rule.dims.iter().map(|(k, v)| (k.clone(), v.clone())));
                out.push(dims);
            } else if let Some(num) = head
                .captures(label)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim_start_matches('0'))
            {
                let mut dims = set.clone();
                dims.insert(
                    self.head.dim.clone(),
                    format!("{num:0>width$}", width = self.head.pad),
                );
                out.push(dims);
            } else {
                bail!(
                    "row {label:?} is neither a head (pattern {:?}) nor a listed section or block row",
                    self.head.pattern
                );
            }
        }
        Ok(out)
    }
}

/// The `pdf_table` driver for one source.
#[derive(Debug, Clone)]
pub struct PdfTable {
    spec: Spec,
    templates: HashMap<String, Template>,
    /// Connector spec + every template it uses.
    sha256: [u8; 32],
}

/// The newest `latest` (edition, absolute URL) pairs of a listing page's
/// links that match `link.pattern`. Several links for one edition (an issue
/// reissued under a longer name, `-1`, `_edited`) keep the one in the latest
/// upload folder, then the longest file name.
fn listing_editions(html: &str, page: &str, link: &ListingLink) -> Result<Vec<(String, String)>> {
    let rx =
        regex::Regex::new(&link.pattern).with_context(|| format!("links[{}].pattern", link.key))?;
    let base = reqwest::Url::parse(page).context("discover.page")?;
    let doc = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse("a[href]").map_err(|e| anyhow::anyhow!("selector: {e}"))?;
    let rank = |u: &str| {
        let (dir, name) = u.rsplit_once('/').unwrap_or(("", u));
        (dir.to_owned(), name.len(), name.to_owned())
    };
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for a in doc.select(&sel) {
        let Some(url) = a
            .value()
            .attr("href")
            .and_then(|h| base.join(h.trim()).ok())
            .map(|u| u.to_string())
        else {
            continue;
        };
        let Some(c) = rx.captures(&url) else { continue };
        let edition = render_edition(&link.edition, &|i| c.get(i).map(|m| m.as_str().to_owned()))?;
        match found.get(&edition) {
            Some(cur) if rank(cur) >= rank(&url) => {}
            _ => {
                found.insert(edition, url);
            }
        }
    }
    Ok(found.into_iter().rev().take(link.latest).collect())
}

/// Reader recorded on text-layer cells.
pub const READER: &str = "pdftotext";

/// Reader recorded on cells read by OCR (a book printed without a text
/// layer). Class C: an extract made of these needs per-cell sign-off.
pub const OCR_READER: &str = "ocr";

impl PdfTable {
    pub fn from_spec(l: &Loaded<ConnectorSpec>) -> Result<Self> {
        let spec: Spec = serde_json::from_value(l.json.clone())
            .with_context(|| format!("{}: invalid pdf_table spec", l.path.display()))?;
        let root = l
            .path
            .parent()
            .and_then(Path::parent)
            .context("connector spec outside a registry")?;
        Self::new(spec, l.sha256, root)
    }

    pub fn new(spec: Spec, spec_sha: [u8; 32], registry_root: &Path) -> Result<Self> {
        let mut h = Sha256::new();
        h.update(spec_sha);
        let mut templates = HashMap::new();
        let mut ids: Vec<&str> = spec
            .extract
            .tables
            .iter()
            .map(|t| t.template.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            let (t, sha) = template::load(registry_root, id)?;
            h.update(id.as_bytes());
            h.update(sha);
            templates.insert(id.to_owned(), t);
        }
        match spec.discover.kind.as_deref() {
            None | Some("static") => ensure!(
                !spec.discover.files.is_empty() && spec.discover.links.is_empty(),
                "pdf_table: static discovery needs discover.files (and no links)"
            ),
            Some("listing_page") => {
                ensure!(
                    spec.discover.page.is_some() && !spec.discover.links.is_empty(),
                    "pdf_table: listing_page discovery needs discover.page and discover.links"
                );
                for l in &spec.discover.links {
                    let rx = regex::Regex::new(&l.pattern)
                        .with_context(|| format!("links[{}].pattern", l.key))?;
                    ensure!(l.latest >= 1, "links[{}].latest must be at least 1", l.key);
                    // The edition template must only name groups the pattern has.
                    let n = rx.captures_len();
                    render_edition(&l.edition, &|i| (i >= 1 && i < n).then(|| "0".to_owned()))
                        .with_context(|| format!("links[{}].edition", l.key))?;
                }
            }
            Some(k) => bail!("pdf_table: unknown discover.kind {k:?}"),
        }
        for t in &spec.extract.tables {
            ensure!(
                spec.discover.files.iter().any(|f| f.key == t.file)
                    || spec.discover.links.iter().any(|l| l.key == t.file),
                "table {}: no file or link {:?} in discover",
                t.id,
                t.file
            );
        }
        for o in &spec.standardise.outputs {
            ensure!(
                spec.extract.tables.iter().any(|t| t.id == o.table),
                "output {}: unknown table {:?}",
                o.indicator,
                o.table
            );
            let g = &o.geo;
            ensure!(
                g.fixed.is_some() != g.from_label.is_some(),
                "output {}: geo needs exactly one of fixed, from_label",
                o.indicator
            );
            let p = &o.period;
            ensure!(
                usize::from(p.from_header.is_some())
                    + usize::from(p.from_label.is_some())
                    + usize::from(p.fixed.is_some())
                    + usize::from(p.from_edition)
                    == 1,
                "output {}: period needs exactly one of from_header, from_label, fixed, from_edition",
                o.indicator
            );
            ensure!(
                o.scale.is_finite() && o.scale > 0.0,
                "output {}: bad scale",
                o.indicator
            );
            if let Some(r) = &o.rows_from_label {
                ensure!(
                    o.rows.is_none(),
                    "output {}: rows and rows_from_label are exclusive",
                    o.indicator
                );
                let rx = regex::Regex::new(&r.head.pattern).with_context(|| {
                    format!("output {}: rows_from_label.head.pattern", o.indicator)
                })?;
                ensure!(
                    rx.captures_len() >= 2,
                    "output {}: rows_from_label.head.pattern needs a capture group for the head number",
                    o.indicator
                );
            }
        }
        Ok(Self {
            spec,
            templates,
            sha256: h.finalize().into(),
        })
    }

    #[must_use]
    pub const fn spec(&self) -> &Spec {
        &self.spec
    }

    /// The template of a table id (`id` or `id@edition` for a listing).
    #[must_use]
    pub fn template_of(&self, table_id: &str) -> Option<(&TableSpec, &Template)> {
        let id = table_id.split_once('@').map_or(table_id, |(i, _)| i);
        let t = self.spec.extract.tables.iter().find(|t| t.id == id)?;
        Some((t, self.templates.get(&t.template)?))
    }

    /// `discover` for `kind: listing_page`: the newest `latest` editions of
    /// each link kind found on the page (or, with `--from DIR`, in the dir).
    async fn discover_listing(&self, ctx: &DiscoverCtx<'_>) -> Result<Discovery> {
        let d = &self.spec.discover;
        let page = d.page.as_deref().context("discover.page")?;
        let html = if ctx.opts.from_dir.is_none() {
            ctx.http
                .get(page)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .with_context(|| format!("GET {page}"))?
                .text()
                .await
                .with_context(|| format!("reading {page}"))?
        } else {
            String::new()
        };
        let mut candidates = Vec::new();
        for l in &d.links {
            let found: Vec<(String, String)> = if let Some(dir) = &ctx.opts.from_dir {
                // Fixtures: `DIR/<key>-<edition>.pdf`, newest edition first.
                let prefix = format!("{}-", l.key);
                let mut v: Vec<(String, String)> = Vec::new();
                for e in
                    std::fs::read_dir(dir).with_context(|| format!("--from {}", dir.display()))?
                {
                    let name = e?.file_name().to_string_lossy().into_owned();
                    if let Some(ed) = name
                        .strip_prefix(&prefix)
                        .and_then(|n| n.strip_suffix(".pdf"))
                    {
                        v.push((ed.to_owned(), format!("{page}#{name}")));
                    }
                }
                v.sort_by(|a, b| b.0.cmp(&a.0));
                v.truncate(l.latest);
                v
            } else {
                listing_editions(&html, page, l)?
            };
            ensure!(
                !found.is_empty(),
                "listing page {page}: no link matches {:?}",
                l.pattern
            );
            for (edition, url) in found {
                let key = format!("{}-{edition}", l.key);
                let local_path = ctx
                    .opts
                    .from_dir
                    .as_ref()
                    .map(|dir| dir.join(format!("{key}.pdf")));
                candidates.push(Candidate {
                    key,
                    url,
                    local_path,
                    media_type: Some("application/pdf".to_owned()),
                    edition: Some(edition),
                    ..Candidate::default()
                });
            }
        }
        let mut h = Sha256::new();
        for c in &candidates {
            h.update(c.url.as_bytes());
            h.update([0]);
        }
        Ok(Discovery {
            candidates,
            fingerprint: ctx.opts.from_dir.is_none().then(|| h.finalize().into()),
            ..Discovery::default()
        })
    }

    /// The file edition of a table id: the `@edition` of a listing table,
    /// else the edition of its static file.
    #[must_use]
    pub fn table_edition(&self, table_id: &str) -> Option<String> {
        if let Some((_, e)) = table_id.split_once('@') {
            return Some(e.to_owned());
        }
        let (t, _) = self.template_of(table_id)?;
        self.file(&t.file).and_then(|f| f.edition.clone())
    }

    fn file(&self, key: &str) -> Option<&FileSpec> {
        self.spec.discover.files.iter().find(|f| f.key == key)
    }

    /// Edition label of a discovered file.
    #[must_use]
    pub fn file_edition(&self, key: &str) -> Option<&str> {
        self.file(key).and_then(|f| f.edition.as_deref())
    }
}

/// Rebuilds a [`template::Table`] from extract cells, so template checks can
/// be re-run on a stored extract (evidence sheets) exactly as at extraction.
#[must_use]
pub fn table_from_cells(cells: &[Cell], table_id: &str, ed: &template::Edition) -> template::Table {
    let mine: Vec<&Cell> = cells.iter().filter(|c| c.table_id == table_id).collect();
    let mut headers: Vec<(u32, template::THeader)> = mine
        .iter()
        .filter(|c| c.r == 0)
        .map(|c| {
            (
                c.c,
                template::THeader {
                    key: c.col_header.clone().unwrap_or_default(),
                    text: c.text.clone(),
                    page: c.page.and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
                    bbox: c.bbox.unwrap_or([0.0; 4]),
                },
            )
        })
        .collect();
    headers.sort_by_key(|h| h.0);
    let mut rows: BTreeMap<u32, template::TRow> = BTreeMap::new();
    for c in mine.iter().filter(|c| c.r > 0) {
        let page = c.page.and_then(|p| u32::try_from(p).ok()).unwrap_or(0);
        let row = rows.entry(c.r).or_insert_with(|| template::TRow {
            label: String::new(),
            label_page: page,
            label_bbox: [0.0; 4],
            cells: BTreeMap::new(),
        });
        if c.c == 0 {
            row.label.clone_from(&c.text);
            row.label_page = page;
            row.label_bbox = c.bbox.unwrap_or([0.0; 4]);
        } else if let Some(k) = &c.col_header {
            row.cells.insert(
                k.clone(),
                template::TCell {
                    text: c.text.clone(),
                    page,
                    bbox: c.bbox.unwrap_or([0.0; 4]),
                    value: ed.number.parse(&c.text),
                    conf: c.conf.filter(|_| c.reader == OCR_READER),
                },
            );
        }
    }
    template::Table {
        template_id: String::new(),
        edition_idx: 0,
        first_page: headers.first().map_or(0, |h| h.1.page),
        headers: headers.into_iter().map(|h| h.1).collect(),
        rows: rows.into_values().collect(),
    }
}

/// Template + table ids of every `pdf_table` table in a set of cells, for
/// evidence sheets.
#[must_use]
pub fn table_ids(cells: &[Cell]) -> Vec<String> {
    let mut v: Vec<String> = cells.iter().map(|c| c.table_id.clone()).collect();
    v.dedup();
    v.sort();
    v.dedup();
    v
}

/// Words of the pages an `ocr:` window names, one page at a time.
async fn ocr_words(
    sandbox: &lanka_extractd::Sandbox,
    pdf: &[u8],
    o: &template::OcrSpec,
    rotate: u16,
    dpi: u32,
    threshold: Option<u8>,
    psm: Option<u8>,
) -> Result<lanka_extractd::Words> {
    ensure!(
        o.pages[0] >= 1 && o.pages[1] >= o.pages[0] && o.pages[1] - o.pages[0] < 40,
        "ocr.pages {:?}: expected a window of at most 40 pages",
        o.pages
    );
    let mut all = lanka_extractd::Words::default();
    for page in o.pages[0]..=o.pages[1] {
        let w = sandbox
            .ocr_with(
                pdf,
                page,
                &lanka_extractd::OcrOptions {
                    dpi,
                    rotate,
                    threshold,
                    psm,
                    ..lanka_extractd::OcrOptions::default()
                },
            )
            .await
            .with_context(|| format!("OCR of page {page}"))?;
        all.pages.extend(w.pages);
        all.words.extend(w.words);
    }
    Ok(all)
}

/// The words a template reads: the text layer, or (a book without one) the
/// OCR of the window the template edition names. The second value is the
/// reader to record on the cells.
pub async fn table_words(
    sandbox: &lanka_extractd::Sandbox,
    pdf: &[u8],
    template: &Template,
    edition: Option<&str>,
) -> Result<(lanka_extractd::Words, &'static str)> {
    let (_, ed) = template.edition(edition)?;
    // An edition with an `ocr` window names the pages the table is on: read
    // only those (a book of 500 pages and hundreds of MB is not scanned whole).
    let (first, last) = ed.ocr.as_ref().map_or((0, 0), |o| (o.pages[0], o.pages[1]));
    let words = sandbox
        .pdf_words(pdf, first, last)
        .await
        .context("reading the text layer")?;
    if !words.words.is_empty() {
        return Ok((words.rotated(ed.rotate), READER));
    }
    let o = ed.ocr.as_ref().with_context(|| {
        format!(
            "{}: the PDF has no text layer (scanned or outlined glyphs): add `ocr: {{ pages: [first, last] }}` \
             to the template edition, or use `lanka extract propose` (class C)",
            template.id
        )
    })?;
    let words = ocr_words(sandbox, pdf, o, ed.rotate, o.dpi, o.threshold, o.psm).await?;
    ensure!(
        !words.words.is_empty(),
        "{}: OCR of pages {:?} found no words",
        template.id,
        o.pages
    );
    Ok((words, OCR_READER))
}

/// Reads the table of an edition: the text layer, or an OCR read; with an
/// `ocr.also` list, a majority vote among that many OCR reads. The second
/// value is the reader to record on the cells.
pub async fn read_voted(
    sandbox: &lanka_extractd::Sandbox,
    pdf: &[u8],
    template: &Template,
    edition: Option<&str>,
) -> Result<(template::Table, &'static str)> {
    let (words, reader) = table_words(sandbox, pdf, template, edition).await?;
    let first = template.read(&words, edition)?;
    let (_, ed) = template.edition(edition)?;
    let Some(o) = ed
        .ocr
        .as_ref()
        .filter(|o| reader == OCR_READER && !o.also.is_empty())
    else {
        return Ok((first, reader));
    };
    let mut tables = vec![first];
    for pass in &o.also {
        let w = ocr_words(
            sandbox,
            pdf,
            o,
            ed.rotate,
            pass.dpi,
            pass.threshold.or(o.threshold),
            pass.psm.or(o.psm),
        )
        .await?;
        let t = template.read(&w, edition).with_context(|| {
            format!(
                "OCR vote: the read at {} dpi did not give the table",
                pass.dpi
            )
        })?;
        tables.push(t);
    }
    Ok((template::vote(&tables), reader))
}

/// Reads one table: words → template → checks → cells.
pub async fn read_table(
    sandbox: &lanka_extractd::Sandbox,
    pdf: &[u8],
    template: &Template,
    edition: Option<&str>,
    table_id: &str,
    artifact_idx: u32,
) -> Result<(Vec<Cell>, Vec<template::CheckResult>)> {
    let (table, reader) = read_voted(sandbox, pdf, template, edition).await?;
    let (_, ed) = template.edition(edition)?;
    let results = table.check(ed);
    Ok((table_cells(&table, table_id, artifact_idx, reader), results))
}

/// Cells of a read table (`r = 0` headers, then rows; `c = 0` the label).
#[must_use]
pub fn table_cells(
    table: &template::Table,
    table_id: &str,
    artifact_idx: u32,
    reader: &str,
) -> Vec<Cell> {
    let mut out = Vec::new();
    let col_of: HashMap<&str, u32> = table
        .headers
        .iter()
        .enumerate()
        .map(|(i, h)| (h.key.as_str(), u32::try_from(i).unwrap_or(u32::MAX)))
        .collect();
    let base = |r: u32, c: u32| Cell {
        table_id: table_id.to_owned(),
        r,
        c,
        text: String::new(),
        vtype: CellType::String,
        page: None,
        bbox: None,
        sheet: None,
        a1: None,
        row_header: None,
        col_header: None,
        artifact_idx,
        conf: Some(1.0),
        reader: reader.to_owned(),
    };
    for (c, h) in table.headers.iter().enumerate() {
        let c = u32::try_from(c).unwrap_or(u32::MAX);
        let mut cell = base(0, c);
        cell.text.clone_from(&h.text);
        cell.page = i32::try_from(h.page).ok();
        cell.bbox = (h.bbox != [0.0; 4]).then_some(h.bbox);
        cell.col_header = Some(h.key.clone());
        out.push(cell);
    }
    let label_key = table.headers.first().map(|h| h.key.clone());
    for (i, row) in table.rows.iter().enumerate() {
        let r = u32::try_from(i + 1).unwrap_or(u32::MAX);
        let mut l = base(r, 0);
        l.text.clone_from(&row.label);
        l.page = i32::try_from(row.label_page).ok();
        l.bbox = Some(row.label_bbox);
        l.row_header = Some(row.label.clone());
        l.col_header.clone_from(&label_key);
        out.push(l);
        let mut cols: Vec<(&String, &template::TCell)> = row.cells.iter().collect();
        cols.sort_by_key(|(k, _)| col_of.get(k.as_str()).copied().unwrap_or(u32::MAX));
        for (k, tc) in cols {
            let mut cell = base(r, col_of.get(k.as_str()).copied().unwrap_or(u32::MAX));
            cell.text.clone_from(&tc.text);
            cell.vtype = if matches!(tc.value, Value::Number(_)) {
                CellType::Number
            } else {
                CellType::String
            };
            cell.page = i32::try_from(tc.page).ok();
            cell.bbox = Some(tc.bbox);
            cell.row_header = Some(row.label.clone());
            cell.col_header = Some(k.clone());
            // A text layer is exact; an OCR cell is as sure as its weakest word.
            cell.conf = if reader == OCR_READER {
                tc.conf
            } else {
                Some(1.0)
            };
            out.push(cell);
        }
    }
    out
}

/// A table as read back from extract cells.
#[derive(Debug, Default)]
pub struct CellTable<'a> {
    /// Column key → (header text, cell index).
    pub headers: BTreeMap<String, (&'a str, u32)>,
    /// Rows in order: label, label cell index, column key → cell index.
    pub rows: Vec<(&'a str, u32, BTreeMap<&'a str, u32>)>,
    pub artifact_idx: u32,
}

/// Groups the cells of one table (by `table_id`).
pub fn cell_table<'a>(cells: &'a [Cell], table_id: &str) -> Result<CellTable<'a>> {
    let mut t = CellTable::default();
    let mut rows: BTreeMap<u32, (&str, u32, BTreeMap<&str, u32>)> = BTreeMap::new();
    let mut seen = false;
    for (i, c) in cells
        .iter()
        .enumerate()
        .filter(|(_, c)| c.table_id == table_id)
    {
        let i = u32::try_from(i)?;
        seen = true;
        t.artifact_idx = c.artifact_idx;
        let key = c
            .col_header
            .as_deref()
            .context("cell without a column key")?;
        if c.r == 0 {
            t.headers.insert(key.to_owned(), (c.text.as_str(), i));
        } else if c.c == 0 {
            rows.entry(c.r)
                .or_insert_with(|| ("", 0, BTreeMap::new()))
                .0 = c.text.as_str();
            rows.entry(c.r).or_default().1 = i;
        } else {
            rows.entry(c.r)
                .or_insert_with(|| ("", 0, BTreeMap::new()))
                .2
                .insert(key, i);
        }
    }
    ensure!(seen, "table {table_id} is not in the extract");
    t.rows = rows.into_values().collect();
    Ok(t)
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// Period code from printed text.
pub fn parse_period(how: PeriodParse, text: &str) -> Result<String> {
    if how == PeriodParse::Month {
        return parse_month(text, None);
    }
    let year = text
        .split(|c: char| !c.is_ascii_digit())
        .find(|t| t.len() == 4 && (t.starts_with("19") || t.starts_with("20")))
        .with_context(|| format!("no year in {text:?}"))?;
    match how {
        PeriodParse::Year => Ok(year.to_owned()),
        PeriodParse::Month => parse_month(text, None),
        PeriodParse::Quarter => {
            let up = text.to_ascii_uppercase();
            let q = up
                .match_indices('Q')
                .find_map(|(i, _)| {
                    up[i + 1..]
                        .chars()
                        .next()
                        .filter(|c| ('1'..='4').contains(c))
                })
                .with_context(|| format!("no quarter in {text:?}"))?;
            Ok(format!("{year}-Q{q}"))
        }
        PeriodParse::QuarterEnd => {
            let lower = text.to_ascii_lowercase();
            let m = lower
                .split(|c: char| !c.is_ascii_alphabetic())
                .find_map(|w| MONTHS.iter().position(|m| w.len() >= 3 && w.starts_with(m)))
                .with_context(|| format!("no month in {text:?}"))?;
            Ok(format!("{year}-Q{}", m / 3 + 1))
        }
        PeriodParse::HalfYear => {
            let lower = text.to_ascii_lowercase();
            let words: Vec<&str> = lower
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            let half = words
                .iter()
                .find_map(|w| match *w {
                    "h1" => Some(1),
                    "h2" => Some(2),
                    _ => None,
                })
                .or_else(|| {
                    words.windows(2).find_map(|p| match p {
                        ["first", "half"] => Some(1),
                        ["second", "half"] => Some(2),
                        _ => None,
                    })
                })
                .with_context(|| format!("no half-year in {text:?}"))?;
            Ok(format!("{year}-H{half}"))
        }
        PeriodParse::RollingMonth => {
            bail!(
                "rolling_month periods come from the row order (period.from_label: rolling_month), not one text"
            )
        }
    }
}

fn year_in(text: &str) -> Option<&str> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|t| t.len() == 4 && (t.starts_with("19") || t.starts_with("20")))
}

/// `YYYY-MM` from a month name and a year in the text, or `carried`.
fn parse_month(text: &str, carried: Option<&str>) -> Result<String> {
    let year = year_in(text)
        .or(carried)
        .with_context(|| format!("no year in {text:?} (and none above)"))?;
    let lower = text.to_ascii_lowercase();
    let m = lower
        .split(|c: char| !c.is_ascii_alphabetic())
        .find_map(|w| MONTHS.iter().position(|m| w.len() >= 3 && w.starts_with(m)))
        .with_context(|| format!("no month in {text:?}"))?;
    Ok(format!("{year}-{:02}", m + 1))
}

#[async_trait]
impl Connector for PdfTable {
    fn source_id(&self) -> &str {
        &self.spec.source
    }

    fn version(&self) -> &str {
        &self.spec.version
    }

    fn extractor(&self) -> &str {
        "pdf_table"
    }

    fn spec_sha256(&self) -> Option<[u8; 32]> {
        Some(self.sha256)
    }

    async fn discover(&self, ctx: &DiscoverCtx<'_>) -> Result<Discovery> {
        if self.spec.discover.kind.as_deref() == Some("listing_page") {
            return self.discover_listing(ctx).await;
        }
        let mut candidates = Vec::new();
        for f in &self.spec.discover.files {
            let local_path = ctx
                .opts
                .from_dir
                .as_ref()
                .map(|d| d.join(format!("{}.pdf", f.key)));
            if let Some(p) = &local_path {
                ensure!(p.is_file(), "--from: {} is missing", p.display());
            }
            candidates.push(Candidate {
                key: f.key.clone(),
                url: f.url.clone(),
                local_path,
                media_type: Some("application/pdf".to_owned()),
                edition: f.edition.clone(),
                ..Candidate::default()
            });
        }
        ensure!(!candidates.is_empty(), "pdf_table: no files");
        Ok(Discovery {
            candidates,
            fingerprint: None,
            ..Discovery::default()
        })
    }

    async fn extract(&self, ctx: &ExtractCtx<'_>, fetched: &[Fetched]) -> Result<Vec<ExtractOut>> {
        let mut cells = Vec::new();
        for t in &self.spec.extract.tables {
            let tpl = &self.templates[&t.template];
            if self.spec.discover.links.iter().any(|l| l.key == t.file) {
                // A listing: the table is read from every file of the link,
                // newest edition first; only the newest must read.
                let prefix = format!("{}-", t.file);
                let mut files: Vec<(usize, &Fetched, &str)> = fetched
                    .iter()
                    .enumerate()
                    .filter_map(|(ai, f)| Some((ai, f, f.key.strip_prefix(&prefix)?)))
                    .collect();
                ensure!(
                    !files.is_empty(),
                    "table {}: no file of link {} was fetched",
                    t.id,
                    t.file
                );
                files.sort_by(|a, b| b.2.cmp(a.2));
                for (n, (ai, f, edition)) in files.into_iter().enumerate() {
                    let id = format!("{}@{edition}", t.id);
                    let pdf = f.read()?;
                    let read = read_table(
                        ctx.sandbox,
                        &pdf,
                        tpl,
                        Some(edition),
                        &id,
                        u32::try_from(ai)?,
                    )
                    .await
                    .with_context(|| format!("table {id} ({})", t.template))
                    .and_then(|(tc, results)| match failed_summary(&results) {
                        Some(s) => bail!("table {id} ({}): template check failed: {s}", t.template),
                        None => Ok(tc),
                    });
                    match read {
                        Ok(tc) => cells.extend(tc),
                        Err(e) if n > 0 => {
                            tracing::warn!(
                                edition,
                                "skipping an older file the template does not read: {e:#}"
                            );
                        }
                        Err(e) => return Err(e),
                    }
                }
                continue;
            }
            let (ai, f) = fetched
                .iter()
                .enumerate()
                .find(|(_, f)| f.key == t.file)
                .with_context(|| format!("table {}: file {} was not fetched", t.id, t.file))?;
            let edition = self.file(&t.file).and_then(|f| f.edition.as_deref());
            let pdf = f.read()?;
            let (tc, results) =
                read_table(ctx.sandbox, &pdf, tpl, edition, &t.id, u32::try_from(ai)?)
                    .await
                    .with_context(|| format!("table {} ({})", t.id, t.template))?;
            if let Some(s) = failed_summary(&results) {
                bail!(
                    "table {} ({}): template check failed: {s}",
                    t.id,
                    t.template
                );
            }
            cells.extend(tc);
        }
        // Cells read by OCR are class C (per-cell sign-off before approval,
        // 03 §3.3): they go in an extract of their own, so a book with a
        // text layer is not held for review by one printed without.
        let (ocr, text): (Vec<Cell>, Vec<Cell>) =
            cells.into_iter().partition(|c| c.reader == OCR_READER);
        Ok([text, ocr]
            .into_iter()
            .filter(|c| !c.is_empty())
            .map(ExtractOut::Cells)
            .collect())
    }

    #[allow(clippy::too_many_lines)]
    fn standardise(
        &self,
        ctx: &StdCtx<'_>,
        extracts: &[ExtractRef],
        sink: &mut dyn OutputSink,
    ) -> Result<()> {
        let s = &self.spec.standardise;
        let ds_of = |o: &OutSpec| o.dataset.clone().unwrap_or_else(|| s.dataset.clone());
        for o in &s.outputs {
            let id = ds_of(o);
            let ds = ctx
                .registry
                .dataset(&id)
                .with_context(|| format!("registry has no dataset {id}"))?;
            ensure!(
                ds.indicators.iter().any(|i| i.id == o.indicator),
                "{id} does not declare {}",
                o.indicator
            );
        }
        let need_names = s.outputs.iter().any(|o| o.geo.from_label.is_some());
        let alias_path = ctx.registry.root.join("crosswalks/ds-name-aliases.csv");
        let level_names = if need_names {
            let aliases = std::fs::read_to_string(&alias_path).ok();
            Some(crate::drivers::table::Names::new(
                &ctx.lookup.units,
                aliases.as_deref(),
            )?)
        } else {
            None
        };
        let names = if need_names {
            let units: Vec<UnitRef> = ctx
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
            let aliases = std::fs::read_to_string(&alias_path).unwrap_or_default();
            Some(NameIndex::new(&units, &aliases)?)
        } else {
            None
        };
        let root = ctx.profile.admin.root().to_owned();
        // Dataset → (editions, rows), in the order of first appearance.
        let mut by_ds: Vec<(String, Vec<String>, Vec<ObsRow>)> = Vec::new();
        for (ei, x) in extracts.iter().enumerate() {
            let cells = x.data.cells();
            for (o, inst) in s.outputs.iter().flat_map(|o| {
                // The table, or one instance per edition of a listing (`id@edition`).
                let mut ids: Vec<&str> = cells
                    .iter()
                    .map(|c| c.table_id.as_str())
                    .filter(|id| {
                        *id == o.table
                            || id
                                .strip_prefix(o.table.as_str())
                                .is_some_and(|r| r.starts_with('@'))
                    })
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                ids.into_iter().map(move |id| (o, id))
            }) {
                let (tspec, tpl) = self
                    .template_of(inst)
                    .with_context(|| format!("unknown table {}", o.table))?;
                let edition = self.table_edition(inst);
                let ds_id = ds_of(o);
                let di = if let Some(i) = by_ds.iter().position(|d| d.0 == ds_id) {
                    i
                } else {
                    by_ds.push((ds_id, Vec::new(), Vec::new()));
                    by_ds.len() - 1
                };
                if let Some(e) = &edition
                    && !by_ds[di].1.contains(e)
                {
                    by_ds[di].1.push(e.clone());
                }
                let (_, ed) = tpl.edition(edition.as_deref())?;
                let t = cell_table(cells, inst)?;
                let month_periods = if o.period.from_label == Some(PeriodParse::RollingMonth) {
                    let e = edition.as_deref().with_context(|| {
                        format!(
                            "{}: period.from_label: rolling_month needs a file edition",
                            o.table
                        )
                    })?;
                    let labels: Vec<&str> = t.rows.iter().map(|r| r.0).collect();
                    rolling_months(&labels, e).with_context(|| o.table.clone())?
                } else {
                    Vec::new()
                };
                // Row selection: every row, or the mapped ones (by label + occurrence).
                let mut picked: Vec<(usize, DimMap)> = Vec::new();
                match (&o.rows, &o.rows_from_label) {
                    (None, Some(rules)) => {
                        let labels: Vec<&str> = t.rows.iter().map(|r| r.0).collect();
                        let dims = rules
                            .dims_of(&labels)
                            .with_context(|| format!("table {inst}"))?;
                        picked.extend(dims.into_iter().enumerate());
                    }
                    (None, None) => {
                        picked.extend((0..t.rows.len()).map(|i| (i, DimMap::new())));
                    }
                    (Some(map), _) => {
                        for (reference, dims) in map {
                            let (label, nth) = match reference.rsplit_once('#') {
                                Some((l, n)) if n.parse::<usize>().is_ok() => {
                                    (l, n.parse().unwrap_or(1))
                                }
                                _ => (reference.as_str(), 1),
                            };
                            let want = norm(label);
                            let i = t
                                .rows
                                .iter()
                                .enumerate()
                                .filter(|(_, r)| norm(r.0) == want)
                                .nth(nth - 1)
                                .map(|(i, _)| i)
                                .with_context(|| {
                                    format!("{}: row {reference:?} not in the table", o.table)
                                })?;
                            picked.push((i, dims.clone()));
                        }
                    }
                }
                // Year carried down the rows for month labels without one.
                let mut years: Vec<Option<String>> = Vec::with_capacity(t.rows.len());
                let mut last: Option<String> = None;
                for r in &t.rows {
                    if let Some(y) = year_in(r.0) {
                        last = Some(y.to_owned());
                    }
                    years.push(last.clone());
                }
                for (ri, row_dims) in picked {
                    let (label, label_cell, by_col) = &t.rows[ri];
                    let geo = match (&o.geo.fixed, &o.geo.from_label) {
                        (Some(f), _) if f == "root" => (root.clone(), None),
                        (Some(f), _) => (f.clone(), None),
                        (None, Some(lg)) => {
                            if lg.root.iter().any(|r| norm(r) == norm(label)) {
                                (root.clone(), Some("root_label"))
                            } else if lg.skip.iter().any(|r| norm(r) == norm(label)) {
                                continue;
                            } else if lg.level != 2 {
                                let idx = level_names.as_ref().context("name index")?;
                                let (code, method) =
                                    idx.resolve(lg.level, label).with_context(|| {
                                        format!(
                                            "{}: unmatched name {label:?} (level {})",
                                            o.table, lg.level
                                        )
                                    })?;
                                (code, Some(method))
                            } else {
                                let idx = names.as_ref().context("name index")?;
                                let m = idx.district(label).with_context(|| {
                                    format!(
                                        "{}: unmatched name {label:?} (level {})",
                                        o.table, lg.level
                                    )
                                })?;
                                let method = match m {
                                    crate::connectors::dcs_census::Match::Exact(_) => "name_exact",
                                    crate::connectors::dcs_census::Match::Alias(_) => "name_alias",
                                };
                                let code = match m {
                                    crate::connectors::dcs_census::Match::Exact(p)
                                    | crate::connectors::dcs_census::Match::Alias(p) => p,
                                };
                                (code, Some(method))
                            }
                        }
                        (None, None) => bail!("geo"),
                    };
                    for (col, col_dims) in &o.columns {
                        let Some(&ci) = by_col.get(col.as_str()) else {
                            continue;
                        };
                        let cell = &cells[ci as usize];
                        let value = match ed.number.parse(&cell.text) {
                            Value::Number(v) => v * o.scale,
                            Value::Missing => continue,
                            Value::Text => bail!(
                                "{}: {label:?}/{col}: {:?} is not a number",
                                o.table,
                                cell.text
                            ),
                        };
                        let header = t.headers.get(col.as_str()).map_or("", |h| h.0);
                        let period =
                            match (&o.period.from_header, &o.period.from_label, &o.period.fixed) {
                                (Some(p), _, _) => parse_period(*p, header)?,
                                (_, Some(PeriodParse::Month), _) => {
                                    parse_month(label, years[ri].as_deref())?
                                }
                                (_, Some(PeriodParse::RollingMonth), _) => {
                                    month_periods[ri].clone()
                                }
                                (_, Some(p), _) => parse_period(*p, label)?,
                                (_, _, Some(f)) => f.clone(),
                                _ if o.period.from_edition => {
                                    edition.clone().with_context(|| {
                                        format!(
                                            "{}: period.from_edition needs a file edition",
                                            o.table
                                        )
                                    })?
                                }
                                _ => bail!("period"),
                            };
                        let mut status = o.status.default.unwrap_or(Status::Normal);
                        for (m, st) in &o.status.header_markers {
                            if header.contains(m.as_str()) {
                                status = *st;
                            }
                        }
                        for (m, st) in &o.status.label_markers {
                            if label.contains(m.as_str()) {
                                status = *st;
                            }
                        }
                        let mut dims: Vec<(&str, &str)> = col_dims
                            .iter()
                            .map(|(k, v)| (k.as_str(), v.as_str()))
                            .collect();
                        dims.extend(row_dims.iter().map(|(k, v)| (k.as_str(), v.as_str())));
                        let art = x.artifact(cell.artifact_idx)?;
                        by_ds[di].2.push(ObsRow {
                            indicator_id: o.indicator.clone(),
                            geo_code: geo.0.clone(),
                            period,
                            dims: dims_key(&dims),
                            value: Some(value),
                            lo: None,
                            hi: None,
                            basis: Basis::Reported,
                            status,
                            flags: Flags::EMPTY,
                            artifact: cell.artifact_idx as usize,
                            prov: Some(CellProv { extract: ei, row: ci }),
                            locator: serde_json::json!({
                                "url": art.url, "page": cell.page, "bbox": cell.bbox,
                                "table": o.table, "template": tspec.template, "edition": edition,
                                "row": label, "col": col, "header": header,
                                "label_cell": label_cell,
                                "geo_match": geo.1.map(|m| serde_json::json!({ "name": label, "method": m })),
                            }),
                            verbatim: Some(cell.text.clone()),
                            method: match cell.reader.as_str() {
                                READER => Method::PdfText,
                                OCR_READER => Method::Ocr,
                                _ => Method::LlmDual,
                            },
                            confidence: cell.conf,
                        });
                    }
                }
            }
        }
        ensure!(
            by_ds.iter().any(|d| !d.2.is_empty()),
            "pdf_table: no observations from the extract"
        );
        for (dataset_id, editions, rows) in by_ds {
            let vintage = s
                .vintage
                .as_ref()
                .map(|v| v.replace("{edition}", &editions.join(", ")));
            sink.begin(OutputHeader {
                dataset_id,
                kind: OutputKind::Observations,
                vintage,
            })?;
            for r in rows {
                sink.obs(r)?;
            }
            sink.end()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    fn rules() -> RowRules {
        serde_json::from_value(serde_json::json!({
            "head": { "pattern": r"^(?:[IVXLC]+\s+)?[0O]*(\d{1,4})(?:[\s.),°]|[A-Za-z])", "dim": "head", "pad": 3 },
            "lines": [
                { "labels": ["0135 Human Rights Commission of Sri Lanka"], "dims": { "head": "013" } },
                { "labels": ["Recurrent Expenditure"], "set": { "expenditure_type": "recurrent", "head_type": "total" }, "dims": { "head": "total" } },
                { "labels": ["Special Spending Unit", "Special Spending Units"], "set": { "head_type": "ssu" }, "dims": { "head": "total" } },
                { "labels": ["Ministry", "Ministries"], "set": { "head_type": "ministry" }, "dims": { "head": "total" } },
                { "labels": ["Discontinued Spending Heads (From 2020)"], "dims": { "head": "999" } }
            ]
        }))
        .expect("rules")
    }

    fn dims(d: &DimMap) -> String {
        d.iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";")
    }

    #[test]
    fn row_labels_give_section_block_and_head_dims() {
        let labels = [
            "Recurrent Expenditure",
            "S p e c i a l S p e n d i n g U n i t",
            "XXXIII 13 Human Rights Commission",
            "0135 Human Rights Commission of Sri Lanka",
            "0101 Ministry of Buddha Sasana",
            "Ministry",
            "0176Ministry of Ports",
            "O11 Office of the Finance Commission",
            "313° Central Provincial Council",
            "Discontinued Spending Heads (From 2020)",
        ];
        let got: Vec<String> = rules()
            .dims_of(&labels)
            .expect("dims")
            .iter()
            .map(dims)
            .collect();
        assert_eq!(
            got,
            [
                "expenditure_type=recurrent;head=total;head_type=total",
                "expenditure_type=recurrent;head=total;head_type=ssu",
                "expenditure_type=recurrent;head=013;head_type=ssu",
                // An exact label can correct the head without resetting its section.
                "expenditure_type=recurrent;head=013;head_type=ssu",
                // Leading zeros are dropped: 0101 is head 101.
                "expenditure_type=recurrent;head=101;head_type=ssu",
                "expenditure_type=recurrent;head=total;head_type=ministry",
                "expenditure_type=recurrent;head=176;head_type=ministry",
                // An O read for a 0.
                "expenditure_type=recurrent;head=011;head_type=ministry",
                "expenditure_type=recurrent;head=313;head_type=ministry",
                // A line with no `set` keeps the block it is in.
                "expenditure_type=recurrent;head=999;head_type=ministry",
            ]
        );
    }

    /// The connector's own rules on the labels the OCR read from the draft
    /// 2027 book (Vol. I, table 4.4, p. 38). The recurrent Human Rights
    /// Commission row is read "0135", which the head pattern alone takes for
    /// head 135, the Ministry of Plantation; the connector's exact-label line
    /// puts it back under 013. Every head stays in one block.
    #[test]
    fn the_connector_attributes_the_2027_ocr_rows_to_one_block_per_head() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../..");
        let connector: serde_json::Value = lanka_core::yaml::from_str(
            &std::fs::read_to_string(format!(
                "{root}/registry/connectors/treasury-budget-estimates.yaml"
            ))
            .expect("connector"),
        )
        .expect("connector yaml");
        let labels: Vec<String> = serde_json::from_str(
            &std::fs::read_to_string(format!(
                "{root}/engine/crates/lanka-ingest/tests/fixtures/treasury-budget-estimates/be-2027-table-4.4-labels.json"
            ))
            .expect("labels"),
        )
        .expect("labels json");
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let outputs = connector["standardise"]["outputs"]
            .as_array()
            .expect("outputs");
        let be_2027: Vec<_> = outputs.iter().filter(|o| o["table"] == "be_2027").collect();
        assert_eq!(be_2027.len(), 3, "estimate, revised and actual");
        for o in be_2027 {
            let rules: super::RowRules =
                serde_json::from_value(o["rows_from_label"].clone()).expect("rules");
            let rows = rules
                .dims_of(&labels)
                .expect("every label is a head or a line");
            let at = |label: &str| {
                let i = labels.iter().position(|l| *l == label).expect(label);
                dims(&rows[i])
            };
            assert_eq!(
                at("0135 Human Rights Commission of Sri Lanka"),
                "expenditure_type=recurrent;head=013;head_type=ssu"
            );
            assert_eq!(
                at("135 Ministry of Plantation and Community Infrastructure"),
                "expenditure_type=recurrent;head=135;head_type=ministry"
            );
            let mut block: BTreeMap<&str, &str> = BTreeMap::new();
            for r in &rows {
                let (Some(head), Some(kind)) = (r.get("head"), r.get("head_type")) else {
                    continue;
                };
                if head == "total" {
                    continue;
                }
                let first = *block.entry(head).or_insert(kind);
                assert_eq!(first, kind, "head {head} is in two blocks");
            }
            assert_eq!(block.get("013"), Some(&"ssu"));
            assert_eq!(block.get("135"), Some(&"ministry"));
        }
    }

    #[test]
    fn a_row_that_is_neither_a_head_nor_a_listed_line_is_an_error() {
        let e = rules()
            .dims_of(&["Recurrent Expenditure", "Ministry of Health"])
            .expect_err("no head number");
        assert!(e.to_string().contains("neither a head"), "{e}");
    }

    fn weekly_link(latest: usize) -> ListingLink {
        ListingLink {
            key: "weekly".to_owned(),
            pattern: r"Weekly-Dengue-Update-(\d{4})-Week-(\d{1,2})[^/]*\.pdf$".to_owned(),
            edition: "{1}-W{2:02}".to_owned(),
            latest,
        }
    }

    #[test]
    fn edition_templates_pad_and_reject_missing_groups() {
        let rx = regex::Regex::new(r"(\d{4})-Week-(\d+)").expect("ok");
        let c = rx.captures("2026-Week-7").expect("ok");
        let g = |i: usize| c.get(i).map(|m| m.as_str().to_owned());
        assert_eq!(render_edition("{1}-W{2:02}", &g).expect("ok"), "2026-W07");
        assert_eq!(render_edition("{1}/{2}", &g).expect("ok"), "2026/7");
        assert!(render_edition("{3}", &g).is_err());
        assert!(render_edition("{1", &g).is_err());
    }

    /// The NDCU weekly-report page (trimmed): the newest issue is found
    /// whatever order the page lists them, reissues (`-1`, `_edited-AD-1`)
    /// count once, and the cover images (`...-pdf.jpg`) are not issues.
    #[test]
    fn the_weekly_report_listing_yields_the_newest_editions() {
        let html = include_str!("../../tests/fixtures/ndcu-dengue-listing/weekly-report.html");
        let page = "https://www.dengue.health.gov.lk/weekly-report/";
        let got = listing_editions(html, page, &weekly_link(3)).expect("ok");
        let editions: Vec<&str> = got.iter().map(|(e, _)| e.as_str()).collect();
        assert_eq!(editions, ["2026-W48", "2026-W47", "2026-W46"]);
        assert_eq!(
            got[0].1,
            "https://www.dengue.health.gov.lk/wp-content/uploads/2026/12/Weekly-Dengue-Update-2026-Week-48.pdf"
        );
        assert!(
            got[1]
                .1
                .ends_with("/2026/11/Weekly-Dengue-Update-2026-Week-47-1.pdf")
        );
        let all = listing_editions(html, page, &weekly_link(50)).expect("ok");
        assert_eq!(all.len(), 10);
        assert!(
            all.iter()
                .any(|(e, u)| e == "2026-W44" && u.ends_with("Week-44_edited-AD-1.pdf"))
        );
        assert!(all.iter().all(|(_, u)| u.ends_with(".pdf")));
        // a page without issues is an error upstream (discover ensures non-empty)
        assert!(
            listing_editions("<a href='/x.pdf'>x</a>", page, &weekly_link(1))
                .expect("ok")
                .is_empty()
        );
    }

    #[test]
    fn a_reissue_in_a_later_folder_or_with_a_longer_name_wins() {
        let html = r#"<a href="/wp-content/uploads/2026/08/Weekly-Dengue-Update-2026-Week-31.pdf"></a>
            <a href="/wp-content/uploads/2026/08/Weekly-Dengue-Update-2026-Week-31-1.pdf"></a>
            <a href="/wp-content/uploads/2026/07/Weekly-Dengue-Update-2026-Week-31-9-extra.pdf"></a>"#;
        let got = listing_editions(html, "https://example.org/list/", &weekly_link(1)).expect("ok");
        assert_eq!(
            got,
            [(
                "2026-W31".to_owned(),
                "https://example.org/wp-content/uploads/2026/08/Weekly-Dengue-Update-2026-Week-31-1.pdf"
                    .to_owned()
            )]
        );
    }
    use super::*;

    #[test]
    fn outputs_may_name_their_dataset() {
        let o: OutSpec = serde_json::from_value(serde_json::json!({
            "table": "t", "dataset": "other-ds", "indicator": "x.y",
            "geo": { "fixed": "root" }, "period": { "fixed": "2024" }, "columns": { "a": {} }
        }))
        .expect("out spec");
        assert_eq!(o.dataset.as_deref(), Some("other-ds"));
        let o: OutSpec = serde_json::from_value(serde_json::json!({
            "table": "t", "indicator": "x.y",
            "geo": { "fixed": "root" }, "period": { "fixed": "2024" }, "columns": { "a": {} }
        }))
        .expect("out spec");
        assert_eq!(o.dataset, None);
    }

    #[test]
    fn periods_from_printed_headers() {
        assert_eq!(
            parse_period(PeriodParse::Year, "2020(1) Total;").expect("y"),
            "2020"
        );
        assert_eq!(
            parse_period(PeriodParse::Year, "2024 *").expect("y"),
            "2024"
        );
        assert_eq!(
            parse_period(PeriodParse::QuarterEnd, "End June 2026 USD million").expect("q"),
            "2026-Q2"
        );
        assert_eq!(
            parse_period(PeriodParse::QuarterEnd, "End March 2026 LKR billion").expect("q"),
            "2026-Q1"
        );
        assert!(parse_period(PeriodParse::Year, "Total").is_err());
        assert_eq!(
            parse_period(PeriodParse::Month, "2022 January").expect("m"),
            "2022-01"
        );
        assert_eq!(parse_month("February", Some("2023")).expect("m"), "2023-02");
        assert_eq!(
            parse_period(PeriodParse::Quarter, "2024Q2").expect("q"),
            "2024-Q2"
        );
        assert_eq!(
            parse_period(PeriodParse::Quarter, "2026 Q1").expect("q"),
            "2026-Q1"
        );
        assert!(parse_period(PeriodParse::Quarter, "2025").is_err());
        assert!(parse_month("March", None).is_err());
        assert_eq!(
            parse_period(PeriodParse::HalfYear, "2025 H2").expect("h"),
            "2025-H2"
        );
        assert_eq!(
            parse_period(PeriodParse::HalfYear, "first half of 2026").expect("h"),
            "2026-H1"
        );
        assert!(parse_period(PeriodParse::HalfYear, "2025 Total").is_err());
        assert_eq!(
            rolling_months(
                &[
                    "October", "November", "December", "January", "February", "March"
                ],
                "2026-Q1"
            )
            .expect("m"),
            [
                "2025-10", "2025-11", "2025-12", "2026-01", "2026-02", "2026-03"
            ]
        );
        let eighteen = [
            "Oct", "Nov", "Dec", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep",
            "Oct", "Nov", "Dec", "Jan", "Feb", "Mar",
        ];
        let m = rolling_months(&eighteen, "2024-Q1").expect("m");
        assert_eq!((m[0].as_str(), m[17].as_str()), ("2022-10", "2024-03"));
        assert!(rolling_months(&["January", "February"], "2026-Q1").is_err());
        assert!(rolling_months(&["Total"], "2026-Q1").is_err());
    }
}

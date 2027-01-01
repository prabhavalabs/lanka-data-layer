//! The selector language shared by the tabular drivers (03 §2.2): how an L1
//! extract (cells of a sheet or HTML table, records of a CSV or JSON API)
//! becomes tables with named columns, and how table rows become
//! observations or features.
//!
//! ```yaml
//! standardise:
//!   dataset: dcs-paddy-statistics
//!   tables:
//!     - id: production_maha
//!       artifact: "^production_maha$"          # regex on the artifact key (default: all)
//!       header: { anchor: "^DISTRICT$", rows: 1, fill_right: true }
//!       rows: { until_blank: 2, stop: ["^Source"] }
//!       rename: { "2000/2021": "2020/2021" }   # printed-header corrections, reviewed in the spec
//!       fill_down: [Year]
//!   outputs:
//!     - table: production_maha
//!       indicator: agri.paddy_production_t
//!       melt: { columns: "^\\d{4}/\\d{4}$" }    # wide → long: one row per matching column
//!       geo: { column: DISTRICT, match: name, level: 2, root_names: ["SRI LANKA"], skip: ["UDAWALAWE"] }
//!       period: { melt: true, regex: "^(\\d{4})/\\d{4}$", replace: "${1}-Maha", freq: S }
//!       value: { number: { thousands: ",", missing: ["-", ""] } }
//! ```
//!
//! A *source* (`Src`) names where a text comes from — a column (`column` or
//! a bare string), a column `index`, the melted header (`melt: true`), a
//! constant (`value`), a `template` over columns (`{Year} {Month}`,
//! `{melt}`, `{key}`), or the first row of another table (`table` +
//! `column`) — and how it is transformed, in this order: trim, `regex`
//! (first capture group, or `replace` with `$1`-style references), `date`
//! (`parse` with a chrono format, re-`format`), `map` (exact lookup;
//! `unmapped: error | drop | keep`), `case`. A source that yields nothing
//! drops the row (an empty cell is no observation).
//!
//! `map` is an exact lookup unless `fold: true`, which ignores case, spacing
//! and punctuation on both sides (printed names that differ only in how they
//! are written: `Viet Nam` / `VIETNAM`). Table specs also take `above`
//! (a title above the header, such as the year, becomes a column), `rows.join`
//! (a name wrapped over two rows is one row) and outputs take
//! `sum_duplicates` (rows sharing a key are summed, not a duplicate error).
//!
//! Every value keeps its provenance: the extract row of the cell it was
//! read from, the printed token as `verbatim`, and a locator (`sheet` +
//! `a1`, HTML `table`/`row`/`col`, CSV `row` + `column`, JSON `path`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use lanka_core::period::{Freq, Period};
use lanka_core::{Basis, Flags, Method, Status};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::connector::{
    CellProv, FeatureIn, ObsRow, OutputHeader, OutputKind, OutputSink, StdCtx, UnitRef,
};
use crate::extract::{CellType, ExtractRef};
use crate::registry::{FieldSpec, Registry};

// ───────────────────────────── table model ─────────────────────────────────

/// Where a table cell was printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loc {
    Sheet { sheet: String, a1: String },
    Html { table: u32, row: u32, col: u32 },
    Record { path: String, field: String },
}

/// One cell of an assembled table, with its provenance.
#[derive(Debug, Clone)]
pub struct TCell {
    pub text: String,
    pub vtype: CellType,
    /// Index into the extracts given to `standardise`.
    pub extract: usize,
    /// Row of that extract.
    pub row: u32,
    pub artifact: u32,
    pub loc: Loc,
}

/// A table with named columns.
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub id: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<TCell>>>,
    /// Artifact key of each row (for `{key}`).
    pub keys: Vec<String>,
    /// Artifact URL of each row (locators).
    pub urls: Vec<String>,
    /// Built from records (CSV/JSON): a field absent from every record is
    /// an empty column, not a spec error.
    pub records: bool,
}

impl Table {
    #[must_use]
    pub fn col(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c == name)
    }
}

/// Collapses whitespace runs to one space and trims.
#[must_use]
pub fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ───────────────────────────── table specs ─────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderSpec {
    /// Regex matched against cell text; the first matching cell (row-major)
    /// starts the header.
    pub anchor: String,
    /// Header rows (their texts are joined with a space per column).
    #[serde(default = "one")]
    pub rows: u32,
    /// Carry a header text right over empty cells (merged headers) on all
    /// but the last header row.
    #[serde(default)]
    pub fill_right: bool,
    /// Use the n-th match of `anchor` (row-major, 1-based): stacked tables
    /// on one sheet repeat their header.
    #[serde(default = "one")]
    pub occurrence: u32,
    /// At least this many columns from the anchor, even where the header
    /// prints fewer (unlabelled value columns are named `#<letter>`).
    #[serde(default)]
    pub min_width: u32,
    /// This many columns left of the anchor belong to the table too: the
    /// header cell above the row labels is empty, so the anchor is the first
    /// printed header (they are named `#<letter>`).
    #[serde(default)]
    pub lead: u32,
}

const fn one() -> u32 {
    1
}

const fn two() -> u32 {
    2
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RowsSpec {
    /// The table ends after this many consecutive empty rows.
    #[serde(default = "two")]
    pub until_blank: u32,
    /// The table ends at a row whose first text matches one of these.
    #[serde(default)]
    pub stop: Vec<String>,
    /// Rows whose first text matches one of these are skipped.
    #[serde(default)]
    pub skip: Vec<String>,
    /// Continuation rows: a name wrapped over two rows ("CENTRAL AFRICAN" /
    /// "REPUBLIC"), the numbers split between them. A row whose first text
    /// matches one of these, and that has values where the row above is
    /// empty, is merged into the row above (texts joined, empty cells
    /// filled).
    #[serde(default)]
    pub join: Vec<String>,
}

impl Default for RowsSpec {
    fn default() -> Self {
        Self {
            until_blank: 2,
            stop: Vec::new(),
            skip: Vec::new(),
            join: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableSpec {
    pub id: String,
    /// Regex on the artifact key (default: every artifact).
    #[serde(default)]
    pub artifact: Option<String>,
    /// Regex on the extract table id (`<key>!<sheet>`, `<key>#<n>`, a CSV
    /// key or a JSON table id).
    #[serde(default)]
    pub source: Option<String>,
    /// Cells only: where the header is.
    #[serde(default)]
    pub header: Option<HeaderSpec>,
    #[serde(default)]
    pub rows: RowsSpec,
    /// Header text corrections (printed typos).
    #[serde(default)]
    pub rename: BTreeMap<String, String>,
    /// Columns whose empty cells repeat the cell above (merged row labels).
    #[serde(default)]
    pub fill_down: Vec<String>,
    /// Section rows (a block label such as a year printed alone above a
    /// block of rows): removed from the table, their label carried into a
    /// new column for the rows below.
    #[serde(default)]
    pub section: Option<SectionSpec>,
    /// A title above the header (a year printed in the sheet title).
    #[serde(default)]
    pub above: Option<AboveSpec>,
}

/// The first cell above the header whose text matches `pattern` (row-major)
/// fills column `into` of every row of that sheet; its text is the first
/// capture group (else the whole match), its provenance the title cell's.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AboveSpec {
    pub pattern: String,
    pub into: String,
}

/// A row whose only text is a `column` cell matching `pattern` starts a
/// section; the cell (its provenance kept) fills column `into` of every
/// following row until the next section row. Rows before the first section
/// row get no value.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionSpec {
    pub column: String,
    pub pattern: String,
    pub into: String,
}

/// Applies a [`SectionSpec`] to an assembled table.
fn apply_section(table: &mut Table, s: &SectionSpec) -> Result<()> {
    let c = table
        .col(&s.column)
        .with_context(|| format!("table {}: section column {:?}", table.id, s.column))?;
    ensure!(
        table.col(&s.into).is_none(),
        "table {}: section column {:?} already exists",
        table.id,
        s.into
    );
    let rx = re(&s.pattern)?;
    table.columns.push(s.into.clone());
    let mut current: Option<TCell> = None;
    let mut rows = Vec::with_capacity(table.rows.len());
    let mut keys = Vec::with_capacity(table.keys.len());
    let mut urls = Vec::with_capacity(table.urls.len());
    let old = std::mem::take(&mut table.rows);
    for (i, mut row) in old.into_iter().enumerate() {
        let others = row
            .iter()
            .enumerate()
            .any(|(j, cell)| j != c && cell.is_some());
        let label = row.get(c).and_then(Option::as_ref);
        if !others && label.is_some_and(|l| rx.is_match(&clean(&l.text))) {
            current = label.cloned();
            continue;
        }
        row.resize(table.columns.len() - 1, None);
        row.push(current.clone());
        rows.push(row);
        if let Some(k) = table.keys.get(i) {
            keys.push(k.clone());
        }
        if let Some(u) = table.urls.get(i) {
            urls.push(u.clone());
        }
    }
    table.rows = rows;
    table.keys = keys;
    table.urls = urls;
    Ok(())
}

// ───────────────────────────── sources ─────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Unmapped {
    #[default]
    Error,
    Drop,
    Keep,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    Upper,
    Lower,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DateConv {
    /// chrono format of the text (a missing day defaults to 1).
    pub parse: String,
    /// chrono format of the result.
    pub format: String,
}

/// Where a text comes from, and how it is transformed (module docs).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SrcFull {
    pub column: Option<String>,
    pub index: Option<usize>,
    pub melt: bool,
    pub value: Option<String>,
    pub template: Option<String>,
    /// With `column`: read the first row of this table instead …
    pub table: Option<String>,
    /// … or the row whose `key_column` equals this row's artifact key.
    pub key_column: Option<String>,
    pub regex: Option<String>,
    pub replace: Option<String>,
    pub date: Option<DateConv>,
    pub map: BTreeMap<String, String>,
    /// Look `map` up ignoring case, spacing and punctuation ([`norm`]).
    pub fold: bool,
    pub unmapped: Unmapped,
    pub case: Option<Case>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Src {
    Column(String),
    Full(Box<SrcFull>),
}

impl Src {
    fn full(&self) -> SrcFull {
        match self {
            Self::Column(c) => SrcFull {
                column: Some(c.clone()),
                ..SrcFull::default()
            },
            Self::Full(f) => (**f).clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub column: String,
    #[serde(default)]
    pub eq: Option<String>,
    #[serde(default, rename = "in")]
    pub any_of: Vec<String>,
    #[serde(default)]
    pub not_in: Vec<String>,
    #[serde(default)]
    pub regex: Option<String>,
    /// Keep rows where the column is empty (true) or not empty (false).
    #[serde(default)]
    pub empty: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeltSpec {
    /// Regex on column names: each matching column becomes a row.
    pub columns: String,
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GeoMatch {
    /// The text is a geo code (p-code or `scheme:code`) after `map`.
    Code,
    /// The text is a printed name, matched to a unit of `level`.
    Name,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GeoOut {
    /// The profile's root unit.
    #[serde(default)]
    pub root: bool,
    /// A fixed geo code.
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default, rename = "match")]
    pub matching: Option<GeoMatch>,
    #[serde(default)]
    pub level: Option<i16>,
    /// Names that mean the root unit ("SRI LANKA", "Total").
    #[serde(default)]
    pub root_names: Vec<String>,
    /// Names that are not units (irrigation systems, notes): rows dropped.
    #[serde(default)]
    pub skip: Vec<String>,
    #[serde(flatten)]
    pub src: SrcFull,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PeriodParse {
    /// Already canonical for the frequency.
    AsIs,
    /// Four digits.
    Year,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PeriodOut {
    /// Frequency code (`A`, `M`, `S`, …) or registry period type (`year`, …).
    pub freq: String,
    /// `as_is` (default), `year`, or a chrono format (`%Y %B`; a missing
    /// day defaults to 1) whose date is the start of the period.
    #[serde(default)]
    pub parse: Option<String>,
    #[serde(flatten)]
    pub src: SrcFull,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberSpec {
    #[serde(default)]
    pub thousands: Option<String>,
    #[serde(default)]
    pub decimal: Option<String>,
    /// Tokens meaning "no value" (row skipped).
    #[serde(default)]
    pub missing: Vec<String>,
    /// Multiplier applied to the parsed value (the verbatim keeps the token).
    #[serde(default)]
    pub scale: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ValueOut {
    #[serde(default)]
    pub number: Option<NumberSpec>,
    #[serde(flatten)]
    pub src: SrcFull,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusOut {
    #[serde(default)]
    pub codes: BTreeMap<String, (Basis, Status)>,
    #[serde(default = "reported_normal")]
    pub default: (Basis, Status),
    /// Observations from a period on take `codes[since.code]` (projections
    /// from the publisher's edition year: no yearly edits).
    #[serde(default)]
    pub since: Option<SinceSpec>,
    #[serde(flatten)]
    pub src: SrcFull,
}

/// `status.since`: a source evaluating to the first period (of the output's
/// frequency) that takes status code `code`, per row (so `table` +
/// `key_column` can read it from a metadata table, per series).
#[derive(Debug, Clone, Deserialize)]
pub struct SinceSpec {
    pub code: String,
    #[serde(flatten)]
    pub src: SrcFull,
}

const fn reported_normal() -> (Basis, Status) {
    (Basis::Reported, Status::Normal)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureOut {
    pub key: Src,
    pub kind: Src,
    #[serde(default)]
    pub name: Option<Src>,
    /// A point feature has `lon` and `lat` …
    #[serde(default)]
    pub lon: Option<Src>,
    #[serde(default)]
    pub lat: Option<Src>,
    /// … a line feature has `line` instead.
    #[serde(default)]
    pub line: Option<LineSpec>,
    /// Rows repeating an earlier row's key fold into it instead of being a
    /// duplicate error: the output table is the vertex table itself (a GTFS
    /// `shapes.txt`, one row per vertex) and `line.through` names it.
    #[serde(default)]
    pub distinct: bool,
    #[serde(default)]
    pub attrs: BTreeMap<String, Src>,
}

/// `feature.line`: a LineString through ordered points of another table.
///
/// ```yaml
/// feature:
///   key: id
///   kind: { value: route }
///   line:
///     through: route_stops       # one row per vertex, in route order
///     by: route                  # … rows whose `route` equals this feature's key
///     point: stop                # … name the vertex by this column
///     points: { table: stops, key: name, lon: lng, lat: lat }
///     count: stop_count          # optional: receives the vertex count
/// ```
///
/// Vertices that carry their own coordinates (a GTFS `shapes.txt`) need no
/// `points` table: give `lon` and `lat` columns of `through` instead of
/// `point` and `points`, and `distinct: true` on the feature when `through`
/// is the output table.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineSpec {
    /// Table with one row per vertex.
    pub through: String,
    /// Column of `through` holding the owning feature's key.
    pub by: String,
    /// Column of `through` naming the vertex (a `points.key` value).
    #[serde(default)]
    pub point: Option<String>,
    /// Numeric column of `through` ordering the vertices (default: table order).
    #[serde(default)]
    pub order: Option<String>,
    /// Declared integer field that receives the number of vertices.
    #[serde(default)]
    pub count: Option<String>,
    #[serde(default)]
    pub points: Option<PointsSpec>,
    /// Vertex coordinates read from `through` itself.
    #[serde(default)]
    pub lon: Option<String>,
    #[serde(default)]
    pub lat: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointsSpec {
    pub table: String,
    pub key: String,
    pub lon: String,
    pub lat: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    pub table: String,
    /// Default: `standardise.dataset`.
    #[serde(default)]
    pub dataset: Option<String>,
    #[serde(default)]
    pub filter: Vec<Filter>,
    /// Observations sharing a key are summed instead of being a duplicate
    /// error (a row printed twice under two spellings of one name).
    #[serde(default)]
    pub sum_duplicates: bool,
    #[serde(default)]
    pub melt: Option<MeltSpec>,
    // observations
    #[serde(default)]
    pub indicator: Option<Src>,
    #[serde(default)]
    pub geo: Option<GeoOut>,
    #[serde(default)]
    pub period: Option<PeriodOut>,
    #[serde(default)]
    pub dims: BTreeMap<String, Src>,
    #[serde(default)]
    pub value: Option<ValueOut>,
    #[serde(default)]
    pub lo: Option<ValueOut>,
    #[serde(default)]
    pub hi: Option<ValueOut>,
    #[serde(default)]
    pub status: Option<StatusOut>,
    #[serde(default)]
    pub method: Option<Method>,
    // features
    #[serde(default)]
    pub feature: Option<FeatureOut>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum VintageSpec {
    Fixed(String),
    From(Box<SrcFull>),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StdSpec {
    pub dataset: String,
    #[serde(default)]
    pub vintage: Option<VintageSpec>,
    #[serde(default)]
    pub tables: Vec<TableSpec>,
    pub outputs: Vec<OutputSpec>,
    /// Warn when an output delivers nothing (otherwise an error).
    #[serde(default)]
    pub allow_empty: bool,
}

// ───────────────────────────── compiled ────────────────────────────────────

fn re(s: &str) -> Result<Regex> {
    Regex::new(s).with_context(|| format!("bad regex {s:?}"))
}

/// A compiled source.
#[derive(Debug, Clone)]
struct CSrc {
    f: SrcFull,
    regex: Option<Regex>,
    /// `map` keyed by [`norm`] (when `fold`).
    folded: HashMap<String, String>,
}

impl CSrc {
    fn new(f: SrcFull) -> Result<Self> {
        let n = usize::from(f.column.is_some())
            + usize::from(f.index.is_some())
            + usize::from(f.melt)
            + usize::from(f.value.is_some())
            + usize::from(f.template.is_some());
        ensure!(
            n <= 1,
            "a source takes one of column, index, melt, value, template"
        );
        ensure!(
            f.table.is_none() || f.column.is_some(),
            "`table` needs `column`"
        );
        ensure!(
            f.replace.is_none() || f.regex.is_some(),
            "`replace` needs `regex`"
        );
        let regex = f.regex.as_deref().map(re).transpose()?;
        let mut folded: HashMap<String, String> = HashMap::new();
        if f.fold {
            for (k, v) in &f.map {
                let n = norm(k);
                if let Some(old) = folded.insert(n.clone(), v.clone()) {
                    ensure!(
                        old == *v,
                        "map keys fold to {n:?} but map to {old:?} and {v:?}"
                    );
                }
            }
        }
        Ok(Self { f, regex, folded })
    }

    fn has_base(&self) -> bool {
        self.f.column.is_some()
            || self.f.index.is_some()
            || self.f.melt
            || self.f.value.is_some()
            || self.f.template.is_some()
    }
}

/// One row being mapped: the table row plus the melted column, if any.
#[derive(Clone, Copy)]
struct RowCtx<'a> {
    t: &'a Table,
    r: usize,
    melt: Option<usize>,
    tables: &'a HashMap<String, Table>,
}

impl<'a> RowCtx<'a> {
    fn cell(&self, c: usize) -> Option<&'a TCell> {
        self.t.rows[self.r].get(c).and_then(Option::as_ref)
    }

    fn named(&self, name: &str) -> Result<Option<&'a TCell>> {
        if self.t.records && self.t.col(name).is_none() {
            return Ok(None); // a field no record carries
        }
        let c = self.t.col(name).with_context(|| {
            format!(
                "table {}: no column {name:?} (columns: {})",
                self.t.id,
                self.t.columns.join(" | ")
            )
        })?;
        Ok(self.cell(c))
    }

    /// The cell a source reads (for verbatim and provenance).
    fn source_cell(&self, s: &CSrc) -> Result<Option<&'a TCell>> {
        if s.f.table.is_some() {
            return Ok(None);
        }
        if let Some(c) = &s.f.column {
            return self.named(c);
        }
        if let Some(i) = s.f.index {
            return Ok(self.cell(i));
        }
        if !s.has_base() || s.f.melt {
            // a value with no base reads the melted cell
            return Ok(self.melt.and_then(|m| self.cell(m)));
        }
        Ok(None)
    }

    fn base(&self, s: &CSrc, value_default: bool) -> Result<Option<String>> {
        let f = &s.f;
        if let (Some(t), Some(c)) = (&f.table, &f.column) {
            let other = self
                .tables
                .get(t)
                .with_context(|| format!("no table {t:?}"))?;
            let ci = other
                .col(c)
                .with_context(|| format!("table {t}: no column {c:?}"))?;
            let want = match &f.key_column {
                None => None,
                Some(k) => Some((
                    other
                        .col(k)
                        .with_context(|| format!("table {t}: no column {k:?}"))?,
                    self.t
                        .keys
                        .get(self.r)
                        .map(String::as_str)
                        .unwrap_or_default(),
                )),
            };
            return Ok(other
                .rows
                .iter()
                .filter(|r| {
                    want.is_none_or(|(kc, key)| {
                        r.get(kc)
                            .and_then(Option::as_ref)
                            .is_some_and(|c| c.text == key)
                    })
                })
                .find_map(|r| r.get(ci).and_then(Option::as_ref))
                .map(|c| c.text.clone()));
        }
        if let Some(v) = &f.value {
            return Ok(Some(v.clone()));
        }
        if let Some(tpl) = &f.template {
            return self.template(tpl);
        }
        if f.melt && !value_default {
            let m = self.melt.context("`melt: true` without a `melt` section")?;
            return Ok(Some(self.t.columns[m].clone()));
        }
        if !s.has_base() && !value_default {
            bail!("source has no column, index, melt, value or template");
        }
        Ok(self.source_cell(s)?.map(|c| c.text.clone()))
    }

    fn template(&self, tpl: &str) -> Result<Option<String>> {
        let mut out = String::new();
        let mut rest = tpl;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let j = rest[i..]
                .find('}')
                .with_context(|| format!("unclosed placeholder in {tpl:?}"))?;
            let name = &rest[i + 1..i + j];
            let v = match name {
                "melt" => self.melt.map(|m| self.t.columns[m].clone()),
                "key" => self.t.keys.get(self.r).cloned(),
                _ => self.named(name)?.map(|c| c.text.clone()),
            };
            match v {
                Some(v) if !v.trim().is_empty() => out.push_str(v.trim()),
                _ => return Ok(None),
            }
            rest = &rest[i + j + 1..];
        }
        out.push_str(rest);
        Ok(Some(out))
    }

    /// Evaluates a source: `Ok(None)` drops the row.
    fn eval(&self, s: &CSrc, value_default: bool) -> Result<Option<String>> {
        let Some(raw) = self.base(s, value_default)? else {
            return Ok(None);
        };
        let mut v = clean(&raw);
        if v.is_empty() {
            return Ok(None);
        }
        if let Some(rx) = &s.regex {
            let Some(caps) = rx.captures(&v) else {
                return match s.f.unmapped {
                    Unmapped::Drop => Ok(None),
                    Unmapped::Keep => Ok(Some(v)),
                    Unmapped::Error => bail!("{v:?} does not match {}", rx.as_str()),
                };
            };
            v = match &s.f.replace {
                Some(r) => {
                    let mut o = String::new();
                    caps.expand(r, &mut o);
                    o
                }
                None => caps
                    .get(1)
                    .or_else(|| caps.get(0))
                    .map(|m| m.as_str().to_owned())
                    .unwrap_or_default(),
            };
        }
        if let Some(d) = &s.f.date {
            let date = parse_date(&v, &d.parse)
                .with_context(|| format!("{v:?} is not a date of format {:?}", d.parse))?;
            v = date.format(&d.format).to_string();
        }
        if !s.f.map.is_empty() {
            let hit = if s.f.fold {
                s.folded.get(&norm(&v))
            } else {
                s.f.map.get(&v)
            };
            match hit {
                Some(m) => v.clone_from(m),
                None => match s.f.unmapped {
                    Unmapped::Drop => return Ok(None),
                    Unmapped::Keep => {}
                    Unmapped::Error => bail!("{v:?} is not in the map"),
                },
            }
        }
        match s.f.case {
            Some(Case::Upper) => v = v.to_uppercase(),
            Some(Case::Lower) => v = v.to_lowercase(),
            None => {}
        }
        Ok((!v.is_empty()).then_some(v))
    }
}

/// Parses a date with a chrono format; a format without a day gets day 1.
pub fn parse_date(text: &str, fmt: &str) -> Option<chrono::NaiveDate> {
    use chrono::NaiveDate;
    NaiveDate::parse_from_str(text, fmt).ok().or_else(|| {
        if fmt.contains("%d") || fmt.contains("%e") {
            return None;
        }
        NaiveDate::parse_from_str(&format!("{text} 1"), &format!("{fmt} %d")).ok()
    })
}

// ───────────────────────────── assembly ────────────────────────────────────

/// Builds the declared tables from the extracts (pure).
pub fn assemble(specs: &[TableSpec], extracts: &[ExtractRef]) -> Result<HashMap<String, Table>> {
    let mut out = HashMap::new();
    for spec in specs {
        let art = spec.artifact.as_deref().map(re).transpose()?;
        let src = spec.source.as_deref().map(re).transpose()?;
        let mut table = Table {
            id: spec.id.clone(),
            ..Table::default()
        };
        let mut matched = 0usize;
        for (ei, x) in extracts.iter().enumerate() {
            // cells grouped by (table_id, artifact)
            let mut cell_groups: BTreeMap<(String, u32), Vec<u32>> = BTreeMap::new();
            for (i, c) in x.data.cells().iter().enumerate() {
                cell_groups
                    .entry((c.table_id.clone(), c.artifact_idx))
                    .or_default()
                    .push(u32::try_from(i)?);
            }
            let mut rec_groups: BTreeMap<(String, u32), Vec<u32>> = BTreeMap::new();
            for (i, r) in x.data.records().iter().enumerate() {
                rec_groups
                    .entry((r.table_id.clone(), r.artifact_idx))
                    .or_default()
                    .push(u32::try_from(i)?);
            }
            for ((tid, ai), idx) in cell_groups {
                let a = x.artifact(ai)?;
                if !art.as_ref().is_none_or(|r| r.is_match(&a.key))
                    || !src.as_ref().is_none_or(|r| r.is_match(&tid))
                {
                    continue;
                }
                let h = spec
                    .header
                    .as_ref()
                    .with_context(|| format!("table {}: cells need a `header`", spec.id))?;
                let part = from_cells(spec, h, ei, x, &idx)
                    .with_context(|| format!("table {} from {tid}", spec.id))?;
                merge(&mut table, part, &a.key, &a.url);
                matched += 1;
            }
            for ((tid, ai), idx) in rec_groups {
                let a = x.artifact(ai)?;
                if !art.as_ref().is_none_or(|r| r.is_match(&a.key))
                    || !src.as_ref().is_none_or(|r| r.is_match(&tid))
                {
                    continue;
                }
                let part = from_records(spec, ei, x, &idx);
                merge(&mut table, part, &a.key, &a.url);
                matched += 1;
            }
        }
        ensure!(
            matched > 0,
            "table {}: no extract table matches (artifact {:?}, source {:?})",
            spec.id,
            spec.artifact,
            spec.source
        );
        if let Some(s) = &spec.section {
            apply_section(&mut table, s)?;
        }
        for name in &spec.fill_down {
            let c = table
                .col(name)
                .with_context(|| format!("table {}: fill_down column {name:?}", spec.id))?;
            let mut last: Option<TCell> = None;
            for row in &mut table.rows {
                match row.get(c).and_then(Option::as_ref) {
                    Some(cell) => last = Some(cell.clone()),
                    None => {
                        if row.len() <= c {
                            row.resize(c + 1, None);
                        }
                        row[c].clone_from(&last);
                    }
                }
            }
        }
        out.insert(spec.id.clone(), table);
    }
    Ok(out)
}

/// Appends `part` to `t`, aligning columns by name.
fn merge(t: &mut Table, part: Table, key: &str, url: &str) {
    t.records |= part.records;
    let map: Vec<usize> = part
        .columns
        .iter()
        .map(|c| {
            t.col(c).unwrap_or_else(|| {
                t.columns.push(c.clone());
                t.columns.len() - 1
            })
        })
        .collect();
    for row in part.rows {
        let mut r = vec![None; t.columns.len()];
        for (i, c) in row.into_iter().enumerate() {
            if let Some(c) = c {
                r[map[i]] = Some(c);
            }
        }
        t.rows.push(r);
        t.keys.push(key.to_owned());
        t.urls.push(url.to_owned());
    }
    let n = t.columns.len();
    for r in &mut t.rows {
        r.resize(n, None);
    }
}

fn from_records(spec: &TableSpec, ei: usize, x: &ExtractRef, idx: &[u32]) -> Table {
    let recs = x.data.records();
    let mut cols: BTreeSet<&str> = BTreeSet::new();
    for &i in idx {
        cols.extend(recs[i as usize].fields.keys().map(String::as_str));
    }
    let columns: Vec<String> = cols
        .iter()
        .map(|c| {
            spec.rename
                .get(*c)
                .cloned()
                .unwrap_or_else(|| (*c).to_owned())
        })
        .collect();
    let pos: HashMap<&str, usize> = cols.iter().enumerate().map(|(i, c)| (*c, i)).collect();
    let mut rows = Vec::with_capacity(idx.len());
    for &i in idx {
        let r = &recs[i as usize];
        let mut row = vec![None; columns.len()];
        for (k, v) in &r.fields {
            if v.trim().is_empty() {
                continue;
            }
            row[pos[k.as_str()]] = Some(TCell {
                text: v.clone(),
                vtype: CellType::String,
                extract: ei,
                row: i,
                artifact: r.artifact_idx,
                loc: Loc::Record {
                    path: r.path.clone(),
                    field: k.clone(),
                },
            });
        }
        rows.push(row);
    }
    Table {
        id: spec.id.clone(),
        columns,
        rows,
        records: true,
        ..Table::default()
    }
}

fn from_cells(
    spec: &TableSpec,
    h: &HeaderSpec,
    ei: usize,
    x: &ExtractRef,
    idx: &[u32],
) -> Result<Table> {
    let cells = x.data.cells();
    let mut grid: BTreeMap<u32, BTreeMap<u32, u32>> = BTreeMap::new();
    for &i in idx {
        let c = &cells[i as usize];
        if !c.text.trim().is_empty() {
            grid.entry(c.r).or_default().insert(c.c, i);
        }
    }
    let anchor = re(&h.anchor)?;
    ensure!(h.occurrence >= 1, "header.occurrence starts at 1");
    let (hr, hc) = grid
        .iter()
        .flat_map(|(r, cols)| {
            cols.iter()
                .filter(|(_, i)| anchor.is_match(&clean(&cells[**i as usize].text)))
                .map(move |(c, _)| (*r, *c))
        })
        .nth(h.occurrence as usize - 1)
        .with_context(|| {
            format!(
                "header anchor {:?} (occurrence {}) not found (template miss)",
                h.anchor, h.occurrence
            )
        })?;
    let hc = hc.checked_sub(h.lead).with_context(|| {
        format!(
            "header.lead {}: the anchor is in column {} of the sheet",
            h.lead,
            hc + 1
        )
    })?;
    let depth = h.rows;
    let header_rows: Vec<u32> = (hr..hr + depth).collect();
    let max_c = header_rows
        .iter()
        .filter_map(|r| grid.get(r))
        .filter_map(|cols| cols.keys().next_back().copied())
        .max()
        .unwrap_or(hc)
        .max(hc + h.min_width.saturating_sub(1));
    let ncols = (max_c - hc + 1) as usize;
    let mut parts: Vec<Vec<String>> = vec![Vec::new(); ncols];
    for (k, r) in header_rows.iter().enumerate() {
        let last = k + 1 == header_rows.len();
        let mut carry: Option<String> = None;
        for (j, part) in parts.iter_mut().enumerate() {
            let c = hc + u32::try_from(j)?;
            let t = grid
                .get(r)
                .and_then(|cols| cols.get(&c))
                .map(|i| clean(&cells[*i as usize].text))
                .filter(|t| !t.is_empty());
            let t = match t {
                Some(t) => {
                    carry = Some(t.clone());
                    Some(t)
                }
                None if h.fill_right && !last => carry.clone(),
                None => None,
            };
            if let Some(t) = t {
                part.push(t);
            }
        }
    }
    let title = spec
        .above
        .as_ref()
        .map(|a| -> Result<(String, TCell)> {
            let rx = re(&a.pattern)?;
            grid.range(..hr)
                .flat_map(|(_, cols)| cols.values())
                .find_map(|&i| {
                    let c = &cells[i as usize];
                    let text = clean(&c.text);
                    let caps = rx.captures(&text)?;
                    let got = caps.get(1).or_else(|| caps.get(0))?.as_str().to_owned();
                    Some((i, c, got))
                })
                .map(|(i, c, got)| {
                    let loc = match (&c.sheet, &c.a1) {
                        (Some(s), Some(a1)) => Loc::Sheet {
                            sheet: s.clone(),
                            a1: a1.clone(),
                        },
                        _ => Loc::Html {
                            table: 0,
                            row: c.r,
                            col: c.c,
                        },
                    };
                    (
                        a.into.clone(),
                        TCell {
                            text: got,
                            vtype: c.vtype,
                            extract: ei,
                            row: i,
                            artifact: c.artifact_idx,
                            loc,
                        },
                    )
                })
                .with_context(|| {
                    format!(
                        "no cell above the header matches `above.pattern` {:?}",
                        a.pattern
                    )
                })
        })
        .transpose()?;
    let mut columns = Vec::with_capacity(ncols);
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (j, p) in parts.iter().enumerate() {
        let mut name = if p.is_empty() {
            format!(
                "#{}",
                crate::connectors::dcs_census::col_letters(hc + u32::try_from(j)?)
            )
        } else {
            p.join(" ")
        };
        if let Some(fix) = spec.rename.get(&name) {
            name.clone_from(fix);
        }
        let n = seen.entry(name.clone()).or_default();
        *n += 1;
        if *n > 1 {
            name = format!("{name} ({n})");
        }
        columns.push(name);
    }
    let stop: Vec<Regex> = spec
        .rows
        .stop
        .iter()
        .map(|s| re(s))
        .collect::<Result<_>>()?;
    let skip: Vec<Regex> = spec
        .rows
        .skip
        .iter()
        .map(|s| re(s))
        .collect::<Result<_>>()?;
    let join: Vec<Regex> = spec
        .rows
        .join
        .iter()
        .map(|s| re(s))
        .collect::<Result<_>>()?;
    let last_header = hr + depth - 1;
    let max_row = grid.keys().next_back().copied().unwrap_or(last_header);
    let mut rows: Vec<Vec<Option<TCell>>> = Vec::new();
    let mut blanks = 0u32;
    let mut started = false;
    for r in last_header + 1..=max_row {
        let in_range: Vec<(u32, u32)> = grid
            .get(&r)
            .map(|cols| {
                cols.range(hc..=max_c)
                    .map(|(c, i)| (*c, *i))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if in_range.is_empty() {
            if started {
                blanks += 1;
                if blanks >= spec.rows.until_blank {
                    break;
                }
            }
            continue;
        }
        blanks = 0;
        let first = clean(&cells[in_range[0].1 as usize].text);
        if stop.iter().any(|s| s.is_match(&first)) {
            break;
        }
        started = true;
        if skip.iter().any(|s| s.is_match(&first)) {
            continue;
        }
        let mut row = vec![None; ncols];
        for (c, i) in in_range {
            let cell = &cells[i as usize];
            let loc = match (&cell.sheet, &cell.a1) {
                (Some(s), Some(a1)) => Loc::Sheet {
                    sheet: s.clone(),
                    a1: a1.clone(),
                },
                _ => Loc::Html {
                    table: cell
                        .table_id
                        .rsplit('#')
                        .next()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(0),
                    row: cell.r,
                    col: cell.c,
                },
            };
            row[(c - hc) as usize] = Some(TCell {
                text: cell.text.clone(),
                vtype: cell.vtype,
                extract: ei,
                row: i,
                artifact: cell.artifact_idx,
                loc,
            });
        }
        if join.iter().any(|j| j.is_match(&first))
            && let Some(prev) = rows.last_mut()
            && (1..ncols).any(|j| prev[j].is_none() && row[j].is_some())
        {
            for j in 1..ncols {
                if prev[j].is_none() {
                    prev[j] = row[j].take();
                }
            }
            if let (Some(p), Some(n)) = (prev[0].as_mut(), row[0].as_ref()) {
                p.text = format!("{} {}", clean(&p.text), clean(&n.text));
            }
            continue;
        }
        rows.push(row);
    }
    if let Some((into, cell)) = title {
        ensure!(
            !columns.contains(&into),
            "table {}: `above.into` column {into:?} already exists",
            spec.id
        );
        columns.push(into);
        for row in &mut rows {
            row.push(Some(cell.clone()));
        }
    }
    Ok(Table {
        id: spec.id.clone(),
        columns,
        rows,
        ..Table::default()
    })
}

// ───────────────────────────── names → codes ───────────────────────────────

/// Lowercase ASCII letters and digits only ("Nuwara-Eliya" == "NUWARA ELIYA").
#[must_use]
pub fn norm(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Printed unit names → codes, per admin level, with the reviewed aliases
/// of `registry/crosswalks/ds-name-aliases.csv` (and level suffixes like
/// "District" stripped).
#[derive(Debug, Default)]
pub struct Names {
    by_level: HashMap<i16, HashMap<String, String>>,
    alias: HashMap<(i16, String), String>,
}

impl Names {
    pub fn new(units: &[UnitRef], aliases_csv: Option<&str>) -> Result<Self> {
        let mut by_level: HashMap<i16, HashMap<String, String>> = HashMap::new();
        for u in units {
            by_level
                .entry(u.level)
                .or_default()
                .insert(norm(strip_suffix(&u.name_en)), u.code.clone());
        }
        let mut alias = HashMap::new();
        for line in aliases_csv
            .unwrap_or_default()
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
        {
            let f: Vec<&str> = line.splitn(4, ',').collect();
            ensure!(f.len() >= 3, "bad alias line {line:?}");
            let level: i16 = f[0]
                .parse()
                .with_context(|| format!("alias level {line:?}"))?;
            alias.insert((level, f[1].to_owned()), f[2].to_owned());
        }
        Ok(Self { by_level, alias })
    }

    /// `None` when the name is not a unit of `level`. A province (level 1)
    /// is the text before the word "province" ("Uva province Local Government
    /// Authorities", "Western Province"), or the name without a trailing "PC".
    #[must_use]
    pub fn resolve(&self, level: i16, name: &str) -> Option<(String, &'static str)> {
        let m = self.by_level.get(&level)?;
        let n = if level == 1 {
            norm(province_head(name))
        } else {
            norm(strip_suffix(name))
        };
        if let Some(c) = m.get(&n) {
            return Some((c.clone(), "name_exact"));
        }
        let a = self.alias.get(&(level, n))?;
        m.get(a).map(|c| (c.clone(), "name_alias"))
    }
}

/// The text before the word "province", else the name without " PC".
fn province_head(s: &str) -> &str {
    let t = s.trim();
    let head = t
        .to_ascii_lowercase()
        .find("province")
        .map_or(t, |i| t[..i].trim_end());
    head.strip_suffix(" PC")
        .or_else(|| head.strip_suffix(" pc"))
        .unwrap_or(head)
}

fn strip_suffix(s: &str) -> &str {
    let t = s.trim();
    for suf in [
        " District",
        " DISTRICT",
        " Province",
        " PROVINCE",
        " District Secretariat",
    ] {
        if let Some(x) = t.strip_suffix(suf) {
            return x;
        }
    }
    t
}

// ───────────────────────────── mapping ─────────────────────────────────────

fn parse_number(text: &str, spec: Option<&NumberSpec>) -> Result<Option<f64>> {
    let t = text.trim();
    if let Some(n) = spec
        && n.missing.iter().any(|m| m.trim() == t)
    {
        return Ok(None);
    }
    if t.is_empty() {
        return Ok(None);
    }
    let mut s = t.to_owned();
    if let Some(th) = spec.and_then(|n| n.thousands.as_deref()) {
        s = s.replace(th, "");
    }
    if let Some(d) = spec.and_then(|n| n.decimal.as_deref())
        && d != "."
    {
        s = s.replace(d, ".");
    }
    let s = s.replace(' ', "");
    let v: f64 = s
        .parse()
        .with_context(|| format!("non-numeric value {t:?}"))?;
    ensure!(v.is_finite(), "non-finite value {t:?}");
    Ok(Some(v * spec.and_then(|n| n.scale).unwrap_or(1.0)))
}

fn freq_of(s: &str) -> Result<Freq> {
    if s.len() == 1
        && let Some(f) = s.chars().next().and_then(Freq::from_char)
    {
        return Ok(f);
    }
    Freq::from_period_type(s).with_context(|| format!("unknown frequency {s:?}"))
}

fn period_code(
    text: &str,
    p: &PeriodOut,
    freq: Freq,
    cal: &lanka_core::Calendars,
) -> Result<String> {
    let period = match p.parse.as_deref() {
        None | Some("as_is") => Period::parse(freq, text, cal),
        Some("year") => {
            ensure!(
                text.len() == 4 && text.bytes().all(|b| b.is_ascii_digit()),
                "{text:?} is not a year"
            );
            Period::parse(freq, text, cal)
        }
        Some(fmt) => {
            let d = parse_date(text, fmt)
                .with_context(|| format!("{text:?} is not a date of format {fmt:?}"))?;
            Period::new(freq, d, cal)
        }
    }
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(period.render(cal))
}

fn locator(t: &Table, r: usize, cell: Option<&TCell>) -> Value {
    let url = t.urls.get(r).cloned().unwrap_or_default();
    match cell.map(|c| &c.loc) {
        Some(Loc::Sheet { sheet, a1 }) => json!({ "url": url, "sheet": sheet, "cell": a1 }),
        Some(Loc::Html { table, row, col }) => {
            json!({ "url": url, "table": table, "row": row, "col": col })
        }
        Some(Loc::Record { path, field }) => json!({ "url": url, "path": path, "field": field }),
        None => json!({ "url": url }),
    }
}

/// The compiled output of one `outputs[]` entry.
struct COut<'s> {
    filters: Vec<(usize, &'s Filter, Option<Regex>)>,
    melt: Vec<usize>,
    indicator: Option<CSrc>,
    geo: Option<(CSrc, &'s GeoOut)>,
    period: Option<(CSrc, Freq)>,
    dims: Vec<(String, CSrc)>,
    value: Option<CSrc>,
    lo: Option<CSrc>,
    hi: Option<CSrc>,
    status: Option<CSrc>,
    since: Option<(CSrc, &'s SinceSpec)>,
}

impl<'s> COut<'s> {
    fn new(spec: &'s OutputSpec, t: &Table) -> Result<Self> {
        let mut filters = Vec::new();
        for f in &spec.filter {
            let c = match t.col(&f.column) {
                Some(c) => c,
                None if t.records => usize::MAX,
                None => bail!("filter: no column {:?} in {}", f.column, t.id),
            };
            filters.push((c, f, f.regex.as_deref().map(re).transpose()?));
        }
        let melt = match &spec.melt {
            None => Vec::new(),
            Some(m) => {
                let rx = re(&m.columns)?;
                let v: Vec<usize> = t
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| rx.is_match(c) && !m.exclude.contains(c))
                    .map(|(i, _)| i)
                    .collect();
                ensure!(
                    !v.is_empty(),
                    "melt: no column of {} matches {:?} (columns: {})",
                    t.id,
                    m.columns,
                    t.columns.join(" | ")
                );
                v
            }
        };
        let opt = |s: &Option<Src>| s.as_ref().map(|s| CSrc::new(s.full())).transpose();
        Ok(Self {
            filters,
            melt,
            indicator: opt(&spec.indicator)?,
            geo: spec
                .geo
                .as_ref()
                .map(|g| CSrc::new(g.src.clone()).map(|c| (c, g)))
                .transpose()?,
            period: spec
                .period
                .as_ref()
                .map(|p| -> Result<_> { Ok((CSrc::new(p.src.clone())?, freq_of(&p.freq)?)) })
                .transpose()?,
            dims: spec
                .dims
                .iter()
                .map(|(k, s)| CSrc::new(s.full()).map(|c| (k.clone(), c)))
                .collect::<Result<_>>()?,
            value: spec
                .value
                .as_ref()
                .map(|v| CSrc::new(v.src.clone()))
                .transpose()?,
            lo: spec
                .lo
                .as_ref()
                .map(|v| CSrc::new(v.src.clone()))
                .transpose()?,
            hi: spec
                .hi
                .as_ref()
                .map(|v| CSrc::new(v.src.clone()))
                .transpose()?,
            status: spec
                .status
                .as_ref()
                .map(|s| CSrc::new(s.src.clone()))
                .transpose()?,
            since: match spec.status.as_ref().and_then(|s| s.since.as_ref()) {
                None => None,
                Some(s) => {
                    ensure!(
                        spec.status
                            .as_ref()
                            .is_some_and(|st| st.codes.contains_key(&s.code)),
                        "status.since: code {:?} is not in status.codes",
                        s.code
                    );
                    Some((CSrc::new(s.src.clone())?, s))
                }
            },
        })
    }

    fn keep(&self, t: &Table, r: usize) -> bool {
        self.filters.iter().all(|(c, f, rx)| {
            let v = t.rows[r]
                .get(*c)
                .and_then(Option::as_ref)
                .map(|c| clean(&c.text))
                .unwrap_or_default();
            f.eq.as_ref().is_none_or(|e| &v == e)
                && (f.any_of.is_empty() || f.any_of.contains(&v))
                && !f.not_in.contains(&v)
                && rx.as_ref().is_none_or(|r| r.is_match(&v))
                && f.empty.is_none_or(|e| e == v.is_empty())
        })
    }
}

/// Outcome counters of one output (warnings).
#[derive(Debug, Default)]
struct Counts {
    rows: usize,
    /// Observation keys delivered so far in this dataset → where.
    keys: HashMap<(String, String, String, String), String>,
    skipped_names: BTreeMap<String, usize>,
    unmatched: BTreeSet<String>,
}

/// Maps assembled tables to outputs (the tabular drivers' `standardise`).
pub fn standardise(
    spec: &StdSpec,
    ctx: &StdCtx<'_>,
    extracts: &[ExtractRef],
    sink: &mut dyn OutputSink,
) -> Result<()> {
    let tables = assemble(&spec.tables, extracts)?;
    let tables = with_record_tables(spec, tables, extracts)?;
    let alias_path = ctx.registry.root.join("crosswalks/ds-name-aliases.csv");
    let aliases = std::fs::read_to_string(&alias_path).ok();
    let names = Names::new(&ctx.lookup.units, aliases.as_deref())?;
    // Outputs of the same dataset are written into one version.
    let mut order: Vec<String> = Vec::new();
    let mut by_ds: HashMap<String, Vec<&OutputSpec>> = HashMap::new();
    for o in &spec.outputs {
        let ds = o.dataset.clone().unwrap_or_else(|| spec.dataset.clone());
        if !by_ds.contains_key(&ds) {
            order.push(ds.clone());
        }
        by_ds.entry(ds).or_default().push(o);
    }
    let vintage = match &spec.vintage {
        None => None,
        Some(VintageSpec::Fixed(s)) => Some(s.clone()),
        Some(VintageSpec::From(f)) => {
            // Evaluated on the first row of the first output's table.
            let s = CSrc::new((**f).clone())?;
            let empty = Table::default();
            let t = spec
                .outputs
                .first()
                .and_then(|o| tables.get(&o.table))
                .filter(|t| !t.rows.is_empty())
                .unwrap_or(&empty);
            if t.rows.is_empty() {
                None
            } else {
                RowCtx {
                    t,
                    r: 0,
                    melt: None,
                    tables: &tables,
                }
                .eval(&s, false)
                .context("vintage")?
            }
        }
    };
    for ds_id in order {
        let ds = ctx
            .registry
            .dataset(&ds_id)
            .with_context(|| format!("registry has no dataset {ds_id}"))?;
        let outs = &by_ds[&ds_id];
        let features = outs.iter().any(|o| o.feature.is_some());
        ensure!(
            outs.iter().all(|o| o.feature.is_some() == features),
            "{ds_id}: outputs mix observations and features"
        );
        sink.begin(OutputHeader {
            dataset_id: ds_id.clone(),
            kind: if features {
                OutputKind::Features
            } else {
                OutputKind::Observations
            },
            vintage: vintage.clone(),
        })?;
        let mut keys: HashMap<(String, String, String, String), String> = HashMap::new();
        for o in outs {
            let t = tables
                .get(&o.table)
                .with_context(|| format!("output: no table {:?}", o.table))?;
            let mut counts = Counts {
                keys: std::mem::take(&mut keys),
                ..Counts::default()
            };
            if features {
                map_features(ctx.registry, ds, o, t, &tables, sink, &mut counts)
                    .with_context(|| format!("{ds_id} from table {}", t.id))?;
            } else {
                map_obs(ctx, ds, o, t, &tables, &names, sink, &mut counts)
                    .with_context(|| format!("{ds_id} from table {}", t.id))?;
            }
            keys = std::mem::take(&mut counts.keys);
            for (n, k) in &counts.skipped_names {
                ctx.warn(format!(
                    "{ds_id}/{}: {k} row(s) for {n:?} skipped (not a unit)",
                    t.id
                ));
            }
            if counts.rows == 0 {
                let msg = format!("{ds_id}: table {} produced no rows", t.id);
                if spec.allow_empty {
                    ctx.warn(msg);
                } else {
                    bail!(msg);
                }
            }
        }
        sink.end()?;
    }
    Ok(())
}

/// Record extracts need no assembly spec: a table per `table_id` is made
/// available under that id when no declared table has it.
fn with_record_tables(
    spec: &StdSpec,
    mut tables: HashMap<String, Table>,
    extracts: &[ExtractRef],
) -> Result<HashMap<String, Table>> {
    let wanted: BTreeSet<&str> = spec
        .outputs
        .iter()
        .map(|o| o.table.as_str())
        .chain(
            spec.outputs
                .iter()
                .flat_map(|o| o.dims.values().chain(o.indicator.iter()))
                .filter_map(|s| match s {
                    Src::Full(f) => f.table.as_deref(),
                    Src::Column(_) => None,
                }),
        )
        .chain(match &spec.vintage {
            Some(VintageSpec::From(f)) => f.table.as_deref(),
            _ => None,
        })
        .chain(
            spec.outputs
                .iter()
                .filter_map(|o| o.feature.as_ref()?.line.as_ref())
                .flat_map(|l| {
                    [
                        Some(l.through.as_str()),
                        l.points.as_ref().map(|p| p.table.as_str()),
                    ]
                    .into_iter()
                    .flatten()
                }),
        )
        .filter(|t| !tables.contains_key(*t))
        .collect();
    for id in wanted {
        let auto = TableSpec {
            id: id.to_owned(),
            artifact: None,
            source: Some(format!("^{}$", regex::escape(id))),
            header: None,
            rows: RowsSpec::default(),
            rename: BTreeMap::new(),
            fill_down: Vec::new(),
            section: None,
            above: None,
        };
        let t = assemble(std::slice::from_ref(&auto), extracts)?;
        tables.extend(t);
    }
    Ok(tables)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn map_obs(
    ctx: &StdCtx<'_>,
    ds: &crate::registry::DatasetSpec,
    o: &OutputSpec,
    t: &Table,
    tables: &HashMap<String, Table>,
    names: &Names,
    sink: &mut dyn OutputSink,
    counts: &mut Counts,
) -> Result<()> {
    let c = COut::new(o, t)?;
    let ind_src = c.indicator.as_ref().context("output needs `indicator`")?;
    let geo = c.geo.as_ref().context("output needs `geo`")?;
    let (period_src, freq) = c.period.as_ref().context("output needs `period`")?;
    let value_src = c.value.as_ref().context("output needs `value`")?;
    let vspec = o.value.as_ref().and_then(|v| v.number.as_ref());
    let declared: BTreeSet<&str> = ds.indicators.iter().map(|i| i.id.as_str()).collect();
    let method = o.method.unwrap_or(Method::SheetCell);
    let root = ctx.profile.admin.root().to_owned();
    let melt: Vec<Option<usize>> = if c.melt.is_empty() {
        vec![None]
    } else {
        c.melt.iter().copied().map(Some).collect()
    };
    ensure!(
        !o.sum_duplicates || (o.lo.is_none() && o.hi.is_none()),
        "table {}: `sum_duplicates` cannot carry `lo`/`hi`",
        t.id
    );
    let mut summed: Vec<ObsRow> = Vec::new();
    let mut summed_at: HashMap<(String, String, String, String), usize> = HashMap::new();
    for r in 0..t.rows.len() {
        if !c.keep(t, r) {
            continue;
        }
        for m in &melt {
            let rc = RowCtx {
                t,
                r,
                melt: *m,
                tables,
            };
            let at = || {
                format!(
                    "table {} row {}{}",
                    t.id,
                    r + 1,
                    m.map(|m| format!(" column {:?}", t.columns[m]))
                        .unwrap_or_default()
                )
            };
            let vcell = rc.source_cell(value_src)?;
            let Some(vtext) = rc.eval(value_src, true).with_context(at)? else {
                continue;
            };
            let Some(value) = parse_number(&vtext, vspec).with_context(at)? else {
                continue;
            };
            let Some(indicator) = rc.eval(ind_src, false).with_context(at)? else {
                continue;
            };
            ensure!(
                declared.contains(indicator.as_str()),
                "{}: indicator {indicator:?} is not declared by {}",
                at(),
                ds.id
            );
            // geography
            let (gsrc, g) = geo;
            let geo_code = if g.root {
                root.clone()
            } else if let Some(code) = &g.code {
                code.clone()
            } else {
                let Some(text) = rc.eval(gsrc, false).with_context(at)? else {
                    continue;
                };
                if g.skip.iter().any(|s| norm(s) == norm(&text)) {
                    *counts.skipped_names.entry(text).or_default() += 1;
                    continue;
                }
                if g.root_names.iter().any(|s| norm(s) == norm(&text)) {
                    root.clone()
                } else {
                    match g.matching.unwrap_or(GeoMatch::Code) {
                        GeoMatch::Code => text,
                        GeoMatch::Name => {
                            let level = g.level.context("geo match: name needs `level`")?;
                            match names.resolve(level, &text) {
                                Some((code, _)) => code,
                                None => {
                                    counts.unmatched.insert(text);
                                    continue;
                                }
                            }
                        }
                    }
                }
            };
            let Some(ptext) = rc.eval(period_src, false).with_context(at)? else {
                continue;
            };
            let p = o.period.as_ref().context("period")?;
            let period = period_code(&ptext, p, *freq, &ctx.profile.calendars).with_context(at)?;
            let mut pairs: Vec<(String, String)> = Vec::new();
            let mut dropped = false;
            for (k, s) in &c.dims {
                match rc.eval(s, false).with_context(at)? {
                    Some(v) => pairs.push((k.clone(), v)),
                    None => {
                        dropped = true;
                        break;
                    }
                }
            }
            if dropped {
                continue;
            }
            let refs: Vec<(&str, &str)> = pairs
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let bound = |s: &Option<CSrc>, spec: &Option<ValueOut>| -> Result<Option<f64>> {
                match s {
                    None => Ok(None),
                    Some(s) => match rc.eval(s, true)? {
                        None => Ok(None),
                        Some(t) => parse_number(
                            &t,
                            spec.as_ref().and_then(|v| v.number.as_ref()).or(vspec),
                        ),
                    },
                }
            };
            let lo = bound(&c.lo, &o.lo).with_context(at)?;
            let hi = bound(&c.hi, &o.hi).with_context(at)?;
            let since = match &c.since {
                None => None,
                Some((s, spec)) => match rc.eval(s, false).with_context(at)? {
                    None => None,
                    Some(first) => {
                        let first = Period::parse(*freq, &first, &ctx.profile.calendars)
                            .map_err(|e| anyhow::anyhow!("status.since: {e}"))
                            .with_context(at)?;
                        let this = Period::parse(*freq, &period, &ctx.profile.calendars)
                            .map_err(|e| anyhow::anyhow!("{e}"))
                            .with_context(at)?;
                        (this.start >= first.start).then_some(spec.code.as_str())
                    }
                },
            };
            let (basis, status) = match (&c.status, &o.status) {
                (Some(_), Some(spec)) if since.is_some() => since
                    .and_then(|k| spec.codes.get(k).copied())
                    .unwrap_or(spec.default),
                (Some(s), Some(spec)) if s.has_base() => match rc.eval(s, false)? {
                    Some(code) => spec.codes.get(&code).copied().unwrap_or(spec.default),
                    None => spec.default,
                },
                (Some(_), Some(spec)) => spec.default,
                _ => (Basis::Reported, Status::Normal),
            };
            let dims = crate::connector::dims_key(&refs);
            let key = (
                indicator.clone(),
                geo_code.clone(),
                period.clone(),
                dims.clone(),
            );
            if let Some(&i) = summed_at.get(&key) {
                let prev = &mut summed[i];
                prev.value = Some(prev.value.unwrap_or(0.0) + value);
                let more = vcell.map_or(vtext, |c| c.text.trim().to_owned());
                prev.verbatim = Some(format!(
                    "{} + {more}",
                    prev.verbatim.as_deref().unwrap_or("")
                ));
                continue;
            }
            if let Some(prev) = counts.keys.insert(key.clone(), at()) {
                bail!(
                    "duplicate key {indicator} {geo_code} {period} {dims:?}: {} and {prev} (header typo? use `rename`)",
                    at()
                );
            }
            counts.rows += 1;
            let row = ObsRow {
                indicator_id: indicator,
                geo_code,
                period,
                dims,
                value: Some(value),
                lo,
                hi,
                basis,
                status,
                flags: Flags::EMPTY,
                artifact: vcell.map_or(0, |c| c.artifact as usize),
                prov: vcell.map(|c| CellProv {
                    extract: c.extract,
                    row: c.row,
                }),
                locator: locator(t, r, vcell),
                verbatim: Some(vcell.map_or(vtext, |c| c.text.trim().to_owned())),
                method,
                confidence: Some(1.0),
            };
            if o.sum_duplicates {
                summed_at.insert(key, summed.len());
                summed.push(row);
            } else {
                sink.obs(row)?;
            }
        }
    }
    for row in summed {
        sink.obs(row)?;
    }
    if !counts.unmatched.is_empty() {
        bail!(
            "{} unmatched geography name(s) in table {} (add them to `skip`, `root_names` or registry/crosswalks/ds-name-aliases.csv): {}",
            counts.unmatched.len(),
            t.id,
            counts
                .unmatched
                .iter()
                .take(30)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    Ok(())
}

fn map_features(
    registry: &Registry,
    ds: &crate::registry::DatasetSpec,
    o: &OutputSpec,
    t: &Table,
    tables: &HashMap<String, Table>,
    sink: &mut dyn OutputSink,
    counts: &mut Counts,
) -> Result<()> {
    let _ = registry;
    let c = COut::new(o, t)?;
    let f = o.feature.as_ref().context("feature")?;
    let key = CSrc::new(f.key.full())?;
    let kind = CSrc::new(f.kind.full())?;
    let name = f.name.as_ref().map(|n| CSrc::new(n.full())).transpose()?;
    let fields: BTreeMap<&str, &FieldSpec> =
        ds.fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let shape = match (&f.line, &f.lon, &f.lat) {
        (Some(l), None, None) => Shape::Line(LineIndex::new(l, tables, &fields)?),
        (None, Some(x), Some(y)) => {
            Shape::Point(Box::new((CSrc::new(x.full())?, CSrc::new(y.full())?)))
        }
        _ => bail!("{}: a feature needs `lon` and `lat`, or `line`", t.id),
    };
    let mut attrs: Vec<(String, &FieldSpec, CSrc)> = Vec::new();
    for (k, s) in &f.attrs {
        let fs = fields
            .get(k.as_str())
            .with_context(|| format!("attribute {k:?} is not a declared field of {}", ds.id))?;
        attrs.push((k.clone(), fs, CSrc::new(s.full())?));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for r in 0..t.rows.len() {
        if !c.keep(t, r) {
            continue;
        }
        let rc = RowCtx {
            t,
            r,
            melt: None,
            tables,
        };
        let at = || format!("table {} row {}", t.id, r + 1);
        let (Some(k), Some(kd)) = (
            rc.eval(&key, false).with_context(at)?,
            rc.eval(&kind, false).with_context(at)?,
        ) else {
            continue;
        };
        if f.distinct && seen.contains(&k) {
            continue;
        }
        let mut extra: Vec<(&str, usize)> = Vec::new();
        let g = match &shape {
            Shape::Point(ll) => {
                let (lon, lat) = &**ll;
                let (Some(x), Some(y)) = (
                    rc.eval(lon, false).with_context(at)?,
                    rc.eval(lat, false).with_context(at)?,
                ) else {
                    continue;
                };
                let x: f64 = x.parse().with_context(|| format!("{}: lon {x:?}", at()))?;
                let y: f64 = y.parse().with_context(|| format!("{}: lat {y:?}", at()))?;
                ensure!(x.is_finite() && y.is_finite(), "{}: non-finite point", at());
                crate::geom::Geometry::Point([x, y])
            }
            Shape::Line(li) => {
                let coords = li
                    .line(&k)
                    .with_context(|| format!("{}: line {k:?}", at()))?;
                if let Some(c) = &li.count {
                    extra.push((c.as_str(), coords.len()));
                }
                crate::geom::Geometry::LineString(coords)
            }
        };
        let [x, y] = g
            .rep_point()
            .with_context(|| format!("{}: empty geometry", at()))?;
        if !seen.insert(k.clone()) {
            ensure!(f.distinct, "{}: duplicate feature key {k:?}", at());
            continue;
        }
        let mut map = serde_json::Map::new();
        for (n, fs, s) in &attrs {
            if let Some(v) = rc.eval(s, false).with_context(at)?
                && let Some(tv) = crate::drivers::feature_rules::typed(fs, &v)
            {
                map.insert(n.clone(), tv);
            }
        }
        for (n, v) in extra {
            map.insert(n.to_owned(), Value::from(v));
        }
        let kcell = rc.source_cell(&key)?;
        counts.rows += 1;
        sink.feature(FeatureIn {
            key: k,
            kind: kd,
            name_en: name
                .as_ref()
                .map(|n| rc.eval(n, false))
                .transpose()?
                .flatten(),
            name_si: None,
            name_ta: None,
            geometry: g.to_geojson6(),
            rep: [crate::geom::round6(x), crate::geom::round6(y)],
            attrs: map,
            flags: Flags::EMPTY,
            entity_id: None,
            artifact: kcell.map_or(0, |c| c.artifact as usize),
            prov: kcell.map(|c| CellProv {
                extract: c.extract,
                row: c.row,
            }),
        })?;
    }
    Ok(())
}

/// How a feature output makes its geometry.
enum Shape {
    Point(Box<(CSrc, CSrc)>),
    Line(LineIndex),
}

/// A line's vertex: a named point of the `points` table, or coordinates
/// read from the vertex row itself.
enum Vertex {
    Named(String),
    At(crate::geom::Coord),
}

/// The vertices of every line of one output, grouped by owner key.
struct LineIndex {
    lines: HashMap<String, Vec<(f64, Vertex)>>,
    points: HashMap<String, crate::geom::Coord>,
    count: Option<String>,
}

fn parse_coord(x: &str, y: &str, at: &dyn Fn() -> String) -> Result<crate::geom::Coord> {
    let px: f64 = x.parse().with_context(|| format!("{}: lon {x:?}", at()))?;
    let py: f64 = y.parse().with_context(|| format!("{}: lat {y:?}", at()))?;
    ensure!(
        px.is_finite() && py.is_finite(),
        "{}: non-finite point",
        at()
    );
    Ok([px, py])
}

impl LineIndex {
    fn new(
        l: &LineSpec,
        tables: &HashMap<String, Table>,
        fields: &BTreeMap<&str, &FieldSpec>,
    ) -> Result<Self> {
        if let Some(c) = &l.count {
            let f = fields
                .get(c.as_str())
                .with_context(|| format!("line.count {c:?} is not a declared field"))?;
            ensure!(
                f.ty == crate::registry::FieldType::Integer,
                "line.count field {c:?} must be an integer"
            );
        }
        let through = tables
            .get(&l.through)
            .with_context(|| format!("line.through: no table {:?}", l.through))?;
        let col = |t: &Table, n: &str| {
            t.col(n)
                .with_context(|| format!("table {}: no column {n:?}", t.id))
        };
        let by = col(through, &l.by)?;
        // Named vertices (`point` + `points`) or vertices with coordinates (`lon` + `lat`).
        let named = match (&l.point, &l.points, &l.lon, &l.lat) {
            (Some(p), Some(_), None, None) => Some(col(through, p)?),
            (None, None, Some(_), Some(_)) => None,
            _ => bail!(
                "line: give `point` and `points`, or `lon` and `lat` columns of `through`, not both"
            ),
        };
        let xy = match (&l.lon, &l.lat) {
            (Some(x), Some(y)) => Some((col(through, x)?, col(through, y)?)),
            _ => None,
        };
        let ord = l.order.as_deref().map(|o| col(through, o)).transpose()?;
        let mut lines: HashMap<String, Vec<(f64, Vertex)>> = HashMap::new();
        for (i, row) in through.rows.iter().enumerate() {
            let text = |c: usize| row.get(c).and_then(Option::as_ref).map(|c| clean(&c.text));
            let at = || format!("table {} row {}", through.id, i + 1);
            let Some(owner) = text(by) else { continue };
            let vertex = match (named, xy) {
                (Some(pc), _) => {
                    let Some(p) = text(pc) else { continue };
                    Vertex::Named(p)
                }
                (None, Some((xc, yc))) => {
                    let (Some(x), Some(y)) = (text(xc), text(yc)) else {
                        continue;
                    };
                    Vertex::At(parse_coord(&x, &y, &at)?)
                }
                (None, None) => unreachable!("checked above"),
            };
            let o = match ord {
                Some(c) => text(c)
                    .and_then(|t| t.parse::<f64>().ok())
                    .with_context(|| format!("{}: no numeric order", at()))?,
                None => i as f64,
            };
            lines.entry(owner).or_default().push((o, vertex));
        }
        for v in lines.values_mut() {
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        let mut points = HashMap::new();
        if let Some(ps) = &l.points {
            let pts = tables
                .get(&ps.table)
                .with_context(|| format!("line.points: no table {:?}", ps.table))?;
            let (kc, xc, yc) = (col(pts, &ps.key)?, col(pts, &ps.lon)?, col(pts, &ps.lat)?);
            for (i, row) in pts.rows.iter().enumerate() {
                let text = |c: usize| row.get(c).and_then(Option::as_ref).map(|c| clean(&c.text));
                let (Some(k), Some(x), Some(y)) = (text(kc), text(xc), text(yc)) else {
                    continue;
                };
                let at = || format!("table {} row {}", pts.id, i + 1);
                let c = parse_coord(&x, &y, &at)?;
                ensure!(
                    points.insert(k.clone(), c).is_none(),
                    "{}: duplicate point key {k:?}",
                    at()
                );
            }
        }
        Ok(Self {
            lines,
            points,
            count: l.count.clone(),
        })
    }

    /// The vertices of the line of owner `key` (at least two, every named one a known point).
    fn line(&self, key: &str) -> Result<Vec<crate::geom::Coord>> {
        let vs = self.lines.get(key).context("no vertex rows")?;
        let coords = vs
            .iter()
            .map(|(_, v)| match v {
                Vertex::At(c) => Ok(*c),
                Vertex::Named(n) => self
                    .points
                    .get(n)
                    .copied()
                    .with_context(|| format!("vertex {n:?} is not a known point")),
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(coords.len() >= 2, "a line needs at least two vertices");
        Ok(coords)
    }
}

/// Shared handle so drivers can keep a parsed spec behind an `Arc`.
pub type SharedStd = Arc<StdSpec>;

#[cfg(test)]
mod tests {
    use super::*;

    fn table(id: &str, cols: &[&str], rows: &[&[&str]]) -> Table {
        let cell = |text: &str| {
            Some(TCell {
                text: text.to_owned(),
                vtype: CellType::String,
                extract: 0,
                row: 0,
                artifact: 0,
                loc: Loc::Record {
                    path: "$".into(),
                    field: "x".into(),
                },
            })
        };
        Table {
            id: id.to_owned(),
            columns: cols.iter().map(|c| (*c).to_owned()).collect(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| cell(c)).collect())
                .collect(),
            keys: vec![String::new(); rows.len()],
            urls: vec![String::new(); rows.len()],
            records: true,
        }
    }

    fn line_spec(order: Option<&str>) -> LineSpec {
        serde_json::from_value(serde_json::json!({
            "through": "rs", "by": "route", "point": "stop", "order": order,
            "count": "n",
            "points": { "table": "stops", "key": "name", "lon": "lng", "lat": "lat" }
        }))
        .expect("line spec")
    }

    fn tables(rs: Table) -> HashMap<String, Table> {
        let stops = table(
            "stops",
            &["name", "lat", "lng"],
            &[
                &["A", "6.9", "79.8"],
                &["B", "6.95", "79.9"],
                &["C", "7.0", "80.0"],
            ],
        );
        HashMap::from([("rs".to_owned(), rs), ("stops".to_owned(), stops)])
    }

    fn count_field() -> FieldSpec {
        serde_json::from_value(serde_json::json!({ "name": "n", "type": "integer" }))
            .expect("field")
    }

    #[test]
    fn lines_follow_route_order_through_known_points() {
        let rs = table(
            "rs",
            &["route", "stop", "seq"],
            &[
                &["R1", "C", "3"],
                &["R2", "B", "1"],
                &["R1", "A", "1"],
                &["R1", "B", "2"],
                &["R2", "C", "2"],
            ],
        );
        let tb = tables(rs);
        let cf = count_field();
        let fields = BTreeMap::from([("n", &cf)]);
        // ordered by `seq`, not table order
        let li = LineIndex::new(&line_spec(Some("seq")), &tb, &fields).expect("index");
        assert_eq!(
            li.line("R1").expect("R1"),
            vec![[79.8, 6.9], [79.9, 6.95], [80.0, 7.0]]
        );
        assert_eq!(li.line("R2").expect("R2"), vec![[79.9, 6.95], [80.0, 7.0]]);
        assert!(li.line("R9").is_err(), "no vertex rows");
        // table order without `order`
        let li = LineIndex::new(&line_spec(None), &tb, &fields).expect("index");
        assert_eq!(li.line("R1").expect("R1")[0], [80.0, 7.0]);
    }

    #[test]
    fn lines_take_vertices_with_their_own_coordinates() {
        let spec: LineSpec = serde_json::from_value(serde_json::json!({
            "through": "shapes", "by": "shape_id", "order": "seq", "lon": "lon", "lat": "lat"
        }))
        .expect("line spec");
        let shapes = table(
            "shapes",
            &["shape_id", "seq", "lat", "lon"],
            &[
                &["S1", "2", "6.95", "79.9"],
                &["S2", "1", "7.0", "80.0"],
                &["S1", "10", "7.0", "80.0"],
                &["S1", "1", "6.9", "79.8"],
                &["S2", "2", "7.1", "80.1"],
            ],
        );
        let tb = HashMap::from([("shapes".to_owned(), shapes)]);
        let li = LineIndex::new(&spec, &tb, &BTreeMap::new()).expect("index");
        // numeric order: 1 < 2 < 10 (not text order)
        assert_eq!(
            li.line("S1").expect("S1"),
            vec![[79.8, 6.9], [79.9, 6.95], [80.0, 7.0]]
        );
        assert_eq!(li.line("S2").expect("S2"), vec![[80.0, 7.0], [80.1, 7.1]]);
        // `point` + `points` and `lon` + `lat` together are ambiguous
        let both: LineSpec = serde_json::from_value(serde_json::json!({
            "through": "shapes", "by": "shape_id", "lon": "lon", "lat": "lat", "point": "x",
            "points": { "table": "t", "key": "k", "lon": "a", "lat": "b" }
        }))
        .expect("line spec");
        assert!(LineIndex::new(&both, &tb, &BTreeMap::new()).is_err());
    }

    #[test]
    fn lines_reject_unknown_points_and_short_lines() {
        let cf = count_field();
        let fields = BTreeMap::from([("n", &cf)]);
        let unknown = tables(table(
            "rs",
            &["route", "stop"],
            &[&["R1", "A"], &["R1", "Z"]],
        ));
        let li = LineIndex::new(&line_spec(None), &unknown, &fields).expect("index");
        let e = format!("{:#}", li.line("R1").expect_err("unknown"));
        assert!(e.contains("\"Z\""), "{e}");
        let short = tables(table("rs", &["route", "stop"], &[&["R1", "A"]]));
        let li = LineIndex::new(&line_spec(None), &short, &fields).expect("index");
        assert!(li.line("R1").is_err(), "one vertex is not a line");
        // `count` must be a declared integer field
        assert!(LineIndex::new(&line_spec(None), &short, &BTreeMap::new()).is_err());
    }

    #[test]
    fn province_names_in_labels() {
        let u = |code: &str, level: i16, name: &str| UnitRef {
            code: code.into(),
            level,
            name_en: name.into(),
            parent: None,
        };
        let units = [
            u("LK7", 1, "North Central Province"),
            u("LK9", 1, "Sabaragamuwa Province"),
            u("LK11", 2, "Colombo District"),
        ];
        let n = Names::new(
            &units,
            Some("level,alias_norm,target_norm,note\n1,sabaragamuva,sabaragamuwa,x\n"),
        )
        .expect("names");
        let code = |l: i16, s: &str| n.resolve(l, s).map(|(c, _)| c);
        for s in [
            "North Central",
            "North Central Province",
            "North-Central province Local Government Authorities",
            "North Central PC",
        ] {
            assert_eq!(code(1, s).as_deref(), Some("LK7"), "{s}");
        }
        assert_eq!(
            n.resolve(1, "Sabaragamuva Province"),
            Some(("LK9".into(), "name_alias"))
        );
        assert_eq!(code(1, "Colombo"), None, "provinces only");
        assert_eq!(code(2, "Colombo District").as_deref(), Some("LK11"));
    }

    #[test]
    fn numbers_and_dates() {
        let n = NumberSpec {
            thousands: Some(",".into()),
            decimal: None,
            missing: vec!["-".into(), "n.a.".into()],
            scale: None,
        };
        assert_eq!(parse_number("1,234.5", Some(&n)).expect("ok"), Some(1234.5));
        assert_eq!(parse_number(" - ", Some(&n)).expect("ok"), None);
        assert!(parse_number("abc", Some(&n)).is_err());
        assert_eq!(
            parse_date("1986 January", "%Y %B").map(|d| d.to_string()),
            Some("1986-01-01".into())
        );
        let cal = lanka_core::Calendars {
            fiscal_start_month: 1,
            seasons: vec![("Maha".into(), 9, 1), ("Yala".into(), 4, 1)],
        };
        let p = PeriodOut {
            freq: "M".into(),
            parse: Some("%Y %B".into()),
            src: SrcFull::default(),
        };
        assert_eq!(
            period_code("2024 March", &p, Freq::M, &cal).expect("ok"),
            "2024-03"
        );
        let s = PeriodOut {
            freq: "S".into(),
            parse: None,
            src: SrcFull::default(),
        };
        assert_eq!(
            period_code("1978-Maha", &s, Freq::S, &cal).expect("ok"),
            "1978-Maha"
        );
        assert_eq!(norm("Nuwara-Eliya"), norm("NUWARA ELIYA"));
        assert_eq!(strip_suffix("Colombo District"), "Colombo");
    }

    #[test]
    fn folded_maps_ignore_case_spacing_and_punctuation() {
        let f = |pairs: &[(&str, &str)]| SrcFull {
            column: Some("c".into()),
            fold: true,
            map: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            ..SrcFull::default()
        };
        let s = CSrc::new(f(&[("Viet Nam", "VN"), ("Lao, People's Dem. Rep.", "LA")])).expect("ok");
        assert_eq!(
            s.folded.get(&norm("VIETNAM")).map(String::as_str),
            Some("VN")
        );
        assert_eq!(
            s.folded
                .get(&norm("lao peoples dem rep"))
                .map(String::as_str),
            Some("LA")
        );
        // two spellings of one name may agree, not disagree
        assert!(CSrc::new(f(&[("Viet Nam", "VN"), ("VIETNAM", "VN")])).is_ok());
        assert!(CSrc::new(f(&[("Viet Nam", "VN"), ("VIETNAM", "XX")])).is_err());
    }

    #[test]
    fn section_rows_become_a_column() {
        let cell = |t: &str, r: u32| {
            Some(TCell {
                text: t.into(),
                vtype: CellType::String,
                extract: 0,
                row: r,
                artifact: 0,
                loc: Loc::Sheet {
                    sheet: "S".into(),
                    a1: format!("A{r}"),
                },
            })
        };
        let mut t = Table {
            id: "t".into(),
            columns: vec!["District".into(), "Total".into()],
            rows: vec![
                vec![cell("Note", 1), None],
                vec![cell("2022(e)", 2), None],
                vec![cell("Ampara", 3), cell("126", 3)],
                vec![cell("Total", 4), cell("3632", 4)],
                vec![cell("2023", 5), None],
                vec![cell("Ampara", 6), cell("127", 6)],
                // a number in the label column with other cells is data, not a section
                vec![cell("2024", 7), cell("1", 7)],
            ],
            keys: vec!["k".into(); 7],
            urls: vec!["u".into(); 7],
            records: false,
        };
        let s = SectionSpec {
            column: "District".into(),
            pattern: r"^\d{4}".into(),
            into: "Year".into(),
        };
        apply_section(&mut t, &s).expect("section");
        assert_eq!(t.columns, ["District", "Total", "Year"]);
        let years: Vec<Option<&str>> = t
            .rows
            .iter()
            .map(|r| r[2].as_ref().map(|c| c.text.as_str()))
            .collect();
        assert_eq!(
            years,
            [
                None,
                Some("2022(e)"),
                Some("2022(e)"),
                Some("2023"),
                Some("2023")
            ]
        );
        assert_eq!(t.keys.len(), 5);
        assert_eq!(t.rows[3][2].as_ref().map(|c| c.row), Some(5));
        let dup = SectionSpec {
            column: "District".into(),
            pattern: "x".into(),
            into: "Total".into(),
        };
        assert!(apply_section(&mut t, &dup).is_err());
    }
}

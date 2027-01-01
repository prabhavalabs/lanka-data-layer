//! Census of Population and Housing 2024 (Department of Census and
//! Statistics), final report tables A5–A7 at DS-division resolution.
//!
//! Row-level provenance: every value carries its workbook table, sheet and
//! A1 cell address plus the verbatim cell value, and points at the archived
//! XLSX (sha256). `extract` reads every string/number cell of each workbook's
//! first sheet into a `cells` extract (table = A5/A6/A7, A1 address,
//! verbatim text); `standardise` rebuilds the data rows from those cells.
//! Parsing rules are ported from `foundry/src/lib/census.ts`
//! and `foundry/src/steps/census.ts` (v1): column B holds a trilingual name
//! ("si\nta\nen"), values start at column C; rows run in document order —
//! country, then each "<Name> District" followed by its DS divisions. The
//! tables' own additivity is enforced, so silent layout drift fails loudly.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use calamine::{Data, Reader, Xlsx};
use serde_json::json;

use lanka_core::{Basis, Flags, Method, Status};

use crate::connector::{
    Candidate, CellProv, Connector, CrosswalkRow, DiscoverCtx, Discovery, ExtractCtx, Fetched,
    ObsRow, OutputHeader, OutputKind, OutputSink, StdCtx, UnitRef, dims_key,
};
use crate::extract::{Cell, CellType, ExtractOut, ExtractRef};

pub struct DcsCensus2024;

/// Connector version (part of every extract and run record).
pub const VERSION: &str = "2.1.0";

const SOURCE: &str = "dcs-census-2024";
const DS_POPULATION: &str = "dcs-census-2024-population";
const DS_ETH_REL: &str = "dcs-census-2024-ethnicity-religion";
const SEX_RATIO: &str = "census24.sex_ratio";
const PERIOD: &str = "2024";
const BASE: &str =
    "http://www.statistics.gov.lk/Population/StaticalInformation/CPH2024/PopulationA";
const BOUNDARY_SET: &str = "cod-ab-lka";
const NAME_SET: &str = "name:dcs-cph2024";
/// Census DS rows that are a part of one COD-AB division: (normalised census
/// name, normalised name of the census row they are added to). COD-AB has one
/// Kalmunai (58 GN divisions); the census prints its two halves apart.
const DS_PARTS: &[(&str, &str)] = &[("kalmunainorthsub", "kalmunai")];
/// Census DS rows without a COD-AB ADM3 (none in 2024 once `DS_PARTS` are added).
const MAX_UNMATCHED_DS: usize = 5;

/// What each value column means: (indicator, dims, column label).
type ColSpec = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
);

const P: &str = "census24.pop_total";
const AGE: &str = "census24.pop_age_sex";
const A5_COLS: &[ColSpec] = &[
    (P, &[("sex", "total")], "Total"),
    (P, &[("sex", "male")], "Male"),
    (P, &[("sex", "female")], "Female"),
    (AGE, &[("age_group", "0-14"), ("sex", "total")], "Under 15"),
    (AGE, &[("age_group", "15-59"), ("sex", "total")], "15-59"),
    (AGE, &[("age_group", "60-64"), ("sex", "total")], "60-64"),
    (
        AGE,
        &[("age_group", "65+"), ("sex", "total")],
        "65 and over",
    ),
];

const E: &str = "census24.pop_by_ethnicity";
const A6_COLS: &[ColSpec] = &[
    ("", &[], "Total"),
    (E, &[("ethnicity", "sinhala")], "Sinhala"),
    (E, &[("ethnicity", "sri_lankan_tamil")], "Sri Lankan Tamil"),
    (E, &[("ethnicity", "indian_tamil")], "Indian Tamil"),
    (E, &[("ethnicity", "moor")], "Sri Lanka Yonaka/Moor"),
    (E, &[("ethnicity", "burgher")], "Burgher"),
    (E, &[("ethnicity", "malay")], "Malay"),
    (E, &[("ethnicity", "sri_lanka_chetty")], "Sri Lanka Chetty"),
    (E, &[("ethnicity", "bharatha")], "Bharatha"),
    (E, &[("ethnicity", "veddha")], "Veddha"),
    (E, &[("ethnicity", "other")], "Other"),
];

const R: &str = "census24.pop_by_religion";
const A7_COLS: &[ColSpec] = &[
    ("", &[], "Total"),
    (R, &[("religion", "buddhist")], "Buddhist"),
    (R, &[("religion", "hindu")], "Hindu"),
    (R, &[("religion", "muslim")], "Islam"),
    (R, &[("religion", "roman_catholic")], "Roman Catholic"),
    (R, &[("religion", "other_christian")], "Other Christian"),
    (R, &[("religion", "other")], "Other"),
];

/// (table, target dataset, column map).
const TABLES: &[(&str, &str, &[ColSpec])] = &[
    ("A5", DS_POPULATION, A5_COLS),
    ("A6", DS_ETH_REL, A6_COLS),
    ("A7", DS_ETH_REL, A7_COLS),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Country,
    District,
    Ds,
}

#[derive(Debug, Clone)]
pub struct SheetRow {
    pub kind: Kind,
    pub name_en: String,
    /// Absolute 0-based sheet row.
    pub row: u32,
    pub values: Vec<f64>,
    pub verbatim: Vec<String>,
    /// Extract row of each value cell.
    pub cells: Vec<u32>,
    /// Sheet rows added into this one (`DS_PARTS`).
    pub added: Vec<u32>,
}

impl SheetRow {
    /// Adds a row that is a part of the same unit.
    fn add(&mut self, part: &Self) {
        for (v, p) in self.values.iter_mut().zip(&part.values) {
            *v += p;
        }
        for (v, p) in self.verbatim.iter_mut().zip(&part.verbatim) {
            *v = format!("{v} + {p}");
        }
        self.name_en = format!("{} + {}", self.name_en, part.name_en);
        self.added.push(part.row);
    }

    /// A1 reference of a value column ("C244", "C244+C243" when parts were added).
    fn a1(&self, col: u32) -> String {
        std::iter::once(&self.row)
            .chain(&self.added)
            .map(|r| format!("{}{}", col_letters(col), r + 1))
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// Excel column letters for a 0-based column index.
#[must_use]
pub fn col_letters(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + u8::try_from(c % 26).unwrap_or(0));
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

/// Verbatim text and type of a workbook cell (`None` for empty, boolean,
/// date and error cells — none of which can be a value or a name).
fn cell_text(d: &Data) -> Option<(String, CellType)> {
    match d {
        Data::Int(i) => Some((i.to_string(), CellType::Number)),
        Data::Float(f) => {
            let v = if f.fract() == 0.0 && f.abs() < 1e15 {
                format!("{f:.0}")
            } else {
                f.to_string()
            };
            Some((v, CellType::Number))
        }
        Data::String(s) => Some((s.clone(), CellType::String)),
        _ => None,
    }
}

/// Value and verbatim token of a cell ("1,234" strings count as numbers).
fn num(c: &Cell) -> Option<(f64, String)> {
    match c.vtype {
        CellType::Number => c.text.parse::<f64>().ok().map(|v| (v, c.text.clone())),
        CellType::String => {
            let t = c.text.trim().replace(',', "");
            t.parse::<f64>().ok().map(|v| (v, c.text.trim().to_owned()))
        }
    }
}

/// Extracts every string/number cell of the workbook's first sheet.
pub fn extract_cells(bytes: &[u8], table: &str, artifact_idx: u32) -> Result<Vec<Cell>> {
    let mut wb: Xlsx<_> =
        calamine::open_workbook_from_rs(Cursor::new(bytes)).context("opening XLSX")?;
    let (sheet, range) = wb
        .worksheets()
        .into_iter()
        .next()
        .context("workbook has no sheets")?;
    let (r0, c0) = range.start().context("empty sheet")?;
    let mut out = Vec::new();
    for (i, row) in range.rows().enumerate() {
        let r = r0 + u32::try_from(i)?;
        for (j, d) in row.iter().enumerate() {
            let c = c0 + u32::try_from(j)?;
            let Some((text, vtype)) = cell_text(d) else {
                continue;
            };
            out.push(Cell {
                table_id: table.to_owned(),
                r,
                c,
                text,
                vtype,
                page: None,
                bbox: None,
                sheet: Some(sheet.clone()),
                a1: Some(format!("{}{}", col_letters(c), r + 1)),
                row_header: None,
                col_header: None,
                artifact_idx,
                conf: None,
                reader: "calamine".to_owned(),
            });
        }
    }
    Ok(out)
}

/// Rebuilds the data rows of one table from its cells (port of
/// `parseCensusSheet`): column B holds the name, values start at column C.
/// `cells` yields (extract row, cell) pairs of one table.
pub fn sheet_rows<'a>(
    cells: impl Iterator<Item = (u32, &'a Cell)>,
    value_count: usize,
) -> Result<(String, Vec<SheetRow>)> {
    let mut by_row: BTreeMap<u32, BTreeMap<u32, (u32, &Cell)>> = BTreeMap::new();
    let mut sheet = None;
    for (idx, c) in cells {
        sheet = sheet.or_else(|| c.sheet.clone());
        by_row.entry(c.r).or_default().insert(c.c, (idx, c));
    }
    let sheet = sheet.context("table has no cells")?;
    let (col_b, col_c) = (1u32, 2u32);
    let mut out = Vec::new();
    for (abs_row, cols) in &by_row {
        let Some((_, name)) = cols
            .get(&col_b)
            .filter(|(_, c)| c.vtype == CellType::String)
        else {
            continue;
        };
        if name.text.trim().is_empty() || cols.get(&col_c).and_then(|(_, c)| num(c)).is_none() {
            continue; // titles, headers, spacers
        }
        let name_en = name
            .text
            .split('\n')
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or_default()
            .to_owned();
        let mut values = Vec::with_capacity(value_count);
        let mut verbatim = Vec::with_capacity(value_count);
        let mut cell_idx = Vec::with_capacity(value_count);
        for k in 0..value_count {
            let col = col_c + u32::try_from(k)?;
            let Some(((v, raw), idx)) = cols.get(&col).and_then(|(i, c)| num(c).map(|n| (n, *i)))
            else {
                bail!(
                    "row {:?} has a non-numeric value at {}{} (layout change?)",
                    name_en,
                    col_letters(col),
                    abs_row + 1
                );
            };
            values.push(v);
            verbatim.push(raw);
            cell_idx.push(idx);
        }
        let kind = if name_en.contains("Sri Lanka") {
            Kind::Country
        } else if name_en.ends_with("District") {
            Kind::District
        } else {
            Kind::Ds
        };
        let name_en = if kind == Kind::Country {
            "Sri Lanka".to_owned()
        } else {
            name_en
        };
        out.push(SheetRow {
            kind,
            name_en,
            row: *abs_row,
            values,
            verbatim,
            cells: cell_idx,
            added: Vec::new(),
        });
    }
    Ok((sheet, out))
}

/// Extract + rebuild in one step (tests, `connector test`).
pub fn parse_sheet(bytes: &[u8], value_count: usize) -> Result<(String, Vec<SheetRow>)> {
    let cells = extract_cells(bytes, "t", 0)?;
    sheet_rows(
        cells
            .iter()
            .enumerate()
            .map(|(i, c)| (u32::try_from(i).unwrap_or(u32::MAX), c)),
        value_count,
    )
}

/// Lowercase, keep only ASCII letters/digits ("Ja-Ela" == "Ja Ela").
#[must_use]
pub fn normalize(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Name → p-code index built from `geo.admin_units` plus the reviewed alias
/// list in `registry/crosswalks/ds-name-aliases.csv`.
pub struct NameIndex {
    districts: HashMap<String, String>,
    ds: HashMap<String, HashMap<String, String>>,
    district_alias: HashMap<String, String>,
    ds_alias: HashMap<String, String>,
}

pub enum Match {
    Exact(String),
    Alias(String),
}

impl Match {
    fn pcode(&self) -> &str {
        match self {
            Self::Exact(p) | Self::Alias(p) => p,
        }
    }
    const fn method(&self) -> &'static str {
        match self {
            Self::Exact(_) => "name_exact",
            Self::Alias(_) => "name_alias",
        }
    }
}

impl NameIndex {
    pub fn new(units: &[UnitRef], aliases_csv: &str) -> Result<Self> {
        let mut districts = HashMap::new();
        let mut ds: HashMap<String, HashMap<String, String>> = HashMap::new();
        for UnitRef {
            code: pcode,
            level,
            name_en: name,
            parent,
        } in units
        {
            match level {
                2 => {
                    districts.insert(normalize(name.trim_end_matches(" District")), pcode.clone());
                }
                3 => {
                    if let Some(p) = parent {
                        ds.entry(p.clone())
                            .or_default()
                            .insert(normalize(name), pcode.clone());
                    }
                }
                _ => {}
            }
        }
        let (mut district_alias, mut ds_alias) = (HashMap::new(), HashMap::new());
        for line in aliases_csv.lines().skip(1).filter(|l| !l.trim().is_empty()) {
            let f: Vec<&str> = line.splitn(4, ',').collect();
            ensure!(f.len() >= 3, "bad alias line {line:?}");
            let target = if f[0] == "2" {
                &mut district_alias
            } else {
                &mut ds_alias
            };
            target.insert(f[1].to_owned(), f[2].to_owned());
        }
        Ok(Self {
            districts,
            ds,
            district_alias,
            ds_alias,
        })
    }

    pub fn district(&self, census_name: &str) -> Option<Match> {
        let n = normalize(
            census_name
                .trim_end_matches(" District")
                .trim_end_matches("District"),
        );
        if let Some(p) = self.districts.get(&n) {
            return Some(Match::Exact(p.clone()));
        }
        let a = self.district_alias.get(&n)?;
        self.districts.get(a).map(|p| Match::Alias(p.clone()))
    }

    pub fn ds(&self, district: &str, census_name: &str) -> Option<Match> {
        let n = normalize(census_name);
        let within = self.ds.get(district)?;
        if let Some(p) = within.get(&n) {
            return Some(Match::Exact(p.clone()));
        }
        let a = self.ds_alias.get(&n)?;
        within.get(a).map(|p| Match::Alias(p.clone()))
    }
}

/// A census row with no COD-AB unit: (district p-code, census name, total).
type Unmatched = (String, String, f64);

struct Resolved {
    pcode: String,
    row: SheetRow,
}

/// Port of `resolveRows`: document-order resolution + additivity checks.
/// The country row keys to `root` (the profile's level-0 p-code).
fn resolve(
    table: &str,
    root: &str,
    rows: Vec<SheetRow>,
    idx: &NameIndex,
    xw: &mut Vec<CrosswalkRow>,
) -> Result<(Vec<Resolved>, Vec<Unmatched>)> {
    let mut resolved = Vec::new();
    let mut unmatched = Vec::new();
    let mut parts: Vec<(String, SheetRow)> = Vec::new();
    let mut country: Option<Vec<f64>> = None;
    let mut district: Option<(String, String, Vec<f64>)> = None;
    let mut ds_sum: Vec<f64> = Vec::new();
    let mut district_sum: Vec<f64> = Vec::new();

    let check = |d: &Option<(String, String, Vec<f64>)>, sums: &[f64]| -> Result<()> {
        if let Some((_, name, vals)) = d {
            ensure!(
                vals.as_slice() == sums,
                "{table}: DS rows of {name} do not sum to the district row"
            );
        }
        Ok(())
    };

    for row in rows {
        match row.kind {
            Kind::Country => {
                country = Some(row.values.clone());
                district_sum = vec![0.0; row.values.len()];
                resolved.push(Resolved {
                    pcode: root.to_owned(),
                    row,
                });
            }
            Kind::District => {
                check(&district, &ds_sum)?;
                let m = idx
                    .district(&row.name_en)
                    .with_context(|| format!("{table}: unknown district {:?}", row.name_en))?;
                xw.push(CrosswalkRow {
                    from_set: NAME_SET.to_owned(),
                    from_code: row.name_en.clone(),
                    to_set: BOUNDARY_SET.to_owned(),
                    to_code: m.pcode().to_owned(),
                    weight: 1.0,
                    method: m.method(),
                });
                ds_sum = vec![0.0; row.values.len()];
                for (s, v) in district_sum.iter_mut().zip(&row.values) {
                    *s += v;
                }
                district = Some((
                    m.pcode().to_owned(),
                    row.name_en.clone(),
                    row.values.clone(),
                ));
                resolved.push(Resolved {
                    pcode: m.pcode().to_owned(),
                    row,
                });
            }
            Kind::Ds => {
                let Some((dp, _, _)) = &district else {
                    bail!("{table}: DS row {:?} before any district", row.name_en)
                };
                for (s, v) in ds_sum.iter_mut().zip(&row.values) {
                    *s += v;
                }
                match idx.ds(dp, &row.name_en) {
                    Some(m) => {
                        xw.push(CrosswalkRow {
                            from_set: NAME_SET.to_owned(),
                            from_code: format!("{dp}/{}", row.name_en),
                            to_set: BOUNDARY_SET.to_owned(),
                            to_code: m.pcode().to_owned(),
                            weight: 1.0,
                            method: m.method(),
                        });
                        resolved.push(Resolved {
                            pcode: m.pcode().to_owned(),
                            row,
                        });
                    }
                    None => {
                        let n = normalize(&row.name_en);
                        let whole = DS_PARTS
                            .iter()
                            .find(|(part, _)| *part == n)
                            .and_then(|(_, whole)| idx.ds(dp, whole));
                        match whole {
                            Some(m) => {
                                xw.push(CrosswalkRow {
                                    from_set: NAME_SET.to_owned(),
                                    from_code: format!("{dp}/{}", row.name_en),
                                    to_set: BOUNDARY_SET.to_owned(),
                                    to_code: m.pcode().to_owned(),
                                    weight: 1.0,
                                    method: "name_alias",
                                });
                                parts.push((m.pcode().to_owned(), row));
                            }
                            None => {
                                unmatched.push((dp.clone(), row.name_en.clone(), row.values[0]));
                            }
                        }
                    }
                }
            }
        }
    }
    check(&district, &ds_sum)?;
    for (pcode, part) in parts {
        resolved
            .iter_mut()
            .find(|r| r.pcode == pcode)
            .with_context(|| format!("{table}: {:?} has no {pcode} row to join", part.name_en))?
            .row
            .add(&part);
    }
    let country = country.with_context(|| format!("{table}: no country row"))?;
    ensure!(
        country == district_sum,
        "{table}: district rows do not sum to the country row"
    );
    Ok((resolved, unmatched))
}

#[async_trait]
impl Connector for DcsCensus2024 {
    fn source_id(&self) -> &str {
        SOURCE
    }

    fn version(&self) -> &str {
        VERSION
    }

    async fn discover(&self, ctx: &DiscoverCtx<'_>) -> Result<Discovery> {
        Ok(Discovery {
            candidates: TABLES
                .iter()
                .map(|(t, _, _)| {
                    let local = ctx.opts.from_dir.as_ref().map(|d| {
                        d.join(match *t {
                            "A5" => "a5-sex-age.xlsx",
                            "A6" => "a6-ethnicity.xlsx",
                            _ => "a7-religion.xlsx",
                        })
                    });
                    Candidate {
                        key: (*t).to_owned(),
                        url: format!("{BASE}/{t}"),
                        local_path: local,
                        media_type: Some(
                            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                                .to_owned(),
                        ),
                        edition: Some("CPH 2024 final report".to_owned()),
                        ..Candidate::default()
                    }
                })
                .collect(),
            // One-off final report: local files are fingerprinted by the
            // pipeline; remote ones are always fetched (sha256 then decides).
            fingerprint: None,
            ..Discovery::default()
        })
    }

    async fn extract(&self, _ctx: &ExtractCtx<'_>, fetched: &[Fetched]) -> Result<Vec<ExtractOut>> {
        let mut cells = Vec::new();
        for (t, _, _) in TABLES {
            let (ai, f) = fetched
                .iter()
                .enumerate()
                .find(|(_, f)| f.key == *t)
                .with_context(|| format!("table {t} was not fetched"))?;
            cells.extend(
                extract_cells(&f.read()?, t, u32::try_from(ai)?)
                    .with_context(|| format!("table {t}"))?,
            );
        }
        Ok(vec![ExtractOut::Cells(cells)])
    }

    #[allow(clippy::too_many_lines)]
    fn standardise(
        &self,
        ctx: &StdCtx<'_>,
        extracts: &[ExtractRef],
        sink: &mut dyn OutputSink,
    ) -> Result<()> {
        let x = extracts.first().context("no extract")?;
        let units: Vec<UnitRef> = ctx
            .lookup
            .units
            .iter()
            .filter(|u| matches!(u.level, 2 | 3))
            .cloned()
            .collect();
        ensure!(
            !units.is_empty(),
            "no ADM2/ADM3 units in geo.units — run `lanka ingest run hdx-cod-ab-lka` first"
        );
        let alias_path = ctx.registry.root.join("crosswalks/ds-name-aliases.csv");
        let aliases = std::fs::read_to_string(&alias_path)
            .with_context(|| format!("reading {}", alias_path.display()))?;
        let idx = NameIndex::new(&units, &aliases)?;
        let cells = x.data.cells();

        let mut rows: HashMap<&str, Vec<ObsRow>> = HashMap::new();
        let mut xw: Vec<CrosswalkRow> = Vec::new();
        let mut totals: HashMap<&str, HashMap<String, f64>> = HashMap::new();
        for (t, dataset, cols) in TABLES {
            let out = rows.entry(*dataset).or_default();
            let table_cells = cells
                .iter()
                .enumerate()
                .filter(|(_, c)| c.table_id == *t)
                .map(|(i, c)| (u32::try_from(i).unwrap_or(u32::MAX), c));
            let ai = cells
                .iter()
                .find(|c| c.table_id == *t)
                .map(|c| c.artifact_idx as usize)
                .with_context(|| format!("table {t} is not in the extract"))?;
            let (sheet, sheet_rows) =
                sheet_rows(table_cells, cols.len()).with_context(|| format!("table {t}"))?;
            let (resolved, unmatched) =
                resolve(t, ctx.profile.admin.root(), sheet_rows, &idx, &mut xw)?;
            ensure!(
                unmatched.len() <= MAX_UNMATCHED_DS,
                "{t}: {} unmatched DS divisions (max {MAX_UNMATCHED_DS}): {:?}",
                unmatched.len(),
                unmatched
            );
            for (d, name, total) in &unmatched {
                ctx.warn(format!(
                    "{t}: DS row {name:?} in {d} has no COD-AB ADM3 (population {total}) — not keyed"
                ));
            }
            let tot = totals.entry(t).or_default();
            for r in resolved {
                tot.insert(r.pcode.clone(), r.row.values[0]);
                for (k, (indicator, dims, label)) in cols.iter().enumerate() {
                    if indicator.is_empty() {
                        continue; // grand total column of A6/A7: checked, not stored twice
                    }
                    let col = 2 + u32::try_from(k)?;
                    out.push(ObsRow {
                        indicator_id: (*indicator).to_owned(),
                        geo_code: r.pcode.clone(),
                        period: PERIOD.to_owned(),
                        dims: dims_key(dims),
                        value: Some(r.row.values[k]),
                        lo: None,
                        hi: None,
                        basis: Basis::Reported,
                        status: Status::Normal,
                        flags: Flags::EMPTY,
                        artifact: ai,
                        prov: Some(CellProv {
                            extract: 0,
                            row: r.row.cells[k],
                        }),
                        locator: json!({
                            "table": t, "sheet": sheet,
                            "cell": r.row.a1(col),
                            "row": r.row.name_en, "column": label,
                        }),
                        verbatim: Some(r.row.verbatim[k].clone()),
                        method: Method::SheetCell,
                        confidence: Some(1.0),
                    });
                }
                if *t == "A5" && r.row.values[2] > 0.0 {
                    // Declared derived indicator: males per 100 females.
                    let (m, f) = (r.row.values[1], r.row.values[2]);
                    out.push(ObsRow {
                        indicator_id: SEX_RATIO.to_owned(),
                        geo_code: r.pcode.clone(),
                        period: PERIOD.to_owned(),
                        dims: String::new(),
                        value: Some((100.0 * m / f * 1e4).round() / 1e4),
                        lo: None,
                        hi: None,
                        basis: Basis::Computed,
                        status: Status::Normal,
                        flags: Flags::EMPTY,
                        artifact: ai,
                        prov: Some(CellProv {
                            extract: 0,
                            row: r.row.cells[1],
                        }),
                        locator: json!({
                            "table": t, "sheet": sheet, "formula": "100 * male / female",
                            "inputs": [r.row.a1(3), r.row.a1(4)],
                            "row": r.row.name_en,
                        }),
                        verbatim: None,
                        method: Method::Derived,
                        confidence: Some(1.0),
                    });
                }
            }
        }
        // The three tables publish one enumeration: totals must agree.
        let a5 = totals.get("A5").context("A5 missing")?;
        for t in ["A6", "A7"] {
            for (p, v) in totals.get(t).with_context(|| format!("{t} missing"))? {
                ensure!(
                    a5.get(p) == Some(v),
                    "{t} total for {p} ({v}) disagrees with A5 ({:?})",
                    a5.get(p)
                );
            }
        }
        xw.sort_by(|a, b| (&a.from_code, &a.to_code).cmp(&(&b.from_code, &b.to_code)));
        xw.dedup_by(|a, b| a.from_code == b.from_code && a.to_code == b.to_code);
        sink.begin(OutputHeader {
            dataset_id: SOURCE.to_owned(),
            kind: OutputKind::Crosswalks,
            vintage: None,
        })?;
        for r in xw {
            sink.crosswalk(r)?;
        }
        sink.end()?;
        for dataset in [DS_POPULATION, DS_ETH_REL] {
            sink.begin(OutputHeader {
                dataset_id: dataset.to_owned(),
                kind: OutputKind::Observations,
                vintage: Some("CPH 2024 final report".to_owned()),
            })?;
            for r in rows.remove(dataset).unwrap_or_default() {
                sink.obs(r)?;
            }
            sink.end()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_letters() {
        assert_eq!(col_letters(0), "A");
        assert_eq!(col_letters(2), "C");
        assert_eq!(col_letters(25), "Z");
        assert_eq!(col_letters(26), "AA");
        assert_eq!(col_letters(27), "AB");
    }

    #[test]
    fn names_normalise_and_alias() {
        let u = |code: &str, level, name: &str, parent: &str| UnitRef {
            code: code.into(),
            level,
            name_en: name.into(),
            parent: Some(parent.into()),
        };
        let units = vec![
            u("LK11", 2, "Colombo District", "LK1"),
            u("LK13", 2, "Kalutara District", "LK1"),
            u("LK1103", 3, "Colombo", "LK11"),
            u("LK1336", 3, "Matugama", "LK13"),
        ];
        let idx = NameIndex::new(
            &units,
            "level,alias_norm,target_norm,note\n3,mathugama,matugama,x\n",
        )
        .expect("index");
        assert!(matches!(idx.district("Colombo District"), Some(Match::Exact(p)) if p == "LK11"));
        assert!(matches!(idx.ds("LK13", "Mathugama"), Some(Match::Alias(p)) if p == "LK1336"));
        assert!(
            idx.ds("LK11", "Mathugama").is_none(),
            "aliases never cross districts"
        );
    }

    /// The census prints Kalmunai in two rows; both belong to the one COD-AB unit.
    #[test]
    fn a_split_division_is_added_together() {
        let unit = |code: &str, level, name: &str| UnitRef {
            code: code.into(),
            level,
            name_en: name.into(),
            parent: Some(if level == 2 { "LK5" } else { "LK52" }.into()),
        };
        let idx = NameIndex::new(
            &[
                unit("LK52", 2, "Ampara District"),
                unit("LK5221", 3, "Kalmunai"),
            ],
            "level,alias_norm,target_norm,note\n",
        )
        .expect("index");
        let row = |kind, name: &str, row, total: f64| SheetRow {
            kind,
            name_en: name.into(),
            row,
            values: vec![total],
            verbatim: vec![total.to_string()],
            cells: vec![row],
            added: Vec::new(),
        };
        let rows = vec![
            row(Kind::Country, "Sri Lanka", 7, 84_354.0),
            row(Kind::District, "Ampara District", 8, 84_354.0),
            row(Kind::Ds, "Kalmunai North Sub", 9, 31_556.0),
            row(Kind::Ds, "Kalmunai", 10, 52_798.0),
        ];
        let (resolved, unmatched) =
            resolve("A5", "LK", rows, &idx, &mut Vec::new()).expect("resolves");
        assert!(unmatched.is_empty(), "{unmatched:?}");
        let k: Vec<_> = resolved.iter().filter(|r| r.pcode == "LK5221").collect();
        assert_eq!(k.len(), 1);
        assert_eq!(k[0].row.values, [84_354.0]);
        assert_eq!(k[0].row.verbatim, ["52798 + 31556"]);
        assert_eq!(k[0].row.a1(2), "C11+C10");
    }

    /// Parses the real workbook when `LANKA_TEST_CENSUS_DIR` points at the
    /// v1 raw cache (`foundry/data/raw/census-2024`).
    #[test]
    fn parses_real_a5_if_present() {
        let Some(dir) = std::env::var_os("LANKA_TEST_CENSUS_DIR") else {
            return;
        };
        let bytes =
            std::fs::read(std::path::Path::new(&dir).join("a5-sex-age.xlsx")).expect("a5 workbook");
        let (sheet, rows) = parse_sheet(&bytes, A5_COLS.len()).expect("parses");
        assert_eq!(sheet, "A5");
        assert_eq!(rows[0].kind, Kind::Country);
        assert_eq!(rows[0].values[0], 21_781_800.0);
        assert_eq!(rows[0].row + 1, 8, "country row is sheet row 8");
        assert_eq!(rows.iter().filter(|r| r.kind == Kind::District).count(), 25);
    }
}

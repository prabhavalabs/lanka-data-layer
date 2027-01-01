//! WP-07 golden tests of the tabular drivers on real government files kept
//! as fixtures (`tests/fixtures/<source>/`), through `lanka connector test`'s
//! engine: extract → Parquet round trip → standardise → expectations.
//! No network, no database (the district lookup is built here).

use std::path::PathBuf;

use lanka_core::Profile;
use lanka_ingest::Registry;
use lanka_ingest::connector::{Lookup, UnitRef};
use lanka_ingest::connector_test::{TestReport, run};
use serde_json::Value;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn registry() -> (Registry, Profile) {
    let reg = Registry::load(root().join("registry")).expect("registry");
    let p = Profile::load(Profile::discover(&root().join("registry")).expect("profile"))
        .expect("profile loads");
    (reg, p)
}

/// COD-AB districts (code, name) under their provinces.
const DISTRICTS: &[(&str, &str)] = &[
    ("LK11", "Colombo District"),
    ("LK12", "Gampaha District"),
    ("LK13", "Kalutara District"),
    ("LK21", "Kandy District"),
    ("LK22", "Matale District"),
    ("LK23", "Nuwara Eliya District"),
    ("LK31", "Galle District"),
    ("LK32", "Matara District"),
    ("LK33", "Hambantota District"),
    ("LK41", "Jaffna District"),
    ("LK42", "Mannar District"),
    ("LK43", "Vavuniya District"),
    ("LK44", "Mullaitivu District"),
    ("LK45", "Kilinochchi District"),
    ("LK51", "Batticaloa District"),
    ("LK52", "Ampara District"),
    ("LK53", "Trincomalee District"),
    ("LK61", "Kurunegala District"),
    ("LK62", "Puttalam District"),
    ("LK71", "Anuradhapura District"),
    ("LK72", "Polonnaruwa District"),
    ("LK81", "Badulla District"),
    ("LK82", "Monaragala District"),
    ("LK91", "Ratnapura District"),
    ("LK92", "Kegalle District"),
];

fn lookup() -> Lookup {
    let mut units = vec![UnitRef {
        code: "LK".into(),
        level: 0,
        name_en: "Sri Lanka".into(),
        parent: None,
    }];
    for (c, n) in DISTRICTS {
        units.push(UnitRef {
            code: (*c).into(),
            level: 2,
            name_en: (*n).into(),
            parent: Some(c[..3].to_owned()),
        });
    }
    Lookup {
        units,
        coverage: None,
    }
}

async fn test(source: &str, reg: &Registry, p: &Profile) -> anyhow::Result<TestReport> {
    let dir = root()
        .join("engine/crates/lanka-ingest/tests/fixtures")
        .join(source);
    let work = std::env::temp_dir().join(format!("lanka-golden-{source}-{}", std::process::id()));
    run(reg, p, source, Some(&dir), &work, &lookup(), usize::MAX).await
}

fn find<'a>(rows: &'a [Value], f: &[(&str, &str)]) -> &'a Value {
    rows.iter()
        .find(|r| f.iter().all(|(k, v)| r[*k].as_str() == Some(*v)))
        .unwrap_or_else(|| panic!("no row {f:?}"))
}

#[tokio::test]
async fn dcs_agriculture_html_and_xlsx() {
    let (reg, p) = registry();
    let r = test("dcs-agriculture", &reg, &p).await.expect("runs");
    assert_eq!(r.driver, "html_table");
    let idx = r
        .outputs
        .iter()
        .find(|o| o.dataset == "dcs-agri-production-index")
        .expect("index");
    let paddy = r
        .outputs
        .iter()
        .find(|o| o.dataset == "dcs-paddy-statistics")
        .expect("paddy");
    // 11 groups × 12 years from the HTML table (commented-out cells are not read)
    assert_eq!(idx.rows, 132);
    let tea = find(&idx.first, &[("dims", "group=tea"), ("period", "2014")]);
    assert_eq!(tea["value"], 109.03);
    assert_eq!(tea["verbatim"], "109.03");
    assert_eq!(tea["locator"]["table"], 0);
    let overall = find(&idx.first, &[("dims", "group=total"), ("period", "2025")]);
    assert!(overall["value"].as_f64().is_some());
    // 8 workbooks, districts × seasons (Total columns only), reporting areas skipped
    // Maha production by district only for 1983/84-2007/08 (mislabelled elsewhere upstream)
    assert_eq!(paddy.rows, 9002);
    let is = |r: &Value, i: &str, g: &str, p: &str| {
        r["indicator"] == i && r["geo"] == g && r["period"] == p
    };
    assert!(
        !paddy
            .first
            .iter()
            .any(|r| is(r, "agri.paddy_production_t", "LK11", "1978-Maha"))
    );
    let national = find(
        &paddy.first,
        &[
            ("indicator", "agri.paddy_production_t"),
            ("geo", "LK"),
            ("period", "1978-Maha"),
        ],
    );
    assert_eq!(national["value"], 1395.6);
    assert_eq!(national["locator"]["sheet"], "Maha Season");
    assert_eq!(national["locator"]["cell"], "C32");
    find(
        &paddy.first,
        &[
            ("indicator", "agri.paddy_production_t"),
            ("geo", "LK11"),
            ("period", "1983-Maha"),
        ],
    );
    // the printed header "198" is the 1980 Yala season (spec rename)
    find(
        &paddy.first,
        &[
            ("indicator", "agri.paddy_production_t"),
            ("geo", "LK11"),
            ("period", "1980-Yala"),
        ],
    );
    // "2000/2021" in the extent and yield sheets is the 2020/21 Maha season
    find(
        &paddy.first,
        &[
            ("indicator", "agri.paddy_sown_ha"),
            ("geo", "LK"),
            ("period", "2020-Maha"),
        ],
    );
    // alias-matched district spellings (KILLINOCHCHI, MULLATIVU)
    find(
        &paddy.first,
        &[
            ("indicator", "agri.paddy_harvested_ha"),
            ("geo", "LK45"),
            ("period", "2010-Maha"),
        ],
    );
    assert!(r.warnings.iter().any(|w| w.contains("UDAWALAWE")));
    assert!(!r.failed(), "no error-severity expectation fails");
}

#[tokio::test]
async fn a_printed_header_typo_without_a_rename_is_a_duplicate_key() {
    let (mut reg, p) = registry();
    let spec = reg.connectors.get_mut("dcs-agriculture").expect("spec");
    for t in spec.json["standardise"]["tables"]
        .as_array_mut()
        .expect("tables")
    {
        if t["id"] == "sown_maha"
            && let Some(m) = t.as_object_mut()
        {
            m.remove("rename");
        }
    }
    let err = test("dcs-agriculture", &reg, &p)
        .await
        .expect_err("duplicate");
    let msg = format!("{err:#}");
    assert!(msg.contains("duplicate key agri.paddy_sown_ha"), "{msg}");
    assert!(msg.contains("2000-Maha"), "{msg}");
}

#[tokio::test]
async fn cbsl_exchange_rates_xlsx() {
    let (reg, p) = registry();
    let r = test("cbsl-exchange-rates", &reg, &p).await.expect("runs");
    let o = &r.outputs[0];
    assert_eq!((o.dataset.as_str(), o.rows), ("cbsl-exchange-rates", 9600));
    let usd = find(
        &o.first,
        &[
            ("indicator", "fx.rate_monthly_avg"),
            ("dims", "currency=USD"),
            ("period", "1986-01"),
        ],
    );
    assert_eq!(usd["value"], 27.5052);
    assert_eq!(usd["locator"]["cell"], "E9");
    // SDR is ISO 4217 XDR; the year is filled down; "Annual Averages" rows are not months
    find(
        &o.first,
        &[
            ("indicator", "fx.rate_end_month"),
            ("dims", "currency=XDR"),
            ("period", "1995-02"),
        ],
    );
    assert!(
        !o.first
            .iter()
            .any(|r| r["verbatim"].as_str().is_some_and(|v| v.contains("Annual")))
    );
    assert!(!r.failed());
    let names: Vec<&str> = o.expectations.iter().map(|e| e.check).collect();
    assert!(names.contains(&"period_continuity") && names.contains(&"max_step_change"));
    // IF_REER.xlsx: Excel month-end dates, then printed months ("Nov-21", "Aug-26 (d)")
    let e = r
        .outputs
        .iter()
        .find(|o| o.dataset == "cbsl-neer-reer")
        .expect("reer output");
    assert_eq!(e.rows, 330);
    let jan13 = find(
        &e.first,
        &[
            ("indicator", "fx.neer"),
            ("dims", "basket=cur24"),
            ("period", "2013-01"),
        ],
    );
    assert_eq!(jan13["locator"]["cell"], "C6");
}

/// basis of the observation for `year` in the first output.
fn basis_of(r: &TestReport, year: &str) -> String {
    r.outputs[0]
        .first
        .iter()
        .find(|x| x["period"].as_str() == Some(year))
        .and_then(|x| x["basis"].as_str())
        .unwrap_or_else(|| panic!("no row for {year}"))
        .to_owned()
}

#[tokio::test]
async fn imf_projections_follow_the_edition_year() {
    let (reg, p) = registry();
    // Real DataMapper responses, trimmed: NGDP_RPCH for LKA 2020-2031, WEO October 2026.
    let r = test("imf-data", &reg, &p).await.expect("runs");
    assert_eq!(
        (r.outputs[0].dataset.as_str(), r.outputs[0].rows),
        ("imf-weo-lka", 12)
    );
    assert_eq!(basis_of(&r, "2025"), "reported");
    assert_eq!(basis_of(&r, "2026"), "forecast");
    assert_eq!(basis_of(&r, "2031"), "forecast");
    // Income per person: one answer for every country, of which the compared ones are kept (not Sudan).
    let income = r
        .outputs
        .iter()
        .find(|o| o.dataset == "imf-weo-income-comparison")
        .expect("income output");
    assert_eq!(income.rows, 24);
    let thailand = |year| find(&income.first, &[("dims", "country=TH"), ("period", year)]);
    assert_eq!(thailand("2026")["value"], 27724.338);
    assert_eq!(thailand("2026")["basis"], "forecast");
    assert_eq!(thailand("2025")["basis"], "reported");
    // The next edition moves the boundary without a registry edit.
    let dir = std::env::temp_dir().join(format!("lanka-golden-imf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let src = root().join("engine/crates/lanka-ingest/tests/fixtures/imf-data");
    for file in ["NGDP_RPCH.json", "PPPPC.json"] {
        std::fs::copy(src.join(file), dir.join(file)).expect("copy");
    }
    let cat = std::fs::read_to_string(src.join("indicators.json"))
        .expect("catalogue")
        .replace("(October 2026)", "(April 2027)");
    std::fs::write(dir.join("indicators.json"), cat).expect("write");
    let work = dir.join("work");
    let r = run(
        &reg,
        &p,
        "imf-data",
        Some(&dir),
        &work,
        &lookup(),
        usize::MAX,
    )
    .await
    .expect("runs");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(basis_of(&r, "2026"), "reported");
    assert_eq!(basis_of(&r, "2027"), "forecast");
}

/// DCS poverty lines: district names are images in the header (read by file
/// name) and the column of row labels has no header (`header.lead`).
#[tokio::test]
async fn dcs_poverty_lines_html_image_headers() {
    let (reg, p) = registry();
    // The two pages, trimmed to a few rows (October 2026).
    let r = test("dcs-poverty-lines", &reg, &p).await.expect("runs");
    let rows = &r.outputs[0].first;
    let value = |ind: &str, geo: &str, period: &str| {
        find(
            rows,
            &[("indicator", ind), ("geo", geo), ("period", period)],
        )["value"]
            .as_f64()
    };
    let month = "pov.official_line";
    assert_eq!(value(month, "LK", "2026-10"), Some(17814.0));
    assert_eq!(value(month, "LK11", "2026-10"), Some(19212.0));
    // "kaluthara", "mulative" and "batcaloa" are their districts, not a position
    assert_eq!(value(month, "LK13", "2026-10"), Some(18699.0));
    assert_eq!(value(month, "LK44", "2026-10"), Some(17688.0));
    assert_eq!(value(month, "LK51", "2026-10"), Some(17911.0));
    assert_eq!(value(month, "LK92", "2025-05"), Some(17170.0));
    assert_eq!(value(month, "LK", "2022-06"), Some(12444.0));
    let year = "pov.official_line_year";
    assert_eq!(value(year, "LK", "2012"), Some(5223.0));
    assert_eq!(value(year, "LK11", "2019"), Some(7513.0));
    assert_eq!(value(year, "LK", "2020"), Some(7395.0));
    // 2019 is on both pages and read once: 4 months and 3 years of 26 areas
    assert_eq!(rows.len(), 7 * 26);
}

/// PUCSL SAIDI/SAIFI: two stacked blocks per sheet (`header.occurrence`),
/// unlabelled month columns (`header.min_width`), months by position.
#[tokio::test]
async fn pucsl_stacked_blocks_xlsx() {
    let (reg, p) = registry();
    let r = test("pucsl", &reg, &p).await.expect("runs");
    let o = &r.outputs[0];
    assert_eq!(
        (o.dataset.as_str(), o.rows),
        ("pucsl-supply-reliability", 5314)
    );
    // 2024-Q4 CEB sheets split each month by cause: Jaffna, October, planned
    let jaffna = find(
        &o.first,
        &[
            ("indicator", "ener.saidi"),
            (
                "dims",
                "cause=planned;distribution_area=dl1_jaffna;licensee=DL1",
            ),
            ("period", "2024-10"),
        ],
    );
    assert_eq!(jaffna["value"], 84.1);
    // the SAIFI block is the anchor's second occurrence
    find(
        &o.first,
        &[
            ("indicator", "ener.saifi"),
            (
                "dims",
                "cause=total;distribution_area=dl1_jaffna_east;licensee=DL1",
            ),
            ("period", "2024-07"),
        ],
    );
    // LECO 2025-Q1 prints SAIDI in hours: × 60, verbatim kept
    let kotte = find(
        &o.first,
        &[
            ("indicator", "ener.saidi"),
            (
                "dims",
                "cause=total;distribution_area=dl5_kotte;licensee=DL5",
            ),
            ("period", "2025-01"),
        ],
    );
    assert!((kotte["value"].as_f64().expect("number") - 57.6).abs() < 1e-9);
    assert_eq!(kotte["verbatim"], "0.96");
    assert!(!r.failed());
}

/// Irrigation Department river gauges: the ArcGIS FeatureServer's
/// `queryTopFeatures` GeoJSON (newest reading per gauge) through `geo_file`.
/// The fixture is five real gauges of the live response; the connector's
/// `row_count` expectation is sized for the 40-gauge network, so only the
/// geometry check is asserted here.
#[tokio::test]
async fn irrigation_river_gauges_arcgis_geojson() {
    let (reg, p) = registry();
    let r = test("irrigation-river-gauges", &reg, &p)
        .await
        .expect("runs");
    assert_eq!(r.driver, "geo_file");
    let o = &r.outputs[0];
    assert_eq!(
        (o.dataset.as_str(), o.kind, o.rows),
        ("irrigation-river-water-levels", "features", 5)
    );
    let kithulgala = o
        .first
        .iter()
        .find(|f| f["name"] == "Kithulgala")
        .expect("Kithulgala");
    assert_eq!(kithulgala["key"], "gauges/Kithulgala");
    assert_eq!(kithulgala["kind"], "river_gauge");
    // the listed position, not the one typed in with this reading
    assert!(kithulgala.to_string().contains("80.419497"), "{kithulgala}");
    let a = &kithulgala["attrs"];
    assert_eq!(a["river"], "Kelani Ganga");
    assert_eq!(a["basin"], "Kelani Ganga");
    assert_eq!(a["alert_level_m"], 3.0);
    assert_eq!(a["minor_flood_level_m"], 4.0);
    assert_eq!(a["major_flood_level_m"], 6.0);
    assert_eq!(a["water_level_m"], 1.73);
    assert_eq!(a["rainfall_mm"], 0.0);
    assert_eq!(a["observed_at_ms"], 1_796_466_698_856_i64);
    // Ampara has no thresholds upstream (null): the attributes are absent, not zero
    let ampara = o
        .first
        .iter()
        .find(|f| f["name"] == "Ampara")
        .expect("Ampara");
    assert!(
        ampara["attrs"]
            .get("alert_level_m")
            .is_none_or(Value::is_null)
    );
    assert_eq!(ampara["attrs"]["basin"], "Gal Oya");
    // a name with parentheses survives as key and name
    assert!(
        o.first
            .iter()
            .any(|f| f["name"] == "Kalawellawa (Millakanda)")
    );
    assert!(
        !o.expectations
            .iter()
            .any(|c| c.is_error() && format!("{c:?}").contains("geometry")),
        "{:?}",
        o.expectations
    );
}

#[test]
fn every_connector_spec_builds_its_driver() {
    let (reg, _) = registry();
    for (id, spec) in &reg.connectors {
        lanka_ingest::drivers::driver_for(spec).unwrap_or_else(|e| panic!("{id}: {e:#}"));
    }
}

/// SLTDA's nine yearly workbooks (2018-2026), trimmed to ~35 countries each with
/// the Total row recomputed over the kept rows: every layout drift of the real files
/// (header anchor, month spellings, title year, wrapped names, duplicate rows).
#[tokio::test]
async fn sltda_tourist_arrivals_xlsx_across_nine_layouts() {
    let (mut reg, p) = registry();
    // the trimmed fixtures hold a fraction of the real row count
    let spec = reg.connectors.get_mut("sltda").expect("spec");
    spec.json["expect"]
        .as_array_mut()
        .expect("expect")
        .retain(|e| e["check"] != "row_count");
    let r = test("sltda", &reg, &p).await.expect("runs");
    assert_eq!(r.artifacts.len(), 9);
    let o = &r.outputs[0];
    assert_eq!(o.dataset, "sltda-tourist-arrivals");
    assert_eq!(o.rows, 3477);
    let at = |dim: &str, period: &str| {
        find(
            &o.first,
            &[
                ("indicator", "tour.arrivals"),
                ("dims", dim),
                ("period", period),
            ],
        )
    };
    // 2026 ("March", "Aug"): the year comes from the sheet title, countries by ISO code
    let af = at("source_country=AF", "2026-11");
    assert_eq!(af["value"], 12.0);
    assert_eq!(af["locator"]["sheet"], "All Country");
    assert_eq!(af["locator"]["cell"], "O4");
    assert_eq!(at("source_country=VN", "2026-02")["value"], 1627.0);
    // the "Total" row (labelled in the Rank / No column) is source_country=total
    assert_eq!(at("source_country=total", "2026-01")["value"], 116263.0);
    // 2019 and 2018: upper-case months and ISO formal names
    assert_eq!(at("source_country=AF", "2019-01")["value"], 49.0);
    assert_eq!(at("source_country=AF", "2018-01")["value"], 83.0);
    assert_eq!(at("source_country=DZ", "2018-01")["value"], 38.0);
    // 2018 labels its total outside the table: no total series for that year
    assert!(!o.first.iter().any(|r| r["dims"] == "source_country=total"
        && r["period"].as_str().is_some_and(|p| p.starts_with("2018"))));
    // 2021 and 2020 label the total in the Country column
    assert_eq!(at("source_country=total", "2021-12")["value"], 38579.0);
    assert_eq!(at("source_country=total", "2020-01")["value"], 98944.0);
    // historic or non-ISO printed names keep their own codes
    assert_eq!(at("source_country=EU", "2021-10")["value"], 1.0);
    assert_eq!(at("source_country=AN", "2024-09")["value"], 1.0);
    assert_eq!(at("source_country=AN", "2018-03")["value"], 1.0);
    // "Congo, The Democratic Republic" and "Democratic Republic of Congo" are CD
    assert_eq!(at("source_country=CD", "2023-02")["value"], 3.0);
    // 2020 wraps "CENTRAL AFRICAN" / "REPUBLIC" over two rows: the halves are one country
    assert_eq!(at("source_country=CF", "2020-01")["value"], 0.0);
    assert_eq!(at("source_country=CF", "2020-03")["value"], 1.0);
    assert_eq!(at("source_country=DO", "2020-03")["value"], 1.0);
    // 2022 prints Zimbabwe twice ("Republic Of Zimbabwe" and "Zimbabwe"): summed
    let zw = at("source_country=ZW", "2022-01");
    assert_eq!(zw["value"], 25.0);
    assert_eq!(zw["verbatim"], "6 + 19");
    assert_eq!(at("source_country=SC", "2019-04")["value"], 0.0);
    assert!(!r.failed(), "no error-severity expectation fails");
    let names: Vec<&str> = o.expectations.iter().map(|e| e.check).collect();
    assert!(names.contains(&"sum_dims"));
}

#[tokio::test]
async fn sltda_unseen_country_name_fails_the_run() {
    let (mut reg, p) = registry();
    let spec = reg.connectors.get_mut("sltda").expect("spec");
    let map = spec.json["standardise"]["outputs"][0]["dims"]["source_country"]["map"]
        .as_object_mut()
        .expect("map");
    map.remove("Afghanistan");
    map.remove("AFGHANISTAN, ISLAMIC REPUBLIC OF");
    let err = test("sltda", &reg, &p).await.expect_err("unmapped");
    assert!(format!("{err:#}").contains("is not in the map"), "{err:#}");
}

/// NDCU Weekly Dengue Update table 1 (`pdf_table`, files found from a
/// listing): page 1 of issues 44 (a differently laid out issue whose
/// footnotes share lines with the running text) and 48, read through the
/// template; the week of each issue is its edition.
#[tokio::test]
async fn ndcu_dengue_weekly_pdf_listing_editions() {
    if std::process::Command::new("pdftotext")
        .arg("-v")
        .output()
        .is_err()
    {
        eprintln!("SKIPPED ndcu_dengue_weekly_pdf_listing_editions: pdftotext not installed");
        return;
    }
    let (reg, p) = registry();
    let r = test("ndcu-dengue", &reg, &p).await.expect("runs");
    assert_eq!(r.driver, "pdf_table");
    let o = r
        .outputs
        .iter()
        .find(|o| o.dataset == "dengue-weekly-cases")
        .expect("dataset");
    // 26 reporting units (25 districts, Ampara as two RDHS) × 2 issues; the
    // national total row is not a district.
    assert_eq!(o.rows, 52);
    let cases = |geo: &str, dims: &str, week: &str| {
        find(
            &o.first,
            &[
                ("indicator", "heal.dengue_cases"),
                ("geo", geo),
                ("dims", dims),
                ("period", week),
            ],
        )
    };
    let colombo = cases("LK11", "", "2026-W48");
    assert_eq!(colombo["value"], 604.0);
    assert_eq!(colombo["verbatim"], "604");
    assert_eq!(colombo["locator"]["edition"], "2026-W48");
    assert_eq!(cases("LK23", "", "2026-W48")["value"], 44.0);
    assert_eq!(cases("LK82", "", "2026-W48")["value"], 26.0);
    // each issue gives its own week: the previous week printed in issue 48
    // (week 47) is not loaded; issue 44 gives week 44
    assert_eq!(cases("LK11", "", "2026-W44")["value"], 262.0);
    assert!(
        !o.first
            .iter()
            .any(|r| r["geo"] == "LK11" && r["period"] == "2026-W47")
    );
    // Ampara district: two RDHS rows, told apart by the rdhs dimension
    assert_eq!(cases("LK52", "rdhs=ampara", "2026-W48")["value"], 26.0);
    let kalmunai = cases("LK52", "rdhs=kalmunai", "2026-W48");
    assert_eq!(kalmunai["value"], 146.0);
    assert_eq!(kalmunai["locator"]["row"], "Kalmunai*");
    assert_eq!(kalmunai["locator"]["geo_match"]["method"], "name_alias");
    assert!(!r.failed(), "no error-severity expectation fails");
}

/// The 339 DS divisions of COD-AB (p-code, name, district), as the name
/// matching of the DMC landslide warnings needs them.
fn lookup_with_ds_divisions() -> Lookup {
    let mut l = lookup();
    for line in include_str!("fixtures/dmc-ds-units.csv").lines() {
        let mut f = line.splitn(3, ',');
        let (Some(code), Some(name), Some(parent)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        l.units.push(UnitRef {
            code: code.into(),
            level: 3,
            name_en: name.into(),
            parent: Some(parent.into()),
        });
    }
    l
}

/// DMC landslide early warnings (code connector `dmc`): four real messages,
/// two of them on 2026-11-27 (16:00 and 21:00; the day's value is the last
/// message's), one with Level 3 areas and lists split over a page break.
#[tokio::test]
async fn dmc_landslide_warnings_levels_from_columns() {
    if std::process::Command::new("pdftotext")
        .arg("-v")
        .output()
        .is_err()
    {
        eprintln!("SKIPPED dmc_landslide_warnings_levels_from_columns: pdftotext not installed");
        return;
    }
    let (reg, p) = registry();
    let dir = root().join("engine/crates/lanka-ingest/tests/fixtures/dmc");
    let work = std::env::temp_dir().join(format!("lanka-golden-dmc-{}", std::process::id()));
    let r = run(
        &reg,
        &p,
        "dmc",
        Some(&dir),
        &work,
        &lookup_with_ds_divisions(),
        usize::MAX,
    )
    .await
    .expect("runs");
    let o = r
        .outputs
        .iter()
        .find(|o| o.dataset == "dmc-landslide-warnings")
        .expect("dataset");
    let on = |day: &str| -> Vec<Value> {
        o.first
            .iter()
            .filter(|r| r["period"].as_str() == Some(day))
            .cloned()
            .collect()
    };
    let level = |day: &str, ds: &str| -> f64 {
        on(day)
            .into_iter()
            .find(|r| r["locator"]["ds"].as_str() == Some(ds))
            .unwrap_or_else(|| panic!("{day}: no {ds}"))["value"]
            .as_f64()
            .expect("level")
    };
    // 2026-11-28 16:00, 5th update: 18 DS divisions, all Level 1
    let d28 = on("2026-11-28");
    assert_eq!(d28.len(), 18);
    assert!(d28.iter().all(|r| r["value"] == 1.0));
    let udadumbara = find(&d28, &[("verbatim", "Udadumbara")]);
    assert_eq!(udadumbara["geo"], "LK2118");
    assert_eq!(udadumbara["locator"]["marker"], "↓");
    assert_eq!(
        udadumbara["locator"]["message_id"],
        "LEWM-28-11-2026-1600-05"
    );
    assert_eq!(udadumbara["locator"]["issued_at"], "2026-11-28T16:00");
    assert_eq!(udadumbara["locator"]["valid_from"], "2026-11-28T16:00");
    assert_eq!(udadumbara["locator"]["valid_until"], "2026-11-29T16:00");
    assert_eq!(udadumbara["locator"]["geo_match"]["method"], "name_alias");
    assert!(
        udadumbara["locator"]["url"]
            .as_str()
            .is_some_and(|u| u.ends_with("lewm-2026-11-28-1600.pdf"))
    );
    // 2026-11-27: the 21:00 message replaces the 16:00 one for the day; in it
    // Udadumbara moved up to Level 2 (the second column)
    assert_eq!(level("2026-11-27", "Udadumbara"), 2.0);
    assert_eq!(level("2026-11-27", "Walapane"), 2.0);
    assert_eq!(level("2026-11-27", "Rattota"), 1.0);
    assert!(
        on("2026-11-27")
            .iter()
            .all(|r| r["locator"]["message_id"] == "LEWM-27-11-2026-2100-04")
    );
    // 2026-10-27: all three levels; lists that sit mid-row, and names printed
    // with their own spelling matched through the crosswalk
    assert_eq!(level("2026-10-27", "Dodangoda"), 3.0);
    assert_eq!(level("2026-10-27", "Bulathsinhala"), 3.0);
    assert_eq!(level("2026-10-27", "Horana"), 1.0);
    assert_eq!(level("2026-10-27", "Attanagalla"), 2.0);
    assert_eq!(level("2026-10-27", "Kuruwita"), 3.0);
    assert_eq!(level("2026-10-27", "Pelmadulla"), 3.0);
    assert!(!r.failed());
}

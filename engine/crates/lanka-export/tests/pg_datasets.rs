//! Bulk downloads against PostGIS: a tiny release (a bulk indicators
//! dataset with a dimension, boundaries, an `api`-tier and a `link`-tier
//! dataset) is exported; the files, checksums, manifest, changelog and
//! pointers are checked, then a second release, a pinned rebuild and a
//! tier change.
//!
//! Gated like the other Postgres tests:
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-export --test pg_datasets

use std::io::Read;
use std::path::{Path, PathBuf};

use lanka_core::{Basis, Flags, Method, Profile, Status};
use lanka_export::datasets::{self, BuildOpts, DirIndex, Latest, Manifest, Tier};
use lanka_ingest::Registry;
use lanka_ingest::connector::{AdminUnitIn, BoundarySet, ObsRow};
use lanka_ingest::geo_load::publish_admin_units;
use lanka_ingest::publish::{StageInput, publish_observations};
use lanka_ingest::run::RunTracker;
use lanka_ingest::train::run_train;
use lanka_store::FsStore;
use serde_json::json;
use sqlx::{Connection, Executor, PgConnection, PgPool};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

const PROFILE: &str = r#"
id: zz
name: { en: Testland }
iso3166: { alpha2: ZZ, alpha3: ZZZ }
site: { base_url: https://example.org }
languages: [en]
timezone: UTC
currency: XXX
grid: { lat_max: 10.0, lon_min: 79.4, step_deg: 0.001, rows: 4200, cols: 2700 }
admin:
  scheme: admin
  pcode_pattern: "^ZZ[0-9]*$"
  root_code: ZZ
  levels:
    - { level: 0, digits: 0, name: { en: Country } }
    - { level: 1, digits: 1, name: { en: Region } }
    - { level: 2, digits: 2, name: { en: District } }
  reference_boundary_set: dl-set
  boundary_dataset: dl-geo
metric_crs: EPSG:4326
calendars: { fiscal: { start_month: 1 }, agri: { start_month: 1 } }
schemes: []
"#;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-dl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("mkdir");
    d
}

fn fixture() -> (PathBuf, Profile) {
    let dir = tmp("registry");
    for d in ["schema", "sources", "datasets", "codelists"] {
        std::fs::create_dir_all(dir.join(d)).expect("mkdir");
    }
    for f in [
        "source.schema.json",
        "dataset.schema.json",
        "codelist.schema.json",
        "units.schema.json",
        "profile.schema.json",
    ] {
        std::fs::copy(
            repo_root().join("registry/schema").join(f),
            dir.join("schema").join(f),
        )
        .expect("copy schema");
    }
    std::fs::copy(
        repo_root().join("registry/codelists/sex.yaml"),
        dir.join("codelists/sex.yaml"),
    )
    .expect("copy codelist");
    std::fs::write(
        dir.join("units.yaml"),
        "units:\n  - { code: '{thing}', label: things, kind: count }\n",
    )
    .expect("units");
    let source = |id: &str, licence: &str, datasets: &str| {
        format!(
            "id: {id}\npublisher: Publisher {id}\ntitle: Source {id}\nhomepage: https://example.org/{id}\n\
             access: {{method: api, endpoint: https://example.org, auth: none}}\n\
             licence: {licence}\ncadence: {{frequency: annual}}\n\
             geo: {{levels: [national, adm2], join: pcode}}\nthemes: [ECON]\ndatasets: [{datasets}]\n\
             priority: P3\neffort: S\nstatus: active\n"
        )
    };
    for (id, lic, ds) in [
        (
            "dl-open",
            "{id: cc-by-4.0, status: open, url: 'https://creativecommons.org/licenses/by/4.0/', attribution: Open Office}",
            "dl-a, dl-geo",
        ),
        (
            "dl-unclear",
            "{id: lk-gov-unstated, status: permission_unclear}",
            "dl-api",
        ),
        (
            "dl-closed",
            "{id: closed-terms, status: restricted}",
            "dl-link",
        ),
    ] {
        std::fs::write(dir.join(format!("sources/{id}.yaml")), source(id, lic, ds))
            .expect("source");
    }
    let dataset = |id: &str, src: &str, ind: &str, dims: &str| {
        format!(
            "id: {id}\ntitle: Dataset {id}\ndescription: Fixture dataset {id}.\nsource_ids: [{src}]\n\
             indicators:\n  - {{id: {ind}, label: Count, unit: '{{thing}}', measure_type: count, aggregation: sum,\n\
             \x20     class: official, dims: [{dims}], geo_levels: [national, adm2], period_type: year}}\n\
             time_coverage: {{from: 2020}}\nmethod: Counted.\nlimits: [Not real data.]\npublication_class: A\n"
        )
    };
    std::fs::write(
        dir.join("datasets/dl-a.yaml"),
        dataset("dl-a", "dl-open", "dl.count", "sex"),
    )
    .expect("ds");
    std::fs::write(
        dir.join("datasets/dl-api.yaml"),
        dataset("dl-api", "dl-unclear", "dl.api", ""),
    )
    .expect("ds");
    std::fs::write(
        dir.join("datasets/dl-link.yaml"),
        dataset("dl-link", "dl-closed", "dl.link", ""),
    )
    .expect("ds");
    std::fs::write(
        dir.join("datasets/dl-geo.yaml"),
        "id: dl-geo\ntitle: Fixture boundaries\ndescription: Fixture admin units.\nsource_ids: [dl-open]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Squares.]\npublication_class: A\n\
         kind: boundaries\n",
    )
    .expect("geo");
    let p = dir.join("profile.yaml");
    std::fs::write(&p, PROFILE).expect("profile");
    (dir.clone(), Profile::load(&p).expect("profile"))
}

fn square(x0: f64, y0: f64, d: f64) -> Box<serde_json::value::RawValue> {
    serde_json::value::to_raw_value(&json!({"type": "Polygon",
        "coordinates": [[[x0, y0], [x0 + d, y0], [x0 + d, y0 + d], [x0, y0 + d], [x0, y0]]]}))
    .expect("raw")
}

fn unit(code: &str, level: i16, parent: Option<&str>, x: f64, d: f64) -> AdminUnitIn {
    AdminUnitIn {
        pcode: code.into(),
        level,
        name_en: format!("Unit {code}"),
        name_si: None,
        name_ta: None,
        parent_pcode: parent.map(Into::into),
        geometry: square(x, 6.0, d),
        artifact: 0,
    }
}

fn obs(ind: &str, geo: &str, sex: Option<&str>, v: Option<f64>) -> ObsRow {
    ObsRow {
        indicator_id: ind.into(),
        geo_code: geo.into(),
        period: "2024".into(),
        dims: sex.map(|s| format!("sex={s}")).unwrap_or_default(),
        value: v,
        lo: None,
        hi: None,
        basis: Basis::Reported,
        status: if v.is_some() {
            Status::Normal
        } else {
            Status::Missing
        },
        flags: if geo == "ZZ12" {
            Flags::from_names(["OCR"]).expect("flag")
        } else {
            Flags::EMPTY
        },
        artifact: 0,
        prov: None,
        locator: json!({"sheet": "T1"}),
        verbatim: v.map(|x| x.to_string()),
        method: Method::SheetCell,
        confidence: Some(1.0),
    }
}

async fn artifact(pool: &PgPool, source: &str, n: u8) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, archive_path)
         VALUES ($1, $2, 'https://example.org/t', now(), 1, 'raw/x') RETURNING id",
    )
    .bind(vec![n; 32])
    .bind(source)
    .fetch_one(pool)
    .await
    .expect("artifact")
}

async fn stage(
    pool: &PgPool,
    reg: &Registry,
    profile: &Profile,
    source: &str,
    dataset: &str,
    rows: &[ObsRow],
    art: i64,
) {
    let run_id = RunTracker::start(pool, source, "test")
        .await
        .expect("run")
        .run_id;
    let r = publish_observations(
        pool,
        reg,
        profile,
        StageInput {
            run_id,
            dataset_id: dataset,
            vintage: Some("2024"),
            rows,
            artifact_ids: &[art],
            extract_ids: &[],
        },
    )
    .await
    .expect("publish");
    assert_eq!(r.outcome, "approved", "{dataset}: {}", r.note);
}

fn gunzip(p: &Path) -> String {
    let mut s = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(p).expect("open"))
        .read_to_string(&mut s)
        .expect("gunzip");
    s
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> T {
    serde_json::from_slice(&std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .expect("json")
}

#[tokio::test]
async fn release_downloads_against_postgis() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_dl_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {db} WITH (FORCE)"
        ))))
        .await
        .expect("drop");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {db}"
        ))))
        .await
        .expect("create");
    let url = format!(
        "{}/{db}",
        admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b)
    );
    let result = tokio::spawn(async move { run(&url).await }).await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {db} WITH (FORCE)"
        ))))
        .await
        .expect("drop");
    if let Err(e) = result {
        std::panic::resume_unwind(e.into_panic());
    }
}

#[allow(clippy::too_many_lines)]
async fn run(url: &str) {
    let pool = lanka_core::db::connect(url, lanka_core::db::PoolRole::Ingest)
        .await
        .expect("pool");
    lanka_core::db::migrate(&pool).await.expect("migrate");
    let (dir, profile) = fixture();
    let reg = Registry::load(&dir).expect("registry");
    reg.sync(&pool, &profile).await.expect("sync");
    let store_root = tmp("store");
    let store = FsStore::new(&store_root);

    // Nothing released yet: nothing to do.
    let r = datasets::build(&pool, &store, &BuildOpts::default())
        .await
        .expect("empty build");
    assert!(r.release.is_none() && r.datasets.is_empty());

    let run_id = RunTracker::start(&pool, "dl-open", "test")
        .await
        .expect("run")
        .run_id;
    let units = vec![
        unit("ZZ", 0, None, 79.5, 1.0),
        unit("ZZ1", 1, Some("ZZ"), 79.5, 1.0),
        unit("ZZ11", 2, Some("ZZ1"), 79.5, 0.5),
        unit("ZZ12", 2, Some("ZZ1"), 80.0, 0.5),
    ];
    let set = BoundarySet {
        id: "dl-set".into(),
        title: "Fixture".into(),
        vintage: Some("2026".into()),
        notes: None,
    };
    publish_admin_units(&pool, &profile, run_id, "dl-geo", &set, &units, &[], &[])
        .await
        .expect("units");
    let a1 = artifact(&pool, "dl-open", 1).await;
    let a2 = artifact(&pool, "dl-unclear", 2).await;
    let a3 = artifact(&pool, "dl-closed", 3).await;
    let rows_a = vec![
        obs(
            "dl.count",
            "ZZ12",
            Some("male"),
            Some(76.335_988_888_888_86),
        ),
        obs("dl.count", "ZZ11", Some("female"), Some(10.0)),
        obs("dl.count", "ZZ11", Some("male"), Some(12.0)),
        obs("dl.count", "ZZ12", Some("female"), None),
    ];
    stage(&pool, &reg, &profile, "dl-open", "dl-a", &rows_a, a1).await;
    stage(
        &pool,
        &reg,
        &profile,
        "dl-unclear",
        "dl-api",
        &[obs("dl.api", "ZZ11", None, Some(5.0))],
        a2,
    )
    .await;
    stage(
        &pool,
        &reg,
        &profile,
        "dl-closed",
        "dl-link",
        &[obs("dl.link", "ZZ11", None, Some(7.0))],
        a3,
    )
    .await;
    let t1 = run_train(&pool, "test", None, None).await.expect("train");
    assert_eq!(t1.outcome, "released");
    let rel1 = t1.data_version.clone().expect("data_version");

    // ── first build ──
    let r = datasets::build(&pool, &store, &BuildOpts::default())
        .await
        .expect("build");
    assert_eq!(r.release.as_deref(), Some(rel1.as_str()));
    assert!(r.current && r.manifest_written);
    assert_eq!(r.failed, 0, "{:?}", r.datasets);
    let outcome = |id: &str| {
        r.datasets
            .iter()
            .find(|o| o.dataset == id)
            .map(|o| o.outcome)
            .unwrap_or("absent")
    };
    assert_eq!(outcome("dl-a"), "built");
    assert_eq!(outcome("dl-api"), "built");
    assert_eq!(outcome("dl-geo"), "built");
    assert_eq!(outcome("dl-link"), "no_files");

    let m: Manifest = read_json(&store_root.join(format!("releases/{rel1}/manifest.json")));
    assert_eq!(m.manifest_version, 1);
    assert_eq!(m.release, rel1);
    assert!(m.previous_release.is_none());
    let entry = |m: &Manifest, id: &str| {
        m.datasets
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .unwrap_or_else(|| panic!("{id} not in manifest"))
    };
    let a = entry(&m, "dl-a");
    assert_eq!((a.redistribution, a.in_aggregate), (Tier::Bulk, true));
    assert_eq!(a.attribution, vec!["Open Office (CC-BY-4.0)".to_owned()]);
    let names: Vec<&str> = a.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "data.parquet",
            "data.csv.gz",
            "README.md",
            "LICENSE.txt",
            "datapackage.json"
        ]
    );
    // Every listed file exists with the stated size and sha256.
    for d in &m.datasets {
        for f in &d.files {
            let rel = f.url.strip_prefix("/dl/").expect("dl url");
            let (sha, n) = datasets::file_sha256(&store_root.join(rel))
                .await
                .expect("hash");
            assert_eq!((sha.as_str(), n), (f.sha256.as_str(), f.bytes), "{}", f.url);
        }
    }
    let a_dir = store_root.join(format!("datasets/dl-a/{}", a.dsv));
    let csv = gunzip(&a_dir.join("data.csv.gz"));
    let lines: Vec<&str> = csv.split("\r\n").collect();
    assert_eq!(
        lines[0],
        "dataset,indicator,geo,geo_level,period,time_start,dim_sex,value,unit,unit_mult,lo,hi,basis,status,flags,obs_id"
    );
    // Sorted by indicator, geo, period, dims; noise rounded away; missing empty.
    assert!(
        lines[1].starts_with(
            "dl-a,dl.count,ZZ11,2,2024,2024-01-01,female,10,{thing},0,,,reported,normal,,"
        ),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("dl-a,dl.count,ZZ11,2,2024,2024-01-01,male,12,"),
        "{}",
        lines[2]
    );
    assert!(
        lines[3].starts_with(
            "dl-a,dl.count,ZZ12,2,2024,2024-01-01,female,,{thing},0,,,reported,missing,OCR,"
        ),
        "{}",
        lines[3]
    );
    assert!(lines[4].contains(",male,76.335989,"), "{}", lines[4]);
    assert_eq!(lines.len(), 6);
    let pq = std::fs::File::open(a_dir.join("data.parquet")).expect("parquet");
    let rows: usize = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(pq)
        .expect("reader")
        .build()
        .expect("build")
        .map(|b| b.expect("batch").num_rows())
        .sum();
    assert_eq!(rows, 4);
    let pkg: serde_json::Value = read_json(&a_dir.join("datapackage.json"));
    assert_eq!(pkg["name"], "dl-a");
    assert_eq!(pkg["resources"][0]["path"], "data.parquet");
    let readme = std::fs::read_to_string(a_dir.join("README.md")).expect("readme");
    assert!(readme.starts_with("# Dataset dl-a\n"), "{readme}");
    assert!(readme.contains(&format!("release `{rel1}`")));

    let api = entry(&m, "dl-api");
    assert_eq!((api.redistribution, api.in_aggregate), (Tier::Api, false));
    let api_readme =
        std::fs::read_to_string(store_root.join(format!("datasets/dl-api/{}/README.md", api.dsv)))
            .expect("api readme");
    assert!(
        api_readme.starts_with("> **Licence notice.**"),
        "{api_readme}"
    );

    let link = entry(&m, "dl-link");
    assert_eq!(link.redistribution, Tier::Link);
    assert!(link.files.is_empty() && link.path.is_none() && link.note.is_some());
    assert!(!store_root.join("datasets/dl-link").exists());
    assert_eq!(link.sources[0].homepage, "https://example.org/dl-closed");

    let geo = entry(&m, "dl-geo");
    let fc = gunzip(&store_root.join(format!("datasets/dl-geo/{}/features.geojson.gz", geo.dsv)));
    let fc: serde_json::Value = serde_json::from_str(&fc).expect("geojson");
    assert_eq!(fc["features"].as_array().map(Vec::len), Some(4));
    assert_eq!(fc["features"][0]["properties"]["pcode"], "ZZ");

    let latest: Latest = read_json(&store_root.join("releases/latest.json"));
    assert_eq!(latest.release, rel1);
    assert_eq!(
        latest.manifest,
        format!("/dl/releases/{rel1}/manifest.json")
    );
    let (sha, _) =
        datasets::file_sha256(&store_root.join(format!("releases/{rel1}/manifest.json")))
            .await
            .expect("hash");
    assert_eq!(latest.manifest_sha256, sha);
    assert!(store_root.join("releases/current/manifest.json").is_file());
    assert!(
        store_root
            .join("datasets/dl-a/latest/data.parquet")
            .is_file()
    );
    let changelog =
        std::fs::read_to_string(store_root.join(format!("releases/{rel1}/CHANGELOG.md")))
            .expect("changelog");
    assert!(changelog.contains("## Added"), "{changelog}");
    assert!(changelog.contains("`dl-a`"));

    // ── a second build changes nothing ──
    let r = datasets::build(
        &pool,
        &store,
        &BuildOpts {
            verify: true,
            ..BuildOpts::default()
        },
    )
    .await
    .expect("rebuild");
    assert!(!r.manifest_written);
    assert!(
        r.datasets
            .iter()
            .all(|o| matches!(o.outcome, "kept" | "no_files")),
        "{:?}",
        r.datasets
    );

    // ── a new version of dl-a (one more row: appends pass the gate), released ──
    let mut rows_b = rows_a.clone();
    rows_b.push(obs("dl.count", "ZZ", Some("female"), Some(22.0)));
    let a4 = artifact(&pool, "dl-open", 4).await;
    stage(&pool, &reg, &profile, "dl-open", "dl-a", &rows_b, a4).await;
    let t2 = run_train(&pool, "test", None, None).await.expect("train 2");
    let rel2 = t2.data_version.clone().expect("data_version 2");
    let r = datasets::build(&pool, &store, &BuildOpts::default())
        .await
        .expect("build 2");
    assert_eq!(r.failed, 0);
    assert_eq!(
        r.datasets
            .iter()
            .filter(|o| o.outcome == "built")
            .map(|o| o.dataset.as_str())
            .collect::<Vec<_>>(),
        ["dl-a"]
    );
    let m2: Manifest = read_json(&store_root.join(format!("releases/{rel2}/manifest.json")));
    assert_eq!(m2.previous_release.as_deref(), Some(rel1.as_str()));
    let a2e = entry(&m2, "dl-a");
    assert_ne!(a2e.dsv, a.dsv);
    assert_eq!(a2e.first_release, rel2);
    assert_eq!(entry(&m2, "dl-api").first_release, rel1);
    // The first version's directory is immutable and stays.
    assert!(a_dir.join(datasets::FILES_JSON).is_file());
    let changelog =
        std::fs::read_to_string(store_root.join(format!("releases/{rel2}/CHANGELOG.md")))
            .expect("changelog 2");
    assert!(
        changelog.contains(&format!("`{}` → `{}`", a.dsv, a2e.dsv)),
        "{changelog}"
    );
    assert!(!changelog.contains("## Added"));
    let latest: Latest = read_json(&store_root.join("releases/latest.json"));
    assert_eq!(latest.release, rel2);
    assert_eq!(
        std::fs::read_link(store_root.join("datasets/dl-a/latest")).expect("link"),
        PathBuf::from(&a2e.dsv)
    );

    // ── an older release rebuilt on request does not move the pointers ──
    let r = datasets::build(
        &pool,
        &store,
        &BuildOpts {
            release: Some(rel1.clone()),
            ..BuildOpts::default()
        },
    )
    .await
    .expect("pinned");
    assert!(!r.current);
    let latest: Latest = read_json(&store_root.join("releases/latest.json"));
    assert_eq!(latest.release, rel2);
    assert!(
        datasets::build(
            &pool,
            &store,
            &BuildOpts {
                release: Some("19990101.1".into()),
                ..BuildOpts::default()
            },
        )
        .await
        .is_err()
    );

    // ── a licence turned internal: files removed, dataset unlisted ──
    sqlx::query(
        "UPDATE catalog.licences SET redistribution = 'internal' WHERE id = 'lk-gov-unstated'",
    )
    .execute(&pool)
    .await
    .expect("tier");
    let r = datasets::build(&pool, &store, &BuildOpts::default())
        .await
        .expect("build 3");
    assert!(
        r.datasets
            .iter()
            .any(|o| o.dataset == "dl-api" && o.outcome == "removed")
    );
    let m3: Manifest = read_json(&store_root.join(format!("releases/{rel2}/manifest.json")));
    assert!(m3.datasets.iter().all(|d| d.id != "dl-api"));
    assert!(
        !store_root
            .join(format!("datasets/dl-api/{}", api.dsv))
            .exists()
    );
    // The surviving directories still verify.
    let idx: DirIndex =
        read_json(&store_root.join(format!("datasets/dl-a/{}/files.json", a2e.dsv)));
    assert_eq!(idx.redistribution, Tier::Bulk);

    let _ = std::fs::remove_dir_all(&store_root);
    let _ = std::fs::remove_dir_all(&dir);
}

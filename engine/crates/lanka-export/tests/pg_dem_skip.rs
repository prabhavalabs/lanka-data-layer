//! `lanka tiles build` after a rebuild from the archive that skipped the
//! raster sources: the restored database records the elevation layer, but
//! its grid file is not in the new store. Then `dem` alone fails
//! (`missing_input`, naming the file; its previous build stays current) and
//! the other tilesets are still built, unless `skip_missing_dem` leaves `dem`
//! out (neither built nor failed).
//!
//! Gated like the other Postgres tests (and needs tippecanoe):
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-export --test pg_dem_skip

use std::path::PathBuf;

use lanka_core::Profile;
use lanka_export::dem::{ELEVATION_LAYER, missing_grid};
use lanka_export::tiles::{BuildOptions, FailReason, build_all, build_all_with};
use lanka_ingest::Registry;
use lanka_ingest::connector::{AdminUnitIn, BoundarySet};
use lanka_ingest::geo_load::publish_admin_units;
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
  reference_boundary_set: ds-set
  boundary_dataset: ds-geo
metric_crs: EPSG:4326
calendars: { fiscal: { start_month: 1 }, agri: { start_month: 1 } }
schemes: []
"#;

/// A registry with one boundaries dataset, so the run has an `admin`
/// tileset to build besides `dem`.
fn fixture(dir: &std::path::Path) -> (Registry, Profile) {
    let _ = std::fs::remove_dir_all(dir);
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
    std::fs::write(
        dir.join("units.yaml"),
        "units:\n  - { code: '{count}', label: count, kind: count }\n",
    )
    .expect("units");
    std::fs::write(
        dir.join("sources/ds-src.yaml"),
        "id: ds-src\npublisher: Test\ntitle: Boundary source\nhomepage: https://example.org\n\
         access: {method: api, endpoint: https://example.org, auth: none}\n\
         licence: {id: odbl-1.0, status: attribution, attribution: (c) test contributors}\ncadence: {frequency: daily}\n\
         geo: {levels: [point], join: spatial}\nthemes: [TRAN]\ndatasets: [ds-geo]\n\
         priority: P3\neffort: S\nstatus: active\n",
    )
    .expect("source");
    std::fs::write(
        dir.join("datasets/ds-geo.yaml"),
        "id: ds-geo\ntitle: Fixture boundaries\ndescription: Fixture admin units.\nsource_ids: [ds-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Two squares.]\npublication_class: A\n\
         kind: boundaries\n",
    )
    .expect("geo");
    let p = dir.join("profile.yaml");
    std::fs::write(&p, PROFILE).expect("profile");
    let profile = Profile::load(&p).expect("profile");
    (Registry::load(dir).expect("registry"), profile)
}

fn unit(code: &str, level: i16, parent: Option<&str>) -> AdminUnitIn {
    let g = json!({"type": "Polygon",
        "coordinates": [[[79.5, 6.0], [80.5, 6.0], [80.5, 7.0], [79.5, 7.0], [79.5, 6.0]]]});
    AdminUnitIn {
        pcode: code.into(),
        level,
        name_en: format!("Unit {code}"),
        name_si: None,
        name_ta: None,
        parent_pcode: parent.map(Into::into),
        geometry: serde_json::value::to_raw_value(&g).expect("raw"),
        artifact: 0,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_elevation_grid_fails_only_dem_unless_skipped() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_dem_skip_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
    let drop = format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop.clone())))
        .await
        .expect("drop");
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {db}"
        ))))
        .await
        .expect("create");
    let base = admin_url
        .rsplit_once('/')
        .map_or(admin_url.as_str(), |(b, _)| b);
    let url = format!("{base}/{db}");
    let res = tokio::spawn(async move {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        run(&pool).await;
        pool.close().await;
    })
    .await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
        .await
        .expect("drop test database");
    if let Err(e) = res {
        std::panic::resume_unwind(e.into_panic());
    }
}

#[allow(clippy::too_many_lines)]
async fn run(pool: &PgPool) {
    if lanka_export::tippecanoe::version().is_err() {
        eprintln!("skipping the dem checks: no tippecanoe");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("lanka-dem-skip-{}", std::process::id()));
    let root = tmp.join("store");
    let (reg, profile) = fixture(&tmp.join("registry"));
    std::fs::create_dir_all(&root).expect("mkdir");
    let store = FsStore::new(&root);
    let only = ["dem".to_owned()];
    reg.sync(pool, &profile).await.expect("sync");

    // no boundaries and no elevation layer: nothing to say, nothing built
    assert_eq!(missing_grid(pool, &store).await.expect("missing"), None);
    let report = build_all(pool, &store, &reg, &profile, &[], false)
        .await
        .expect("an empty database builds nothing");
    assert!(
        report.tilesets.is_empty() && report.failed.is_empty(),
        "{report:?}"
    );
    let skip = BuildOptions {
        skip_missing_dem: true,
        ..BuildOptions::default()
    };

    // released boundaries, so there is an `admin` tileset to build
    let set = BoundarySet {
        id: "ds-set".into(),
        title: "Fixture".into(),
        vintage: Some("2026".into()),
        notes: None,
    };
    let run_id = RunTracker::start(pool, "ds-src", "test")
        .await
        .expect("run")
        .run_id;
    let units = [unit("ZZ", 0, None), unit("ZZ1", 1, Some("ZZ"))];
    publish_admin_units(pool, &profile, run_id, "ds-geo", &set, &units, &[], &[])
        .await
        .expect("units");
    let t = run_train(pool, "test", None, None).await.expect("train");
    assert_eq!(t.outcome, "released");

    // the restored database records the layer and a previous dem build; the
    // new store has no grid file
    sqlx::raw_sql(
        "INSERT INTO catalog.datasets (id, title, description, method, limits, publication_class, spec, spec_sha256)
         VALUES ('it-dem', 'Elevation', 'Fixture.', 'm', '{x}', 'A', '{}', '\\x00');
         INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, dataset_ids, input_hash, tool, built_at)
         VALUES ('dem', 'd0d0d0d0d0d0d0d0', 'tiles/dem/d0d0d0d0d0d0d0d0.pmtiles', 1, 0, 12, '[]',
                 '{it-dem}', '\\x00', 'test', now())",
    )
    .execute(pool)
    .await
    .expect("dataset and previous dem build");
    sqlx::query(
        "INSERT INTO geo.grid_layers (id, period, dataset_id, dtype, unit, zonal, source_res_m, bin_path, sha256)
         VALUES ($1, '2024', 'it-dem', 'i16', 'm', 'mean', 30, 'grids/terrain.elevation/2024.bin', '\\x00')",
    )
    .bind(ELEVATION_LAYER)
    .execute(pool)
    .await
    .expect("grid layer");
    let path = missing_grid(pool, &store)
        .await
        .expect("missing")
        .expect("the file is missing");
    assert!(
        path.ends_with("grids/terrain.elevation/2024.bin"),
        "{}",
        path.display()
    );
    let current = |id: &'static str| async move {
        sqlx::query_scalar::<_, String>("SELECT sha16 FROM geo.current_tilesets WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .expect("current build")
    };

    // without --skip-missing-dem: the other tilesets are built, dem alone
    // fails with `missing_input` and keeps its previous build
    let report = build_all(pool, &store, &reg, &profile, &[], false)
        .await
        .expect("a run with a missing grid");
    assert_eq!(report.built(), vec!["admin"], "{report:?}");
    assert!(current("admin").await.is_some());
    assert_eq!(report.failed.len(), 1, "{report:?}");
    let f = &report.failed[0];
    assert_eq!(f.id, "dem");
    assert_eq!(f.reason, FailReason::MissingInput);
    for want in [
        "missing_input: ",
        "terrain.elevation/2024.bin",
        "lanka ingest run copernicus-dem --force",
        "--skip-missing-dem",
        "previous build stays current",
    ] {
        assert!(f.error.contains(want), "{want:?} in {}", f.error);
    }
    let v = serde_json::to_value(&report).expect("json");
    assert_eq!(v["failed"][0]["reason"], "missing_input");
    assert_eq!(current("dem").await.as_deref(), Some("d0d0d0d0d0d0d0d0"));
    assert!(!root.join("tiles/dem").exists(), "dem was not attempted");

    // only dem: nothing built, dem failed
    let report = build_all(pool, &store, &reg, &profile, &only, false)
        .await
        .expect("a dem-only run with a missing grid");
    assert!(report.tilesets.is_empty(), "{report:?}");
    assert_eq!(report.failed.len(), 1, "{report:?}");
    assert_eq!(report.failed[0].id, "dem");
    assert_eq!(report.failed[0].reason, FailReason::MissingInput);

    // other tilesets only: dem was not asked for, so it is not reported
    let report = build_all(pool, &store, &reg, &profile, &["admin".to_owned()], false)
        .await
        .expect("an admin-only run with a missing grid");
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(
        report
            .tilesets
            .iter()
            .map(|b| b.id.as_str())
            .collect::<Vec<_>>(),
        vec!["admin"],
        "{report:?}"
    );

    // with --skip-missing-dem: dem is neither built nor failed
    let report = build_all_with(pool, &store, &reg, &profile, &[], false, &skip)
        .await
        .expect("skipped with --skip-missing-dem");
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(
        report
            .tilesets
            .iter()
            .map(|b| b.id.as_str())
            .collect::<Vec<_>>(),
        vec!["admin"],
        "{report:?}"
    );
    assert!(report.built().is_empty(), "admin is unchanged: {report:?}");
    let report = build_all_with(pool, &store, &reg, &profile, &only, false, &skip)
        .await
        .expect("a dem-only run skipped with --skip-missing-dem");
    assert!(
        report.tilesets.is_empty() && report.failed.is_empty(),
        "{report:?}"
    );
    assert_eq!(current("dem").await.as_deref(), Some("d0d0d0d0d0d0d0d0"));

    // the file is there: no longer missing
    let file = root.join("grids/terrain.elevation/2024.bin");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, b"x").expect("write");
    assert_eq!(missing_grid(pool, &store).await.expect("missing"), None);
    let _ = std::fs::remove_dir_all(&tmp);
}

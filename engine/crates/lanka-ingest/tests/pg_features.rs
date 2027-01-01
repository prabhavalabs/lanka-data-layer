//! WP-04 features on Postgres: range-versioned staging, the changed-only
//! refresh, release closes, the gate, reject, A → B → A, derived unit and
//! grid cell, coverage, immutability and the feature reads.
//!
//! Gated like `pg_integration.rs`:
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-ingest --test pg_features

use std::path::PathBuf;

use lanka_core::features::{FeatureQuery, NearestQuery};
use lanka_core::{Catalog, Flags, Profile};
use lanka_ingest::Registry;
use lanka_ingest::connector::{AdminUnitIn, BoundarySet, FeatureIn};
use lanka_ingest::features::{FeatureStageInput, load_coverage, publish_features};
use lanka_ingest::geo_load::publish_admin_units;
use lanka_ingest::publish::{self, PublishResult};
use lanka_ingest::run::RunTracker;
use lanka_ingest::train::run_train;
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
  reference_boundary_set: ft-set
  boundary_dataset: ft-geo
metric_crs: EPSG:4326
calendars: { fiscal: { start_month: 1 }, agri: { start_month: 1 } }
schemes: []
"#;

fn fixture() -> (PathBuf, Profile) {
    // One directory per call: the tests run in parallel.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "lanka-ft-registry-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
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
        dir.join("sources/ft-src.yaml"),
        "id: ft-src\npublisher: Test\ntitle: Feature source\nhomepage: https://example.org\n\
         access: {method: api, endpoint: https://example.org, auth: none}\n\
         licence: {id: odbl-1.0, status: attribution, attribution: (c) test contributors}\ncadence: {frequency: daily}\n\
         geo: {levels: [point], join: spatial}\nthemes: [TRAN]\ndatasets: [ft-geo, ft-feat]\n\
         priority: P3\neffort: S\nstatus: active\n",
    )
    .expect("source");
    std::fs::write(
        dir.join("datasets/ft-geo.yaml"),
        "id: ft-geo\ntitle: Fixture boundaries\ndescription: Fixture admin units.\nsource_ids: [ft-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Two squares.]\npublication_class: A\n\
         kind: boundaries\n",
    )
    .expect("geo");
    std::fs::write(
        dir.join("datasets/ft-feat.yaml"),
        "id: ft-feat\ntitle: Fixture features\ndescription: Fixture points, lines and polygons.\nsource_ids: [ft-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Not real.]\npublication_class: A\n\
         kind: features\nsearchable: true\n\
         fields:\n- {name: status, type: string, enum: [open, proposed]}\n- {name: lanes, type: integer, unit: '{count}'}\n\
         tiles: {minzoom: 6, maxzoom: 12, attrs: [status]}\n",
    )
    .expect("features dataset");
    let p = dir.join("profile.yaml");
    std::fs::write(&p, PROFILE).expect("profile");
    let profile = Profile::load(&p).expect("profile");
    (dir, profile)
}

fn square(x0: f64, y0: f64, w: f64, h: f64) -> Box<serde_json::value::RawValue> {
    serde_json::value::to_raw_value(&json!({"type": "Polygon",
        "coordinates": [[[x0, y0], [x0 + w, y0], [x0 + w, y0 + h], [x0, y0 + h], [x0, y0]]]}))
    .expect("raw")
}

fn unit(
    code: &str,
    level: i16,
    parent: Option<&str>,
    g: Box<serde_json::value::RawValue>,
) -> AdminUnitIn {
    AdminUnitIn {
        pcode: code.into(),
        level,
        name_en: format!("Unit {code}"),
        name_si: None,
        name_ta: None,
        parent_pcode: parent.map(Into::into),
        geometry: g,
        artifact: 0,
    }
}

/// Feature `i`: points west of 80.0 (unit ZZ11), lines/polygons east (ZZ12).
fn feat(i: u32, variant: u32) -> FeatureIn {
    let x = 79.6003 + f64::from(i % 100) * 0.008;
    let y = 6.1 + f64::from(i / 100) * 0.07 + f64::from(variant) * 1e-5;
    let (g, rep, kind) = match i % 3 {
        0 => (
            format!(r#"{{"type":"Point","coordinates":[{x:.6},{y:.6}]}}"#),
            [x, y],
            "point",
        ),
        1 => (
            format!(
                r#"{{"type":"LineString","coordinates":[[{x:.6},{y:.6}],[{:.6},{:.6}]]}}"#,
                x + 0.002,
                y + 0.002
            ),
            [x + 0.001, y + 0.001],
            "line",
        ),
        _ => (
            format!(
                r#"{{"type":"Polygon","coordinates":[[[{x:.6},{y:.6}],[{:.6},{y:.6}],[{:.6},{:.6}],[{x:.6},{:.6}],[{x:.6},{y:.6}]]]}}"#,
                x + 0.003,
                x + 0.003,
                y + 0.003,
                y + 0.003
            ),
            [x + 0.0015, y + 0.0015],
            "area",
        ),
    };
    let mut attrs = serde_json::Map::new();
    attrs.insert(
        "status".into(),
        json!(if i.is_multiple_of(7) {
            "proposed"
        } else {
            "open"
        }),
    );
    attrs.insert("lanes".into(), json!(i % 4 + 1));
    FeatureIn {
        key: format!("way/{i}"),
        kind: kind.into(),
        name_en: Some(format!("Feature {i}")),
        name_si: None,
        name_ta: None,
        geometry: g,
        rep: [
            lanka_ingest::geom::round6(rep[0]),
            lanka_ingest::geom::round6(rep[1]),
        ],
        attrs,
        flags: if i.is_multiple_of(11) {
            Flags::UNOFFICIAL_GEOM
        } else {
            Flags::EMPTY
        },
        entity_id: None,
        artifact: 0,
        prov: None,
    }
}

async fn stage(
    pool: &PgPool,
    reg: &Registry,
    profile: &Profile,
    rows: &[FeatureIn],
) -> anyhow::Result<PublishResult> {
    let cov = load_coverage(pool, profile).await?;
    let run_id = RunTracker::start(pool, "ft-src", "test").await?.run_id;
    publish_features(
        pool,
        reg,
        profile,
        FeatureStageInput {
            run_id,
            dataset_id: "ft-feat",
            vintage: Some("2026-11-20"),
            rows,
            artifact_ids: &[],
            extract_ids: &[],
            coverage: cov.as_deref(),
            grid_units: None,
        },
    )
    .await
}

async fn release(pool: &PgPool) {
    let t = run_train(pool, "test", None, None).await.expect("train");
    assert_eq!(t.outcome, "released");
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(pool)
        .await
        .expect(sql)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn features_range_versioned_against_postgis() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_feat_{}", std::process::id());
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

    // Boundaries: the country is two 0.5° squares, 79.5–80.5 E, 6.0–7.0 N.
    let units = vec![
        unit("ZZ", 0, None, square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ1", 1, Some("ZZ"), square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ11", 2, Some("ZZ1"), square(79.5, 6.0, 0.5, 1.0)),
        unit("ZZ12", 2, Some("ZZ1"), square(80.0, 6.0, 0.5, 1.0)),
    ];
    let set = BoundarySet {
        id: "ft-set".into(),
        title: "Fixture".into(),
        vintage: Some("2026".into()),
        notes: None,
    };
    let run_id = RunTracker::start(&pool, "ft-src", "test")
        .await
        .expect("run")
        .run_id;
    publish_admin_units(&pool, &profile, run_id, "ft-geo", &set, &units, &[], &[])
        .await
        .expect("units");

    // ── v1: 1,000 features, plus 2 outside the country (dropped) ──
    let v1: Vec<FeatureIn> = (0..1000).map(|i| feat(i, 0)).collect();
    let mut far = feat(5000, 0);
    far.rep = [81.5, 8.5];
    far.geometry = r#"{"type":"Point","coordinates":[81.5,8.5]}"#.into();
    let mut off_grid = feat(5001, 0);
    off_grid.rep = [70.0, 5.0];
    off_grid.geometry = r#"{"type":"Point","coordinates":[70,5]}"#.into();
    let mut with_far = v1.clone();
    with_far.push(far);
    with_far.push(off_grid);
    let r1 = stage(&pool, &reg, &profile, &with_far).await.expect("v1");
    assert_eq!(r1.outcome, "approved", "{}", r1.note);
    assert_eq!((r1.rows, r1.rows_written), (1000, 1000));
    assert!(
        r1.note.contains("2 feature(s) outside the country"),
        "{}",
        r1.note
    );
    release(&pool).await;
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM geo.features WHERE unit_key IS NULL"
        )
        .await,
        0
    );
    // Unit by representative point: x < 80.0 → ZZ11.
    let wrong: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM geo.features f JOIN geo.units u ON u.key = f.unit_key
         WHERE u.code <> CASE WHEN ST_X(f.rep) < 80.0 THEN 'ZZ11' ELSE 'ZZ12' END",
    )
    .fetch_one(&pool)
    .await
    .expect("units");
    assert_eq!(wrong, 0);
    // Cell ids equal the canonical Rust grid.
    let cells: Vec<(f64, f64, i32)> =
        sqlx::query_as("SELECT ST_Y(rep), ST_X(rep), cell_id FROM geo.features")
            .fetch_all(&pool)
            .await
            .expect("cells");
    for (lat, lon, c) in &cells {
        assert_eq!(
            lanka_core::grid::cell_id(*lat, *lon).map(|v| v as i32),
            Some(*c)
        );
    }

    // ── identical delivery: nothing copied or written ──
    let same = stage(&pool, &reg, &profile, &with_far).await.expect("same");
    assert_eq!((same.outcome, same.rows_written), ("unchanged", 0));

    // ── the daily refresh: 9 changed, 5 removed, 3 added (under the 1 % gates) ──
    let mut v2 = v1.clone();
    for f in v2.iter_mut().take(9) {
        let i: u32 = f.key[4..].parse().expect("id");
        *f = feat(i, 1);
    }
    v2.retain(|f| {
        !matches!(
            f.key.as_str(),
            "way/990" | "way/991" | "way/992" | "way/993" | "way/994"
        )
    });
    v2.extend((1000..1003).map(|i| feat(i, 0)));
    let r2 = stage(&pool, &reg, &profile, &v2).await.expect("v2");
    assert_eq!(r2.outcome, "approved", "{}", r2.note);
    assert_eq!(
        r2.rows_written, 12,
        "only changed and new features are written"
    );
    let d = r2.diff.as_ref().expect("diff");
    assert_eq!(
        (d.rows_added, d.rows_changed, d.rows_removed, d.prev_rows),
        (3, 9, 5, 1000)
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM data.version_closes").await,
        14
    );
    // Before the train the release still serves v1.
    let cat = Catalog::load(&pool).await.expect("catalog");
    let page = lanka_core::features::features(
        &pool,
        &cat,
        "ft-feat",
        &FeatureQuery {
            limit: Some(2000),
            ..FeatureQuery::default()
        },
    )
    .await
    .expect("page");
    assert_eq!(page.number_returned, 1000);
    release(&pool).await;
    assert_eq!(
        count(&pool, "SELECT count(*) FROM data.version_closes").await,
        0
    );
    let cur: i64 = count(
        &pool,
        "SELECT count(*) FROM geo.features f JOIN data.current_versions c ON c.dataset_key = f.dataset_key
         WHERE f.vto = 2147483647 AND f.vfrom <= c.seq",
    )
    .await;
    assert_eq!(cur, 998);
    // Every released seq reconstructs: seq 1 had 1,000 rows, seq 2 has 998.
    for (seq, n) in [(1, 1000), (2, 998)] {
        let k: i64 =
            sqlx::query_scalar("SELECT count(*) FROM geo.features WHERE vfrom <= $1 AND vto >= $1")
                .bind(seq)
                .fetch_one(&pool)
                .await
                .expect("seq");
        assert_eq!(k, n, "seq {seq}");
    }
    assert_eq!(
        count(&pool, "SELECT count(*) FROM geo.features").await,
        1012
    );

    // ── gate: 20 % changed → review; reject deletes the staged rows ──
    let mut v3 = v2.clone();
    for f in v3.iter_mut().take(200) {
        let i: u32 = f.key[4..].parse().expect("id");
        *f = feat(i, 2);
    }
    let r3 = stage(&pool, &reg, &profile, &v3).await.expect("v3");
    assert_eq!(r3.outcome, "in_review", "{}", r3.note);
    assert_eq!(r3.rows_written, 200);
    publish::reject(&pool, &r3.dsv, "tester", "too many edits")
        .await
        .expect("reject");
    assert_eq!(
        count(&pool, "SELECT count(*) FROM geo.features").await,
        1012
    );
    assert_eq!(
        count(&pool, "SELECT count(*) FROM data.version_closes").await,
        0
    );

    // ── A → B → A: v1's content again is a new version with v1's dsv ──
    let r4 = stage(&pool, &reg, &profile, &v1).await.expect("v4");
    assert_eq!(r4.dsv, r1.dsv);
    assert_eq!(r4.outcome, "approved");
    assert_eq!(r4.rows_written, 9 + 5, "9 reverted + 5 restored");
    release(&pool).await;
    let back = lanka_core::features::features(
        &pool,
        &Catalog::load(&pool).await.expect("catalog"),
        "ft-feat",
        &FeatureQuery {
            limit: Some(2000),
            ..FeatureQuery::default()
        },
    )
    .await
    .expect("page");
    assert_eq!(back.number_returned, 1000);

    geometry_counts(&pool, &reg, &profile).await;
    tile_builds(&pool, &reg, &profile).await;

    // ── immutability: only vto may change ──
    assert!(
        sqlx::query("UPDATE geo.features SET kind = 'x' WHERE feature_id = (SELECT min(feature_id) FROM geo.features)")
            .execute(&pool)
            .await
            .is_err()
    );

    // ── reads ──
    let cat = Catalog::load(&pool).await.expect("catalog");
    let mut seen = 0;
    let mut cursor = None;
    loop {
        let p = lanka_core::features::features(
            &pool,
            &cat,
            "ft-feat",
            &FeatureQuery {
                within: Some("ZZ11".into()),
                kinds: vec!["point".into()],
                cursor,
                limit: Some(50),
                ..FeatureQuery::default()
            },
        )
        .await
        .expect("page");
        seen += p.number_returned;
        assert!(
            p.features
                .iter()
                .all(|f| f.properties.unit.as_deref() == Some("ZZ11"))
        );
        match p.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    let expect = v1
        .iter()
        .filter(|f| f.kind == "point" && f.rep[0] < 80.0)
        .count();
    assert_eq!(seen, expect);
    let q = lanka_core::features::features(
        &pool,
        &cat,
        "ft-feat",
        &FeatureQuery {
            q: Some("feature 99".into()),
            bbox: Some([79.5, 6.0, 80.5, 7.0]),
            ..FeatureQuery::default()
        },
    )
    .await
    .expect("q");
    assert!(q.features.iter().any(|f| f.id == "way/99"));
    assert!(q.features.iter().all(|f| {
        f.properties
            .name
            .as_deref()
            .is_some_and(|n| n.contains("Feature 99"))
    }));
    let one = lanka_core::features::feature(&pool, &cat, "ft-feat", "way/11")
        .await
        .expect("one");
    assert_eq!(one.properties.flags, Flags::UNOFFICIAL_GEOM);
    assert_eq!(one.properties.attrs["lanes"], 4);
    // flat: fields sit beside the core properties, never under `attrs`
    let j = serde_json::to_value(&one.properties).expect("json");
    assert_eq!(j["lanes"], 4);
    assert!(j.get("attrs").is_none() && j.get("name_en").is_none());
    let near = lanka_core::features::nearest(
        &pool,
        &cat,
        &NearestQuery {
            lat: 6.1,
            lon: 79.6003,
            datasets: vec!["ft-feat".into()],
            limit: Some(3),
            ..NearestQuery::default()
        },
    )
    .await
    .expect("nearest");
    assert_eq!(near.len(), 3);
    assert_eq!(near[0].feature.id, "way/0");
    assert_eq!(near[0].feature.distance_m, Some(0.0));
    assert!(
        near.windows(2)
            .all(|w| w[0].feature.distance_m <= w[1].feature.distance_m)
    );
    assert!(
        lanka_core::features::nearest(
            &pool,
            &cat,
            &NearestQuery {
                lat: 6.1,
                lon: 79.6003,
                datasets: vec!["ft-feat".into()],
                limit: Some(51),
                ..NearestQuery::default()
            },
        )
        .await
        .is_err()
    );
}

/// Exact geometry counts of the released version (1,000 features: kinds
/// `point`, `line` and `area` by `i % 3`; the 12 closed rows of earlier
/// versions are not counted), and the same counts in the layer index of a
/// tile build, kept when a forced rebuild writes the same file again.
async fn geometry_counts(pool: &PgPool, reg: &Registry, profile: &Profile) {
    use lanka_core::features::GeometryTypes;
    let gt = |point, line, polygon| GeometryTypes {
        point,
        line,
        polygon,
    };
    let cat = Catalog::load(pool).await.expect("catalog");
    let d = &cat.datasets["ft-feat"];
    let seq = d.current.as_ref().expect("released").seq;
    let g = lanka_core::features::geometry_counts(pool, d.key, seq)
        .await
        .expect("geometry counts");
    assert_eq!(g.geometry_types, gt(334, 333, 333));
    assert_eq!(g.geometry_types_by_kind.len(), 3);
    assert_eq!(g.geometry_types_by_kind["point"], gt(334, 0, 0));
    assert_eq!(g.geometry_types_by_kind["line"], gt(0, 333, 0));
    assert_eq!(g.geometry_types_by_kind["area"], gt(0, 0, 333));

    if lanka_export::tippecanoe::version().is_err() {
        eprintln!("skipping the tile layer counts: no tippecanoe");
        return;
    }
    let root = std::env::temp_dir().join(format!("lanka-ft-geom-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fs = lanka_store::FsStore::new(&root);
    let plan = lanka_export::tiles::plans(pool, reg, profile)
        .await
        .expect("plans")
        .into_iter()
        .find(|p| p.id == "ft-feat")
        .expect("ft-feat plan");
    let layer = || async {
        let layers: serde_json::Value =
            sqlx::query_scalar("SELECT layers FROM geo.current_tilesets WHERE id = 'ft-feat'")
                .fetch_one(pool)
                .await
                .expect("tileset");
        layers[0].clone()
    };
    let built = lanka_export::tiles::build(pool, &fs, profile, &plan, true)
        .await
        .expect("tile build");
    assert!(built.built);
    let want_types = json!({"point": 334, "line": 333, "polygon": 333});
    let want_kinds = json!({
        "area": {"point": 0, "line": 0, "polygon": 333},
        "line": {"point": 0, "line": 333, "polygon": 0},
        "point": {"point": 334, "line": 0, "polygon": 0}
    });
    let l = layer().await;
    assert_eq!(l["dataset"], "ft-feat");
    assert_eq!(l["features"], 1000);
    assert_eq!(l["geometry_types"], want_types);
    assert_eq!(l["geometry_types_by_kind"], want_kinds);
    // the layer index parses as the documented vector `TileLayer`
    let typed: lanka_core::features::VectorTileLayer =
        serde_json::from_value(l).expect("a VectorTileLayer");
    assert_eq!(typed.geometry_types, Some(gt(334, 333, 333)));
    // a build without the counts (made before they were recorded) gets them
    // from a rebuild, even when the file comes out byte-identical
    sqlx::query("UPDATE geo.tilesets SET layers = '[{\"id\": \"ft-feat\"}]' WHERE id = 'ft-feat'")
        .execute(pool)
        .await
        .expect("strip the counts");
    lanka_export::tiles::build(pool, &fs, profile, &plan, true)
        .await
        .expect("rebuild");
    let l = layer().await;
    assert_eq!(l["geometry_types"], want_types);
    assert_eq!(l["geometry_types_by_kind"], want_kinds);
    let _ = std::fs::remove_dir_all(&root);
}

/// Server-side tile builds: the staleness check (`lanka tiles status`), a
/// build only of what is stale, the one-build-at-a-time lock, and a failed
/// build that leaves the previous build current, its file in place and no
/// scratch directory behind.
async fn tile_builds(pool: &PgPool, reg: &Registry, profile: &Profile) {
    use lanka_export::tiles::{self, Staleness};
    if lanka_export::tippecanoe::version().is_err() {
        eprintln!("skipping the tile build checks: no tippecanoe");
        return;
    }
    let root = std::env::temp_dir().join(format!("lanka-ft-tiles-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let fs = lanka_store::FsStore::new(&root);
    let only = vec!["ft-feat".to_owned()];
    let state = || async {
        tiles::status(pool, &fs, reg, profile)
            .await
            .expect("status")
            .into_iter()
            .find(|t| t.id == "ft-feat")
            .expect("ft-feat status")
    };
    let current = || async {
        sqlx::query_as::<_, (String, String)>(
            "SELECT sha16, path FROM geo.current_tilesets WHERE id = 'ft-feat'",
        )
        .fetch_one(pool)
        .await
        .expect("current build")
    };
    let scratch = || {
        std::fs::read_dir(root.join("tmp"))
            .map(|d| {
                d.filter_map(Result::ok)
                    .filter(|e| e.file_name().to_string_lossy().contains("tiles_"))
                    .count()
            })
            .unwrap_or(0)
    };

    // built earlier in this store's database by `geometry_counts` (another
    // store root): the row matches, the file is not here
    assert_eq!(state().await.state, Staleness::FileMissing);
    let r = tiles::build_all(pool, &fs, reg, profile, &only, false)
        .await
        .expect("build the missing file");
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    assert_eq!(r.built(), vec!["ft-feat"]);
    let s = state().await;
    assert_eq!(s.state, Staleness::Fresh);
    assert!(s.changed.is_empty());
    // fresh: a second run builds nothing
    let r = tiles::build_all(pool, &fs, reg, profile, &only, false)
        .await
        .expect("no-op build");
    assert!(r.built().is_empty() && r.failed.is_empty(), "{r:?}");
    assert_eq!(r.tilesets.len(), 1);

    // other inputs recorded (a new dataset version, spec or tool) → stale,
    // and the next build rebuilds it
    sqlx::query(
        "UPDATE geo.tilesets SET input_hash = '\\x00', version_ids = '{0}'
          WHERE (id, sha16) = (SELECT id, sha16 FROM geo.current_tilesets WHERE id = 'ft-feat')",
    )
    .execute(pool)
    .await
    .expect("age the build");
    let s = state().await;
    assert_eq!(s.state, Staleness::InputsChanged);
    assert_eq!(s.changed, vec!["ft-feat"]);
    let r = tiles::build_all(pool, &fs, reg, profile, &only, false)
        .await
        .expect("stale build");
    assert!(r.built().contains(&"ft-feat"), "{r:?}");
    assert_eq!(state().await.state, Staleness::Fresh);
    let (sha16, path) = current().await;
    assert!(root.join(&path).is_file());

    // one build at a time: refused while another holds the lock
    let mut other = pool.acquire().await.expect("conn").detach();
    sqlx::query("SELECT pg_advisory_lock(hashtext('lanka-tiles-build'))")
        .execute(&mut other)
        .await
        .expect("hold the build lock");
    let e = tiles::build_all(pool, &fs, reg, profile, &only, true)
        .await
        .expect_err("a second build is refused");
    assert!(
        format!("{e:#}").contains("another tile build is running"),
        "{e:#}"
    );
    other.close().await.expect("release the lock");

    // a run first removes tile builds' scratch directories older than a day
    // (and nothing else); then, with too little free space, the tileset is
    // not built: `insufficient_disk`, an error event, the current build stays
    let tmp = root.join("tmp");
    let left = tmp.join(".1-1-tiles_ft_feat");
    let young = tmp.join(".1-2-tiles_ft_feat");
    let copy = tmp.join(".1-3-copy");
    for d in [&left, &young, &copy] {
        std::fs::create_dir_all(d.join("sub")).expect("scratch");
    }
    let two_days = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400);
    for d in [&left, &copy] {
        std::fs::File::open(d)
            .and_then(|f| f.set_modified(two_days))
            .expect("age it");
    }
    let tight = tiles::BuildOptions {
        guard: tiles::DiskGuard {
            min_free: u64::MAX,
            factor: 3,
        },
        ..tiles::BuildOptions::default()
    };
    let r = tiles::build_all_with(pool, &fs, reg, profile, &only, true, &tight)
        .await
        .expect("a guarded run");
    assert_eq!(r.scratch_removed, vec![".1-1-tiles_ft_feat".to_owned()]);
    assert!(!left.exists() && young.is_dir() && copy.is_dir());
    std::fs::remove_dir_all(&young).expect("young");
    std::fs::remove_dir_all(&copy).expect("copy");
    assert!(r.tilesets.is_empty(), "{r:?}");
    assert_eq!(r.failed.len(), 1, "{r:?}");
    assert_eq!(r.failed[0].reason, tiles::FailReason::InsufficientDisk);
    assert!(
        r.failed[0].error.starts_with("insufficient_disk: "),
        "{}",
        r.failed[0].error
    );
    assert_eq!(current().await, (sha16.clone(), path.clone()));
    assert!(root.join(&path).is_file());
    assert_eq!(scratch(), 0, "nothing was started");
    let ev: (String, serde_json::Value) = sqlx::query_as(
        "SELECT level::text, data FROM ops.run_events WHERE kind = 'tiles_insufficient_disk' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .expect("the error event");
    assert_eq!(ev.0, "error");
    assert_eq!(ev.1["tileset"], "ft-feat");
    assert_eq!(ev.1["need_bytes"], u64::MAX);
    // the default guard (2 GiB, 3 × the previous build) lets it build (the
    // same inputs give the same file: the current build stays this one)
    assert!(
        tiles::build_all(pool, &fs, reg, profile, &only, true)
            .await
            .expect("unguarded run")
            .failed
            .is_empty()
    );

    // a build that fails after its export (here: tippecanoe refuses the
    // layer name) publishes nothing: the previous build stays current, its
    // file stays, and the scratch directory is gone
    let mut plan = tiles::plans(pool, reg, profile)
        .await
        .expect("plans")
        .into_iter()
        .find(|p| p.id == "ft-feat")
        .expect("ft-feat plan");
    plan.layers[0].id = "bad layer".into();
    let builds: i64 = sqlx::query_scalar("SELECT count(*) FROM geo.tilesets WHERE id = 'ft-feat'")
        .fetch_one(pool)
        .await
        .expect("count");
    tiles::build(pool, &fs, profile, &plan, true)
        .await
        .expect_err("the broken build fails");
    assert_eq!(current().await, (sha16.clone(), path.clone()));
    assert!(root.join(&path).is_file(), "the served file is untouched");
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM geo.tilesets WHERE id = 'ft-feat'")
        .fetch_one(pool)
        .await
        .expect("count");
    assert_eq!(after, builds, "no tileset row");
    assert_eq!(scratch(), 0, "scratch directories removed");
    assert_eq!(state().await.state, Staleness::Fresh);
    let _ = std::fs::remove_dir_all(&root);
}

/// The daily-refresh cost at OSM road-network scale: 240,000 features, then
/// a day's churn (0.4 % changed, 0.1 % removed, 0.1 % added) writes only the
/// churn. Timings are printed (release builds: `--release`).
#[tokio::test]
async fn daily_refresh_writes_only_the_churn() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_featscale_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
    for sql in [
        format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"),
        format!("CREATE DATABASE {db}"),
    ] {
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql)))
            .await
            .expect("db");
    }
    let url = format!(
        "{}/{db}",
        admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b)
    );
    let result = tokio::spawn(async move {
        let pool = lanka_core::db::connect(&url, lanka_core::db::PoolRole::Ingest)
            .await
            .expect("pool");
        lanka_core::db::migrate(&pool).await.expect("migrate");
        let (dir, profile) = fixture();
        let reg = Registry::load(&dir).expect("registry");
        reg.sync(&pool, &profile).await.expect("sync");
        let units = vec![
            unit("ZZ", 0, None, square(79.5, 6.0, 1.0, 1.0)),
            unit("ZZ1", 1, Some("ZZ"), square(79.5, 6.0, 1.0, 1.0)),
            unit("ZZ11", 2, Some("ZZ1"), square(79.5, 6.0, 0.5, 1.0)),
            unit("ZZ12", 2, Some("ZZ1"), square(80.0, 6.0, 0.5, 1.0)),
        ];
        let set = BoundarySet {
            id: "ft-set".into(),
            title: "Fixture".into(),
            vintage: None,
            notes: None,
        };
        let run_id = RunTracker::start(&pool, "ft-src", "test")
            .await
            .expect("run")
            .run_id;
        publish_admin_units(&pool, &profile, run_id, "ft-geo", &set, &units, &[], &[])
            .await
            .expect("units");
        // 240 rows × 1,000 columns of features inside the two squares.
        let make = |i: u32, v: u32| {
            let mut f = feat(i % 1000, v);
            let x = 79.5003 + f64::from(i % 1000) * 0.000_99;
            let y = 6.0003 + f64::from(i / 1000) * 0.0041;
            f.key = format!("way/{i}");
            f.geometry = format!(
                r#"{{"type":"LineString","coordinates":[[{x:.6},{y:.6}],[{:.6},{:.6}],[{:.6},{y:.6}]]}}"#,
                x + 0.0004,
                y + 0.0004,
                x + 0.0008
            );
            f.rep = [lanka_ingest::geom::round6(x + 0.0004), lanka_ingest::geom::round6(y + 0.0004)];
            if v > 0 {
                f.name_en = Some(format!("Renamed {i}"));
            }
            f
        };
        let base: Vec<FeatureIn> = (0..240_000).map(|i| make(i, 0)).collect();
        let t = std::time::Instant::now();
        let r = stage(&pool, &reg, &profile, &base).await.expect("first");
        eprintln!("first load: {} features in {:?}", r.rows_written, t.elapsed());
        release(&pool).await;
        let t = std::time::Instant::now();
        let r = stage(&pool, &reg, &profile, &base).await.expect("same");
        eprintln!("identical delivery: {} written in {:?}", r.rows_written, t.elapsed());
        assert_eq!(r.rows_written, 0);
        let mut day = base.clone();
        for f in day.iter_mut().step_by(250) {
            let i: u32 = f.key[4..].parse().expect("id");
            *f = make(i, 1);
        }
        day.retain(|f| !f.key.ends_with("777"));
        let removed = base.len() - day.len();
        day.extend((240_000..240_240).map(|i| {
            let mut f = make(i - 240_000, 0);
            f.key = format!("way/{i}");
            f
        }));
        let t = std::time::Instant::now();
        let r = stage(&pool, &reg, &profile, &day).await.expect("day");
        let d = r.diff.clone().expect("diff");
        eprintln!(
            "daily refresh: +{} ~{} -{} → {} written in {:?} ({})",
            d.rows_added,
            d.rows_changed,
            d.rows_removed,
            r.rows_written,
            t.elapsed(),
            r.outcome
        );
        assert_eq!(usize::try_from(d.rows_removed).expect("n"), removed);
        assert_eq!(r.rows_written, d.rows_added + d.rows_changed);
        assert!(r.rows_written < 1500, "{}", r.rows_written);
        assert_eq!(r.outcome, "approved");
    })
    .await;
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

/// T8: a `features` dataset with `review.live_attrs` auto-approves when only
/// live attributes change, goes to review when a non-live attribute, name,
/// geometry or removal trips the gate, and never discards a human-approved
/// unpublished version before the release train publishes it.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn live_dataset_review_gate_and_held_approval() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_featlive_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url).await.expect("admin");
    for sql in [
        format!("DROP DATABASE IF EXISTS {db} WITH (FORCE)"),
        format!("CREATE DATABASE {db}"),
    ] {
        admin
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(sql)))
            .await
            .expect("db");
    }
    let url = format!(
        "{}/{db}",
        admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b)
    );
    let result = tokio::spawn(async move { run_live_gate(&url).await }).await;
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
async fn run_live_gate(url: &str) {
    let pool = lanka_core::db::connect(url, lanka_core::db::PoolRole::Ingest)
        .await
        .expect("pool");
    lanka_core::db::migrate(&pool).await.expect("migrate");
    let (dir, profile) = fixture();
    std::fs::write(
        dir.join("sources/ft-src.yaml"),
        "id: ft-src\npublisher: Test\ntitle: Feature source\nhomepage: https://example.org\n\
         access: {method: api, endpoint: https://example.org, auth: none}\n\
         licence: {id: odbl-1.0, status: attribution, attribution: (c) test contributors}\ncadence: {frequency: realtime}\n\
         geo: {levels: [point], join: spatial}\nthemes: [ENVI]\ndatasets: [ft-geo, ft-feat, ft-gauges]\n\
         priority: P3\neffort: S\nstatus: active\n",
    )
    .expect("source");
    std::fs::write(
        dir.join("datasets/ft-gauges.yaml"),
        "id: ft-gauges\ntitle: Fixture river gauges\ndescription: Fixture live river gauging stations.\nsource_ids: [ft-src]\n\
         indicators: []\ntime_coverage: {}\nmethod: Fixture.\nlimits: [Not real.]\npublication_class: A\n\
         kind: features\nsearchable: true\n\
         fields:\n\
         - {name: river, type: string}\n\
         - {name: alert_level_m, type: number}\n\
         - {name: water_level_m, type: number}\n\
         - {name: rainfall_mm, type: number}\n\
         - {name: observed_at_ms, type: integer}\n\
         review: {live_attrs: [water_level_m, rainfall_mm, observed_at_ms]}\n",
    )
    .expect("gauges dataset");
    let reg = Registry::load(&dir).expect("registry");
    reg.sync(&pool, &profile).await.expect("sync");

    let units = vec![
        unit("ZZ", 0, None, square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ1", 1, Some("ZZ"), square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ11", 2, Some("ZZ1"), square(79.5, 6.0, 0.5, 1.0)),
        unit("ZZ12", 2, Some("ZZ1"), square(80.0, 6.0, 0.5, 1.0)),
    ];
    let set = BoundarySet {
        id: "ft-set".into(),
        title: "Fixture".into(),
        vintage: Some("2026".into()),
        notes: None,
    };
    let run_id = RunTracker::start(&pool, "ft-src", "test")
        .await
        .expect("run")
        .run_id;
    publish_admin_units(&pool, &profile, run_id, "ft-geo", &set, &units, &[], &[])
        .await
        .expect("units");

    let gauge = |i: u32, tick: u32| -> FeatureIn {
        let x = lanka_ingest::geom::round6(79.6 + f64::from(i % 20) * 0.04);
        let y = lanka_ingest::geom::round6(6.2 + f64::from(i / 20) * 0.3);
        let mut attrs = serde_json::Map::new();
        attrs.insert("river".into(), json!(format!("River {}", i % 5)));
        attrs.insert("alert_level_m".into(), json!(5.0 + f64::from(i % 3)));
        attrs.insert(
            "water_level_m".into(),
            json!(1.5 + f64::from(tick) * 0.25 + f64::from(i) * 0.01),
        );
        attrs.insert("rainfall_mm".into(), json!(f64::from(tick) * 2.0));
        attrs.insert(
            "observed_at_ms".into(),
            json!(1_765_000_000_000_i64 + i64::from(tick) * 900_000),
        );
        FeatureIn {
            key: format!("gauges/G{i:02}"),
            kind: "river_gauge".into(),
            name_en: Some(format!("Gauge {i}")),
            name_si: None,
            name_ta: None,
            geometry: format!(r#"{{"type":"Point","coordinates":[{x:.6},{y:.6}]}}"#),
            rep: [x, y],
            attrs,
            flags: Flags::EMPTY,
            entity_id: None,
            artifact: 0,
            prov: None,
        }
    };
    let stage_gauges = |rows: Vec<FeatureIn>| {
        let pool = pool.clone();
        let reg = reg.clone();
        let profile = profile.clone();
        async move {
            let cov = load_coverage(&pool, &profile).await.expect("cov");
            let run_id = RunTracker::start(&pool, "ft-src", "test")
                .await
                .expect("run")
                .run_id;
            publish_features(
                &pool,
                &reg,
                &profile,
                FeatureStageInput {
                    run_id,
                    dataset_id: "ft-gauges",
                    vintage: Some("2026-12-07"),
                    rows: &rows,
                    artifact_ids: &[],
                    extract_ids: &[],
                    coverage: cov.as_deref(),
                    grid_units: None,
                },
            )
            .await
            .expect("publish_features")
        }
    };

    // Initial load of 40 gauges: auto-approved and published.
    let v1: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 0)).collect();
    let r1 = stage_gauges(v1).await;
    assert_eq!(r1.outcome, "approved", "{}", r1.note);
    release(&pool).await;

    // 1. All 40 gauges change all three live attributes, nothing else → auto-approved.
    let v2: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 1)).collect();
    let r2 = stage_gauges(v2).await;
    assert_eq!(r2.outcome, "approved", "{}", r2.note);
    assert_eq!(r2.rows_written, 40);
    assert_eq!(r2.diff.as_ref().map(|d| d.rows_changed), Some(40));

    // An auto-approved unpublished version is still superseded by a newer run.
    let v2b: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 2)).collect();
    let r2b = stage_gauges(v2b).await;
    assert_eq!(r2b.outcome, "approved", "{}", r2b.note);
    let r2_status: String =
        sqlx::query_scalar("SELECT status FROM data.dataset_versions WHERE id = $1")
            .bind(r2.version_id)
            .fetch_one(&pool)
            .await
            .expect("r2 status");
    assert_eq!(r2_status, "rejected", "auto-approved version is superseded");
    release(&pool).await;

    // 2. Threshold (non-live attr `alert_level_m`) changes on 2 of 40 gauges (5 %) → review.
    let mut v3: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 3)).collect();
    for f in v3.iter_mut().take(2) {
        f.attrs.insert("alert_level_m".into(), json!(9.9));
    }
    let r3 = stage_gauges(v3).await;
    assert_eq!(r3.outcome, "in_review", "{}", r3.note);
    assert!(r3.note.contains("2 features changed"), "{}", r3.note);

    // Geometry change on 2 gauges (5 %) → review (supersedes the earlier in_review version).
    let mut v3_geom: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 4)).collect();
    for f in v3_geom.iter_mut().take(2) {
        let nx = lanka_ingest::geom::round6(f.rep[0] + 0.005);
        let ny = f.rep[1];
        f.rep = [nx, ny];
        f.geometry = format!(r#"{{"type":"Point","coordinates":[{nx:.6},{ny:.6}]}}"#);
    }
    let r3_geom = stage_gauges(v3_geom).await;
    assert_eq!(r3_geom.outcome, "in_review", "{}", r3_geom.note);
    assert!(
        r3_geom.note.contains("2 features changed"),
        "{}",
        r3_geom.note
    );

    // Name change on 2 gauges (5 %) → review.
    let mut v3_name: Vec<FeatureIn> = (0..40).map(|i| gauge(i, 5)).collect();
    for f in v3_name.iter_mut().take(2) {
        f.name_en = Some(format!("{} (renamed)", f.name_en.as_deref().unwrap_or("")));
    }
    let r3_name = stage_gauges(v3_name).await;
    assert_eq!(r3_name.outcome, "in_review", "{}", r3_name.note);
    assert!(
        r3_name.note.contains("2 features changed"),
        "{}",
        r3_name.note
    );

    // 3. Two gauges removed (5 %) → review.
    let v4: Vec<FeatureIn> = (0..38).map(|i| gauge(i, 6)).collect();
    let r4 = stage_gauges(v4).await;
    assert_eq!(r4.outcome, "in_review", "{}", r4.note);
    assert!(r4.note.contains("2 features removed"), "{}", r4.note);

    // 4. A person approves the version; a newer run before the train ends `held`
    //    and leaves the approved version untouched until the train publishes it.
    let approved = publish::approve(&pool, &r4.dsv, "tester", Some("decommissioned gauges"))
        .await
        .expect("approve");
    assert_eq!(approved.outcome, "approved");
    let approved_seq: i32 =
        sqlx::query_scalar("SELECT seq FROM data.dataset_versions WHERE id = $1")
            .bind(r4.version_id)
            .fetch_one(&pool)
            .await
            .expect("seq");
    let closes_before = count(&pool, "SELECT count(*) FROM data.version_closes").await;
    let versions_before = count(
        &pool,
        "SELECT count(*) FROM data.dataset_versions WHERE dataset_id = 'ft-gauges'",
    )
    .await;

    let v5: Vec<FeatureIn> = (0..38).map(|i| gauge(i, 7)).collect();
    let held = stage_gauges(v5.clone()).await;
    assert_eq!(held.outcome, "held", "{}", held.note);
    assert_eq!(held.version_id, r4.version_id);
    assert_eq!(held.dsv, r4.dsv);
    assert_eq!(held.rows_written, 0);
    assert_eq!(
        held.note,
        format!("version {approved_seq} is approved and waits for the release train")
    );
    let (status_after, reviewer_after): (String, Option<String>) =
        sqlx::query_as("SELECT status, reviewed_by FROM data.dataset_versions WHERE id = $1")
            .bind(r4.version_id)
            .fetch_one(&pool)
            .await
            .expect("approved row");
    assert_eq!(status_after, "approved");
    assert_eq!(reviewer_after.as_deref(), Some("tester"));
    assert_eq!(
        count(&pool, "SELECT count(*) FROM data.version_closes").await,
        closes_before
    );
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM data.dataset_versions WHERE dataset_id = 'ft-gauges'"
        )
        .await,
        versions_before
    );

    // After the train publishes the human-approved version, the next live run stages and auto-approves.
    release(&pool).await;
    let published_status: String =
        sqlx::query_scalar("SELECT status FROM data.dataset_versions WHERE id = $1")
            .bind(r4.version_id)
            .fetch_one(&pool)
            .await
            .expect("published status");
    assert_eq!(published_status, "published");

    let r5 = stage_gauges(v5).await;
    assert_eq!(r5.outcome, "approved", "{}", r5.note);
    assert_eq!(r5.rows_written, 38);
    release(&pool).await;

    // 5. `review.max_removed_pct: 20`: 4 of 38 silent gauges (11 %) are
    //    published without a review, 12 of 34 (35 %) are not.
    let path = dir.join("datasets/ft-gauges.yaml");
    let yaml = std::fs::read_to_string(&path).expect("gauges dataset");
    std::fs::write(
        &path,
        yaml.replace("review: {", "review: {max_removed_pct: 20, "),
    )
    .expect("gauges dataset");
    let reg = Registry::load(&dir).expect("registry");
    let cov = load_coverage(&pool, &profile).await.expect("cov");
    for (gauges, outcome) in [(34, "approved"), (22, "in_review")] {
        let rows: Vec<FeatureIn> = (0..gauges).map(|i| gauge(i, 20 + gauges)).collect();
        let run_id = RunTracker::start(&pool, "ft-src", "test")
            .await
            .expect("run")
            .run_id;
        let r = publish_features(
            &pool,
            &reg,
            &profile,
            FeatureStageInput {
                run_id,
                dataset_id: "ft-gauges",
                vintage: Some("2026-12-07"),
                rows: &rows,
                artifact_ids: &[],
                extract_ids: &[],
                coverage: cov.as_deref(),
                grid_units: None,
            },
        )
        .await
        .expect("publish_features");
        assert_eq!(r.outcome, outcome, "{gauges} gauges: {}", r.note);
        if outcome == "approved" {
            release(&pool).await;
        } else {
            assert!(r.note.contains("12 features removed (> 20%)"), "{}", r.note);
        }
    }
}

/// Runs `f` against a fresh database (dropped afterwards), or skips.
async fn with_fresh_db<F, Fut>(tag: &str, f: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_{tag}_{}", std::process::id());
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
    let url = format!(
        "{}/{db}",
        admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b)
    );
    let result = tokio::spawn(f(url)).await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
        .await
        .expect("drop");
    if let Err(e) = result {
        std::panic::resume_unwind(e.into_panic());
    }
}

#[tokio::test]
async fn a_withdrawn_dataset_is_not_listed_or_served_and_restores() {
    with_fresh_db("withdraw", |url| async move { run_withdraw(&url).await }).await;
}

#[allow(clippy::too_many_lines)]
async fn run_withdraw(url: &str) {
    use lanka_core::CoreError;
    use lanka_ingest::withdraw;

    let pool = lanka_core::db::connect(url, lanka_core::db::PoolRole::Ingest)
        .await
        .expect("pool");
    lanka_core::db::migrate(&pool).await.expect("migrate");
    let (dir, profile) = fixture();
    let reg = Registry::load(&dir).expect("registry");
    reg.sync(&pool, &profile).await.expect("sync");
    let units = vec![
        unit("ZZ", 0, None, square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ1", 1, Some("ZZ"), square(79.5, 6.0, 1.0, 1.0)),
        unit("ZZ11", 2, Some("ZZ1"), square(79.5, 6.0, 0.5, 1.0)),
        unit("ZZ12", 2, Some("ZZ1"), square(80.0, 6.0, 0.5, 1.0)),
    ];
    let set = BoundarySet {
        id: "ft-set".into(),
        title: "Fixture".into(),
        vintage: Some("2026".into()),
        notes: None,
    };
    let run_id = RunTracker::start(&pool, "ft-src", "test")
        .await
        .expect("run")
        .run_id;
    publish_admin_units(&pool, &profile, run_id, "ft-geo", &set, &units, &[], &[])
        .await
        .expect("units");
    let rows: Vec<FeatureIn> = (0..20).map(|i| feat(i, 0)).collect();
    let r = stage(&pool, &reg, &profile, &rows).await.expect("stage");
    assert_eq!(r.outcome, "approved", "{}", r.note);
    release(&pool).await;
    // Its own tileset (two builds), the admin tileset of another dataset, and a
    // tileset it shares with ft-geo (an old and a current build), with their
    // files in a store; plus its export directory.
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, dataset_ids, input_hash, tool, built_at)
         VALUES ('ft-feat', 'aaaaaaaaaaaaaaaa', 'tiles/ft-feat/aaaaaaaaaaaaaaaa.pmtiles', 1, 6, 12, '[]',
                 '{ft-feat}', '\\x00', 'test', now() - interval '2 days'),
                ('ft-feat', '0123456789abcdef', 'tiles/ft-feat/0123456789abcdef.pmtiles', 1, 6, 12, '[]',
                 '{ft-feat}', '\\x00', 'test', now()),
                ('admin', 'fedcba9876543210', 'tiles/admin/fedcba9876543210.pmtiles', 1, 0, 12, '[]',
                 '{ft-geo}', '\\x00', 'test', now()),
                ('shared', '2222222222222222', 'tiles/shared/2222222222222222.pmtiles', 1, 0, 12, '[]',
                 '{ft-feat,ft-geo}', '\\x00', 'test', now() - interval '2 days'),
                ('shared', '1111111111111111', 'tiles/shared/1111111111111111.pmtiles', 1, 0, 12, '[]',
                 '{ft-geo,ft-feat}', '\\x00', 'test', now())",
    )
    .execute(&pool)
    .await
    .expect("tilesets");
    let root = std::env::temp_dir().join(format!("lanka-ft-withdraw-store-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let put = |rel: &str| {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(&p, rel).expect("write");
    };
    for rel in [
        "tiles/ft-feat/aaaaaaaaaaaaaaaa.pmtiles",
        "tiles/ft-feat/0123456789abcdef.pmtiles",
        "tiles/admin/fedcba9876543210.pmtiles",
        "tiles/shared/2222222222222222.pmtiles",
        "tiles/shared/1111111111111111.pmtiles",
        "datasets/ft-feat/dsv_1/features.parquet",
        "datasets/ft-geo/dsv_1/features.parquet",
    ] {
        put(rel);
    }
    let on_disk = |rel: &str| root.join(rel).exists();
    let published_files = || -> Vec<String> {
        fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(
                        p.strip_prefix(base)
                            .expect("rel")
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        let mut out = Vec::new();
        for ns in ["tiles", "datasets", "releases"] {
            walk(&root.join(ns), &root, &mut out);
        }
        out.sort();
        out
    };
    let all_published = published_files();
    let plan_ids = |pool: PgPool, reg: Registry, profile: Profile| async move {
        lanka_export::tiles::plans(&pool, &reg, &profile)
            .await
            .expect("plans")
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    assert!(
        plan_ids(
            pool.clone(),
            Registry::load(&dir).expect("r"),
            profile.clone()
        )
        .await
        .contains(&"ft-feat".to_owned())
    );

    let snapshot = |pool: PgPool| async move {
        sqlx::query_as::<_, (Option<String>, i64, i64, i64)>(
            "SELECT (SELECT withdrawn_reason FROM catalog.datasets WHERE id = 'ft-feat'),
                    (SELECT count(*) FROM catalog.dataset_withdrawals),
                    (SELECT count(*) FROM data.release_datasets WHERE dataset_id = 'ft-feat'),
                    (SELECT count(*) FROM geo.features f JOIN catalog.datasets d ON d.key = f.dataset_key
                      WHERE d.id = 'ft-feat')",
        )
        .fetch_one(&pool)
        .await
        .expect("snapshot")
    };
    let before = snapshot(pool.clone()).await;
    assert_eq!(before.0, None);
    assert!(before.2 >= 1 && before.3 == 20, "{before:?}");
    let served = |cat: Catalog| async move {
        lanka_core::features::features(
            &pool_of(url).await,
            &cat,
            "ft-feat",
            &FeatureQuery::default(),
        )
        .await
        .map(|fc| fc.features.len())
    };

    let cat = Catalog::load(&pool).await.expect("catalog");
    assert_eq!(served(cat).await.expect("served before"), 20);

    // ── an unknown id errors, nothing written ──
    let e = withdraw::withdraw(&pool, &root, "no-such-dataset", "why", "tester", false)
        .await
        .expect_err("unknown id");
    assert!(format!("{e:#}").contains("no dataset"), "{e:#}");
    let e = withdraw::restore(&pool, &root, "no-such-dataset", None, "tester", false)
        .await
        .expect_err("unknown id");
    assert!(format!("{e:#}").contains("no dataset"), "{e:#}");
    // a restore of a dataset that is not withdrawn (nothing withheld) errors
    let e = withdraw::restore(&pool, &root, "ft-feat", None, "tester", false)
        .await
        .expect_err("not withdrawn");
    assert!(format!("{e:#}").contains("is not withdrawn"), "{e:#}");
    // an empty reason is refused
    assert!(
        withdraw::withdraw(&pool, &root, "ft-feat", "  ", "tester", false)
            .await
            .is_err()
    );
    // a store that is not there is refused: nothing could be withheld
    let e = withdraw::withdraw(
        &pool,
        &root.join("not-mounted"),
        "ft-feat",
        "why",
        "tester",
        false,
    )
    .await
    .expect_err("no store");
    assert!(format!("{e:#}").contains("does not exist"), "{e:#}");
    assert_eq!(snapshot(pool.clone()).await, before);
    // a store that holds none of its tileset builds is the wrong store: refused
    // (it would otherwise "succeed" moving nothing), and it says which store
    let empty = root.with_extension("empty");
    std::fs::create_dir_all(&empty).expect("empty store");
    for e in [
        withdraw::withdraw(&pool, &empty, "ft-feat", "why", "tester", false)
            .await
            .expect_err("wrong store"),
        withdraw::withdraw(&pool, &empty, "ft-feat", "why", "tester", true)
            .await
            .expect_err("wrong store, dry run"),
    ] {
        let m = format!("{e:#}");
        assert!(
            m.contains("wrong store directory")
                && m.contains(&empty.display().to_string())
                && m.contains("tiles/ft-feat/0123456789abcdef.pmtiles")
                && m.contains("--no-files"),
            "{m}"
        );
    }
    assert_eq!(snapshot(pool.clone()).await, before);

    // ── a tile build racing a withdrawal: the build publishes under the same
    //    lock and re-checks there, so it cannot land behind the withdrawal ──
    let tx = lanka_export::tiles::publish_lock(&pool, &["ft-feat".to_owned(), "ft-geo".to_owned()])
        .await
        .expect("a live dataset publishes");
    tx.rollback().await.expect("rollback");
    let mut holder = pool.begin().await.expect("withdrawal tx");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('lanka-release'))")
        .execute(&mut *holder)
        .await
        .expect("lock");
    sqlx::query(
        "UPDATE catalog.datasets SET withdrawn_at = now(), withdrawn_by = 't', withdrawn_reason = 'race'
          WHERE id = 'ft-feat'",
    )
    .execute(&mut *holder)
    .await
    .expect("withdraw in tx");
    let build = tokio::spawn({
        let pool = pool.clone();
        async move {
            lanka_export::tiles::publish_lock(&pool, &["ft-feat".to_owned()])
                .await
                .map(|_| ())
        }
    });
    // the build waits on the lock the withdrawal holds
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND NOT granted)",
            )
            .fetch_one(&pool)
            .await
            .expect("pg_locks");
            if waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the build waits for the withdrawal's lock");
    assert!(!build.is_finished());
    holder.commit().await.expect("withdrawal commits");
    let e = build
        .await
        .expect("join")
        .expect_err("refused after the withdrawal");
    assert!(
        format!("{e:#}").contains("ft-feat withdrawn while the tileset was built"),
        "{e:#}"
    );
    // the whole build: planned while live, withdrawn before it publishes →
    // refused, and no file or tileset row is written
    sqlx::query(
        "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
          WHERE id = 'ft-feat'",
    )
    .execute(&pool)
    .await
    .expect("undo the simulated withdrawal");
    let plan = lanka_export::tiles::plans(&pool, &Registry::load(&dir).expect("r"), &profile)
        .await
        .expect("plans")
        .into_iter()
        .find(|p| p.id == "ft-feat")
        .expect("ft-feat plan");
    sqlx::query(
        "UPDATE catalog.datasets SET withdrawn_at = now(), withdrawn_by = 't', withdrawn_reason = 'race'
          WHERE id = 'ft-feat'",
    )
    .execute(&pool)
    .await
    .expect("withdraw while building");
    let builds_before: i64 = sqlx::query_scalar("SELECT count(*) FROM geo.tilesets")
        .fetch_one(&pool)
        .await
        .expect("count");
    let files_before = published_files();
    if lanka_export::tippecanoe::version().is_ok() {
        let fs = lanka_store::FsStore::new(&root);
        let e = lanka_export::tiles::build(&pool, &fs, &profile, &plan, true)
            .await
            .expect_err("a build of a withdrawn dataset is not published");
        assert!(
            format!("{e:#}").contains("ft-feat withdrawn while the tileset was built"),
            "{e:#}"
        );
        let builds_after: i64 = sqlx::query_scalar("SELECT count(*) FROM geo.tilesets")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(builds_after, builds_before, "no tileset row");
        assert_eq!(published_files(), files_before, "no tile file");
    } else {
        eprintln!("skipping the tile build check: no tippecanoe");
    }
    sqlx::query(
        "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
          WHERE id = 'ft-feat'",
    )
    .execute(&pool)
    .await
    .expect("undo the simulated withdrawal");
    assert_eq!(snapshot(pool.clone()).await, before);

    // ── dry run: reports, changes nothing ──
    let dry = withdraw::withdraw(&pool, &root, "ft-feat", "Source dropped", "tester", true)
        .await
        .expect("dry run");
    assert!(dry.dry_run && dry.at.is_none() && !dry.already && !dry.no_files);
    assert_eq!(dry.store, root.display().to_string());
    assert_eq!(
        dry.tilesets,
        vec!["ft-feat".to_owned(), "shared".to_owned()]
    );
    assert!(dry.current_dsv.is_some());
    let planned: Vec<(&str, &str, withdraw::MoveState)> = dry
        .files
        .iter()
        .map(|m| (m.from.as_str(), m.to.as_str(), m.state))
        .collect();
    assert_eq!(
        planned,
        vec![
            (
                "tiles/ft-feat",
                "withheld/ft-feat/tiles/ft-feat",
                withdraw::MoveState::WouldMove
            ),
            (
                "tiles/shared/2222222222222222.pmtiles",
                "withheld/ft-feat/tiles/shared/2222222222222222.pmtiles",
                withdraw::MoveState::WouldMove
            ),
            (
                "datasets/ft-feat",
                "withheld/ft-feat/datasets/ft-feat",
                withdraw::MoveState::WouldMove
            ),
        ]
    );
    assert_eq!(dry.shared_tilesets.len(), 1);
    assert_eq!(
        (
            dry.shared_tilesets[0].id.as_str(),
            dry.shared_tilesets[0].with.clone()
        ),
        ("shared", vec!["ft-geo".to_owned()])
    );
    assert!(
        dry.warnings.len() == 1
            && dry.warnings[0].contains("tileset shared is shared with ft-geo")
            && dry.warnings[0].contains("/dl/tiles/shared/"),
        "{:?}",
        dry.warnings
    );
    assert_eq!(snapshot(pool.clone()).await, before);
    assert_eq!(published_files(), all_published, "a dry run moves nothing");
    assert!(!on_disk("withheld"));
    let cat = Catalog::load(&pool).await.expect("catalog");
    assert!(cat.withdrawn.is_empty() && cat.datasets.contains_key("ft-feat"));

    // ── withdraw: not listed, 410 on direct reads, files withheld, history kept ──
    let w = withdraw::withdraw(&pool, &root, "ft-feat", "Source dropped", "tester", false)
        .await
        .expect("withdraw");
    assert!(!w.dry_run && w.at.is_some() && !w.already);
    assert!(
        w.files
            .iter()
            .all(|m| m.state == withdraw::MoveState::Moved),
        "{:?}",
        w.files
    );
    assert_eq!(w.files.len(), 3);
    assert_eq!(
        published_files(),
        vec![
            "datasets/ft-geo/dsv_1/features.parquet".to_owned(),
            "tiles/admin/fedcba9876543210.pmtiles".to_owned(),
            "tiles/shared/1111111111111111.pmtiles".to_owned(),
        ],
        "only other datasets' files and the shared current build stay published"
    );
    for rel in [
        "withheld/ft-feat/tiles/ft-feat/aaaaaaaaaaaaaaaa.pmtiles",
        "withheld/ft-feat/tiles/ft-feat/0123456789abcdef.pmtiles",
        "withheld/ft-feat/tiles/shared/2222222222222222.pmtiles",
        "withheld/ft-feat/datasets/ft-feat/dsv_1/features.parquet",
    ] {
        assert!(on_disk(rel), "{rel}");
    }
    let after = snapshot(pool.clone()).await;
    assert_eq!(after.0.as_deref(), Some("Source dropped"));
    assert_eq!(after.1, 1);
    assert_eq!((after.2, after.3), (before.2, before.3), "history is kept");
    let logged: (String, String, Option<String>, serde_json::Value) = sqlx::query_as(
        "SELECT action, actor, reason, files FROM catalog.dataset_withdrawals ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("log");
    assert_eq!(
        (logged.0.as_str(), logged.1.as_str(), logged.2.as_deref()),
        ("withdraw", "tester", Some("Source dropped"))
    );
    assert_eq!(
        logged.3,
        json!([
            {"from": "tiles/ft-feat", "to": "withheld/ft-feat/tiles/ft-feat"},
            {"from": "tiles/shared/2222222222222222.pmtiles",
             "to": "withheld/ft-feat/tiles/shared/2222222222222222.pmtiles"},
            {"from": "datasets/ft-feat", "to": "withheld/ft-feat/datasets/ft-feat"},
        ])
    );
    // the tile planner leaves a withdrawn dataset out
    assert!(
        !plan_ids(
            pool.clone(),
            Registry::load(&dir).expect("r"),
            profile.clone()
        )
        .await
        .contains(&"ft-feat".to_owned()),
        "a withdrawn dataset is in no tileset plan"
    );

    let cat = Catalog::load(&pool).await.expect("catalog");
    assert!(!cat.datasets.contains_key("ft-feat"));
    assert!(!cat.dataset_order.iter().any(|d| d == "ft-feat"));
    assert!(cat.datasets.contains_key("ft-geo"), "other datasets stay");
    let listed = lanka_core::query::catalog_list(&cat, &lanka_core::query::CatalogQuery::default());
    assert!(listed.iter().all(|e| e.id != "ft-feat"));
    assert!(listed.iter().any(|e| e.id == "ft-geo"));
    let gone = |r: Result<(), CoreError>| match r {
        Err(CoreError::Gone(m)) => assert!(m.contains("Source dropped"), "{m}"),
        other => panic!("expected Gone, got {other:?}"),
    };
    gone(cat.check_dataset("ft-feat"));
    gone(served(cat.clone()).await.map(|_| ()));
    gone(
        lanka_core::features::feature(&pool, &cat, "ft-feat", "node/1")
            .await
            .map(|_| ()),
    );
    gone(
        lanka_core::query::dataset_card(&pool, &cat, "ft-feat")
            .await
            .map(|_| ()),
    );
    assert!(cat.check_dataset("ft-geo").is_ok());
    // the operator's status view says withdrawn, and filters on it
    let st = lanka_core::status::datasets(&pool, Some("withdrawn"))
        .await
        .expect("status");
    assert_eq!(
        st.iter().map(|d| d.dataset_id.as_str()).collect::<Vec<_>>(),
        vec!["ft-feat"]
    );
    let all = lanka_core::status::datasets(&pool, None)
        .await
        .expect("status");
    assert!(
        all.iter()
            .any(|d| d.dataset_id == "ft-geo" && d.state == "published")
    );

    // ── re-run (a store that missed the move): no error, no catalogue change ──
    let again = withdraw::withdraw(&pool, &root, "ft-feat", "again", "tester", false)
        .await
        .expect("re-run");
    assert!(again.already);
    assert_eq!(
        again.reason.as_deref(),
        Some("Source dropped"),
        "the first reason stands"
    );
    assert!(
        again
            .files
            .iter()
            .all(|m| m.state == withdraw::MoveState::AlreadyMoved),
        "{:?}",
        again.files
    );
    assert_eq!(
        snapshot(pool.clone()).await.1,
        1,
        "nothing moved, nothing recorded"
    );
    // the shared tileset is rebuilt without it: re-running withholds the old build
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, dataset_ids, input_hash, tool, built_at)
         VALUES ('shared', '3333333333333333', 'tiles/shared/3333333333333333.pmtiles', 1, 0, 12, '[]',
                 '{ft-geo}', '\\x00', 'test', now() + interval '1 minute')",
    )
    .execute(&pool)
    .await
    .expect("rebuilt shared");
    put("tiles/shared/3333333333333333.pmtiles");
    let rebuilt = withdraw::withdraw(&pool, &root, "ft-feat", "again", "tester", false)
        .await
        .expect("after rebuild");
    assert!(rebuilt.shared_tilesets.is_empty() && rebuilt.warnings.is_empty());
    assert!(
        rebuilt
            .files
            .iter()
            .any(|m| m.from == "tiles/shared/1111111111111111.pmtiles"
                && m.state == withdraw::MoveState::Moved)
    );
    assert!(!on_disk("tiles/shared/1111111111111111.pmtiles"));
    assert!(
        on_disk("tiles/shared/3333333333333333.pmtiles"),
        "the new build stays"
    );
    let files_logged: (String, serde_json::Value) = sqlx::query_as(
        "SELECT action, files FROM catalog.dataset_withdrawals ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await
    .expect("log");
    assert_eq!(files_logged.0, "files");
    // the re-run's history is complete: what it moved, and what was moved before
    assert_eq!(
        files_logged.1,
        json!([
            {"from": "tiles/ft-feat", "to": "withheld/ft-feat/tiles/ft-feat", "already": true},
            {"from": "tiles/shared/1111111111111111.pmtiles",
             "to": "withheld/ft-feat/tiles/shared/1111111111111111.pmtiles"},
            {"from": "tiles/shared/2222222222222222.pmtiles",
             "to": "withheld/ft-feat/tiles/shared/2222222222222222.pmtiles", "already": true},
            {"from": "datasets/ft-feat", "to": "withheld/ft-feat/datasets/ft-feat", "already": true},
        ])
    );
    let after = snapshot(pool.clone()).await;
    // a dry-run restore changes nothing either
    let dry_r = withdraw::restore(&pool, &root, "ft-feat", None, "tester", true)
        .await
        .expect("dry restore");
    assert_eq!(dry_r.files.len(), 4, "{:?}", dry_r.files);
    assert_eq!(snapshot(pool.clone()).await, after);
    assert!(on_disk("withheld/ft-feat/tiles/ft-feat"));

    // ── restore: listed and served again, exactly as before, files back ──
    let r = withdraw::restore(
        &pool,
        &root,
        "ft-feat",
        Some("Owner reversed"),
        "tester",
        false,
    )
    .await
    .expect("restore");
    assert!(r.at.is_some() && !r.already);
    let mut expected = all_published.clone();
    expected.push("tiles/shared/3333333333333333.pmtiles".to_owned());
    expected.sort();
    assert_eq!(published_files(), expected, "every withheld file is back");
    assert!(!on_disk("withheld/ft-feat"), "nothing left withheld");
    let restored = snapshot(pool.clone()).await;
    assert_eq!(restored.0, None);
    assert_eq!(restored.1, 3);
    assert_eq!((restored.2, restored.3), (before.2, before.3));
    let cat = Catalog::load(&pool).await.expect("catalog");
    assert!(cat.withdrawn.is_empty() && cat.datasets.contains_key("ft-feat"));
    assert!(cat.datasets["ft-feat"].current.is_some());
    assert_eq!(served(cat).await.expect("served after restore"), 20);
    assert!(
        plan_ids(
            pool.clone(),
            Registry::load(&dir).expect("r"),
            profile.clone()
        )
        .await
        .contains(&"ft-feat".to_owned())
    );

    // ── a store that missed the restore (its database came by dump): a re-run
    //    moves the files back without touching the catalogue ──
    std::fs::create_dir_all(root.join("withheld/ft-feat/datasets")).expect("mkdir");
    std::fs::rename(
        root.join("datasets/ft-feat"),
        root.join("withheld/ft-feat/datasets/ft-feat"),
    )
    .expect("simulate");
    let late = withdraw::restore(&pool, &root, "ft-feat", None, "tester", false)
        .await
        .expect("late restore");
    assert!(late.already);
    assert!(on_disk("datasets/ft-feat/dsv_1/features.parquet"));
    assert_eq!(snapshot(pool.clone()).await.1, 4);
    let e = withdraw::restore(&pool, &root, "ft-feat", None, "tester", false)
        .await
        .expect_err("nothing left");
    assert!(format!("{e:#}").contains("is not withdrawn"), "{e:#}");

    // ── restoring a tileset whose current build carries another withdrawn
    //    dataset warns: /dl/tiles/<id>/ serves that dataset again ──
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, dataset_ids, input_hash, tool, built_at)
         VALUES ('pair', '4444444444444444', 'tiles/pair/4444444444444444.pmtiles', 1, 0, 12, '[]',
                 '{ft-feat,ft-geo}', '\\x00', 'test', now())",
    )
    .execute(&pool)
    .await
    .expect("pair");
    put("tiles/pair/4444444444444444.pmtiles");
    let set_geo = |withdrawn: bool| {
        let pool = pool.clone();
        async move {
            sqlx::query(if withdrawn {
                "UPDATE catalog.datasets SET withdrawn_at = now(), withdrawn_by = 't', withdrawn_reason = 'Other'
                  WHERE id = 'ft-geo'"
            } else {
                "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
                  WHERE id = 'ft-geo'"
            })
            .execute(&pool)
            .await
            .expect("ft-geo");
        }
    };
    set_geo(true).await;
    let w = withdraw::withdraw(&pool, &root, "ft-feat", "Again", "tester", false)
        .await
        .expect("withdraw with ft-geo withdrawn");
    assert!(
        w.files.iter().any(|m| m.from == "tiles/pair"),
        "no live dataset left in pair: withheld whole ({:?})",
        w.files
    );
    let r = withdraw::restore(&pool, &root, "ft-feat", None, "tester", false)
        .await
        .expect("restore");
    assert!(
        r.shared_tilesets
            .iter()
            .any(|t| t.id == "pair" && t.with == vec!["ft-geo".to_owned()]),
        "{:?}",
        r.shared_tilesets
    );
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("tileset pair also carries withdrawn ft-geo")
                && w.contains("/dl/tiles/pair/")),
        "{:?}",
        r.warnings
    );
    set_geo(false).await;
    // a restore that brings back only old builds warns about nothing, even
    // when the (unmoved) current build carries another withdrawn dataset:
    // trio's old build had ft-feat, its current build only ft-geo
    sqlx::query(
        "INSERT INTO geo.tilesets (id, sha16, path, bytes, minzoom, maxzoom, layers, dataset_ids, input_hash, tool, built_at)
         VALUES ('trio', '5555555555555555', 'tiles/trio/5555555555555555.pmtiles', 1, 0, 12, '[]',
                 '{ft-feat}', '\\x00', 'test', now() - interval '1 day'),
                ('trio', '6666666666666666', 'tiles/trio/6666666666666666.pmtiles', 1, 0, 12, '[]',
                 '{ft-geo}', '\\x00', 'test', now())",
    )
    .execute(&pool)
    .await
    .expect("trio");
    put("tiles/trio/5555555555555555.pmtiles");
    put("tiles/trio/6666666666666666.pmtiles");
    let w = withdraw::withdraw(&pool, &root, "ft-feat", "Again", "tester", false)
        .await
        .expect("withdraw");
    assert!(
        w.files.iter().all(|m| m.from != "tiles/pair"),
        "pair is shared with live ft-geo"
    );
    assert!(
        w.files
            .iter()
            .any(|m| m.from == "tiles/trio/5555555555555555.pmtiles"),
        "{:?}",
        w.files
    );
    set_geo(true).await;
    let r = withdraw::restore(&pool, &root, "ft-feat", None, "tester", false)
        .await
        .expect("restore");
    assert!(on_disk("tiles/trio/5555555555555555.pmtiles"));
    assert!(
        r.warnings.is_empty() && r.shared_tilesets.is_empty(),
        "{:?}",
        r.warnings
    );
    set_geo(false).await;

    // ── --no-files: the catalogue only, whatever store is given ──
    let opts = withdraw::Options {
        dry_run: false,
        no_files: true,
    };
    let before_files = published_files();
    let w = withdraw::withdraw_with(&pool, &empty, "ft-feat", "Catalogue only", "tester", opts)
        .await
        .expect("--no-files withdraw");
    assert!(w.no_files && w.files.is_empty() && w.at.is_some());
    assert_eq!(published_files(), before_files, "no file moved");
    let cat = Catalog::load(&pool).await.expect("catalog");
    assert!(cat.withdrawn.contains_key("ft-feat"));
    let r = withdraw::restore_with(
        &pool,
        &root.join("not-mounted"),
        "ft-feat",
        None,
        "tester",
        opts,
    )
    .await
    .expect("--no-files restore");
    assert!(r.no_files && r.files.is_empty() && !r.already);
    let cat = Catalog::load(&pool).await.expect("catalog");
    assert!(cat.withdrawn.is_empty());
    let _ = std::fs::remove_dir_all(&empty);
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn pool_of(url: &str) -> PgPool {
    lanka_core::db::connect(url, lanka_core::db::PoolRole::Api)
        .await
        .expect("api pool")
}

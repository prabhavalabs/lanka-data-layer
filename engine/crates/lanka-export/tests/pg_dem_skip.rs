//! `lanka tiles build` after a rebuild from the archive that skipped the
//! raster sources: the restored database records the elevation layer, but
//! its grid file is not in the new store. The `dem` tileset then fails
//! before anything is built, unless `skip_missing_dem` leaves it out.
//!
//! Gated like the other Postgres tests:
//!   LANKA_TEST_DATABASE_URL=postgres://lanka:…@127.0.0.1:55432/postgres cargo test -p lanka-export --test pg_dem_skip

use std::path::PathBuf;

use lanka_core::Profile;
use lanka_export::dem::{ELEVATION_LAYER, missing_grid};
use lanka_export::tiles::{BuildOptions, build_all, build_all_with};
use lanka_ingest::Registry;
use lanka_store::FsStore;
use sqlx::{Connection, Executor, PgConnection, PgPool};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_elevation_grid_fails_dem_unless_skipped() {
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

async fn run(pool: &PgPool) {
    let root = std::env::temp_dir().join(format!("lanka-dem-skip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("mkdir");
    let store = FsStore::new(&root);
    let dir = repo_root().join("registry");
    let reg = Registry::load(&dir).expect("registry");
    let profile = Profile::load(Profile::discover(&dir).expect("profile path")).expect("profile");
    let only = ["dem".to_owned()];

    // no elevation layer: nothing to say, nothing built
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

    // the restored database records the layer; the new store has no file
    sqlx::raw_sql(
        "INSERT INTO catalog.datasets (id, title, description, method, limits, publication_class, spec, spec_sha256)
         VALUES ('it-dem', 'Elevation', 'Fixture.', 'm', '{x}', 'A', '{}', '\\x00')",
    )
    .execute(pool)
    .await
    .expect("dataset");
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

    for only in [&only[..], &[][..]] {
        let e = build_all(pool, &store, &reg, &profile, only, false)
            .await
            .expect_err("dem without its grid fails");
        let msg = format!("{e:#}");
        assert!(msg.contains("--skip-missing-dem"), "{msg}");
        assert!(msg.contains("terrain.elevation/2024.bin"), "{msg}");
        let report = build_all_with(pool, &store, &reg, &profile, only, false, &skip)
            .await
            .expect("skipped with --skip-missing-dem");
        assert!(
            report.tilesets.iter().all(|b| b.id != "dem")
                && report.failed.iter().all(|f| f.id != "dem"),
            "{report:?}"
        );
    }

    // the file is there: no longer missing
    let file = root.join("grids/terrain.elevation/2024.bin");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, b"x").expect("write");
    assert_eq!(missing_grid(pool, &store).await.expect("missing"), None);
    let _ = std::fs::remove_dir_all(&root);
}

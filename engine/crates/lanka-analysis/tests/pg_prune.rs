//! `lanka ops prune-analyses`: after a rebuild from the archive the stored
//! results come back with the database but their files do not. A row whose
//! `result.json` or a listed output is missing is deleted (with its inputs),
//! so the next request computes it again; a complete one is kept.
//! Gated by `LANKA_TEST_DATABASE_URL`, like the other Postgres tests.

use lanka_analysis::prune::prune_missing;
use sqlx::{Connection, Executor, PgConnection, PgPool};

#[tokio::test(flavor = "multi_thread")]
async fn results_without_their_files_are_deleted() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_an_prune_{}", std::process::id());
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

async fn row(pool: &PgPool, n: u8, pinned: bool) -> String {
    let hex = format!("{n:02x}").repeat(32);
    let id = format!("an_{}", &hex[..16]);
    sqlx::query(
        "INSERT INTO analysis.results (id, fingerprint, method, method_version, request, state, outputs, data_version, pinned)
         VALUES ($1, decode($2, 'hex'), 'describe', '1', '{}', 'ready', '[{\"id\": \"frame\"}]', 'dv1', $3)",
    )
    .bind(&id)
    .bind(&hex)
    .bind(pinned)
    .execute(pool)
    .await
    .expect("result row");
    sqlx::query(
        "INSERT INTO analysis.result_inputs (result_id, dataset_ref, dsv, role) VALUES ($1, 'ds', 'dsv_1', 'x')",
    )
    .bind(&id)
    .execute(pool)
    .await
    .expect("input row");
    id
}

async fn run(pool: &PgPool) {
    let root = std::env::temp_dir().join(format!("lanka-an-prune-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let complete = row(pool, 1, false).await;
    let no_doc = row(pool, 2, true).await;
    let no_output = row(pool, 3, false).await;
    let write = |id: &str, doc: bool, output: bool| {
        let dir = root.join("analysis").join(id);
        std::fs::create_dir_all(dir.join("outputs")).expect("mkdir");
        if doc {
            std::fs::write(dir.join("result.json"), b"{}").expect("doc");
        }
        if output {
            std::fs::write(dir.join("outputs/frame.json"), b"{}").expect("output");
        }
    };
    write(&complete, true, true);
    write(&no_doc, false, true);
    write(&no_output, true, false);

    let dry = prune_missing(pool, &root, true).await.expect("dry run");
    assert_eq!(dry.checked, 3);
    assert_eq!(dry.missing, vec![no_doc.clone(), no_output.clone()]);
    assert_eq!(dry.deleted, 0);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM analysis.results")
        .fetch_one(pool)
        .await
        .expect("count");
    assert_eq!(n, 3, "--dry-run deletes nothing");

    let r = prune_missing(pool, &root, false).await.expect("prune");
    assert_eq!(r.missing, vec![no_doc, no_output]);
    assert_eq!(r.deleted, 2);
    let left: Vec<String> = sqlx::query_scalar("SELECT id FROM analysis.results ORDER BY id")
        .fetch_all(pool)
        .await
        .expect("left");
    assert_eq!(left, vec![complete.clone()]);
    let inputs: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT result_id FROM analysis.result_inputs")
            .fetch_all(pool)
            .await
            .expect("inputs");
    assert_eq!(inputs, vec![complete], "inputs go with their result");

    // a second run finds nothing to do
    let again = prune_missing(pool, &root, false).await.expect("again");
    assert_eq!(
        (again.checked, again.missing.len(), again.deleted),
        (1, 0, 0)
    );
    let _ = std::fs::remove_dir_all(&root);
}

//! Migration 0025 (too-large PDFs are not corrupt) and the duplicate-file
//! report, against a real Postgres. Gated like the other `pg_*` tests: runs
//! only when `LANKA_TEST_DATABASE_URL` points at a server where the user may
//! CREATE DATABASE.

mod common;

use common::{COLLECTION, sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::duplicates;
use sqlx::PgPool;

const MIGRATION: &str = include_str!("../../../migrations/0025_docs_text_too_large.sql");

async fn doc(pool: &PgPool, id: &str, sub: &str) {
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
         VALUES ($1, $2, '1896', $3, '2015-01-10', jsonb_build_object('en', $1::text), $1, 'h')",
    )
    .bind(id)
    .bind(COLLECTION)
    .bind(sub)
    .execute(pool)
    .await
    .expect("document");
}

async fn file(pool: &PgPool, id: &str, lang: &str, status: &str, content: &str, bytes: i64) {
    sqlx::query(
        "INSERT INTO docs.files (doc_id, lang, upstream_path, status, sha256, bytes)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(lang)
    .bind(format!("p/{id}_{lang}.pdf"))
    .bind(status)
    .bind(sha(content.as_bytes()))
    .bind(bytes)
    .execute(pool)
    .await
    .expect("file");
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicates_are_found_and_too_large_files_are_not_corrupt() {
    with_database("dups", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");

    // ── the duplicate report ──
    for (id, sub) in [
        ("gze-1896-28", "28"),
        ("gze-1896-29", "29"),
        ("gze-1896-30", "30"),
        ("gze-1896-31", "31"),
    ] {
        doc(&pool, id, sub).await;
    }
    // 28 and 29: the same file in two languages each
    for lang in ["en", "si"] {
        file(
            &pool,
            "gze-1896-28",
            lang,
            "ok",
            &format!("same-{lang}"),
            10,
        )
        .await;
        file(
            &pool,
            "gze-1896-29",
            lang,
            "ok",
            &format!("same-{lang}"),
            10,
        )
        .await;
    }
    // 30: one bilingual PDF filed under two languages of the same gazette: not a duplicate
    file(&pool, "gze-1896-30", "en", "ok", "bilingual", 10).await;
    file(&pool, "gze-1896-30", "si", "ok", "bilingual", 10).await;
    // 31: unique; and a corrupt file that shares a hash with 28 is not archived content
    file(&pool, "gze-1896-31", "en", "ok", "unique", 10).await;
    file(&pool, "gze-1896-31", "si", "corrupt", "same-en", 10).await;

    let groups = duplicates::find(&pool, COLLECTION).await.expect("find");
    assert_eq!(groups.len(), 2, "{groups:?}");
    for g in &groups {
        assert_eq!(g.documents, 2);
        let ids: Vec<&str> = g.members.iter().map(|m| m.doc_id.as_str()).collect();
        assert_eq!(ids, ["gze-1896-28", "gze-1896-29"]);
    }
    assert!(
        duplicates::find(&pool, "no-such-collection")
            .await
            .expect("find")
            .is_empty()
    );

    // ── too_large is a valid text status ──
    sqlx::query(
        "UPDATE docs.files SET text_status = 'too_large' WHERE doc_id = 'gze-1896-31' AND lang = 'en'",
    )
    .execute(&pool)
    .await
    .expect("too_large is allowed");
    assert!(
        sqlx::query(
            "UPDATE docs.files SET text_status = 'bogus' WHERE doc_id = 'gze-1896-31' AND lang = 'en'"
        )
        .execute(&pool)
        .await
        .is_err()
    );

    // ── the repair of 0025 re-files what the old rule called corrupt ──
    for (lang, bytes, err) in [
        (
            "ta",
            373_054_894_i64,
            "unreadable PDF: sandbox op pdf_info: input 373054894 bytes exceeds 200 MB",
        ),
        (
            "en",
            1_000,
            "unreadable PDF: pdfinfo reported no page count",
        ),
    ] {
        sqlx::query(
            "INSERT INTO docs.files (doc_id, lang, upstream_path, status, sha256, bytes, last_error)
             VALUES ('gze-1896-30', $1, $2, 'corrupt', $3, $4, $5)
             ON CONFLICT (doc_id, lang) DO UPDATE SET status = 'corrupt', bytes = $4, last_error = $5",
        )
        .bind(lang)
        .bind(format!("p/big_{lang}.pdf"))
        .bind(sha(err.as_bytes()))
        .bind(bytes)
        .bind(err)
        .execute(&pool)
        .await
        .expect("corrupt row");
    }
    let repair = &MIGRATION[MIGRATION
        .find("UPDATE docs.files")
        .expect("repair statement")..];
    sqlx::raw_sql(sqlx::AssertSqlSafe(repair.to_owned()))
        .execute(&pool)
        .await
        .expect("repair");
    let (status, text, err, note): (String, Option<String>, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT status, text_status, last_error, note FROM docs.files WHERE doc_id = 'gze-1896-30' AND lang = 'ta'",
        )
        .fetch_one(&pool)
        .await
        .expect("ta");
    assert_eq!(
        (status.as_str(), text.as_deref(), err),
        ("ok", Some("too_large"), None)
    );
    assert_eq!(
        note.as_deref(),
        Some("too large for the text extractor (356 MB, limit 200 MB): archived, text not read")
    );
    // a genuinely unreadable file stays corrupt
    let status: String = sqlx::query_scalar(
        "SELECT status FROM docs.files WHERE doc_id = 'gze-1896-30' AND lang = 'en'",
    )
    .fetch_one(&pool)
    .await
    .expect("en");
    assert_eq!(status, "corrupt");
}

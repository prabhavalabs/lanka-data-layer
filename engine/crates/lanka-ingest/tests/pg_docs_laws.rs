//! The weekly gazette, acts and bills in the archive (13 §1.6) against a real
//! Postgres: the kind the listing fixes is stored with the row, a title-only
//! section is never indexed (not even before `lanka docs excerpts`), the
//! database refuses to make one searchable, and the excerpts step keeps the
//! kind of a collection whose listing fixes it.
//!
//! Gated like the other `pg_*` tests: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.

mod common;

use bytes::Bytes;
use chrono::Utc;
use common::{sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::excerpts::{self, KindRules, Options};
use lanka_ingest::docs::files::index_text;
use lanka_ingest::docs::harvest::{Driver, load_collection, upsert_record};
use lanka_ingest::docs::record::{IdScheme, Kind};
use lanka_ingest::docs::{rsc, weekly};
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;

const RULES: &str = include_str!("../../../../registry/docs/kinds.yaml");
const ISSUE: &str = include_str!("fixtures/docs/weekly_issue.html");
const ACTS: &str = include_str!("fixtures/docs/acts_p1.txt");
const BILLS: &str = include_str!("fixtures/docs/bills_p1.txt");

async fn scalar(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("scalar")
}

async fn kind_of(pool: &PgPool, id: &str) -> (Option<String>, bool) {
    sqlx::query_as("SELECT kind, body_searchable FROM docs.documents WHERE doc_id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("kind")
}

/// The text of a file, as the harvester stores and indexes it on arrival.
async fn text(pool: &PgPool, store: &FsStore, id: &str, lang: &str, body: &str) {
    store
        .put_cas(Ns::Text, Bytes::from(body.to_owned()))
        .await
        .expect("text blob");
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', text_status = 'text', text_sha256 = $3
          WHERE doc_id = $1 AND lang = $2",
    )
    .bind(id)
    .bind(lang)
    .bind(sha(body.as_bytes()))
    .execute(pool)
    .await
    .expect("file text");
    index_text(pool, id, lang, body).await.expect("index");
}

#[tokio::test(flavor = "multi_thread")]
async fn acts_bills_and_weekly_sections_keep_the_kind_their_listing_fixes() {
    with_database("laws", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let dir = std::env::temp_dir().join(format!("lanka_laws_{}", std::process::id()));
    let store = FsStore::new(&dir);
    let rules = KindRules::from_yaml(RULES).expect("rules");

    // ── the collections the migration creates ──────────────────────────────
    let weekly_col = load_collection(&pool, "lk-gazette-weekly")
        .await
        .expect("weekly collection");
    assert_eq!(weekly_col.cfg.driver, Driver::Weekly);
    assert_eq!(weekly_col.cfg.doc_prefix, "gzw");
    assert!(weekly_col.cfg.issue_page_url.is_some() && weekly_col.cfg.kind_from_listing());
    let acts_col = load_collection(&pool, "lk-acts").await.expect("acts");
    assert_eq!(acts_col.cfg.driver, Driver::Table);
    assert_eq!(
        (acts_col.cfg.id_scheme, acts_col.cfg.number_pad),
        (IdScheme::YearFirst, 2)
    );
    assert_eq!(acts_col.cfg.kind.as_deref(), Some("act"));
    let bills_col = load_collection(&pool, "lk-bills").await.expect("bills");
    assert_eq!(bills_col.cfg.kind.as_deref(), Some("bill"));
    // the extraordinary collection is as it was
    let ext = load_collection(&pool, "lk-gazette-extraordinary")
        .await
        .expect("extraordinary");
    assert_eq!(
        (ext.cfg.driver, ext.cfg.id_scheme, ext.cfg.kind.clone()),
        (Driver::Table, IdScheme::Number, None)
    );
    assert!(!ext.cfg.kind_from_listing());

    // ── acts and bills: the listing creates the rows, with their kind ───────
    let mut conn = pool.acquire().await.expect("conn");
    for (col, listing) in [(&acts_col, ACTS), (&bills_col, BILLS)] {
        let page = rsc::parse_listing(listing)
            .expect("parse")
            .expect("a data frame");
        for raw in &page.records {
            let rec = col.normalise(raw).expect("normalise");
            let up = upsert_record(&mut conn, &col.id, &rec, Utc::now())
                .await
                .expect("upsert");
            assert_eq!(up.sighting.kind, Kind::New);
        }
    }
    assert_eq!(
        kind_of(&pool, "act-2026-28").await,
        (Some("act".to_owned()), true)
    );
    assert_eq!(
        kind_of(&pool, "bill-2026-092").await,
        (Some("bill".to_owned()), true)
    );
    // seen again: unchanged, and its kind is not touched
    let page = rsc::parse_listing(ACTS).expect("parse").expect("frame");
    let again = acts_col.normalise(&page.records[0]).expect("normalise");
    let up = upsert_record(&mut conn, &acts_col.id, &again, Utc::now())
        .await
        .expect("upsert");
    assert_eq!(up.sighting.kind, Kind::Unchanged);
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.files WHERE doc_id = 'act-2026-28'"
        )
        .await,
        3
    );

    // ── the weekly gazette: one document a section, kind from the section ──
    let (_, sections) = weekly::parse_issue(ISSUE).expect("issue");
    let date = chrono::NaiveDate::from_ymd_opt(2026, 11, 27).expect("date");
    for s in &sections {
        let rec = weekly::section_record(&weekly_col.cfg.doc_prefix, date, s).expect("record");
        upsert_record(&mut conn, &weekly_col.id, &rec, Utc::now())
            .await
            .expect("upsert");
    }
    drop(conn);
    for (id, kind, open) in [
        ("gzw-2026-11-27-s1", "weekly_general", true),
        ("gzw-2026-11-27-s2", "weekly_advertising", false),
        ("gzw-2026-11-27-s5", "weekly_legal", false),
        ("gzw-2026-11-27-s7", "weekly_provincial", true),
        ("gzw-2026-11-27-s8", "weekly_local", false),
    ] {
        assert_eq!(
            kind_of(&pool, id).await,
            (Some(kind.to_owned()), open),
            "{id}"
        );
    }
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.documents WHERE collection = 'lk-gazette-weekly' AND number IS NULL"
        )
        .await,
        5
    );

    // the database itself refuses to make a title-only section searchable
    let bad = sqlx::query(
        "UPDATE docs.documents SET body_searchable = true WHERE doc_id = 'gzw-2026-11-27-s5'",
    )
    .execute(&pool)
    .await;
    assert!(bad.is_err(), "a legal section can never be body-searchable");
    let bad = sqlx::query(
        "UPDATE docs.documents SET kind = 'weekly_legal', body_searchable = true WHERE doc_id = 'gzw-2026-11-27-s1'",
    )
    .execute(&pool)
    .await;
    assert!(bad.is_err());

    // ── the text arrives: a title-only section is never indexed ────────────
    let legal = "Testamentary action No. 123. In the matter of the estate of the late Mr. Perera of Galle. Petitioner: Mrs. Silva.";
    let general = "The Land Acquisition Act is mentioned here. Appointment of the Chairman of the Public Utilities Commission.";
    let act_text =
        "An Act to amend the Land Acquisition Act, No. 9 of 1950. Be it enacted by the Parliament.";
    text(&pool, &store, "gzw-2026-11-27-s5", "en", legal).await;
    text(&pool, &store, "gzw-2026-11-27-s1", "en", general).await;
    text(&pool, &store, "act-2026-28", "en", act_text).await;
    text(
        &pool,
        &store,
        "bill-2026-092",
        "en",
        "A Bill to provide for welfare benefits.",
    )
    .await;
    // already at arrival (before `lanka docs excerpts`): only the open ones are in the index
    let indexed: Vec<String> = sqlx::query_scalar("SELECT doc_id FROM docs.search ORDER BY doc_id")
        .fetch_all(&pool)
        .await
        .expect("indexed");
    assert_eq!(
        indexed,
        ["act-2026-28", "bill-2026-092", "gzw-2026-11-27-s1"],
        "the legal section is not in the body index, even before the excerpts step"
    );

    // ── the excerpts step keeps the kinds the listing fixed ────────────────
    let rep = excerpts::run(
        &pool,
        &store,
        &rules,
        "lk-gazette-weekly",
        &Options::default(),
    )
    .await
    .expect("weekly excerpts");
    assert_eq!((rep.failed, rep.promoted), (0, 0), "{rep:?}");
    let rep_acts = excerpts::run(&pool, &store, &rules, "lk-acts", &Options::default())
        .await
        .expect("acts excerpts");
    assert_eq!((rep_acts.failed, rep_acts.promoted), (0, 0), "{rep_acts:?}");
    excerpts::run(&pool, &store, &rules, "lk-bills", &Options::default())
        .await
        .expect("bills excerpts");
    // an Act that is about land acquisition is not a land notice: no safety net for it,
    // and neither for a general notification that names the Act
    assert_eq!(
        kind_of(&pool, "act-2026-28").await,
        (Some("act".to_owned()), true)
    );
    assert_eq!(
        kind_of(&pool, "gzw-2026-11-27-s1").await,
        (Some("weekly_general".to_owned()), true)
    );
    assert_eq!(
        kind_of(&pool, "gzw-2026-11-27-s5").await,
        (Some("weekly_legal".to_owned()), false)
    );
    // open ones have an excerpt, the title-only section never
    let ex = |id: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, Option<String>)>(
                "SELECT search_excerpt, excerpt_sha256 FROM docs.files WHERE doc_id = $1 AND lang = 'en'",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("excerpt")
        }
    };
    let (e, done) = ex("act-2026-28").await;
    assert!(e.is_some_and(|e| e.starts_with("An Act to amend")) && done.is_some());
    assert!(ex("gzw-2026-11-27-s1").await.0.is_some());
    let (e, done) = ex("gzw-2026-11-27-s5").await;
    assert!(
        e.is_none() && done.is_some(),
        "the text of a legal section is not even read for an excerpt"
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.files WHERE search_excerpt ~* 'perera|silva'"
        )
        .await,
        0
    );
    // the index: the title-only section stays out
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gzw-2026-11-27-s5'"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'act-2026-28'"
        )
        .await,
        1
    );
    // places come from titles: none in these
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.documents WHERE collection <> 'lk-gazette-extraordinary' AND place_codes IS NULL"
        )
        .await,
        0
    );

    // `--all` again changes nothing (idempotent), and a row that lost its kind falls closed
    excerpts::run(
        &pool,
        &store,
        &rules,
        "lk-gazette-weekly",
        &Options {
            all: true,
            ..Options::default()
        },
    )
    .await
    .expect("weekly excerpts --all");
    assert_eq!(
        kind_of(&pool, "gzw-2026-11-27-s5").await,
        (Some("weekly_legal".to_owned()), false)
    );
    sqlx::query("UPDATE docs.documents SET kind = NULL, body_searchable = false WHERE doc_id = 'gzw-2026-11-27-s1'")
        .execute(&pool)
        .await
        .expect("lose the kind");
    excerpts::run(
        &pool,
        &store,
        &rules,
        "lk-gazette-weekly",
        &Options::default(),
    )
    .await
    .expect("weekly excerpts");
    assert_eq!(
        kind_of(&pool, "gzw-2026-11-27-s1").await,
        (Some("weekly_other".to_owned()), false),
        "a weekly section without a kind is closed, never guessed open"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

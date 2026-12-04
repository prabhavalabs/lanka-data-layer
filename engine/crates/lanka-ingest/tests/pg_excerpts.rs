//! Search excerpts, gazette kinds and places (13 §1.5) against a real Postgres.
//!
//! Gated like the other `pg_*` tests: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.

mod common;

use bytes::Bytes;
use common::{COLLECTION, sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::excerpts::{self, KindRules, Options};
use lanka_ingest::docs::files::index_text;
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;

const RULES: &str = include_str!("../../../../registry/docs/kinds.yaml");

async fn doc(pool: &PgPool, id: &str, number: &str, title: &str) {
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
         VALUES ($1, $2, $3, '01', '2024-05-01', jsonb_build_object('en', $4::text, 'si', $4::text, 'ta', $4::text), $1, 'h')",
    )
    .bind(id)
    .bind(COLLECTION)
    .bind(number)
    .bind(title)
    .execute(pool)
    .await
    .expect("document");
}

/// A file with its text in the store and its tsvector in the index.
async fn file(pool: &PgPool, store: &FsStore, id: &str, lang: &str, text: &str) {
    let (_, _) = store
        .put_cas(Ns::Text, Bytes::from(text.to_owned()))
        .await
        .expect("text blob");
    sqlx::query(
        "INSERT INTO docs.files (doc_id, lang, upstream_path, status, text_status, text_sha256)
         VALUES ($1, $2, $3, 'ok', 'text', $4)",
    )
    .bind(id)
    .bind(lang)
    .bind(format!("p/{id}-{lang}.pdf"))
    .bind(sha(text.as_bytes()))
    .execute(pool)
    .await
    .expect("file");
    // as the harvester does it, before the kinds are known
    index_text(pool, id, lang, text).await.expect("index");
}

async fn scalar(pool: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(pool)
        .await
        .expect("scalar")
}

#[tokio::test(flavor = "multi_thread")]
async fn kinds_excerpts_and_places_are_derived_and_the_private_text_is_not_indexed() {
    with_database("excerpts", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let dir = std::env::temp_dir().join(format!("lanka_excerpts_{}", std::process::id()));
    let store = FsStore::new(&dir);
    let rules = KindRules::from_yaml(RULES).expect("rules");

    // places: a province, a district and a division
    sqlx::query("INSERT INTO geo.units (code, scheme_id, level, name_en) VALUES ('LK', 'admin', 0, 'Sri Lanka')")
        .execute(&pool)
        .await
        .expect("country");
    for (code, level, name, parent) in [
        ("LK3", 1_i16, "Southern Province", "LK"),
        ("LK32", 2, "Matara District", "LK3"),
        ("LK3205", 3, "Weligama", "LK32"),
    ] {
        sqlx::query(
            "INSERT INTO geo.units (code, scheme_id, level, name_en, name_si, parent_key, anc_keys)
             SELECT $1, 'admin', $2, $3, $3, p.key, p.anc_keys || p.key FROM geo.units p WHERE p.code = $4",
        )
        .bind(code)
        .bind(level)
        .bind(name)
        .bind(parent)
        .execute(&pool)
        .await
        .expect("unit");
    }

    let gazette_head = "I fldgi ( ^I& fPoh\nNo. 1/1 (Published by Authority)\nPART I\n";
    // an open gazette in English, Sinhala (legacy font) and Tamil (Unicode)
    doc(
        &pool,
        "gze-1-01",
        "1",
        "Ministry of Health - Appointment of the Secretary",
    )
    .await;
    file(&pool, &store, "gze-1-01", "en", &format!("{gazette_head}The President appoints the Secretary to the Ministry of Health, effective from 1 May.")).await;
    file(
        &pool,
        &store,
        "gze-1-01",
        "si",
        "Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha w;s úfYI wxl 2062$50",
    )
    .await;
    file(
        &pool,
        &store,
        "gze-1-01",
        "ta",
        "சுகாதார அமைச்சின் செயலாளர் நியமனம் தொடர்பான அறிவித்தல்",
    )
    .await;
    // a land notice with the names of owners in its text
    doc(
        &pool,
        "gze-2-01",
        "2",
        "Land Acquisition - Mirissa, Weligama D/S Division, Matara District",
    )
    .await;
    file(
        &pool,
        &store,
        "gze-2-01",
        "en",
        "Notice under Section 7. Owner: Mr. Perera of Mirissa, 12 perches.",
    )
    .await;
    // a vague title, a land notice by its heading
    doc(&pool, "gze-3-01", "3", "Notice").await;
    file(
        &pool,
        &store,
        "gze-3-01",
        "en",
        "NOTICE under the Land Acquisition Act Section 38 Owner: Mrs. Silva",
    )
    .await;
    // a gazette without text
    doc(
        &pool,
        "gze-4-01",
        "4",
        "Central Bank of Sri Lanka - Balance sheet",
    )
    .await;

    // before the run: nothing is classified, so nothing is body-searchable
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.documents WHERE body_searchable"
        )
        .await,
        0
    );
    assert_eq!(scalar(&pool, "SELECT count(*) FROM docs.search").await, 5);

    let rep = excerpts::run(&pool, &store, &rules, COLLECTION, &Options::default())
        .await
        .expect("run");
    assert_eq!(
        (rep.documents, rep.classified, rep.failed),
        (4, 4, 0),
        "{rep:?}"
    );
    assert_eq!(rep.promoted, 1);

    let kind = |id: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, bool)>(
                "SELECT kind, body_searchable FROM docs.documents WHERE doc_id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("kind")
        }
    };
    assert_eq!(kind("gze-1-01").await, ("appointments".to_owned(), true));
    assert_eq!(
        kind("gze-2-01").await,
        ("land_acquisition".to_owned(), false)
    );
    // the safety net: the title said "Notice", the heading said land acquisition
    assert_eq!(
        kind("gze-3-01").await,
        ("land_acquisition".to_owned(), false)
    );
    assert_eq!(kind("gze-4-01").await, ("other".to_owned(), true));

    // excerpts: cleaned, without the gazette heading; none for the private kinds,
    // a Sinhala file in a legacy font is converted, and so is Unicode Tamil
    let ex = |id: &'static str, lang: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (Option<String>, Option<String>)>(
                "SELECT search_excerpt, excerpt_sha256 FROM docs.files WHERE doc_id = $1 AND lang = $2",
            )
            .bind(id)
            .bind(lang)
            .fetch_one(&pool)
            .await
            .expect("excerpt")
        }
    };
    let (e, done) = ex("gze-1-01", "en").await;
    assert_eq!(
        e.as_deref(),
        Some(
            "PART I The President appoints the Secretary to the Ministry of Health, effective from 1 May."
        )
    );
    assert!(done.is_some());
    let (e, done) = ex("gze-1-01", "si").await;
    assert!(
        e.as_deref()
            .is_some_and(|e| e.starts_with("ශ්\u{200d}රී ලංකා ප්\u{200d}රජාතාන්ත්\u{200d}රික"))
            && done.is_some(),
        "legacy font text is converted to Unicode for the excerpt: {e:?}"
    );
    // … and the body index holds the converted words, not the glyph codes
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-1-01' AND lang = 'si'
                AND tsv @@ plainto_tsquery('simple', 'ජනරජයේ')"
        )
        .await,
        1
    );
    assert_eq!(rep.files_converted, 1);
    assert_eq!(rep.index_rewritten, 1);
    assert!(ex("gze-1-01", "ta").await.0.is_some());
    for id in ["gze-2-01", "gze-3-01"] {
        let (e, done) = ex(id, "en").await;
        assert!(
            e.is_none() && done.is_some(),
            "{id}: private text is never kept"
        );
    }
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.files WHERE search_excerpt ~* 'perera|silva'"
        )
        .await,
        0
    );

    // the full-text rows of the private kinds are gone; the others stay
    assert_eq!(rep.search_rows_purged, 2);
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id IN ('gze-2-01', 'gze-3-01')"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-1-01'"
        )
        .await,
        3
    );
    // … and re-extraction cannot bring them back
    index_text(&pool, "gze-2-01", "en", "Owner: Mr. Perera")
        .await
        .expect("index");
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-2-01'"
        )
        .await,
        0
    );
    // the database refuses a private kind that is body-searchable
    let refused =
        sqlx::query("UPDATE docs.documents SET body_searchable = true WHERE doc_id = 'gze-2-01'")
            .execute(&pool)
            .await;
    assert!(refused.is_err());

    // places, with ancestors
    let (places, codes): (serde_json::Value, Vec<String>) =
        sqlx::query_as("SELECT places, place_codes FROM docs.documents WHERE doc_id = 'gze-2-01'")
            .fetch_one(&pool)
            .await
            .expect("places");
    assert_eq!(codes, ["LK3", "LK32", "LK3205"]);
    assert_eq!(places[0]["pcode"], "LK32");
    assert_eq!(places[1]["level"], "adm3");
    let codes: Vec<String> =
        sqlx::query_scalar("SELECT place_codes FROM docs.documents WHERE doc_id = 'gze-4-01'")
            .fetch_one(&pool)
            .await
            .expect("codes");
    assert!(
        codes.is_empty(),
        "a title that names no place: derived, empty"
    );

    // idempotent: nothing left to do
    let again = excerpts::run(&pool, &store, &rules, COLLECTION, &Options::default())
        .await
        .expect("again");
    assert_eq!(
        (again.documents, again.classified, again.failed),
        (0, 0, 0),
        "{again:?}"
    );

    // a changed text is noticed; --all recomputes everything and agrees
    sqlx::query("UPDATE docs.files SET text_sha256 = $1 WHERE doc_id = 'gze-1-01' AND lang = 'en'")
        .bind(sha(b"changed text of the notice"))
        .execute(&pool)
        .await
        .expect("change");
    store
        .put_cas(Ns::Text, Bytes::from_static(b"changed text of the notice"))
        .await
        .expect("blob");
    let third = excerpts::run(&pool, &store, &rules, COLLECTION, &Options::default())
        .await
        .expect("third");
    assert_eq!(third.documents, 1);
    assert_eq!(
        ex("gze-1-01", "en").await.0.as_deref(),
        Some("changed text of the notice")
    );
    let all = excerpts::run(
        &pool,
        &store,
        &rules,
        COLLECTION,
        &Options {
            all: true,
            ..Options::default()
        },
    )
    .await
    .expect("all");
    assert_eq!((all.documents, all.classified, all.failed), (4, 4, 0));
    assert_eq!(all.kinds["land_acquisition"].documents, 2);
    assert_eq!(all.kinds["land_acquisition"].body_searchable, 0);
    assert_eq!(all.kinds["appointments"].body_searchable, 1);

    // a failing read leaves the gazette alone (never half-classified)
    doc(&pool, "gze-5-01", "5", "Ministry of Finance - Order").await;
    sqlx::query("INSERT INTO docs.files (doc_id, lang, upstream_path, status, text_status, text_sha256) VALUES ('gze-5-01', 'en', 'p/x.pdf', 'ok', 'text', $1)")
        .bind("ab".repeat(32))
        .execute(&pool)
        .await
        .expect("file");
    let bad = excerpts::run(&pool, &store, &rules, COLLECTION, &Options::default()).await;
    assert!(
        bad.is_err(),
        "a run in which every gazette failed is an error"
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.documents WHERE doc_id = 'gze-5-01' AND kind IS NULL"
        )
        .await,
        1
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn legacy_text_of_private_kinds_and_unverifiable_gazettes_is_not_made_searchable() {
    with_database("excerpts_legacy", run_legacy).await;
}

async fn run_legacy(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let dir = std::env::temp_dir().join(format!("lanka_excerpts_legacy_{}", std::process::id()));
    let store = FsStore::new(&dir);
    let rules = KindRules::from_yaml(RULES).expect("rules");
    let fm = "Y%S ,xld m%cd;dka;%sl iudcjd§ ckrcfha .eiÜ m;%h wxl 2062$50";

    // a private kind: its Sinhala text is in the legacy font and must never reach the index
    doc(
        &pool,
        "gze-1-01",
        "1",
        "Land Acquisition - Mirissa, Matara District",
    )
    .await;
    file(&pool, &store, "gze-1-01", "si", fm).await;
    // a vague title and no English text: nothing can confirm it is not a land notice
    doc(&pool, "gze-2-01", "2", "Notice").await;
    file(&pool, &store, "gze-2-01", "si", fm).await;
    // the same vague title with an English text that clears it
    doc(&pool, "gze-3-01", "3", "Notice").await;
    file(
        &pool,
        &store,
        "gze-3-01",
        "en",
        "NOTICE of the annual sports meet of the Ministry of Education",
    )
    .await;
    file(&pool, &store, "gze-3-01", "si", fm).await;

    let rep = excerpts::run(
        &pool,
        &store,
        &rules,
        COLLECTION,
        &Options {
            all: true,
            ..Options::default()
        },
    )
    .await
    .expect("run");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(rep.withheld_unverified, 1, "{rep:?}");
    assert_eq!(rep.files_converted, 1, "{rep:?}");

    let excerpt = |id: &'static str, lang: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "SELECT search_excerpt FROM docs.files WHERE doc_id = $1 AND lang = $2",
            )
            .bind(id)
            .bind(lang)
            .fetch_one(&pool)
            .await
            .expect("excerpt")
        }
    };
    assert_eq!(excerpt("gze-1-01", "si").await, None);
    assert_eq!(excerpt("gze-2-01", "si").await, None);
    assert!(excerpt("gze-3-01", "si").await.is_some());
    // the private kind has no index row at all; the unverified gazette keeps its old row untouched
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-1-01'"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-2-01' AND tsv @@ plainto_tsquery('simple', 'ජනරජයේ')"
        )
        .await,
        0
    );
    assert_eq!(
        scalar(
            &pool,
            "SELECT count(*) FROM docs.search WHERE doc_id = 'gze-3-01' AND lang = 'si' AND tsv @@ plainto_tsquery('simple', 'ජනරජයේ')"
        )
        .await,
        1
    );
}

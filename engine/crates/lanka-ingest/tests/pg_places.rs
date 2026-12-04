//! Government linked to places (13 §2.5) against a real Postgres: the
//! Governor and Chief Secretary gazettes to rows and tenures, and the body a
//! gazette's title opens with.
//!
//! Gated like the other `pg_*` tests: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.

mod common;

use bytes::Bytes;
use common::{COLLECTION, sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::civic::place_run::{self, ExtractOptions};
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;

async fn gazette(
    pool: &PgPool,
    store: &FsStore,
    id: &str,
    date: &str,
    title: &str,
    text: Option<&str>,
) {
    let (number, sub) = id
        .trim_start_matches("gze-")
        .split_once('-')
        .expect("gze-NNNN-NN");
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
         VALUES ($1, $2, $3, $4, $5::date, jsonb_build_object('en', $6::text), $1, 'h')",
    )
    .bind(id)
    .bind(COLLECTION)
    .bind(number)
    .bind(sub)
    .bind(date)
    .bind(title)
    .execute(pool)
    .await
    .expect("document");
    if let Some(text) = text {
        store
            .put_cas(Ns::Text, Bytes::from(text.to_owned()))
            .await
            .expect("text blob");
        sqlx::query(
            "INSERT INTO docs.files (doc_id, lang, upstream_path, status, text_status, text_sha256)
             VALUES ($1, 'en', $2, 'ok', 'text', $3)",
        )
        .bind(id)
        .bind(format!("p/{id}.pdf"))
        .bind(sha(text.as_bytes()))
        .execute(pool)
        .await
        .expect("file");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn governors_chief_secretaries_and_issuers_are_derived() {
    with_database("places", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let dir = std::env::temp_dir().join(format!("lanka_places_{}", std::process::id()));
    let store = FsStore::new(&dir);

    sqlx::query("INSERT INTO geo.units (code, scheme_id, level, name_en) VALUES ('LK', 'admin', 0, 'Sri Lanka')")
        .execute(&pool)
        .await
        .expect("country");
    for (code, name) in [
        ("LK3", "Southern Province"),
        ("LK6", "North Western Province"),
    ] {
        sqlx::query(
            "INSERT INTO geo.units (code, scheme_id, level, name_en, parent_key, anc_keys)
             SELECT $1, 'admin', 1, $2, p.key, p.anc_keys || p.key FROM geo.units p WHERE p.code = 'LK'",
        )
        .bind(code)
        .bind(name)
        .execute(&pool)
        .await
        .expect("unit");
    }
    // a person of the registry who later becomes a Governor
    sqlx::query(
        "INSERT INTO civic.persons (person_key, name, short_name) VALUES ('lakshman-yapa-abeywardena', 'Lakshman Yapa Abeywardena', 'L. Abeywardena')",
    )
    .execute(&pool)
    .await
    .expect("person");

    let by = "\nBy Order of the Honourable President,\nSecretary to the President.";
    gazette(
        &pool,
        &store,
        "gze-2258-40",
        "2021-12-16",
        "Presidential Secretariat - Appoint Admiral of the Fleet W. K. J. Karannagoda (Rtd.) as Governor of the North Western Province",
        Some(&format!("IT is hereby notified that the President has been pleased, under Article 154B of the Constitution, to appoint Admiral of the Fleet Wasantha Kumar Jayadewa Karannagoda (Rtd.) as Governor of the North Western Province with effect from December 09, 2021.{by}")),
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2332-26",
        "2023-05-18",
        "Presidential Secretariat - Removed the North Western Province Governor from office",
        Some(&format!("It is hereby notified that, the Hon. President has, under the Article 154B (2) of the Constitution, removed the below mentioned Governors from their offices with effect from May 15, 2023.\n01. Admiral of the Fleet Wasantha Kumar Jayadewa Karannagoda\nHon. Governor of the North Western Province{by}")),
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2332-27",
        "2023-05-18",
        "Presidential Secretariat - Appointed Hon. Provincial Governors with effect from 17.05.2023",
        Some(&format!("It is hereby notified that, the Hon. President, in terms of Article 154B of the Constitution, has appointed following persons as Hon. Provincial Governors with effect from May 17, 2023.\n01. Mr. Lakshman Yapa Abeywardana\nHon. Governor of the North Western Province{by}")),
    )
    .await;
    // a resignation with no appointment before it, and a Chief Secretary
    gazette(
        &pool,
        &store,
        "gze-2382-20",
        "2024-05-02",
        "Presidential Secretariat - Hon. Governors have resigned from their office",
        Some(&format!("It is hereby notified that in terms of Article 154B. (3) of the Constitution, following Hon. Governors have resigned from their office with effect from May 02, 2024.\n01. Dr. William Wijesinghe Gamage\nHon. Governor of the Southern Province{by}")),
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2470-23",
        "2025-12-22",
        "Presidential Secretariat - Appointed Mr. Chandima C. Muhandiramge as the Chief Secretary of the Southern Province",
        Some(&format!("IT is hereby notified that the Honourable President, in terms of Section 31 of the Provincial Councils Act, No. 42 of 1987, has appointed Mr. Chandima C. Muhandiramge, as the Chief Secretary of the Southern Province, with effect from December 19, 2025.{by}")),
    )
    .await;
    // a candidate with no text, and a table that does not pair
    gazette(
        &pool,
        &store,
        "gze-1649-06",
        "2010-04-16",
        "Presidential Secretariat - Appointment of a Chief Secretary of North - Western Province",
        None,
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2110-12",
        "2019-02-12",
        "Presidential Secretariat - Resignation of a Provincial Governors form their Offices",
        Some(&format!("IT is hereby notified that the under mentioned Hon. Provincial Governors have resigned their offices under Article 154B(3).\nSerial No. Name Province Resigned date\n01 Hon. Reginald Cooray Esquire\nHon. Marappullige Jayasinghe Esquire\nSouthern 29.12.2018\nNorth Western\n31.12.2018 31.12.2018{by}")),
    )
    .await;
    // gazettes that are not about a place office, for the issuers
    gazette(
        &pool,
        &store,
        "gze-2500-01",
        "2026-07-01",
        "Land Acquisition - Mirissa, Weligama D/S Division, Matara District",
        None,
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2500-02",
        "2026-07-02",
        "Land Title Settlement Dept. - Notice under section 12",
        None,
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2500-03",
        "2026-07-03",
        "Ministry of Lands - Vesting Order",
        None,
    )
    .await;
    gazette(
        &pool,
        &store,
        "gze-2500-04",
        "2026-07-04",
        "Department of Forest Conservation - Declaration of a forest",
        None,
    )
    .await;
    sqlx::query("INSERT INTO civic.entities (entity_key, name, kind) VALUES ('department-of-forest-conservation', 'Department of Forest Conservation', 'department')")
        .execute(&pool)
        .await
        .expect("entity");

    // extract
    let r = place_run::extract(&pool, &store, &ExtractOptions::default())
        .await
        .expect("extract");
    assert_eq!(r.unread, ["gze-1649-06"]);
    assert_eq!((r.documents, r.with_notices), (7, 6));
    assert_eq!(r.unpaired.len(), 1, "{:?}", r.unpaired);
    assert_eq!((r.rows, r.validated, r.needs_review), (6, 5, 1));
    assert_eq!(r.persons_linked, 1);
    let (pcode, person, status): (Option<String>, Option<String>, String) = sqlx::query_as(
        "SELECT pcode, person_key, status FROM civic.place_office_rows WHERE doc_id = 'gze-2332-27'",
    )
    .fetch_one(&pool)
    .await
    .expect("row");
    assert_eq!(pcode.as_deref(), Some("LK6"));
    assert_eq!(person.as_deref(), Some("lakshman-yapa-abeywardena"));
    assert_eq!(status, "validated");
    // idempotent
    let again = place_run::extract(&pool, &store, &ExtractOptions::default())
        .await
        .expect("extract again");
    assert_eq!(again.rows, r.rows);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM civic.place_office_rows")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(n, 6);

    // build
    let b = place_run::build(&pool).await.expect("build");
    assert_eq!(
        (b.offices, b.tenures, b.in_office, b.start_unknown),
        (3, 4, 2, 1)
    );
    assert_eq!(b.rows_waiting, 1);
    type T = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let terms: Vec<T> = sqlx::query_as(
        "SELECT office_kind, pcode, name, valid_from::text, valid_to::text, ended_by, end_evidence_doc
           FROM civic.place_tenures ORDER BY office_kind DESC, pcode, seq",
    )
    .fetch_all(&pool)
    .await
    .expect("tenures");
    let s = |x: &str| Some(x.to_owned());
    assert_eq!(
        terms,
        vec![
            (
                "governor".to_owned(),
                "LK3".to_owned(),
                s("William Wijesinghe Gamage"),
                None,
                s("2024-05-02"),
                s("resigned"),
                s("gze-2382-20")
            ),
            (
                "governor".to_owned(),
                "LK6".to_owned(),
                s("Admiral of the Fleet Wasantha Kumar Jayadewa Karannagoda"),
                s("2021-12-09"),
                s("2023-05-15"),
                s("removed"),
                s("gze-2332-26")
            ),
            (
                "governor".to_owned(),
                "LK6".to_owned(),
                s("Lakshman Yapa Abeywardana"),
                s("2023-05-17"),
                None,
                None,
                None
            ),
            (
                "chief_secretary".to_owned(),
                "LK3".to_owned(),
                s("Chandima C. Muhandiramge"),
                s("2025-12-19"),
                None,
                None,
                None
            ),
        ]
    );
    place_run::build(&pool).await.expect("build again");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM civic.place_tenures")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(n, 4);

    // issuers
    let i = place_run::issuers(&pool, false).await.expect("issuers");
    assert_eq!(i.derived, 11);
    assert_eq!(
        i.with_issuer, 10,
        "the land acquisition title names no body"
    );
    assert_eq!(i.entities_resolved, 1);
    // no ministry structure is loaded: the ministry is kept by name only
    assert_eq!((i.ministries, i.ministries_resolved), (1, 0));
    type I = (Option<String>, Option<String>, Option<String>);
    type Got = (String, Option<String>, Option<String>, Option<String>);
    let got: Vec<Got> = sqlx::query_as(
        "SELECT doc_id, issuer_key, body_kind, entity_key FROM civic.gazette_issuers
          WHERE doc_id LIKE 'gze-2500-%' ORDER BY doc_id",
    )
    .fetch_all(&pool)
    .await
    .expect("issuers");
    let want: [(&str, I); 4] = [
        ("gze-2500-01", (None, None, None)),
        (
            "gze-2500-02",
            (s("land-title-settlement-department"), s("department"), None),
        ),
        ("gze-2500-03", (s("ministry-of-lands"), s("ministry"), None)),
        (
            "gze-2500-04",
            (
                s("department-of-forest-conservation"),
                s("department"),
                s("department-of-forest-conservation"),
            ),
        ),
    ];
    for ((id, k, kind, e), (wid, (wk, wkind, we))) in got.iter().zip(want.iter()) {
        assert_eq!((id.as_str(), k, kind, e), (*wid, wk, wkind, we));
    }
    // a second run derives nothing; a changed title is derived again
    assert_eq!(
        place_run::issuers(&pool, false)
            .await
            .expect("issuers")
            .derived,
        0
    );
    sqlx::query("UPDATE docs.documents SET title = jsonb_build_object('en', 'Survey Department - Notice') WHERE doc_id = 'gze-2500-03'")
        .execute(&pool)
        .await
        .expect("retitle");
    assert_eq!(
        place_run::issuers(&pool, false)
            .await
            .expect("issuers")
            .derived,
        1
    );
    assert_eq!(
        place_run::issuers(&pool, true)
            .await
            .expect("issuers")
            .derived,
        11
    );

    let _ = std::fs::remove_dir_all(&dir);
}

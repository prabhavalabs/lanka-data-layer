//! Who held each ministry (13 §2.4) against a real Postgres, on a throwaway
//! database: tenures built from appointment rows, one holder per Cabinet
//! office, the next full list, a new government, the 2018 crisis, and the six
//! holder states the structure endpoint serves.
//!
//! Gated like `pg_civic.rs`: runs only when `LANKA_TEST_DATABASE_URL` points at
//! a server where the user may CREATE DATABASE.

use chrono::NaiveDate;
use lanka_core::civic_ministers::{self, HeadingRef, HolderState};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::civic::appoint_build;
use sqlx::{Connection, Executor, PgConnection, PgPool};

async fn with_database<F, Fut>(tag: &str, f: F)
where
    F: FnOnce(String) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let db = format!("lanka_it_{tag}_{}", std::process::id());
    let mut admin = PgConnection::connect(&admin_url)
        .await
        .expect("connect admin");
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
    let result = tokio::spawn(f(format!("{base}/{db}"))).await;
    admin
        .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(drop)))
        .await
        .expect("drop test database");
    if let Err(e) = result {
        std::panic::resume_unwind(e.into_panic());
    }
}

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("date")
}

async fn document(pool: &PgPool, doc_id: &str, issued: NaiveDate) {
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title, upstream_id, meta_hash)
         VALUES ($1, 'lk-gazette-extraordinary', '1', '01', $2, $3, $1, 'h')",
    )
    .bind(doc_id)
    .bind(issued)
    .bind(serde_json::json!({"en": format!("Presidential Secretariat - {doc_id}")}))
    .execute(pool)
    .await
    .expect("document");
}

#[allow(clippy::too_many_arguments)]
async fn row(
    pool: &PgPool,
    doc: &str,
    seq: i32,
    act: &str,
    rank: &str,
    person: Option<&str>,
    title: &str,
    office: Option<&str>,
    at: NaiveDate,
) {
    sqlx::query(
        "INSERT INTO civic.appointment_rows
           (doc_id, notice, seq, act, rank, name_printed, title_printed, effective_date, effective_printed,
            page, quote, layout, person_key, person_match, office_key, office_match, checks, status)
         VALUES ($1, 1, $2, $3, $4, $5, $6, $7, true, 1, $8, 'rows', $9, 'exact', $10, 'exact', '[]', 'validated')",
    )
    .bind(doc)
    .bind(seq)
    .bind(act)
    .bind(rank)
    .bind(person)
    .bind(title)
    .bind(at)
    .bind(format!("{} - {title}", person.unwrap_or("-")))
    .bind(person)
    .bind(office)
    .execute(pool)
    .await
    .expect("appointment row");
}

#[tokio::test(flavor = "multi_thread")]
async fn tenures_are_built_one_holder_at_a_time() {
    with_database("appoint", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    // two structures: 2015 has alpha and beta, 2016 only alpha
    for (id, date) in [
        ("gze-s1", d(2015, 1, 1)),
        ("gze-s2", d(2016, 1, 1)),
        ("gze-a1", d(2015, 2, 1)),
        ("gze-a2", d(2015, 6, 1)),
        ("gze-a3", d(2015, 9, 1)),
        ("gze-a4", d(2015, 2, 1)),
        ("gze-a5", d(2015, 2, 1)),
        ("gze-pm", d(2015, 8, 1)),
        ("gze-c1", d(2018, 10, 1)),
        ("gze-c2", d(2018, 10, 26)),
        ("gze-c3", d(2018, 10, 29)),
        ("gze-r1", d(2017, 5, 1)),
    ] {
        document(&pool, id, date).await;
    }
    sqlx::query(
        "INSERT INTO civic.instruments (doc_id, kind, effective_from, parser, status) VALUES
           ('gze-s1', 'baseline', '2015-01-01', 't', 'validated'),
           ('gze-s2', 'baseline', '2016-01-01', 't', 'validated')",
    )
    .execute(&pool)
    .await
    .expect("instruments");
    sqlx::query(
        "INSERT INTO civic.portfolios (doc_id, seq, title, portfolio_key, first_page) VALUES
           ('gze-s1', 1, 'Minister of Alpha', 'alpha', 1), ('gze-s1', 2, 'Minister of Beta', 'beta', 2),
           ('gze-s1', 3, 'Minister of Gamma', 'gamma', 3),
           ('gze-s2', 1, 'Minister of Alpha', 'alpha', 1), ('gze-s2', 2, 'Minister of Gamma', 'gamma', 2)",
    )
    .execute(&pool)
    .await
    .expect("portfolios");
    for k in ["a", "b", "c", "d", "e", "f", "pres", "pm1", "pm2", "x"] {
        sqlx::query("INSERT INTO civic.persons (person_key, name, short_name) VALUES ($1, $2, $2)")
            .bind(k)
            .bind(format!("Person {}", k.to_uppercase()))
            .execute(&pool)
            .await
            .expect("person");
    }
    sqlx::query(
        "INSERT INTO civic.offices (office_key, kind, title, rank) VALUES
           ('president', 'head_of_state', 'President', 1), ('prime-minister', 'head_of_government', 'Prime Minister', 2)",
    )
    .execute(&pool)
    .await
    .expect("offices");
    // the President all along; a new Prime Minister on 2015-08-01
    sqlx::query(
        "INSERT INTO civic.tenures (office_key, person_key, valid_from, valid_to, basis, evidence_doc, evidence_page, evidence_quote, source, status) VALUES
           ('president', 'pres', '2014-01-01', NULL, 'elected', NULL, NULL, NULL, 'seed', 'needs_review'),
           ('prime-minister', 'pm1', '2014-01-01', '2015-08-01', 'appointed', NULL, NULL, NULL, 'seed', 'needs_review'),
           ('prime-minister', 'pm2', '2015-08-01', NULL, 'appointed', 'gze-pm', 1, 'appointed Prime Minister', 'gazette', 'validated')",
    )
    .execute(&pool)
    .await
    .expect("head tenures");

    // alpha: a, then b replaces a, then b resigns
    row(
        &pool,
        "gze-a1",
        1,
        "appoint",
        "cabinet_minister",
        Some("a"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2015, 2, 1),
    )
    .await;
    row(
        &pool,
        "gze-a2",
        1,
        "appoint",
        "cabinet_minister",
        Some("b"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2015, 6, 1),
    )
    .await;
    row(
        &pool,
        "gze-a3",
        1,
        "resign",
        "cabinet_minister",
        Some("b"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2015, 9, 1),
    )
    .await;
    // beta: c, and the 2016 list does not have beta
    row(
        &pool,
        "gze-a4",
        1,
        "appoint",
        "cabinet_minister",
        Some("c"),
        "Minister of Beta",
        Some("minister:beta"),
        d(2015, 2, 1),
    )
    .await;
    // a state minister: ends with the government (a new Prime Minister on 2015-08-01)
    row(
        &pool,
        "gze-a5",
        1,
        "appoint",
        "state_minister",
        Some("d"),
        "State Minister of Alpha",
        Some("state-minister:alpha"),
        d(2015, 2, 1),
    )
    .await;
    // a resignation of someone who held nothing on record
    row(
        &pool,
        "gze-r1",
        1,
        "resign",
        "cabinet_minister",
        Some("x"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2017, 5, 1),
    )
    .await;
    // the President holds gamma
    row(
        &pool,
        "gze-a1",
        2,
        "charge",
        "cabinet_minister",
        Some("pres"),
        "Minister of Gamma",
        Some("minister:gamma"),
        d(2015, 2, 1),
    )
    .await;
    // 2018: e is minister of alpha, the Cabinet is dissolved, f is appointed in the crisis
    row(
        &pool,
        "gze-c1",
        1,
        "appoint",
        "cabinet_minister",
        Some("e"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2018, 10, 1),
    )
    .await;
    row(
        &pool,
        "gze-c2",
        1,
        "dissolve",
        "cabinet_minister",
        None,
        "Cabinet of Ministers",
        None,
        d(2018, 10, 26),
    )
    .await;
    row(
        &pool,
        "gze-c3",
        1,
        "appoint",
        "cabinet_minister",
        Some("f"),
        "Minister of Alpha",
        Some("minister:alpha"),
        d(2018, 10, 29),
    )
    .await;

    let registry = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
    let r = appoint_build::build(&pool, &registry).await.expect("build");
    assert_eq!(r.overlaps, 0, "{:?}", r.overlap_list);
    assert_eq!(
        r.orphan_ends.len(),
        1,
        "the resignation of x names no tenure: {:?}",
        r.orphan_ends
    );

    type T = (
        String,
        String,
        NaiveDate,
        Option<NaiveDate>,
        Option<String>,
        bool,
        String,
    );
    let tenures = |office: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, T>(
                "SELECT office_key, person_key, valid_from, valid_to, ended_by, contested, status
                 FROM civic.tenures WHERE office_key = $1 ORDER BY valid_from",
            )
            .bind(office)
            .fetch_all(&pool)
            .await
            .expect("tenures")
        }
    };
    // one holder at a time: a replaced by b, b resigned, e ended by the dissolution, f in the crisis
    let alpha = tenures("minister:alpha").await;
    assert_eq!(alpha.len(), 4, "{alpha:?}");
    assert_eq!(
        (alpha[0].1.as_str(), alpha[0].3, alpha[0].4.as_deref()),
        ("a", Some(d(2015, 6, 1)), Some("replaced"))
    );
    assert_eq!(
        (alpha[1].1.as_str(), alpha[1].3, alpha[1].4.as_deref()),
        ("b", Some(d(2015, 9, 1)), Some("resigned"))
    );
    assert_eq!(
        (alpha[2].1.as_str(), alpha[2].3, alpha[2].4.as_deref()),
        ("e", Some(d(2018, 10, 26)), Some("dissolved"))
    );
    assert!(alpha[2].5, "the Cabinet the crisis dissolved is contested");
    assert_eq!(alpha[3].1, "f");
    assert!(alpha[3].5, "an appointment of the crisis is contested");
    assert_eq!(alpha[3].3, None);
    assert!(!alpha[0].5 && !alpha[1].5);
    // the end of b's tenure carries the gazette that ended it
    let end: (Option<String>,) = sqlx::query_as(
        "SELECT end_evidence_doc FROM civic.tenures WHERE office_key = 'minister:alpha' AND person_key = 'b'",
    )
    .fetch_one(&pool)
    .await
    .expect("end evidence");
    assert_eq!(end.0.as_deref(), Some("gze-a3"));
    // beta: not in the next full list, so c ends there
    let beta = tenures("minister:beta").await;
    assert_eq!(beta.len(), 1);
    assert_eq!(
        (beta[0].3, beta[0].4.as_deref()),
        (Some(d(2016, 1, 1)), Some("restructured"))
    );
    // the state minister ended with the government
    let st = tenures("state-minister:alpha").await;
    assert_eq!(
        (st[0].3, st[0].4.as_deref()),
        (Some(d(2015, 8, 1)), Some("dissolved"))
    );
    // gamma is the President's until the structure drops... it is kept in the 2016 list, so it stays
    let gamma = tenures("minister:gamma").await;
    assert_eq!(gamma.len(), 1);
    assert_eq!(gamma[0].1, "pres");
    // every tenure carries a gazette
    let bare: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM civic.tenures WHERE source = 'gazette' AND office_key LIKE '%minister:%' AND evidence_doc IS NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(bare, 0);

    // the holder states of the structure endpoint
    let heads = vec![
        HeadingRef {
            portfolio_key: "alpha".into(),
            title: "Minister of Alpha".into(),
        },
        HeadingRef {
            portfolio_key: "beta".into(),
            title: "Minister of Beta".into(),
        },
        HeadingRef {
            portfolio_key: "gamma".into(),
            title: "Minister of Gamma".into(),
        },
    ];
    let (by, _, cov) = civic_ministers::holders(&pool, d(2015, 7, 1), &heads)
        .await
        .expect("holders");
    assert_eq!(by["alpha"].holder_state, HolderState::Known);
    assert_eq!(by["alpha"].holder.as_ref().expect("holder").person_key, "b");
    assert_eq!(
        by["alpha"]
            .holder
            .as_ref()
            .expect("holder")
            .evidence
            .as_ref()
            .expect("evidence")
            .doc_id,
        "gze-a2"
    );
    assert_eq!(by["gamma"].holder_state, HolderState::HeldByPresident);
    assert_eq!((cov.ministries, cov.with_holder), (3, 3));
    assert_eq!(
        by["alpha"].state_ministers.len(),
        1,
        "the state minister of alpha is matched to its ministry"
    );
    // after the resignation, before anybody else: vacant, with the last holder
    let (by, _, _) = civic_ministers::holders(&pool, d(2015, 10, 1), &heads)
        .await
        .expect("holders");
    assert_eq!(by["alpha"].holder_state, HolderState::Vacant);
    assert_eq!(
        by["alpha"].last_holder.as_ref().expect("last").person_key,
        "b"
    );
    assert!(by["alpha"].holder.is_none());
    // nobody ever named: none found; before the first appointment: not covered
    let (by, _, _) = civic_ministers::holders(&pool, d(2019, 1, 1), &heads)
        .await
        .expect("holders");
    assert_eq!(by["beta"].holder_state, HolderState::NoneFound);
    let (by, _, cov) = civic_ministers::holders(&pool, d(2015, 1, 15), &heads)
        .await
        .expect("holders");
    assert_eq!(by["alpha"].holder_state, HolderState::NotCovered);
    assert_eq!(cov.with_holder, 0);
    // the counts are a step series
    let counts = civic_ministers::counts(&pool, None, None)
        .await
        .expect("counts");
    assert!(counts.windows(2).all(|w| w[0].date < w[1].date));
    assert_eq!(counts[0].cabinet, 3);
    // a family of one ministry: alpha has its tenures, in order, and the gap after b
    let fams = civic_ministers::families(&pool).await.expect("families");
    assert!(fams.iter().any(|f| f.family_key == "alpha"));
    let t = civic_ministers::family_tenures(&pool, "alpha")
        .await
        .expect("family");
    assert!(t.tenures.iter().any(|h| h.person_key == "f" && h.contested));
    assert!(
        t.gaps.iter().any(|g| g.from == d(2015, 9, 1) && g.days > 0),
        "{:?}",
        t.gaps
    );
    assert!(t.periods.iter().any(|p| p.portfolio_key == "alpha"));
}

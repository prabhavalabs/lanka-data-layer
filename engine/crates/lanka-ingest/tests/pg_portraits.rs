//! `lanka civic portraits fetch` against a database that lacks some of the
//! pinned persons (a restore from a snapshot older than `portraits.yaml`).
//! Gated like the other `pg_*` tests on `LANKA_TEST_DATABASE_URL`. No pin
//! here reaches the network: a missing person is decided before any download.

mod common;

use std::collections::BTreeSet;

use common::with_database;
use lanka_core::db::{self, PoolRole};
use lanka_ingest::civic::persons::{OfficialPortraits, PortraitDef, Registry};
use lanka_ingest::civic::portraits;
use lanka_store::FsStore;

fn pin(key: &str, file: Option<&str>, member: Option<u32>, skip: Option<&str>) -> PortraitDef {
    PortraitDef {
        person_key: key.to_owned(),
        commons_file: file.map(str::to_owned),
        parliament_member_id: member,
        crop: None,
        skip: skip.map(str::to_owned),
        note: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pins_of_missing_persons_are_no_person_without_a_download() {
    with_database("portraits", run).await;
}

async fn run(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    sqlx::query("INSERT INTO civic.persons (person_key, name, short_name) VALUES ('held', 'Held Person', 'H. Person')")
        .execute(&pool)
        .await
        .expect("person");
    let root = std::env::temp_dir().join(format!("lanka-it-portraits-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = FsStore::new(&root);
    let reg = Registry {
        persons: Vec::new(),
        terms: Vec::new(),
        portraits: vec![
            // held, but nothing to fetch: skipped before the person matters
            pin("held", None, None, Some("no free photo")),
            // not held: a Commons file and an official photo
            pin("gone-commons", Some("Nobody.jpg"), None, None),
            pin("gone-official", None, Some(4242), None),
        ],
        official_portraits: OfficialPortraits::Shown,
        approved_keys: BTreeSet::new(),
    };
    let out = portraits::fetch(&pool, &store, &reg, None, false)
        .await
        .expect("fetch");
    let got: Vec<(&str, &str)> = out
        .iter()
        .map(|o| (o.person_key.as_str(), o.result.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("held", "skipped"),
            ("gone-commons", portraits::NO_PERSON),
            ("gone-official", portraits::NO_PERSON),
        ]
    );
    assert!(
        out[1].detail.contains("no person gone-commons"),
        "{}",
        out[1].detail
    );
    assert!(
        out[2].detail.starts_with("parliament.lk member 4242"),
        "{}",
        out[2].detail
    );
    // nothing was written for them
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM civic.person_media")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(n, 0);
    // a withdrawn official pin stays `withdrawn`, held or not
    let reg = Registry {
        official_portraits: OfficialPortraits::Withdrawn,
        portraits: vec![pin("gone-official", None, Some(4242), None)],
        ..reg
    };
    let out = portraits::fetch(&pool, &store, &reg, None, false)
        .await
        .expect("fetch withdrawn");
    assert_eq!(out[0].result, "withdrawn");
    let _ = std::fs::remove_dir_all(&root);
}

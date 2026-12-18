//! Restricted PDFs (designation and freezing-order lists, PDPA safeguard)
//! against a real Postgres, a temporary bare git repository and two
//! in-memory GitHubs: the public gazette archive and the private archive.
//!
//! Gated like `pg_docs_mirror.rs`: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.
//!
//! Covered: the daily mirror sends a designation PDF to the private archive
//! only, a land-acquisition PDF to the public one only, and a PDF of an
//! unclassified gazette nowhere (reported); without a usable private archive
//! the restricted PDF is held, never uploaded; the public metadata and
//! manifest lines of a restricted gazette carry no link, and a month that
//! still links one is revisited; `lanka docs restrict --stage` copies the
//! public designation PDFs (from the store or from the public asset), writes
//! the plan before it re-points any row, and leaves a failed file on the
//! public copy and out of the plan; `--delete-public` deletes only planned
//! assets and refuses a changed digest, a row still pointing at the asset and
//! a gazette that is not restricted.

mod common;

use std::path::{Path, PathBuf};

use bytes::Bytes;
use common::{COLLECTION, FakeGh, make_repo, seed_doc, seed_file, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::gh::Gh;
use lanka_ingest::docs::mirror::{self, MirrorOptions, PRIVATE_NOT_CONFIGURED};
use lanka_ingest::docs::restrict::{self, PLAN_RELEASE, PlanLine, RestrictOptions};
use lanka_store::{BlobStore, FsStore, Ns};
use serde_json::Value;
use sqlx::PgPool;

const REPO: &str = "test-org/archive";
const PRIV: &str = "test-org/archive-private";
const PUB_TAG: &str = "gazettes-2026-11-en";
const RESTRICTED_TAG: &str = "gazettes-restricted-2026";

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-restrict-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("work")).expect("scratch");
    d
}

fn mirror_opts(work: &Path, root: &Path, private: Option<&str>) -> MirrorOptions {
    let mut o = MirrorOptions::new(work);
    o.github_repo = REPO.to_owned();
    o.clone_url = Some(root.join("remote.git").to_string_lossy().into_owned());
    o.concurrency = 2;
    o.work_dir = Some(root.join("work"));
    o.private_repo = private.map(str::to_owned);
    o
}

fn restrict_opts(root: &Path, dry_run: bool) -> RestrictOptions {
    RestrictOptions {
        collection: COLLECTION.to_owned(),
        public_repo: REPO.to_owned(),
        private_repo: PRIV.to_owned(),
        work: root.join("restrict"),
        dry_run,
    }
}

/// A gazette of `kind` issued in November 2026 with one English file whose
/// PDF and text are in the store. Returns the PDF's sha256.
async fn gazette(pool: &PgPool, store: &FsStore, doc: &str, kind: Option<&str>) -> String {
    let number = doc.split('-').nth(1).expect("number");
    seed_doc(pool, doc, number, "2026-11-03").await;
    set_kind(pool, doc, kind).await;
    seed_file(pool, doc, "en", "pending").await;
    let pdf = format!("%PDF {doc}");
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from(pdf.clone().into_bytes()))
        .await
        .expect("raw");
    let (t, _) = store
        .put_cas(Ns::Text, Bytes::from(format!("text of {doc}").into_bytes()))
        .await
        .expect("text");
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', sha256 = $2, bytes = $3, pages = 1,
                text_status = 'text', text_sha256 = $4 WHERE doc_id = $1 AND lang = 'en'",
    )
    .bind(doc)
    .bind(b.hex())
    .bind(i64::try_from(pdf.len()).expect("len"))
    .bind(t.hex())
    .execute(pool)
    .await
    .expect("mark ok");
    b.hex()
}

async fn set_kind(pool: &PgPool, doc: &str, kind: Option<&str>) {
    sqlx::query("UPDATE docs.documents SET kind = $2 WHERE doc_id = $1")
        .bind(doc)
        .bind(kind)
        .execute(pool)
        .await
        .expect("kind");
}

fn uploaded(gh: &FakeGh) -> Vec<String> {
    let mut v: Vec<String> = gh
        .state()
        .uploads
        .iter()
        .filter(|(_, n)| n.ends_with(".pdf"))
        .map(|(t, n)| format!("{t}/{n}"))
        .collect();
    v.sort();
    v
}

fn deleted_pdfs(gh: &FakeGh) -> Vec<String> {
    gh.state()
        .deleted_assets
        .iter()
        .filter(|n| n.ends_with(".pdf"))
        .cloned()
        .collect()
}

async fn mirror_of(pool: &PgPool, doc: &str) -> (Option<String>, Option<String>, bool) {
    sqlx::query_as(
        "SELECT mirror_repo, mirror_tag,
                coalesce(mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256, false)
           FROM docs.files WHERE doc_id = $1 AND lang = 'en'",
    )
    .bind(doc)
    .fetch_one(pool)
    .await
    .expect("row")
}

/// The files of `doc`'s line in the year's metadata.
fn meta_files(work: &Path, doc: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(work.join("metadata/documents/2026.jsonl")).expect("meta");
    let line = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("json"))
        .find(|v| v["doc_id"] == doc)
        .unwrap_or_else(|| panic!("{doc} not in the metadata"));
    line["files"].as_array().expect("files").clone()
}

fn linked(files: &[Value]) -> bool {
    files.iter().any(|f| {
        ["url", "release", "asset"]
            .iter()
            .any(|k| f.get(*k).is_some())
    })
}

fn public_manifest(gh: &FakeGh) -> String {
    let a = gh.asset("text-2026-11", "manifest-2026-11.jsonl");
    String::from_utf8(gh.state().blobs[&a.id].clone()).expect("utf8")
}

// ── the daily mirror ───────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_mirror_routes_pdfs_by_kind() {
    with_database("restrict_fwd", run_forward).await;
}

#[allow(clippy::too_many_lines)]
async fn run_forward(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("fwd");
    let store = FsStore::new(root.join("store"));
    gazette(&pool, &store, "gze-4001-01", Some("land_acquisition")).await;
    gazette(&pool, &store, "gze-4002-01", Some("designation_lists")).await;
    gazette(&pool, &store, "gze-4003-01", None).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let opts = mirror_opts(&work, &root, Some(PRIV));

    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    // land: public only; designation: private only; unclassified: nowhere
    assert_eq!(uploaded(&pub_gh), [format!("{PUB_TAG}/gze-4001-01_en.pdf")]);
    assert_eq!(
        uploaded(&priv_gh),
        [format!("{RESTRICTED_TAG}/gze-4002-01_en.pdf")]
    );
    assert_eq!(
        (
            rep.restricted.archived,
            rep.restricted.held,
            rep.restricted.unclassified,
            rep.restricted_public
        ),
        (1, 0, 1, 0)
    );
    assert_eq!(rep.restricted.repo.as_deref(), Some(PRIV));
    assert_eq!(rep.months[0].pdfs_held, 1);
    assert_eq!(
        mirror_of(&pool, "gze-4002-01").await,
        (Some(PRIV.into()), Some(RESTRICTED_TAG.into()), true)
    );
    assert_eq!(mirror_of(&pool, "gze-4003-01").await, (None, None, false));
    // the public lines: the restricted gazette has its source URL and no link
    let desig = meta_files(&work, "gze-4002-01");
    assert!(!linked(&desig), "{desig:?}");
    assert!(desig[0]["source_url"].as_str().is_some());
    assert!(linked(&meta_files(&work, "gze-4001-01")));
    let manifest = public_manifest(&pub_gh);
    let line = manifest
        .lines()
        .find(|l| l.contains("gze-4002-01"))
        .expect("manifest line");
    assert!(
        !line.contains("\"url\"") && !line.contains("archive-private"),
        "{line}"
    );
    let month = std::fs::read_to_string(work.join("months/2026-11.json")).expect("month");
    assert!(!month.contains("restricted"), "{month}");
    // a second run uploads nothing again
    let before = (uploaded(&pub_gh).len(), uploaded(&priv_gh).len());
    mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("again");
    assert_eq!((uploaded(&pub_gh).len(), uploaded(&priv_gh).len()), before);

    // once classified (not restricted), the held PDF goes public
    set_kind(&pool, "gze-4003-01", Some("appointments")).await;
    // a new designation list, and no private archive: held, uploaded nowhere
    gazette(&pool, &store, "gze-4004-01", Some("designation_lists")).await;
    let none = mirror_opts(&work, &root, None);
    let rep = mirror::run_with_private(&pool, &pool, &store, COLLECTION, &none, &pub_gh, None)
        .await
        .expect("no private");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(
        (rep.restricted.held, rep.restricted.archived),
        (1, 0),
        "{rep:?}"
    );
    assert_eq!(
        rep.restricted.reason.as_deref(),
        Some(PRIVATE_NOT_CONFIGURED)
    );
    assert!(uploaded(&pub_gh).contains(&format!("{PUB_TAG}/gze-4003-01_en.pdf")));
    assert!(
        !pub_gh
            .state()
            .uploads
            .iter()
            .any(|(_, n)| n.starts_with("gze-4004-01"))
    );
    // a "private" archive that GitHub reports as public: held as well
    let fake_private = FakeGh::default();
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&fake_private),
    )
    .await
    .expect("public private");
    assert_eq!(rep.restricted.held, 1, "{rep:?}");
    assert!(
        rep.restricted
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("public")),
        "{rep:?}"
    );
    assert!(fake_private.state().uploads.is_empty());
    // no definite answer from GitHub: the PDF fails this run, nothing is uploaded
    priv_gh.state().private_check_fails = true;
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("check fails");
    // the PDF fails (and so does the month's text step, for the same reason)
    assert!(rep.failed >= 1, "{rep:?}");
    assert!(
        rep.errors[0].contains("could not confirm") && rep.errors[0].contains("restricted PDFs"),
        "{rep:?}"
    );
    assert_eq!(uploaded(&priv_gh).len(), 1);
    priv_gh.state().private_check_fails = false;
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("private again");
    assert_eq!((rep.failed, rep.restricted.archived), (0, 1), "{rep:?}");
    assert!(!uploaded(&pub_gh).iter().any(|u| u.contains("gze-4004-01")));
    let _ = std::fs::remove_dir_all(root);
}

// ── the back catalogue: stage, plan, delete ────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn restrict_stages_then_deletes_only_planned_public_assets() {
    with_database("restrict_stage", run_stage).await;
}

async fn plan_lines(priv_gh: &FakeGh, name: &str) -> Vec<PlanLine> {
    let a = priv_gh.asset(PLAN_RELEASE, name);
    let data = priv_gh.state().blobs[&a.id].clone();
    String::from_utf8(data)
        .expect("utf8")
        .lines()
        .map(|l| serde_json::from_str(l).expect("plan line"))
        .collect()
}

#[allow(clippy::too_many_lines)]
async fn run_stage(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("stage");
    let store = FsStore::new(root.join("store"));
    // before the safeguard: everything archived publicly, then classified
    let docs = ["gze-5001-01", "gze-5002-01", "gze-5003-01"];
    let mut shas = Vec::new();
    for d in docs {
        shas.push(gazette(&pool, &store, d, Some("appointments")).await);
    }
    gazette(&pool, &store, "gze-5004-01", Some("appointments")).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let opts = mirror_opts(&work, &root, Some(PRIV));
    mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("public mirror");
    assert_eq!(pub_gh.assets(PUB_TAG).len(), 4);
    assert!(linked(&meta_files(&work, "gze-5001-01")));
    for d in docs {
        set_kind(&pool, d, Some("designation_lists")).await;
    }
    set_kind(&pool, "gze-5004-01", Some("land_acquisition")).await;

    // the next mirror run rewrites the lines that still link them, uploads nothing
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("unlink");
    assert_eq!(rep.restricted_public, 3, "{rep:?}");
    assert_eq!(rep.files_selected, 0);
    for d in docs {
        assert!(!linked(&meta_files(&work, d)), "{d} still linked");
    }
    assert!(linked(&meta_files(&work, "gze-5004-01")));
    // the month's text is not split yet: its public tarball and manifest are
    // left to `text-split --stage/--promote` (the staged manifest has no link)
    assert!(public_manifest(&pub_gh).contains(&format!("{PUB_TAG}/gze-5001-01_en.pdf")));
    assert!(
        priv_gh.state().uploads.is_empty(),
        "{:?}",
        priv_gh.state().uploads
    );

    // one PDF only on GitHub (pruned from the store): read from the public asset
    let blob = store
        .local_path(
            Ns::Raw,
            &lanka_ingest::docs::files::blob_ref(&shas[1], 1)
                .expect("ref")
                .key,
        )
        .expect("path");
    std::fs::remove_file(blob).expect("prune");

    // dry run: the database only
    let dry = restrict::stage(
        &pool,
        &store,
        &pub_gh,
        &priv_gh,
        &restrict_opts(&root, true),
    )
    .await
    .expect("dry run");
    assert_eq!(
        (dry.files, dry.public_releases, dry.in_store),
        (3, 1, 2),
        "{dry:?}"
    );
    assert_eq!(dry.private_releases.get(RESTRICTED_TAG), Some(&3));
    assert!(uploaded(&priv_gh).is_empty());
    assert!(
        !priv_gh
            .state()
            .created_releases
            .iter()
            .any(|t| t == RESTRICTED_TAG || t == PLAN_RELEASE)
    );

    // the third upload fails: its row stays public and it is not planned
    priv_gh
        .state()
        .fail_uploads
        .insert("gze-5003-01_en.pdf".to_owned());
    let rep = restrict::stage(
        &pool,
        &store,
        &pub_gh,
        &priv_gh,
        &restrict_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(
        (rep.uploaded, rep.failed, rep.planned, rep.repointed),
        (2, 1, 2, 2),
        "{rep:?}"
    );
    let plan = rep.plan.clone().expect("plan");
    let lines = plan_lines(&priv_gh, &plan).await;
    assert_eq!(
        lines.iter().map(|l| l.doc_id.as_str()).collect::<Vec<_>>(),
        ["gze-5001-01", "gze-5002-01"]
    );
    for l in &lines {
        assert_eq!((l.repo.as_str(), l.tag.as_str()), (REPO, PUB_TAG));
        assert_eq!(l.private_tag, RESTRICTED_TAG);
        assert!(
            priv_gh
                .asset(RESTRICTED_TAG, &l.private_asset)
                .matches(&l.sha256, l.bytes)
        );
    }
    assert_eq!(
        mirror_of(&pool, "gze-5001-01").await,
        (Some(PRIV.into()), Some(RESTRICTED_TAG.into()), true)
    );
    assert_eq!(
        mirror_of(&pool, "gze-5003-01").await,
        (Some(REPO.into()), Some(PUB_TAG.into()), true)
    );
    // nothing public was deleted by the stage
    assert_eq!(pub_gh.assets(PUB_TAG).len(), 4);
    assert!(deleted_pdfs(&pub_gh).is_empty());

    // delete, dry run: checks, deletes nothing
    let d = restrict::delete_public(&pool, &pub_gh, &priv_gh, &plan, &restrict_opts(&root, true))
        .await
        .expect("delete dry run");
    assert_eq!((d.would_delete, d.refused, d.deleted), (2, 0, 0), "{d:?}");
    assert!(deleted_pdfs(&pub_gh).is_empty());

    // a public asset whose digest changed since the plan is refused
    {
        let mut st = pub_gh.state();
        let a = st
            .releases
            .get_mut(PUB_TAG)
            .expect("release")
            .1
            .iter_mut()
            .find(|a| a.name == "gze-5002-01_en.pdf")
            .expect("asset");
        a.digest = Some(format!("sha256:{}", "1".repeat(64)));
    }
    let d = restrict::delete_public(
        &pool,
        &pub_gh,
        &priv_gh,
        &plan,
        &restrict_opts(&root, false),
    )
    .await
    .expect("delete");
    assert_eq!((d.deleted, d.refused), (1, 1), "{d:?}");
    assert!(d.refusals[0].contains("digest"), "{d:?}");
    assert_eq!(deleted_pdfs(&pub_gh), ["gze-5001-01_en.pdf"]);
    assert_eq!(
        pub_gh.assets(PUB_TAG),
        [
            "gze-5002-01_en.pdf",
            "gze-5003-01_en.pdf",
            "gze-5004-01_en.pdf"
        ]
    );
    // again: the deleted one is gone, the changed one still refused
    let d = restrict::delete_public(
        &pool,
        &pub_gh,
        &priv_gh,
        &plan,
        &restrict_opts(&root, false),
    )
    .await
    .expect("delete again");
    assert_eq!((d.deleted, d.gone, d.refused), (0, 1, 1), "{d:?}");

    // a second stage the same day: a new plan name, the first one kept
    priv_gh.state().fail_uploads.clear();
    let rep2 = restrict::stage(
        &pool,
        &store,
        &pub_gh,
        &priv_gh,
        &restrict_opts(&root, false),
    )
    .await
    .expect("stage again");
    assert_eq!(
        (rep2.uploaded, rep2.planned, rep2.repointed),
        (1, 1, 1),
        "{rep2:?}"
    );
    let plan2 = rep2.plan.clone().expect("plan 2");
    assert_ne!(plan2, plan);
    assert!(plan2.ends_with("-2.jsonl"), "{plan2}");
    assert_eq!(plan_lines(&priv_gh, &plan).await, lines);

    // a forged plan line: a land notice, and a row that still points at the asset
    let land = pub_gh.asset(PUB_TAG, "gze-5004-01_en.pdf");
    let forged = vec![PlanLine {
        doc_id: "gze-5004-01".into(),
        lang: "en".into(),
        sha256: land.digest.clone().expect("digest")[7..].to_owned(),
        bytes: land.size,
        repo: REPO.into(),
        tag: PUB_TAG.into(),
        asset: land.name.clone(),
        asset_id: land.id,
        private_repo: PRIV.into(),
        private_tag: RESTRICTED_TAG.into(),
        private_asset: "gze-5001-01_en.pdf".into(),
        private_asset_id: priv_gh.asset(RESTRICTED_TAG, "gze-5001-01_en.pdf").id,
    }];
    let path = root.join("forged.jsonl");
    let mut data = Vec::new();
    for l in &forged {
        serde_json::to_writer(&mut data, l).expect("json");
        data.push(b'\n');
    }
    std::fs::write(&path, &data).expect("write");
    let rel = priv_gh
        .release_by_tag(PLAN_RELEASE)
        .await
        .expect("release")
        .expect("plans release");
    priv_gh
        .upload_asset(rel.id, "restricted-public-assets-20000101.jsonl", &path)
        .await
        .expect("upload forged");
    let d = restrict::delete_public(
        &pool,
        &pub_gh,
        &priv_gh,
        "restricted-public-assets-20000101.jsonl",
        &restrict_opts(&root, false),
    )
    .await
    .expect("forged");
    assert_eq!((d.deleted, d.refused), (0, 1), "{d:?}");
    assert!(d.refusals[0].contains("restricted kind"), "{d:?}");
    // the same asset as a restricted gazette whose row still points at it
    set_kind(&pool, "gze-5004-01", Some("designation_lists")).await;
    let d = restrict::delete_public(
        &pool,
        &pub_gh,
        &priv_gh,
        "restricted-public-assets-20000101.jsonl",
        &restrict_opts(&root, false),
    )
    .await
    .expect("still pointed at");
    assert_eq!((d.deleted, d.refused), (0, 1), "{d:?}");
    assert!(d.refusals[0].contains("still points"), "{d:?}");
    assert!(
        pub_gh
            .assets(PUB_TAG)
            .contains(&"gze-5004-01_en.pdf".to_owned())
    );
    // a plan whose bytes do not match GitHub's digest is refused as a whole
    {
        let mut st = priv_gh.state();
        let id = st.releases[PLAN_RELEASE]
            .1
            .iter()
            .find(|a| a.name == plan2)
            .expect("plan 2")
            .id;
        st.download_override.insert(id, b"{}\n".to_vec());
    }
    assert!(
        restrict::delete_public(
            &pool,
            &pub_gh,
            &priv_gh,
            &plan2,
            &restrict_opts(&root, false)
        )
        .await
        .is_err()
    );
    let _ = std::fs::remove_dir_all(root);
}

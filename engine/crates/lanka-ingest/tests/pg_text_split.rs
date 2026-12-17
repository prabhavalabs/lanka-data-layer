//! The gazette text split (PDPA safeguard, migration 0031) against a real
//! Postgres, a temporary bare git repository and two in-memory GitHubs: the
//! public gazette archive and the private archive.
//!
//! Gated like `pg_docs_mirror.rs`: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.
//!
//! Covered: a month of mixed kinds gives a public tarball and manifest with
//! only the public text, and a private tarball with the title-only text;
//! without a usable private archive the title-only text is held locally,
//! never uploaded and never evicted; the sweep evicts a title-only text only
//! once its private copy is verified; the read-through reads it back from the
//! private tarball and refuses a wrong one; `text-split --stage`, `--promote`
//! and `--check`, including the promote's refusal without verified private
//! copies, an interrupted stage that changes nothing and an interrupted
//! promote that the next run finishes; a reclassified gazette leaves the
//! public tarball (the daily job revisits an already split month, `--check`
//! and `--stage` catch it); `text-verify --upload` uploads the private copy
//! before it replaces a public tarball, and refuses on a transient private
//! error or a failed private upload; a text tarball replaced after its old
//! asset was deleted leaves no row marked against it; the delete guard's
//! scope rule; export and import keep the scopes; the SQL, Rust and shell
//! lists of title-only kinds agree.

mod common;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use common::{COLLECTION, FakeGh, make_repo, seed_doc, seed_file, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::archive_state::{self, State};
use lanka_ingest::docs::gh::Gh;
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, SweepOptions};
use lanka_ingest::docs::textmirror::{self, CheckOptions, PrivateTarget, Scope};
use lanka_ingest::docs::textsplit::{self, CheckScope, SplitOptions};
use lanka_ingest::srcarchive::private::PrivateSource;
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REPO: &str = "test-org/archive";
const PRIV: &str = "test-org/archive-private";
const MONTH: &str = "2026-11";
const TAG: &str = "text-2026-11";

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-split-it-{tag}-{}", std::process::id()));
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

fn split_opts(root: &Path, dry_run: bool) -> SplitOptions {
    SplitOptions {
        collection: COLLECTION.to_owned(),
        months: Vec::new(),
        work: root.join("split"),
        dry_run,
    }
}

/// A gazette of `kind` with one English file whose PDF and text are in the store.
async fn gazette(
    pool: &PgPool,
    store: &FsStore,
    doc: &str,
    kind: Option<&str>,
    text: &str,
) -> String {
    let number = doc.split('-').nth(1).expect("number");
    seed_doc(pool, doc, number, "2026-11-03").await;
    sqlx::query("UPDATE docs.documents SET kind = $2 WHERE doc_id = $1")
        .bind(doc)
        .bind(kind)
        .execute(pool)
        .await
        .expect("kind");
    seed_file(pool, doc, "en", "pending").await;
    let pdf = format!("%PDF {doc}");
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from(pdf.clone().into_bytes()))
        .await
        .expect("raw");
    let (t, _) = store
        .put_cas(Ns::Text, Bytes::from(text.as_bytes().to_vec()))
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
    t.hex()
}

/// The five kinds of the acceptance case: one public, four title-only.
struct Five {
    app: String,
    land: String,
    designation: String,
    weekly: String,
    unknown: String,
}

const SECRET: &str = "PRIVATE-PERSON";

async fn five(pool: &PgPool, store: &FsStore, all_public: bool) -> Five {
    let k = |k: &'static str| {
        if all_public {
            Some("appointments")
        } else {
            Some(k)
        }
    };
    Five {
        app: gazette(
            pool,
            store,
            "gze-3001-01",
            Some("appointments"),
            "appointment of a secretary",
        )
        .await,
        land: gazette(
            pool,
            store,
            "gze-3002-01",
            k("land_acquisition"),
            &format!("land of {SECRET} one"),
        )
        .await,
        designation: gazette(
            pool,
            store,
            "gze-3003-01",
            k("designation_lists"),
            &format!("listed {SECRET} two"),
        )
        .await,
        weekly: gazette(
            pool,
            store,
            "gze-3004-01",
            k("weekly_legal"),
            &format!("court notice {SECRET} three"),
        )
        .await,
        unknown: gazette(
            pool,
            store,
            "gze-3005-01",
            if all_public {
                Some("appointments")
            } else {
                None
            },
            &format!("not yet classified {SECRET} four"),
        )
        .await,
    }
}

/// The pre-S1 state: everything archived in one public tarball, then the
/// gazettes are classified.
async fn classify(pool: &PgPool) {
    for (doc, kind) in [
        ("gze-3002-01", Some("land_acquisition")),
        ("gze-3003-01", Some("designation_lists")),
        ("gze-3004-01", Some("weekly_legal")),
        ("gze-3005-01", None),
    ] {
        sqlx::query("UPDATE docs.documents SET kind = $2 WHERE doc_id = $1")
            .bind(doc)
            .bind(kind)
            .execute(pool)
            .await
            .expect("classify");
    }
}

fn blob(gh: &FakeGh, tag: &str, name: &str) -> Vec<u8> {
    let a = gh.asset(tag, name);
    gh.state().blobs[&a.id].clone()
}

fn tar_entries(gz: &[u8]) -> Vec<(String, String)> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(gz));
    let mut v: Vec<(String, String)> = ar
        .entries()
        .expect("entries")
        .map(|e| {
            let mut e = e.expect("entry");
            let name = e.path().expect("path").to_string_lossy().into_owned();
            let mut s = String::new();
            e.read_to_string(&mut s).expect("utf8");
            (name, s)
        })
        .collect();
    v.sort();
    v
}

fn names(gz: &[u8]) -> Vec<String> {
    tar_entries(gz).into_iter().map(|(n, _)| n).collect()
}

/// Every asset the public GitHub lists now, as text (tarballs unpacked).
fn public_text(gh: &FakeGh) -> String {
    let st = gh.state();
    let mut out = String::new();
    for (_, assets) in st.releases.values() {
        for a in assets {
            let data = &st.blobs[&a.id];
            if a.name.ends_with(".tar.gz") {
                for (n, t) in tar_entries(data) {
                    out.push_str(&n);
                    out.push_str(&t);
                }
            } else {
                out.push_str(&String::from_utf8_lossy(data));
            }
        }
    }
    out
}

fn manifest_sums(data: &[u8]) -> Vec<(String, Option<String>)> {
    let mut v: Vec<(String, Option<String>)> = String::from_utf8_lossy(data)
        .lines()
        .map(|l| {
            let j: serde_json::Value = serde_json::from_str(l).expect("json line");
            (
                j["doc_id"].as_str().expect("doc").to_owned(),
                j.get("text_sha256")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned),
            )
        })
        .collect();
    v.sort();
    v
}

async fn scopes(pool: &PgPool) -> Vec<(String, Option<String>, bool)> {
    sqlx::query_as(
        "SELECT doc_id, text_mirror_scope, text_mirror_verified_at IS NOT NULL
           FROM docs.files ORDER BY doc_id",
    )
    .fetch_all(pool)
    .await
    .expect("scopes")
}

fn priv_target(gh: &FakeGh) -> PrivateTarget<'_> {
    PrivateTarget {
        gh: gh as &dyn Gh,
        repo: PRIV,
    }
}

fn row(doc: &str, scope: Option<&str>, verified: bool) -> (String, Option<String>, bool) {
    (doc.to_owned(), scope.map(str::to_owned), verified)
}

async fn has_text(store: &FsStore, sha: &str) -> bool {
    store
        .exists(Ns::Text, &textmirror::text_ref(sha).expect("ref").key)
        .await
        .expect("exists")
}

// ── going forward: the archive job splits every month it publishes ─────────

#[tokio::test(flavor = "multi_thread")]
async fn the_archive_job_keeps_title_only_text_out_of_the_public_tarball() {
    with_database("split_fwd", run_forward).await;
}

#[allow(clippy::too_many_lines)]
async fn run_forward(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("fwd");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, false).await;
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
    assert_eq!((rep.text_private.published, rep.text_private.held), (4, 0));

    // the public tarball: only the appointment
    let public_tar = blob(&pub_gh, TAG, "text-2026-11.tar.gz");
    assert_eq!(names(&public_tar), ["gze-3001-01_en.txt"]);
    // the private tarball: the four title-only texts
    let private_tar = blob(&priv_gh, TAG, "text-2026-11.tar.gz");
    assert_eq!(
        names(&private_tar),
        [
            "gze-3002-01_en.txt",
            "gze-3003-01_en.txt",
            "gze-3004-01_en.txt",
            "gze-3005-01_en.txt"
        ]
    );
    // the public manifest lists every file, a text checksum only for the public one
    let sums = manifest_sums(&blob(&pub_gh, TAG, "manifest-2026-11.jsonl"));
    assert_eq!(
        sums,
        [
            ("gze-3001-01".to_owned(), Some(f.app.clone())),
            ("gze-3002-01".to_owned(), None),
            ("gze-3003-01".to_owned(), None),
            ("gze-3004-01".to_owned(), None),
            ("gze-3005-01".to_owned(), None),
        ]
    );
    let psums = manifest_sums(&blob(&priv_gh, TAG, "manifest-2026-11.jsonl"));
    assert_eq!(
        psums,
        [
            ("gze-3002-01".to_owned(), Some(f.land.clone())),
            ("gze-3003-01".to_owned(), Some(f.designation.clone())),
            ("gze-3004-01".to_owned(), Some(f.weekly.clone())),
            ("gze-3005-01".to_owned(), Some(f.unknown.clone())),
        ]
    );
    // nothing public carries the title-only text or its checksum
    let everything = public_text(&pub_gh);
    assert!(!everything.contains(SECRET), "title-only text leaked");
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(
            !everything.contains(sha.as_str()),
            "checksum {sha} published"
        );
    }
    let meta = std::fs::read_to_string(work.join("metadata/documents/2026.jsonl")).expect("meta");
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(!meta.contains(sha.as_str()));
    }
    let readme = std::fs::read_to_string(work.join("README.md")).expect("readme");
    assert!(readme.contains("Text of the title-only kinds is not published"));
    assert_eq!(
        scopes(&pool).await,
        [
            row("gze-3001-01", Some("public"), true),
            row("gze-3002-01", Some("private"), true),
            row("gze-3003-01", Some("private"), true),
            row("gze-3004-01", Some("private"), true),
            row("gze-3005-01", Some("private"), true),
        ]
    );
    let ok = textsplit::check(
        &pool,
        Some((&pub_gh, REPO)),
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
        CheckScope {
            public: true,
            github: true,
        },
    )
    .await
    .expect("check");
    assert!(ok.ok, "{ok:?}");
    assert_eq!((ok.title_only_files, ok.private_archives_checked), (4, 1));

    // a second run publishes nothing again
    let uploads = (pub_gh.state().uploads.len(), priv_gh.state().uploads.len());
    let mut again = opts.clone();
    again.months = vec![MONTH.to_owned()];
    mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &again,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("again");
    assert_eq!(
        (pub_gh.state().uploads.len(), priv_gh.state().uploads.len()),
        uploads
    );

    // ── a gazette reclassified into land acquisition leaves the public
    //    tarball at the next check_month with upload (its text is held) ──
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    let checked = textmirror::check_months(
        &pool,
        &store,
        &pub_gh,
        REPO,
        &CheckOptions {
            collection: COLLECTION.to_owned(),
            months: vec![MONTH.to_owned()],
            work: root.join("work"),
            record_rows: true,
            upload: true,
            dry_run: false,
        },
    )
    .await
    .expect("check_months");
    assert_eq!(checked[0].outcome, "uploaded", "{checked:?}");
    assert!(names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")).is_empty());
    assert!(!public_text(&pub_gh).contains("appointment of a secretary"));
    assert_eq!(
        scopes(&pool).await[0],
        row("gze-3001-01", None, false),
        "not archived in its scope: held"
    );
    assert!(has_text(&store, &f.app).await, "the held text is kept");
    // the next archive run puts it in the private tarball
    mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &again,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("after reclassify");
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    assert_eq!(
        scopes(&pool).await[0],
        row("gze-3001-01", Some("private"), true)
    );

    // ── export and import keep the scopes ──
    let before = scopes(&pool).await;
    let mut buf = Vec::new();
    archive_state::export(&pool, &mut buf)
        .await
        .expect("export");
    let state = State::parse(buf.as_slice()).expect("parse");
    assert!(state.text_archives.iter().any(|a| a.scope == "private"));
    sqlx::query(
        "UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL,
                text_mirror_verified_at = NULL, text_mirror_scope = NULL",
    )
    .execute(&pool)
    .await
    .expect("wipe files");
    sqlx::query("DELETE FROM docs.text_archives")
        .execute(&pool)
        .await
        .expect("wipe archives");
    archive_state::import(&pool, &store, &state, false)
        .await
        .expect("import");
    assert_eq!(scopes(&pool).await, before);
    let repos: Vec<(String, String)> =
        sqlx::query_as("SELECT scope, repo FROM docs.text_archives ORDER BY scope")
            .fetch_all(&pool)
            .await
            .expect("repos");
    assert_eq!(
        repos,
        [
            ("private".to_owned(), PRIV.to_owned()),
            ("public".to_owned(), REPO.to_owned())
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── without a usable private archive: held, not leaked ─────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn without_a_private_archive_title_only_text_is_held_locally() {
    with_database("split_held", run_held).await;
}

async fn run_held(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("held");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, false).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    // the "private" archive reports itself public
    let not_private = FakeGh::default();
    let opts = mirror_opts(&work, &root, Some(PRIV));
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &opts,
        &pub_gh,
        Some(&not_private),
    )
    .await
    .expect("mirror");
    assert_eq!(rep.failed, 0, "the job does not fail on held text: {rep:?}");
    assert_eq!(rep.text_private.held, 4);
    assert!(
        rep.text_private
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("public")),
        "{rep:?}"
    );
    assert!(not_private.state().uploads.is_empty(), "nothing uploaded");
    assert!(not_private.state().created_releases.is_empty());
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    assert!(!public_text(&pub_gh).contains(SECRET));
    let s = scopes(&pool).await;
    assert_eq!(s[0], row("gze-3001-01", Some("public"), true));
    assert!(s[1..].iter().all(|r| r.1.is_none() && !r.2), "{s:?}");

    // no private archive configured at all: held, with that reason
    let mut none = opts.clone();
    none.private_repo = None;
    none.months = vec![MONTH.to_owned()];
    let rep = mirror::run_with_private(&pool, &pool, &store, COLLECTION, &none, &pub_gh, None)
        .await
        .expect("mirror");
    assert_eq!(rep.failed, 0);
    assert_eq!(rep.text_private.held, 4);
    assert_eq!(
        rep.text_private.reason.as_deref(),
        Some(mirror::PRIVATE_NOT_CONFIGURED)
    );
    // the sweep never evicts the held text
    let sw = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: None,
            keep_bytes: None,
        },
    )
    .await
    .expect("sweep");
    assert!(sw.skipped.is_none(), "{sw:?}");
    assert!(
        !has_text(&store, &f.app).await,
        "the public text is evictable"
    );
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(has_text(&store, sha).await, "held text {sha} evicted");
    }

    let _ = std::fs::remove_dir_all(&root);
}

/// A tiny HTTP server: `GET <path>` serves the bytes registered for `<path>`
/// (the public tarball's release-asset URL).
async fn serve(routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = l.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let routes = Arc::clone(&routes);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let resp = match routes.lock().expect("routes").get(&path).cloned() {
                    Some(body) => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&body);
                        r
                    }
                    None => {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                };
                let _ = s.write_all(&resp).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_a_public_tarball_first_keeps_title_only_text_it_alone_held() {
    with_database("split_keep", run_keep).await;
}

async fn run_keep(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("keep");
    let store = FsStore::new(root.join("store"));
    // pre-S1: everything public, verified, and pruned from the store
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0);
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 5);
    // the public text is back in the store (so building the new public
    // tarball reads nothing from GitHub); the title-only text is not
    store
        .put_cas(Ns::Text, Bytes::from_static(b"appointment of a secretary"))
        .await
        .expect("public text");
    classify(&pool).await;
    // the old public tarball is the only copy of the title-only text
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    routes.lock().expect("routes").insert(
        "/text-2026-11.tar.gz".to_owned(),
        blob(&pub_gh, TAG, "text-2026-11.tar.gz"),
    );
    sqlx::query("UPDATE docs.text_archives SET url = $1")
        .bind(format!("{base}/text-2026-11.tar.gz"))
        .execute(&pool)
        .await
        .expect("url");

    // no private archive: the job replaces the public tarball, but reads the
    // title-only text back into the store first
    let mut o = mirror_opts(&work, &root, None);
    o.months = vec![MONTH.to_owned()];
    let rep = mirror::run_with_private(&pool, &pool, &store, COLLECTION, &o, &pub_gh, None)
        .await
        .expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(has_text(&store, sha).await, "{sha}: only copy lost");
    }
    assert_eq!(rep.text_private.held, 4);
    let _ = std::fs::remove_dir_all(&root);
}

// ── the sweep and the read-through ─────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn title_only_text_is_evicted_only_after_its_private_copy_and_read_back_verified() {
    with_database("split_sweep", run_sweep).await;
}

#[allow(clippy::too_many_lines)]
async fn run_sweep(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("sweep");
    let store = FsStore::new(root.join("store"));
    // the pre-S1 state: all five in one public tarball, then classified
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0);
    assert_eq!(names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    classify(&pool).await;

    // verified, but only in the public tarball: not evictable, by either
    // guard (the candidate list and the re-check just before a delete)
    let cands: Vec<String> = textmirror::load_text_candidates(&pool, None, &[], None)
        .await
        .expect("candidates")
        .into_iter()
        .map(|c| c.sha)
        .collect();
    assert_eq!(cands, std::slice::from_ref(&f.app));
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(
            !textmirror::text_blob_safe_to_delete(&pool, sha)
                .await
                .expect("guard"),
            "{sha}"
        );
    }
    assert!(
        textmirror::text_blob_safe_to_delete(&pool, &f.app)
            .await
            .expect("guard")
    );
    // the keys a backup snapshot may drop follow the same rule
    let keys = archive_state::prunable_keys(&pool, COLLECTION, archive_state::KeyKind::Text)
        .await
        .expect("keys");
    let key = |sha: &str| textmirror::text_ref(sha).expect("ref").rel_path();
    assert_eq!(keys, [key(&f.app)]);
    let sweep = |dry_run| SweepOptions {
        dry_run,
        older_than: None,
        keep_bytes: None,
    };
    prune::sweep(&pool, &store, &sweep(false))
        .await
        .expect("sweep");
    assert!(!has_text(&store, &f.app).await, "public text evicted");
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(has_text(&store, sha).await, "title-only text {sha} evicted");
    }
    let rep = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(rep.pruned, 0, "{rep:?}");

    // the stage verifies the private copy: now it may go
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    prune::sweep(&pool, &store, &sweep(false))
        .await
        .expect("sweep");
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(!has_text(&store, sha).await, "verified private: evicted");
    }
    let keys = archive_state::prunable_keys(&pool, COLLECTION, archive_state::KeyKind::Text)
        .await
        .expect("keys");
    assert_eq!(keys.len(), 5);

    // the read-through: from the private tarball, verified
    let src = PrivateSource::Gh(&priv_gh);
    let got = textmirror::text_bytes_with(&pool, &store, &f.land, Some(&src))
        .await
        .expect("read-through");
    assert_eq!(got.as_ref(), format!("land of {SECRET} one").as_bytes());
    assert!(has_text(&store, &f.land).await, "cached");
    let local: bool =
        sqlx::query_scalar("SELECT text_local FROM docs.files WHERE doc_id = 'gze-3002-01'")
            .fetch_one(&pool)
            .await
            .expect("local");
    assert!(local);

    // a private tarball with other bytes is refused; nothing is cached
    store
        .delete(
            Ns::Text,
            &textmirror::text_ref(&f.designation).expect("ref").key,
        )
        .await
        .expect("delete");
    store
        .delete(Ns::Text, &textmirror::text_ref(&f.land).expect("ref").key)
        .await
        .expect("delete");
    let id = priv_gh.asset(TAG, "text-2026-11.tar.gz").id;
    let mut bad = priv_gh.state().blobs[&id].clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xff;
    priv_gh.state().download_override.insert(id, bad);
    let err = textmirror::text_bytes_with(&pool, &store, &f.designation, Some(&src))
        .await
        .expect_err("tampered");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(!has_text(&store, &f.designation).await);
    assert!(!has_text(&store, &f.land).await);
    let _ = std::fs::remove_dir_all(&root);
}

// ── stage, promote, check ──────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn stage_then_promote_replaces_the_public_tarball_only_after_private_copies() {
    with_database("split_promote", run_promote).await;
}

async fn archive_snapshot(pool: &PgPool) -> (Vec<(String, String, String, String)>, String) {
    let a: Vec<(String, String, String, String)> = sqlx::query_as(
        "SELECT month, scope, asset, sha256 FROM docs.text_archives ORDER BY month, scope",
    )
    .fetch_all(pool)
    .await
    .expect("archives");
    let f: String = sqlx::query_scalar(
        "SELECT string_agg(concat_ws('|', doc_id, text_mirror_month, text_mirror_scope,
                                     text_mirror_sha256, text_mirror_verified_at::text), ';'
                           ORDER BY doc_id)
           FROM docs.files",
    )
    .fetch_one(pool)
    .await
    .expect("files");
    (a, f)
}

#[allow(clippy::too_many_lines)]
async fn run_promote(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("promote");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0);
    classify(&pool).await;
    let old_tar = pub_gh.asset(TAG, "text-2026-11.tar.gz");

    // promote before any stage: refused, nothing changes on GitHub
    let err = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect_err("no private copies yet");
    assert!(
        format!("{err:#}").contains("refusing to promote"),
        "{err:#}"
    );
    assert!(pub_gh.state().deleted_assets.is_empty());
    assert!(pub_gh.state().renamed_assets.is_empty());

    // the dry run reads only the database
    let uploads = pub_gh.state().uploads.len();
    let dry = textsplit::stage(&pool, &store, &pub_gh, REPO, None, &split_opts(&root, true))
        .await
        .expect("dry run");
    assert_eq!(
        (
            dry.totals.months_to_stage,
            dry.totals.private_members,
            dry.totals.public_members,
            dry.totals.title_only_in_public
        ),
        (1, 4, 1, 4),
        "{dry:?}"
    );
    assert_eq!(pub_gh.state().uploads.len(), uploads);
    assert!(priv_gh.state().uploads.is_empty());

    // an interrupted stage (an upload fails) changes no row
    let before = archive_snapshot(&pool).await;
    pub_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.next.tar.gz".to_owned());
    let failed = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage report");
    assert_eq!(failed.totals.months_failed, 1, "{failed:?}");
    assert_eq!(archive_snapshot(&pool).await, before);
    pub_gh.state().fail_uploads.clear();

    // the stage: private copy, then the `.next` public assets
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(
        pub_gh.assets(TAG),
        [
            "manifest-2026-11.jsonl",
            "manifest-2026-11.next.jsonl",
            "text-2026-11.next.tar.gz",
            "text-2026-11.tar.gz"
        ]
    );
    assert_eq!(
        pub_gh.asset(TAG, "text-2026-11.tar.gz"),
        old_tar,
        "the stage deletes nothing"
    );
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 4);
    let asset: String =
        sqlx::query_scalar("SELECT asset FROM docs.text_archives WHERE scope = 'public'")
            .fetch_one(&pool)
            .await
            .expect("asset");
    assert_eq!(asset, "text-2026-11.next.tar.gz");
    assert!(
        scopes(&pool).await[1..]
            .iter()
            .all(|r| r.1.as_deref() == Some("private") && r.2)
    );
    // staging twice is a no-op
    let again = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage again");
    assert_eq!(again.totals.months_already_staged, 1);

    // check: staged but not promoted
    let chk = textsplit::check(
        &pool,
        Some((&pub_gh, REPO)),
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
        CheckScope {
            public: true,
            github: true,
        },
    )
    .await
    .expect("check");
    assert!(!chk.ok);
    assert_eq!(chk.months_not_promoted, [MONTH]);
    assert_eq!(chk.title_only_not_private, 0);

    // the promote refuses while one title-only row lacks its private copy …
    sqlx::query(
        "UPDATE docs.files SET text_mirror_verified_at = NULL, text_mirror_month = NULL,
                text_mirror_sha256 = NULL, text_mirror_scope = NULL WHERE doc_id = 'gze-3004-01'",
    )
    .execute(&pool)
    .await
    .expect("unverify");
    let err = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, true),
    )
    .await
    .expect_err("one row without a private copy");
    assert!(format!("{err:#}").contains("1 of 4"), "{err:#}");
    sqlx::query(
        "UPDATE docs.files SET text_mirror_verified_at = now(), text_mirror_month = '2026-11',
                text_mirror_sha256 = text_sha256, text_mirror_scope = 'private'
          WHERE doc_id = 'gze-3004-01'",
    )
    .execute(&pool)
    .await
    .expect("restore");
    // … and while the private tarball on GitHub is not the recorded one
    let pid = priv_gh.asset(TAG, "text-2026-11.tar.gz").id;
    let set_digest = |d: String| {
        let mut st = priv_gh.state();
        for (_, assets) in st.releases.values_mut() {
            for a in assets.iter_mut().filter(|a| a.id == pid) {
                a.digest = Some(d.clone());
            }
        }
    };
    let good = priv_gh
        .asset(TAG, "text-2026-11.tar.gz")
        .digest
        .expect("digest");
    set_digest(format!("sha256:{}", "0".repeat(64)));
    let err = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect_err("private digest differs");
    assert!(
        format!("{err:#}").contains("refusing to promote"),
        "{err:#}"
    );
    set_digest(good);
    assert!(pub_gh.state().deleted_assets.is_empty());

    // the dry run says what would go
    let dry = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, true),
    )
    .await
    .expect("promote dry run");
    assert_eq!(dry.months[0].outcome, "would_promote");
    assert_eq!(
        dry.months[0].deleted,
        ["text-2026-11.tar.gz", "manifest-2026-11.jsonl"]
    );
    assert!(pub_gh.state().deleted_assets.is_empty());

    // an interrupted promote: stopped after the old stable tarball was
    // deleted, before the rename; then after the tarball's rename, before the
    // manifest's. The month always keeps a public tarball (the recorded asset
    // id survives a rename), and the next run finishes the promote.
    let recorded_tar = |pool: PgPool| async move {
        let (id, sha): (i64, String) = sqlx::query_as(
            "SELECT asset_id, sha256 FROM docs.text_archives WHERE scope = 'public'",
        )
        .fetch_one(&pool)
        .await
        .expect("public row");
        (u64::try_from(id).expect("id"), sha)
    };
    let tar_on_github = |id: u64, sha: &str| {
        pub_gh
            .state()
            .releases
            .values()
            .flat_map(|r| &r.1)
            .any(|a| a.id == id && a.digest.as_deref() == Some(&format!("sha256:{sha}")))
    };
    for (stop_before, left) in [
        (
            "text-2026-11.tar.gz",
            [
                "manifest-2026-11.jsonl",
                "manifest-2026-11.next.jsonl",
                "text-2026-11.next.tar.gz",
            ],
        ),
        (
            "manifest-2026-11.jsonl",
            ["manifest-2026-11.next.jsonl", "text-2026-11.tar.gz", ""],
        ),
    ] {
        pub_gh
            .state()
            .fail_rename_once
            .insert(stop_before.to_owned());
        let pr = textsplit::promote(
            &pool,
            &pub_gh,
            REPO,
            Some(priv_target(&priv_gh)),
            &split_opts(&root, false),
        )
        .await
        .expect("interrupted promote report");
        assert_eq!((pr.promoted, pr.failed), (0, 1), "{pr:?}");
        let want: Vec<&str> = left.iter().copied().filter(|x| !x.is_empty()).collect();
        assert_eq!(
            pub_gh.assets(TAG),
            want,
            "stopped before renaming {stop_before}"
        );
        let (id, sha) = recorded_tar(pool.clone()).await;
        assert!(
            tar_on_github(id, &sha),
            "the month lost its recorded public tarball"
        );
        // the old full tarball went first: no title-only text is left public
        assert!(!public_text(&pub_gh).contains(SECRET));
    }

    // the promote finishes what the interrupted ones left
    let pr = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("promote");
    assert_eq!((pr.promoted, pr.failed), (1, 0), "{pr:?}");
    assert_eq!(
        pub_gh.assets(TAG),
        ["manifest-2026-11.jsonl", "text-2026-11.tar.gz"]
    );
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    let (asset, sha, url_): (String, String, String) =
        sqlx::query_as("SELECT asset, sha256, url FROM docs.text_archives WHERE scope = 'public'")
            .fetch_one(&pool)
            .await
            .expect("row");
    assert_eq!(asset, "text-2026-11.tar.gz");
    assert!(url_.ends_with("/releases/download/text-2026-11/text-2026-11.tar.gz"));
    assert_eq!(
        pub_gh.asset(TAG, "text-2026-11.tar.gz").digest,
        Some(format!("sha256:{sha}"))
    );
    assert!(!public_text(&pub_gh).contains(SECRET));
    let chk = textsplit::check(
        &pool,
        Some((&pub_gh, REPO)),
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
        CheckScope {
            public: true,
            github: true,
        },
    )
    .await
    .expect("check");
    assert!(chk.ok, "{chk:?}");

    // acceptance 7: a gazette reclassified into a title-only kind after its
    // month was split is caught by --check and moved by --stage / --promote
    sqlx::query(
        "UPDATE docs.documents SET kind = 'designation_lists' WHERE doc_id = 'gze-3001-01'",
    )
    .execute(&pool)
    .await
    .expect("reclassify");
    let chk = textsplit::check(
        &pool,
        Some((&pub_gh, REPO)),
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
        CheckScope {
            public: true,
            github: true,
        },
    )
    .await
    .expect("check after reclassify");
    assert!(!chk.ok);
    assert_eq!(
        (
            chk.title_only_files,
            chk.title_only_not_private,
            chk.title_only_in_public
        ),
        (5, 1, 1),
        "{chk:?}"
    );
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("re-stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    assert!(names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")).is_empty());
    let pr = textsplit::promote(
        &pool,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("promote again");
    assert_eq!((pr.promoted, pr.failed), (1, 0), "{pr:?}");
    assert!(names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")).is_empty());
    let chk = textsplit::check(
        &pool,
        Some((&pub_gh, REPO)),
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
        CheckScope {
            public: true,
            github: true,
        },
    )
    .await
    .expect("check after re-split");
    assert!(chk.ok, "{chk:?}");
    let (_, sha) = recorded_tar(pool.clone()).await;

    // the month file catches up without uploading the text again
    let text_uploads = |gh: &FakeGh| gh.state().uploads.iter().filter(|(t, _)| t == TAG).count();
    let n = text_uploads(&pub_gh);
    let mut o = mirror_opts(&work, &root, Some(PRIV));
    o.months = vec![MONTH.to_owned()];
    mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("refresh");
    assert_eq!(text_uploads(&pub_gh), n);
    let month: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(work.join("months/2026-11.json")).expect("month file"),
    )
    .expect("json");
    assert_eq!(month["text"]["sha256"], sha.as_str());
    assert_eq!(f.app.len(), 64);
    let _ = std::fs::remove_dir_all(&root);
}

// ── one list of title-only kinds ───────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn sql_rust_and_shell_agree_on_the_title_only_kinds() {
    // the shell gate's list (runs without a database)
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../infra/v2/verify-archive.sh");
    if let Ok(s) = std::fs::read_to_string(&script) {
        let line = s
            .split("TITLE_ONLY=\"")
            .nth(1)
            .and_then(|r| r.split('"').next())
            .expect("TITLE_ONLY in verify-archive.sh");
        for k in lanka_core::docs_search::KINDS {
            let listed = line.contains(&format!("'{k}'"));
            assert_eq!(
                listed,
                lanka_core::docs_search::TITLE_ONLY_KINDS.contains(k),
                "verify-archive.sh and TITLE_ONLY_KINDS disagree on {k}"
            );
        }
        assert!(line.contains("kind IS NULL"));
    }
    with_database("split_kinds", |url: String| async move {
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        for k in lanka_core::docs_search::KINDS
            .iter()
            .map(|k| Some(*k))
            .chain([None])
        {
            let sql: String = sqlx::query_scalar("SELECT docs.required_text_scope($1)")
                .bind(k)
                .fetch_one(&pool)
                .await
                .expect("scope");
            assert_eq!(sql, textmirror::required_text_scope(k).as_str(), "{k:?}");
        }
        assert_eq!(textmirror::required_text_scope(None), Scope::Private);
    })
    .await;
}

// ── review fixes: text-verify --upload, a flaky private archive, a private
//    tarball replaced, a reclassification after the split ────────────────

fn verify_opts(root: &Path) -> CheckOptions {
    CheckOptions {
        collection: COLLECTION.to_owned(),
        months: vec![MONTH.to_owned()],
        work: root.join("work"),
        record_rows: true,
        upload: true,
        dry_run: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn text_verify_upload_puts_the_private_copy_first_or_replaces_nothing() {
    with_database("split_verify", run_verify_upload).await;
}

#[allow(clippy::too_many_lines)]
async fn run_verify_upload(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("verify");
    let store = FsStore::new(root.join("store"));
    // pre-S1: everything verified in the one public tarball, then classified
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0);
    classify(&pool).await;
    let old_tar = pub_gh.asset(TAG, "text-2026-11.tar.gz");

    // the scope rule of the sweep's last re-check: a title-only text verified
    // only in the public tarball may not be deleted; the public text may
    assert!(
        !textmirror::text_blob_safe_to_delete(&pool, &f.land)
            .await
            .expect("guard"),
        "title-only text verified only publicly passed the delete guard"
    );
    assert!(
        textmirror::text_blob_safe_to_delete(&pool, &f.app)
            .await
            .expect("guard")
    );
    // the public text's blob shared by a title-only row verified only
    // publicly: the row of the public kind alone would pass, the title-only
    // row's scope keeps the blob
    let share = |sha: String| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "UPDATE docs.files SET text_sha256 = $1, text_mirror_sha256 = $1
                  WHERE doc_id = 'gze-3002-01'",
            )
            .bind(sha)
            .execute(&pool)
            .await
            .expect("share");
        }
    };
    share(f.app.clone()).await;
    assert!(
        !textmirror::text_blob_safe_to_delete(&pool, &f.app)
            .await
            .expect("guard"),
        "a blob a title-only row needs passed the delete guard"
    );
    share(f.land.clone()).await;

    // a transient error confirming the private archive: the month fails, in
    // text-verify and in the archive job, and nothing public is replaced
    let priv_gh = FakeGh::private();
    priv_gh.state().private_check_fails = true;
    let err = textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &verify_opts(&root),
    )
    .await
    .expect_err("transient private check");
    assert!(format!("{err:#}").contains("could not confirm"), "{err:#}");
    let mut o = mirror_opts(&work, &root, Some(PRIV));
    o.months = vec![MONTH.to_owned()];
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("mirror report");
    assert_eq!(rep.failed, 1, "{rep:?}");
    assert_eq!(rep.text_private.held, 0, "held on a transient error");
    assert_eq!(pub_gh.asset(TAG, "text-2026-11.tar.gz"), old_tar);
    assert!(pub_gh.state().deleted_assets.is_empty());
    assert!(priv_gh.state().uploads.is_empty());
    priv_gh.state().private_check_fails = false;

    // the private upload fails: the public tarball is not replaced
    priv_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.tar.gz".to_owned());
    textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &verify_opts(&root),
    )
    .await
    .expect_err("private upload fails");
    assert_eq!(pub_gh.asset(TAG, "text-2026-11.tar.gz"), old_tar);
    assert!(pub_gh.state().deleted_assets.is_empty());
    priv_gh.state().fail_uploads.clear();

    // the private copy is verified, then the new public tarball fails to
    // upload after the old one was deleted: the public rows are unmarked
    // first, so the sweep keeps their text
    pub_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.tar.gz".to_owned());
    textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &verify_opts(&root),
    )
    .await
    .expect_err("public upload fails");
    assert!(
        !pub_gh
            .assets(TAG)
            .contains(&"text-2026-11.tar.gz".to_owned())
    );
    assert_eq!(scopes(&pool).await[0], row("gze-3001-01", None, false));
    assert!(
        !textmirror::text_blob_safe_to_delete(&pool, &f.app)
            .await
            .expect("guard"),
        "the public text's only tarball is gone, its blob may not be"
    );
    assert!(has_text(&store, &f.app).await);
    pub_gh.state().fail_uploads.clear();

    // the private copy is verified first, then the public tarball replaced
    let checked = textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &verify_opts(&root),
    )
    .await
    .expect("text-verify --upload");
    assert_eq!(checked[0].outcome, "uploaded", "{checked:?}");
    assert_eq!(
        (checked[0].title_only_private, checked[0].title_only_held),
        (4, 0)
    );
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 4);
    assert!(!public_text(&pub_gh).contains(SECRET));
    assert_eq!(
        scopes(&pool).await,
        [
            row("gze-3001-01", Some("public"), true),
            row("gze-3002-01", Some("private"), true),
            row("gze-3003-01", Some("private"), true),
            row("gze-3004-01", Some("private"), true),
            row("gze-3005-01", Some("private"), true),
        ]
    );
    assert!(
        textmirror::text_blob_safe_to_delete(&pool, &f.land)
            .await
            .expect("guard"),
        "verified privately: may go"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn text_verify_upload_without_a_private_archive_reads_title_only_text_back_first() {
    with_database("split_verify_held", run_verify_held).await;
}

async fn run_verify_held(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("verify-held");
    let store = FsStore::new(root.join("store"));
    // pre-S1: everything public, verified, and pruned from the store
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0);
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 5);
    store
        .put_cas(Ns::Text, Bytes::from_static(b"appointment of a secretary"))
        .await
        .expect("public text");
    classify(&pool).await;
    // the old public tarball is the only copy of the title-only text
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    routes.lock().expect("routes").insert(
        "/text-2026-11.tar.gz".to_owned(),
        blob(&pub_gh, TAG, "text-2026-11.tar.gz"),
    );
    sqlx::query("UPDATE docs.text_archives SET url = $1")
        .bind(format!("{base}/text-2026-11.tar.gz"))
        .execute(&pool)
        .await
        .expect("url");

    // the configured "private" archive is definitely public: the text is
    // held (read back into the store first), never uploaded there
    let not_private = FakeGh::default();
    let checked = textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(PrivateTarget {
            gh: &not_private as &dyn Gh,
            repo: PRIV,
        }),
        &verify_opts(&root),
    )
    .await
    .expect("text-verify --upload");
    assert_eq!(checked[0].outcome, "uploaded", "{checked:?}");
    assert_eq!(
        (checked[0].title_only_private, checked[0].title_only_held),
        (0, 4)
    );
    assert!(not_private.state().uploads.is_empty());
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(has_text(&store, sha).await, "{sha}: only copy lost");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reclassified_gazette_is_revisited_and_a_failed_private_replace_unmarks_first() {
    with_database("split_replace", run_replace).await;
}

#[allow(clippy::too_many_lines)]
async fn run_replace(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("replace");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, false).await;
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
    assert!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit")
            .is_empty()
    );
    let old_private = priv_gh.asset(TAG, "text-2026-11.tar.gz");

    // the appointment is reclassified into land acquisition after its month
    // was archived: the daily job (no --month) revisits the month
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    assert_eq!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit"),
        [MONTH]
    );
    // … and the new private tarball fails to upload after the old one was
    // deleted: no row stays marked verified against the deleted tarball
    priv_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.tar.gz".to_owned());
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
    .expect("mirror report");
    assert_eq!(rep.failed, 1, "{rep:?}");
    assert!(
        priv_gh
            .state()
            .deleted_assets
            .contains(&"text-2026-11.tar.gz".to_owned()),
        "the old private tarball was replaced"
    );
    assert!(
        !priv_gh
            .assets(TAG)
            .contains(&"text-2026-11.tar.gz".to_owned())
    );
    let private_marked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files WHERE text_mirror_scope = 'private'
            OR text_mirror_month IS NOT NULL AND text_mirror_scope IS NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("marks");
    assert_eq!(
        private_marked, 0,
        "rows still marked against a deleted tarball"
    );
    // the public tarball still holds the reclassified text: nothing public moved
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    // the sweep evicts none of the title-only texts
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 0, "{pruned:?}");
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown, &f.app] {
        assert!(has_text(&store, sha).await, "{sha}: evicted");
    }

    // the next daily run completes the move
    priv_gh.state().fail_uploads.clear();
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
    .expect("mirror again");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_ne!(priv_gh.asset(TAG, "text-2026-11.tar.gz").id, old_private.id);
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    assert!(names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")).is_empty());
    assert!(
        scopes(&pool)
            .await
            .iter()
            .all(|r| r.1.as_deref() == Some("private") && r.2)
    );
    assert!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit")
            .is_empty()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stage_that_replaces_a_private_tarball_keeps_the_text_it_unmarks() {
    with_database("split_restage", run_restage).await;
}

async fn run_restage(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("restage");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    classify(&pool).await;
    // the archive job records the private copy, then fails on the public
    // manifest: the full public tarball stays, recorded under the stable name
    pub_gh
        .state()
        .fail_uploads
        .insert("manifest-2026-11.jsonl".to_owned());
    let mut o = mirror_opts(&work, &root, Some(PRIV));
    o.months = vec![MONTH.to_owned()];
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("mirror report");
    assert_eq!(rep.failed, 1, "{rep:?}");
    pub_gh.state().fail_uploads.clear();
    // the sweep evicts the four texts verified privately (and the public one)
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 5, "{pruned:?}");
    assert!(!has_text(&store, &f.land).await);
    // the appointment is reclassified; the stage replaces the private tarball
    // (four texts read from the old public tarball) and its upload fails
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    priv_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.tar.gz".to_owned());
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage report");
    assert_eq!(st.totals.months_failed, 1, "{st:?}");
    assert!(
        !priv_gh
            .assets(TAG)
            .contains(&"text-2026-11.tar.gz".to_owned())
    );
    // the unmarked rows' text is in the store, not only in a deleted tarball
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(has_text(&store, sha).await, "{sha}: only copy lost");
    }
    let marked: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs.files WHERE text_mirror_scope = 'private'")
            .fetch_one(&pool)
            .await
            .expect("marks");
    assert_eq!(marked, 0);
    // the next stage completes
    priv_gh.state().fail_uploads.clear();
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    let _ = std::fs::remove_dir_all(&root);
}

// ── a gazette that leaves a tarball keeps its text ─────────────────────────

/// Every entry of the month's text tarball on `gh`: (name, text).
fn tar_texts(gh: &FakeGh) -> Vec<(String, String)> {
    tar_entries(&blob(gh, TAG, "text-2026-11.tar.gz"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gazette_moved_out_of_a_title_only_kind_keeps_its_evicted_text() {
    with_database("split_leave", run_leave).await;
}

#[allow(clippy::too_many_lines)]
async fn run_leave(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("leave");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, false).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let opts = mirror_opts(&work, &root, Some(PRIV));
    let daily = || {
        mirror::run_with_private(
            &pool,
            &pool,
            &store,
            COLLECTION,
            &opts,
            &pub_gh,
            Some(&priv_gh),
        )
    };
    let rep = daily().await.expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 4);

    // the land notice is verified in the private archive only, so the sweep
    // may evict it; its only copy is now the private tarball
    store
        .delete(Ns::Text, &textmirror::text_ref(&f.land).expect("ref").key)
        .await
        .expect("evict");
    sqlx::query("UPDATE docs.files SET text_local = false WHERE doc_id = 'gze-3002-01'")
        .execute(&pool)
        .await
        .expect("not local");
    // … then it is reclassified into a public kind, with no read of its text
    sqlx::query("UPDATE docs.documents SET kind = 'appointments' WHERE doc_id = 'gze-3002-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    assert_eq!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit"),
        [MONTH]
    );

    // the daily job replaces the private tarball without it: its text is
    // read back from the old private tarball first, then published
    let rep = daily().await.expect("mirror after the move");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert!(
        has_text(&store, &f.land).await,
        "the text that left was lost"
    );
    let land = format!("land of {SECRET} one");
    assert_eq!(
        tar_texts(&pub_gh),
        [
            (
                "gze-3001-01_en.txt".to_owned(),
                "appointment of a secretary".to_owned()
            ),
            ("gze-3002-01_en.txt".to_owned(), land.clone()),
        ]
    );
    assert_eq!(
        names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")),
        [
            "gze-3003-01_en.txt",
            "gze-3004-01_en.txt",
            "gze-3005-01_en.txt"
        ]
    );
    assert_eq!(
        scopes(&pool).await,
        [
            row("gze-3001-01", Some("public"), true),
            row("gze-3002-01", Some("public"), true),
            row("gze-3003-01", Some("private"), true),
            row("gze-3004-01", Some("private"), true),
            row("gze-3005-01", Some("private"), true),
        ]
    );
    assert!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit")
            .is_empty()
    );
    // verified: read back from the new public tarball once evicted again
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    routes.lock().expect("routes").insert(
        "/text-2026-11.tar.gz".to_owned(),
        blob(&pub_gh, TAG, "text-2026-11.tar.gz"),
    );
    sqlx::query("UPDATE docs.text_archives SET url = $1 WHERE scope = 'public'")
        .bind(format!("{base}/text-2026-11.tar.gz"))
        .execute(&pool)
        .await
        .expect("url");
    for sha in [&f.land, &f.app] {
        store
            .delete(Ns::Text, &textmirror::text_ref(sha).expect("ref").key)
            .await
            .expect("evict");
    }
    let got = textmirror::text_bytes(&pool, &store, &f.land)
        .await
        .expect("read back from the public tarball");
    assert_eq!(got.as_ref(), land.as_bytes());

    // the inverse still works: the appointment, evicted, moves to a
    // title-only kind and its text from the public tarball to the private one
    store
        .delete(Ns::Text, &textmirror::text_ref(&f.app).expect("ref").key)
        .await
        .expect("evict");
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    let rep = daily().await.expect("mirror after the inverse move");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert!(has_text(&store, &f.app).await);
    assert_eq!(
        tar_texts(&pub_gh),
        [("gze-3002-01_en.txt".to_owned(), land)]
    );
    assert_eq!(
        names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")),
        [
            "gze-3001-01_en.txt",
            "gze-3003-01_en.txt",
            "gze-3004-01_en.txt",
            "gze-3005-01_en.txt"
        ]
    );
    assert!(!public_text(&pub_gh).contains("appointment of a secretary"));
    assert_eq!(
        scopes(&pool).await[0],
        row("gze-3001-01", Some("private"), true)
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── the daily job never promotes a staged month ────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_job_leaves_a_staged_month_to_the_promote() {
    with_database("split_staged_skip", run_staged_skip).await;
}

async fn run_staged_skip(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("staged-skip");
    let store = FsStore::new(root.join("store"));
    five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    classify(&pool).await;
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    // staged, not promoted; then a gazette is reclassified
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    assert!(
        textmirror::months_to_resplit(&pool, COLLECTION, &[])
            .await
            .expect("resplit")
            .is_empty(),
        "a staged month is left to text-split"
    );
    let (deleted, renamed) = {
        let s = pub_gh.state();
        (s.deleted_assets.clone(), s.renamed_assets.clone())
    };
    let next = pub_gh.asset(TAG, "text-2026-11.next.tar.gz");
    let full = pub_gh.asset(TAG, "text-2026-11.tar.gz");
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, Some(PRIV)),
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("daily");
    assert_eq!(rep.failed, 0, "{rep:?}");
    let s = pub_gh.state();
    assert_eq!(
        s.deleted_assets, deleted,
        "the daily job deleted a public asset"
    );
    assert_eq!(
        s.renamed_assets, renamed,
        "the daily job renamed a public asset"
    );
    drop(s);
    assert_eq!(pub_gh.asset(TAG, "text-2026-11.next.tar.gz").id, next.id);
    assert_eq!(pub_gh.asset(TAG, "text-2026-11.tar.gz").id, full.id);
    let _ = std::fs::remove_dir_all(&root);
}

// ── a private copy that is not verified stops the public replace ───────────

#[tokio::test(flavor = "multi_thread")]
async fn a_title_only_text_not_verified_privately_stops_the_public_tarball() {
    with_database("split_unverified", run_unverified).await;
}

async fn run_unverified(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("unverified");
    let store = FsStore::new(root.join("store"));
    five(&pool, &store, false).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    // the private tarball uploads and verifies, but one member's mark does
    // not stick (as when its row changes between the build and the record)
    sqlx::raw_sql(
        "CREATE FUNCTION public.test_drop_private_mark() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.doc_id = 'gze-3002-01' AND NEW.text_mirror_scope = 'private' THEN
             NEW.text_mirror_verified_at := NULL;
           END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER test_drop_private_mark BEFORE UPDATE ON docs.files
           FOR EACH ROW EXECUTE FUNCTION public.test_drop_private_mark();",
    )
    .execute(&pool)
    .await
    .expect("trigger");
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, Some(PRIV)),
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("mirror report");
    assert_eq!(rep.failed, 1, "{rep:?}");
    assert!(
        rep.errors
            .iter()
            .any(|e| e.contains("not verified in the private archive")),
        "{:?}",
        rep.errors
    );
    assert!(
        priv_gh
            .assets(TAG)
            .contains(&"text-2026-11.tar.gz".to_owned())
    );
    assert!(
        !pub_gh
            .assets(TAG)
            .contains(&"text-2026-11.tar.gz".to_owned()),
        "the public tarball was published with a title-only text unverified"
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── the stage dry run counts every month's public text ─────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn the_stage_dry_run_counts_public_text_of_clean_months_too() {
    with_database("split_dry_totals", run_dry_totals).await;
}

async fn run_dry_totals(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("dry-totals");
    let store = FsStore::new(root.join("store"));
    five(&pool, &store, true).await;
    // a clean month: one public gazette in October
    gazette(
        &pool,
        &store,
        "gze-2901-01",
        Some("appointments"),
        "october text",
    )
    .await;
    sqlx::query("UPDATE docs.documents SET issued_on = '2026-10-05' WHERE doc_id = 'gze-2901-01'")
        .execute(&pool)
        .await
        .expect("october");
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    classify(&pool).await;
    let dry = textsplit::stage(&pool, &store, &pub_gh, REPO, None, &split_opts(&root, true))
        .await
        .expect("dry run");
    let t = &dry.totals;
    assert_eq!(
        (
            t.months,
            t.months_to_stage,
            t.months_clean,
            t.private_members,
            t.public_members
        ),
        (2, 1, 1, 4, 2),
        "{dry:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── re-staging a staged month (review round 4, B4) ─────────────────────────

/// Text assets (tarballs and manifests) a GitHub double lists, with their ids.
fn text_assets(gh: &FakeGh) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = gh
        .state()
        .releases
        .values()
        .flat_map(|r| &r.1)
        .filter(|a| a.name.starts_with("text-") || a.name.starts_with("manifest-"))
        .map(|a| (a.name.clone(), a.id))
        .collect();
    v.sort();
    v
}

async fn verified_scope(pool: &PgPool, doc: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT text_mirror_scope FROM docs.files
          WHERE doc_id = $1 AND text_mirror_verified_at IS NOT NULL",
    )
    .bind(doc)
    .fetch_optional(pool)
    .await
    .expect("scope")
    .flatten()
}

/// The reviewer's probe: a re-stage whose `.next` upload fails must not
/// delete the recorded `.next` tarball while its rows stay marked against it.
#[tokio::test(flavor = "multi_thread")]
async fn restaging_keeps_the_text_of_the_recorded_next_tarball_when_its_upload_fails() {
    with_database("split_probe_next", run_probe_next).await;
}

async fn run_probe_next(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("probe-next");
    let store = FsStore::new(root.join("store"));
    let _f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    classify(&pool).await;
    // a public text extracted after the old full tarball was built
    let t_new = gazette(
        &pool,
        &store,
        "gze-3006-01",
        Some("appointments"),
        "late public text",
    )
    .await;
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert!(
        !has_text(&store, &t_new).await,
        "evicted after .next verified"
    );
    assert!(
        !tar_entries(&blob(&pub_gh, TAG, "text-2026-11.tar.gz"))
            .iter()
            .any(|(_, t)| t == "late public text")
    );
    for d in ["gze-3002-01", "gze-3003-01", "gze-3004-01", "gze-3005-01"] {
        let sha: String =
            sqlx::query_scalar("SELECT text_sha256 FROM docs.files WHERE doc_id = $1")
                .bind(d)
                .fetch_one(&pool)
                .await
                .expect("sha");
        textmirror::text_bytes_with(&pool, &store, &sha, Some(&PrivateSource::Gh(&priv_gh)))
            .await
            .expect("hydrate private");
    }
    assert!(!has_text(&store, &t_new).await, "still evicted");
    // reclassify the appointment; re-stage; the .next upload fails
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    pub_gh
        .state()
        .fail_uploads
        .insert("text-2026-11.next.tar.gz".to_owned());
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage report");
    assert_eq!(st.totals.months_failed, 1, "{st:?}");
    let next_there = pub_gh
        .assets(TAG)
        .contains(&"text-2026-11.next.tar.gz".to_owned());
    let in_store = has_text(&store, &t_new).await;
    assert!(
        next_there || in_store,
        "late public text lost: .next deleted, not in store, not in stable tarball"
    );
    assert!(
        in_store,
        "the guard read it back from the recorded .next before deleting it"
    );
    assert_eq!(
        verified_scope(&pool, "gze-3006-01").await,
        None,
        "unmarked before the delete"
    );
    // the next stage rebuilds the month from the store
    pub_gh.state().fail_uploads.clear();
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("restage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")),
        ["gze-3006-01_en.txt"]
    );
    assert_eq!(
        verified_scope(&pool, "gze-3006-01").await.as_deref(),
        Some("public")
    );
    assert_eq!(
        verified_scope(&pool, "gze-3001-01").await.as_deref(),
        Some("private")
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A re-stage reads the evicted private text through the private archive's
/// GitHub client (the double), not the environment token.
#[tokio::test(flavor = "multi_thread")]
async fn restaging_reads_evicted_private_text_through_the_private_archive_client() {
    with_database("split_restage_priv", run_restage_private).await;
}

async fn run_restage_private(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("restage-priv");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    classify(&pool).await;
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(
        pruned.pruned, 5,
        "every text verified in its scope: evicted"
    );
    sqlx::query("UPDATE docs.documents SET kind = 'land_acquisition' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("reclassify");
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("restage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert!(names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")).is_empty());
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 5);
    for sha in [&f.land, &f.designation, &f.weekly, &f.unknown] {
        assert!(
            has_text(&store, sha).await,
            "{sha}: read back through the double"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

// ── the daily job leaves a staged month to --stage / --promote ─────────────

#[tokio::test(flavor = "multi_thread")]
async fn the_archive_job_leaves_a_staged_month_with_new_pdfs_to_the_text_split() {
    with_database("split_staged_daily", run_staged_daily).await;
}

async fn run_staged_daily(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("staged-daily");
    let store = FsStore::new(root.join("store"));
    five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    classify(&pool).await;
    textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    let (pub_before, priv_before) = (text_assets(&pub_gh), text_assets(&priv_gh));
    assert!(
        pub_before
            .iter()
            .any(|(n, _)| n == "text-2026-11.next.tar.gz")
    );

    // new PDFs arrive in the staged month: one public, one title-only
    let t_pub = gazette(
        &pool,
        &store,
        "gze-3007-01",
        Some("appointments"),
        "new public text",
    )
    .await;
    let t_priv = gazette(
        &pool,
        &store,
        "gze-3008-01",
        Some("land_acquisition"),
        &format!("new {SECRET} land"),
    )
    .await;
    let mut o = mirror_opts(&work, &root, Some(PRIV));
    o.months = vec![MONTH.to_owned()];
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("daily");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(rep.uploaded, 2, "the PDFs are mirrored");
    // no text asset replaced, deleted or added, public or private: no implicit promote
    assert_eq!(text_assets(&pub_gh), pub_before);
    assert_eq!(text_assets(&priv_gh), priv_before);
    assert!(!public_text(&pub_gh).contains("new public text"));
    // the new texts are held: unverified, never evicted
    for d in ["gze-3007-01", "gze-3008-01"] {
        assert_eq!(verified_scope(&pool, d).await, None, "{d}");
    }
    textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert!(
        has_text(&store, &t_pub).await && has_text(&store, &t_priv).await,
        "held"
    );
    // text-verify --upload leaves it too
    let checked = textmirror::check_months_with_private(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &CheckOptions {
            collection: COLLECTION.to_owned(),
            months: vec![MONTH.to_owned()],
            work: root.join("work"),
            record_rows: true,
            upload: true,
            dry_run: false,
        },
    )
    .await
    .expect("text-verify");
    assert_eq!(checked[0].outcome, "staged", "{checked:?}");
    assert_eq!(text_assets(&pub_gh), pub_before);

    // --stage re-stages the month with the new text
    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("restage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")),
        ["gze-3001-01_en.txt", "gze-3007-01_en.txt"]
    );
    assert!(
        names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz"))
            .contains(&"gze-3008-01_en.txt".to_owned())
    );
    assert!(!public_text(&pub_gh).contains("new PRIVATE-PERSON land"));
    assert_eq!(
        verified_scope(&pool, "gze-3007-01").await.as_deref(),
        Some("public")
    );
    assert_eq!(
        verified_scope(&pool, "gze-3008-01").await.as_deref(),
        Some("private")
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── a text leaving the public tarball for a reason that is not its kind ────

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_stops_being_ok_is_read_back_before_its_tarball_is_replaced() {
    with_database("split_unok", run_unok).await;
}

async fn run_unok(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("unok");
    let store = FsStore::new(root.join("store"));
    let f = five(&pool, &store, false).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let mut o = mirror_opts(&work, &root, Some(PRIV));
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 5);
    // the public tarball's URL is a local server that has nothing yet
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    sqlx::query("UPDATE docs.text_archives SET url = $1 WHERE scope = 'public'")
        .bind(format!("{base}/text-2026-11.tar.gz"))
        .execute(&pool)
        .await
        .expect("url");

    // the appointment's file stops being ok (not its kind): it leaves the
    // public tarball, which a new public gazette makes the job replace
    sqlx::query("UPDATE docs.files SET status = 'corrupt' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("corrupt");
    gazette(
        &pool,
        &store,
        "gze-3007-01",
        Some("appointments"),
        "another appointment",
    )
    .await;
    o.months = vec![MONTH.to_owned()];
    let tarballs = |gh: &FakeGh| -> Vec<(String, u64)> {
        text_assets(gh)
            .into_iter()
            .filter(|(n, _)| n.ends_with(".tar.gz"))
            .collect()
    };
    let before = tarballs(&pub_gh);

    // its text cannot be read back: the month fails before the tarball that
    // holds it is deleted
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("daily");
    assert_eq!(rep.failed, 1, "{rep:?}");
    assert!(
        rep.errors.iter().any(|e| e.contains("cannot be read back")),
        "{rep:?}"
    );
    assert_eq!(
        tarballs(&pub_gh),
        before,
        "the tarball is neither deleted nor replaced"
    );
    assert!(
        !pub_gh
            .state()
            .deleted_assets
            .iter()
            .any(|n| n.ends_with(".tar.gz")),
        "no tarball deleted"
    );
    assert_eq!(
        verified_scope(&pool, "gze-3001-01").await.as_deref(),
        Some("public"),
        "still marked"
    );

    // readable again: the text is put in the store, then the tarball replaced
    routes.lock().expect("routes").insert(
        "/text-2026-11.tar.gz".to_owned(),
        blob(&pub_gh, TAG, "text-2026-11.tar.gz"),
    );
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("daily again");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3007-01_en.txt"]
    );
    assert!(has_text(&store, &f.app).await, "kept in the store");
    assert_eq!(verified_scope(&pool, "gze-3001-01").await, None);
    textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert!(
        has_text(&store, &f.app).await,
        "never evicted while unverified"
    );
    // ok again: the next run archives it (the sweep evicted the other
    // appointment, which it reads back from the local server)
    routes.lock().expect("routes").insert(
        "/text-2026-11.tar.gz".to_owned(),
        blob(&pub_gh, TAG, "text-2026-11.tar.gz"),
    );
    sqlx::query("UPDATE docs.text_archives SET url = $1 WHERE scope = 'public'")
        .bind(format!("{base}/text-2026-11.tar.gz"))
        .execute(&pool)
        .await
        .expect("url");
    sqlx::query("UPDATE docs.files SET status = 'ok' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("ok again");
    let rep = mirror::run_with_private(
        &pool,
        &pool,
        &store,
        COLLECTION,
        &o,
        &pub_gh,
        Some(&priv_gh),
    )
    .await
    .expect("daily ok again");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.tar.gz")),
        ["gze-3001-01_en.txt", "gze-3007-01_en.txt"]
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── what a first stage leaves in the store ─────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_first_stage_writes_to_the_store_only_text_that_leaves_both_tarballs() {
    with_database("split_store", run_stage_store).await;
}

async fn text_local(pool: &PgPool, doc: &str) -> bool {
    sqlx::query_scalar("SELECT text_local FROM docs.files WHERE doc_id = $1 AND lang = 'en'")
        .bind(doc)
        .fetch_one(pool)
        .await
        .expect("text_local")
}

async fn run_stage_store(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("stage-store");
    let store = FsStore::new(root.join("store"));
    // the pre-S1 state on the server: one full public tarball, every text
    // evicted by the sweep before the gazettes were classified
    let f = five(&pool, &store, true).await;
    let (_bare, work) = make_repo(&root);
    let pub_gh = FakeGh::default();
    let priv_gh = FakeGh::private();
    let rep = mirror::run_with(
        &pool,
        &store,
        COLLECTION,
        &mirror_opts(&work, &root, None),
        &pub_gh,
    )
    .await
    .expect("legacy mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    let pruned = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, 5);
    classify(&pool).await;
    // a public file that is no longer ok leaves both new tarballs
    sqlx::query("UPDATE docs.files SET status = 'corrupt' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("corrupt");

    let st = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("stage");
    assert_eq!(st.totals.months_staged, 1, "{st:?}");
    assert_eq!(names(&blob(&priv_gh, TAG, "text-2026-11.tar.gz")).len(), 4);

    // a title-only text moved to the private tarball: verified there, not
    // written to the store
    for (doc, sha) in [
        ("gze-3002-01", &f.land),
        ("gze-3003-01", &f.designation),
        ("gze-3004-01", &f.weekly),
        ("gze-3005-01", &f.unknown),
    ] {
        assert_eq!(
            verified_scope(&pool, doc).await.as_deref(),
            Some("private"),
            "{doc}"
        );
        assert!(!has_text(&store, sha).await, "{doc}: not written locally");
    }
    // the text that leaves both tarballs is kept, and marked local so the
    // sweep can evict it once it is verified again
    assert_eq!(verified_scope(&pool, "gze-3001-01").await, None);
    assert!(has_text(&store, &f.app).await, "kept in the store");
    assert!(text_local(&pool, "gze-3001-01").await, "marked local");

    // ok again: the re-stage archives it in the `.next` tarball and the
    // sweep evicts the kept copy
    sqlx::query("UPDATE docs.files SET status = 'ok' WHERE doc_id = 'gze-3001-01'")
        .execute(&pool)
        .await
        .expect("ok again");
    let again = textsplit::stage(
        &pool,
        &store,
        &pub_gh,
        REPO,
        Some(priv_target(&priv_gh)),
        &split_opts(&root, false),
    )
    .await
    .expect("re-stage");
    assert_eq!(again.totals.months_staged, 1, "{again:?}");
    assert_eq!(
        names(&blob(&pub_gh, TAG, "text-2026-11.next.tar.gz")),
        ["gze-3001-01_en.txt"]
    );
    assert_eq!(
        verified_scope(&pool, "gze-3001-01").await.as_deref(),
        Some("public")
    );
    textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune again");
    assert!(!has_text(&store, &f.app).await, "evicted once verified");
    let _ = std::fs::remove_dir_all(&root);
}

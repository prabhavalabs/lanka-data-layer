//! Gazette text and dataset source files on GitHub (ADR 0029) against a real
//! Postgres, a temporary bare git repository and an in-memory GitHub.
//!
//! Gated like `pg_docs_mirror.rs`: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.
//!
//! Covered: a month's text becomes verified exactly when GitHub's digest of the
//! tarball matched the tarball built from our blobs; an existing release is
//! recognised (and a different one is not); text prune deletes only verified,
//! unshared blobs; the text read-through downloads the month's tarball,
//! verifies it and every member, and refuses a tampered one; source artifacts
//! are published only for allowlisted licences and active sources, verified, recorded, committed,
//! pruned only when verified and unshared, and read back verified.

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use common::{COLLECTION, FakeGh, git, make_repo, seed_doc, seed_file, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, PruneOptions};
use lanka_ingest::docs::textmirror::{self, CheckOptions};
use lanka_ingest::srcarchive::mirror::{self as srcmirror, SourcesOptions};
use lanka_ingest::srcarchive::{prune as srcprune, readthrough as srcrt};
use lanka_store::{BlobStore, FsStore, Ns};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REPO: &str = "test-org/archive";
const SRC_REPO: &str = "test-org/archive-sources";

fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// A tiny HTTP server: `GET <path>` answers 302 to `/blob<path>`, which serves
/// the bytes registered for `<path>` (like a release-asset URL).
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
                let resp = if let Some(real) = path.strip_prefix("/blob") {
                    match routes.lock().expect("routes").get(real).cloned() {
                        Some(body) => {
                            let mut r = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            )
                            .into_bytes();
                            r.extend_from_slice(&body);
                            r
                        }
                        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    }
                } else {
                    format!("HTTP/1.1 302 Found\r\nLocation: /blob{path}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .into_bytes()
                };
                let _ = s.write_all(&resp).await;
            });
        }
    });
    format!("http://{addr}")
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-archive-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("work")).expect("scratch");
    d
}

/// A document with one English file whose PDF and text are in the store.
async fn archived(
    pool: &PgPool,
    store: &FsStore,
    doc: &str,
    number: &str,
    issued: &str,
    pdf: &'static [u8],
    text: &'static str,
) -> String {
    seed_doc(pool, doc, number, issued).await;
    seed_file(pool, doc, "en", "pending").await;
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(pdf))
        .await
        .expect("raw");
    let (t, _) = store
        .put_cas(Ns::Text, Bytes::from_static(text.as_bytes()))
        .await
        .expect("text");
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', sha256 = $2, bytes = $3, pages = 2,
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

fn mirror_opts(work: &std::path::Path, root: &std::path::Path) -> MirrorOptions {
    let mut o = MirrorOptions::new(work);
    o.github_repo = REPO.to_owned();
    o.clone_url = Some(root.join("remote.git").to_string_lossy().into_owned());
    o.concurrency = 2;
    o.work_dir = Some(root.join("work"));
    o
}

// ── gazette text ───────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn text_is_verified_pruned_only_when_provable_and_read_back_verified() {
    with_database("archtext", run_text).await;
}

#[allow(clippy::too_many_lines)]
async fn run_text(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("text");
    let store = FsStore::new(root.join("store"));

    let t1 = archived(
        &pool,
        &store,
        "gze-2000-01",
        "2000",
        "2026-09-03",
        b"%PDF one",
        "page one\u{c}page two",
    )
    .await;
    let t2 = archived(
        &pool,
        &store,
        "gze-2001-01",
        "2001",
        "2026-09-20",
        b"%PDF two",
        "second gazette text",
    )
    .await;
    // the same text in another month: shared across two files
    let t3 = archived(
        &pool,
        &store,
        "gze-2002-01",
        "2002",
        "2026-10-02",
        b"%PDF three",
        "second gazette text",
    )
    .await;
    assert_eq!(t2, t3);
    let (bare, work) = make_repo(&root);
    let _ = bare;
    let gh = FakeGh::default();
    let opts = mirror_opts(&work, &root);

    // ── only September is mirrored: its text is verified, October's is not ──
    let mut sep = opts.clone();
    sep.months = vec!["2026-09".to_owned()];
    let rep = mirror::run_with(&pool, &store, COLLECTION, &sep, &gh)
        .await
        .expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    let verified: Vec<(String, bool)> = sqlx::query_as(
        "SELECT doc_id, text_mirror_verified_at IS NOT NULL FROM docs.files ORDER BY doc_id",
    )
    .fetch_all(&pool)
    .await
    .expect("rows");
    assert_eq!(
        verified,
        [
            ("gze-2000-01".to_owned(), true),
            ("gze-2001-01".to_owned(), true),
            ("gze-2002-01".to_owned(), false)
        ]
    );
    let (tar_sha, tar_bytes, files): (String, i64, i32) = sqlx::query_as(
        "SELECT sha256, bytes, files FROM docs.text_archives WHERE month = '2026-09'",
    )
    .fetch_one(&pool)
    .await
    .expect("archive");
    let on_github = gh.asset("text-2026-09", "text-2026-09.tar.gz");
    assert_eq!(
        on_github.digest.as_deref(),
        Some(format!("sha256:{tar_sha}").as_str())
    );
    assert_eq!(
        (on_github.size, files),
        (u64::try_from(tar_bytes).expect("bytes"), 2)
    );

    // ── prune: nothing is deleted in a dry run; the shared text stays because
    //    one of its two files is not verified ──
    let dry = textmirror::prune(&pool, &store, COLLECTION, &[], None, true)
        .await
        .expect("dry");
    assert_eq!((dry.candidates, dry.pruned), (1, 1), "{dry:?}");
    assert!(
        store
            .exists(Ns::Text, &textmirror::text_ref(&t1).expect("ref").key)
            .await
            .expect("exists")
    );
    let rep = textmirror::prune(&pool, &store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!((rep.pruned, rep.errors.len()), (1, 0), "{rep:?}");
    let r1 = textmirror::text_ref(&t1).expect("ref");
    let r2 = textmirror::text_ref(&t2).expect("ref");
    assert!(
        !store.exists(Ns::Text, &r1.key).await.expect("exists"),
        "verified, unshared: pruned"
    );
    assert!(
        store.exists(Ns::Text, &r2.key).await.expect("exists"),
        "shared with an unverified file: kept"
    );
    let local: Vec<(String, bool)> =
        sqlx::query_as("SELECT doc_id, text_local FROM docs.files ORDER BY doc_id")
            .fetch_all(&pool)
            .await
            .expect("local");
    assert_eq!(
        local,
        [
            ("gze-2000-01".to_owned(), false),
            ("gze-2001-01".to_owned(), true),
            ("gze-2002-01".to_owned(), true)
        ]
    );

    // ── the read-through: the tarball is served by a local HTTP server ──
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    let tar_path = "/releases/text-2026-09.tar.gz".to_owned();
    // the bytes GitHub holds: rebuild them from a second store holding the same text
    let good = {
        let w = root.join("rebuild");
        let docs = mirror::load_docs(
            &pool,
            &lanka_ingest::docs::harvest::load_collection(&pool, COLLECTION)
                .await
                .expect("col"),
            "2026-09-01".parse().expect("date"),
            "2026-10-01".parse().expect("date"),
        )
        .await
        .expect("docs");
        // t1 is pruned from `store`: building reads it back, so serve first the
        // good bytes from a store copy
        let copy = FsStore::new(root.join("store-copy"));
        copy.put_cas(Ns::Text, Bytes::from_static(b"page one\x0cpage two"))
            .await
            .expect("copy");
        copy.put_cas(Ns::Text, Bytes::from_static(b"second gazette text"))
            .await
            .expect("copy");
        let b = textmirror::build_archive(
            &pool,
            &copy,
            &docs,
            "2026-09",
            &w,
            textmirror::Scope::Public,
        )
        .await
        .expect("build")
        .expect("some");
        let bytes = std::fs::read(&b.path).expect("tar");
        assert_eq!(b.sha256, tar_sha, "the tarball is reproducible");
        bytes
    };
    sqlx::query("UPDATE docs.text_archives SET url = $1 WHERE month = '2026-09'")
        .bind(format!("{base}{tar_path}"))
        .execute(&pool)
        .await
        .expect("url");

    // a tampered tarball (right size, wrong bytes) is refused: nothing is cached
    let mut bad = good.clone();
    let last = bad.len() - 1;
    bad[last] ^= 0xff;
    routes.lock().expect("routes").insert(tar_path.clone(), bad);
    let err = textmirror::text_bytes(&pool, &store, &t1)
        .await
        .expect_err("tampered");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(!store.exists(Ns::Text, &r1.key).await.expect("exists"));

    routes.lock().expect("routes").insert(tar_path, good);
    let got = textmirror::text_bytes(&pool, &store, &t1)
        .await
        .expect("read-through");
    assert_eq!(got.as_ref(), "page one\u{c}page two".as_bytes());
    assert!(
        store.exists(Ns::Text, &r1.key).await.expect("exists"),
        "cached"
    );
    let local: bool =
        sqlx::query_scalar("SELECT text_local FROM docs.files WHERE doc_id = 'gze-2000-01'")
            .fetch_one(&pool)
            .await
            .expect("local");
    assert!(local, "the row says the blob is back");

    // a text that no verified tarball holds cannot be read through
    store.delete(Ns::Text, &r2.key).await.expect("delete");
    sqlx::query("UPDATE docs.files SET text_mirror_verified_at = NULL, text_mirror_month = NULL, text_mirror_sha256 = NULL WHERE doc_id = 'gze-2001-01'")
        .execute(&pool)
        .await
        .expect("unverify");
    let err = textmirror::text_bytes(&pool, &store, &t2)
        .await
        .expect_err("unverified");
    assert!(
        format!("{err:#}").contains("verified GitHub tarball"),
        "{err:#}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn existing_text_releases_are_recognised_and_a_different_one_is_not() {
    with_database("archrecog", run_recognise).await;
}

async fn run_recognise(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("recog");
    let store = FsStore::new(root.join("store"));
    archived(
        &pool,
        &store,
        "gze-2000-01",
        "2000",
        "2022-03-03",
        b"%PDF one",
        "march text",
    )
    .await;
    archived(
        &pool,
        &store,
        "gze-2001-01",
        "2001",
        "2022-03-20",
        b"%PDF two",
        "more march text",
    )
    .await;
    let (_bare, work) = make_repo(&root);
    let gh = FakeGh::default();
    let opts = mirror_opts(&work, &root);
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");

    // forget what the database knows: the release exists, the rows do not
    // say it is verified (the state of releases published before ADR 0029)
    sqlx::query("UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL, text_mirror_verified_at = NULL")
        .execute(&pool)
        .await
        .expect("forget");
    sqlx::query("DELETE FROM docs.text_archives")
        .execute(&pool)
        .await
        .expect("forget");
    let uploads_before = gh.state().uploads.len();
    let o = CheckOptions {
        collection: COLLECTION.to_owned(),
        months: vec!["2022-03".to_owned()],
        work: root.join("work"),
        record_rows: true,
        upload: false,
        dry_run: true,
    };

    // dry run: recognised, nothing recorded
    let r = textmirror::check_months(&pool, &store, &gh, REPO, &o)
        .await
        .expect("dry");
    assert_eq!(r[0].outcome, "recognised", "{r:?}");
    assert_eq!(r[0].recorded, 0);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files WHERE text_mirror_verified_at IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("n");
    assert_eq!(n, 0);

    // real: recorded, nothing uploaded
    let r = textmirror::check_months(
        &pool,
        &store,
        &gh,
        REPO,
        &CheckOptions {
            dry_run: false,
            ..o.clone()
        },
    )
    .await
    .expect("check");
    assert_eq!(
        (r[0].outcome.as_str(), r[0].recorded),
        ("recognised", 2),
        "{r:?}"
    );
    assert_eq!(
        gh.state().uploads.len(),
        uploads_before,
        "recognition uploads nothing"
    );
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files WHERE text_mirror_verified_at IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("n");
    assert_eq!(n, 2);

    // a file whose text changed locally no longer matches the release: not
    // recorded (and with --upload the release is replaced and then recorded)
    sqlx::query("UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL, text_mirror_verified_at = NULL")
        .execute(&pool)
        .await
        .expect("forget");
    sqlx::query("DELETE FROM docs.text_archives")
        .execute(&pool)
        .await
        .expect("forget");
    let (t, _) = store
        .put_cas(Ns::Text, Bytes::from_static(b"re-extracted differently"))
        .await
        .expect("text");
    sqlx::query("UPDATE docs.files SET text_sha256 = $1 WHERE doc_id = 'gze-2000-01'")
        .bind(t.hex())
        .execute(&pool)
        .await
        .expect("change");
    let r = textmirror::check_months(
        &pool,
        &store,
        &gh,
        REPO,
        &CheckOptions {
            dry_run: false,
            ..o.clone()
        },
    )
    .await
    .expect("mismatch");
    assert_eq!(
        (r[0].outcome.as_str(), r[0].recorded),
        ("mismatch", 0),
        "{r:?}"
    );
    assert!(!r[0].tarball_matches);
    let r = textmirror::check_months(
        &pool,
        &store,
        &gh,
        REPO,
        &CheckOptions {
            dry_run: false,
            upload: true,
            ..o.clone()
        },
    )
    .await
    .expect("upload");
    assert_eq!(
        (r[0].outcome.as_str(), r[0].recorded),
        ("uploaded", 2),
        "{r:?}"
    );
    let on_github = gh.asset("text-2022-03", "text-2022-03.tar.gz");
    let (tar_sha,): (String,) =
        sqlx::query_as("SELECT sha256 FROM docs.text_archives WHERE month = '2022-03'")
            .fetch_one(&pool)
            .await
            .expect("sha");
    assert_eq!(
        on_github.digest.as_deref(),
        Some(format!("sha256:{tar_sha}").as_str())
    );

    // a month with text but no release: reported, and looking creates nothing
    archived(
        &pool,
        &store,
        "gze-2002-01",
        "2002",
        "2022-05-03",
        b"%PDF may",
        "may text",
    )
    .await;
    let created = gh.state().created_releases.len();
    let r = textmirror::check_months(
        &pool,
        &store,
        &gh,
        REPO,
        &CheckOptions {
            months: vec!["2022-05".to_owned()],
            dry_run: false,
            ..o.clone()
        },
    )
    .await
    .expect("no release");
    assert_eq!(
        (r[0].outcome.as_str(), r[0].recorded),
        ("no_release", 0),
        "{r:?}"
    );
    assert_eq!(
        gh.state().created_releases.len(),
        created,
        "no release was created by looking"
    );

    // a month with no release: nothing to recognise
    let r = textmirror::check_months(
        &pool,
        &store,
        &gh,
        REPO,
        &CheckOptions {
            months: vec!["2022-04".to_owned()],
            dry_run: true,
            ..o
        },
    )
    .await
    .expect("none");
    assert_eq!(r[0].outcome, "no_text");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_text_flag_runs_with_the_pdf_prune() {
    with_database("archflag", run_flag).await;
}

async fn run_flag(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("flag");
    let store = FsStore::new(root.join("store"));
    let t = archived(
        &pool,
        &store,
        "gze-2000-01",
        "2000",
        "2026-09-03",
        b"%PDF one",
        "one text",
    )
    .await;
    let (_bare, work) = make_repo(&root);
    let gh = FakeGh::default();
    let rep = mirror::run_with(&pool, &store, COLLECTION, &mirror_opts(&work, &root), &gh)
        .await
        .expect("mirror");
    assert_eq!(rep.failed, 0);
    // without the flag the text is never touched
    let rep = prune::run(&pool, &store, COLLECTION, &PruneOptions::default())
        .await
        .expect("prune");
    assert!(rep.text.is_none() && rep.pruned == 1, "{rep:?}");
    assert!(
        store
            .exists(Ns::Text, &textmirror::text_ref(&t).expect("ref").key)
            .await
            .expect("exists")
    );
    // text only
    let rep = prune::run(
        &pool,
        &store,
        COLLECTION,
        &PruneOptions {
            text: true,
            skip_pdf: true,
            ..PruneOptions::default()
        },
    )
    .await
    .expect("prune");
    assert_eq!(rep.pruned, 0, "no PDF is considered");
    assert_eq!(rep.text.as_ref().map(|t| t.pruned), Some(1), "{rep:?}");
    assert!(
        !store
            .exists(Ns::Text, &textmirror::text_ref(&t).expect("ref").key)
            .await
            .expect("exists")
    );
    let _ = std::fs::remove_dir_all(&root);
}

// ── dataset source files ───────────────────────────────────────────────────

async fn seed_source(
    pool: &PgPool,
    id: &str,
    licence: &str,
    status: &str,
    redistribution: &str,
    nc: bool,
) {
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ($1, $2::catalog.licence_status, $3, $4) ON CONFLICT (id) DO NOTHING",
    )
    .bind(licence)
    .bind(status)
    .bind(redistribution)
    .bind(nc)
    .execute(pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
            cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ($1, 'The Publisher', $2, 'https://example.org', 'csv', 'https://example.org/x', 'none', $3,
            'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', $4, '\\x00')",
    )
    .bind(id)
    .bind(format!("Title of {id}"))
    .bind(licence)
    .bind(serde_json::json!({"licence": {"id": licence, "attribution": format!("Attribution of {id}")}}))
    .execute(pool)
    .await
    .expect("source");
}

async fn seed_artifact(
    pool: &PgPool,
    store: &FsStore,
    source: &str,
    url: &str,
    data: &'static [u8],
) -> (i64, String) {
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(data))
        .await
        .expect("raw");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, archive_path)
         VALUES ($1, $2, $3, now(), $4, 'text/csv', $5) RETURNING id",
    )
    .bind(b.sha256.as_slice())
    .bind(source)
    .bind(url)
    .bind(i64::try_from(data.len()).expect("len"))
    .bind(b.rel_path())
    .fetch_one(pool)
    .await
    .expect("artifact");
    (id, b.hex())
}

#[tokio::test(flavor = "multi_thread")]
async fn only_allowlisted_sources_are_published_verified_pruned_safely_and_read_back() {
    with_database("archsrc", run_sources).await;
}

#[allow(clippy::too_many_lines)]
async fn run_sources(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("src");
    let store = FsStore::new(root.join("store"));

    seed_source(
        &pool,
        "open-data",
        "cc-by-4.0",
        "attribution",
        "bulk",
        false,
    )
    .await;
    seed_source(&pool, "odbl-data", "odbl-1.0", "attribution", "bulk", false).await;
    seed_source(
        &pool,
        "gov-data",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    seed_source(&pool, "nc-data", "cc-by-nc-4.0", "restricted", "link", true).await;
    let a1: &[u8] = b"col\n1\n2\n";
    let a2: &[u8] = b"col\n3\n4\n5\n";
    let a3: &[u8] = b"osm bytes";
    let g1: &[u8] = b"government file, permission unclear";
    let n1: &[u8] = b"non-commercial file";
    let shared: &[u8] = b"%PDF a gazette that is also an artifact";
    let (id1, sha1) = seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/dl/Data File.csv?v=1",
        a1,
    )
    .await;
    let (_id2, _) = seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/dl/Data File.csv?v=2",
        a2,
    )
    .await;
    let (_id3, _) = seed_artifact(
        &pool,
        &store,
        "odbl-data",
        "https://example.org/x/extract.osm.pbf",
        a3,
    )
    .await;
    let (_, shag) = seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/gazette.pdf",
        shared,
    )
    .await;
    seed_artifact(&pool, &store, "gov-data", "https://example.org/g.csv", g1).await;
    seed_artifact(&pool, &store, "nc-data", "https://example.org/n.csv", n1).await;
    // a source dropped from the registry: registry sync marks it retired, and
    // its files are neither planned nor mirrored again
    seed_source(
        &pool,
        "gone-data",
        "cc-by-4.0",
        "attribution",
        "bulk",
        false,
    )
    .await;
    let r1: &[u8] = b"file of a retired source";
    seed_artifact(&pool, &store, "gone-data", "https://example.org/r.csv", r1).await;
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id = 'gone-data'")
        .execute(&pool)
        .await
        .expect("retire");
    // one artifact is also a gazette PDF: the gazette archive owns it
    seed_doc(&pool, "gze-9000-01", "9000", "2026-01-02").await;
    seed_file(&pool, "gze-9000-01", "en", "pending").await;
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', sha256 = $1, bytes = 10 WHERE doc_id = 'gze-9000-01'",
    )
    .bind(&shag)
    .execute(&pool)
    .await
    .expect("shared");

    // ── the plan: counts and bytes per licence bucket ──
    let (rows, excluded) = srcmirror::load(&pool, &[]).await.expect("load");
    let plan = srcmirror::plan(&rows, excluded);
    assert_eq!(
        (
            plan.allowed_artifacts,
            plan.denied_artifacts,
            plan.excluded_other_archive
        ),
        (3, 2, 1),
        "{plan:?}"
    );
    assert_eq!(plan.retired_artifacts, 1, "{plan:?}");
    assert_eq!(plan.allowed["CC BY family"].artifacts, 2);
    assert_eq!(plan.allowed["ODbL"].bytes, a3.len() as u64);
    assert!(plan.denied.contains_key("permission unclear (kept local)"));
    assert!(plan.denied.contains_key("non-commercial / no-derivatives"));

    let (bare, work) = make_repo(&root);
    let mut opts = SourcesOptions::new(&work);
    opts.github_repo = SRC_REPO.to_owned();
    opts.clone_url = Some(bare.to_string_lossy().into_owned());
    let gh = FakeGh::default();

    // dry run: reads GitHub, changes nothing
    let mut dry = opts.clone();
    dry.dry_run = true;
    let rep = srcmirror::run_with(&pool, &store, &dry, &gh)
        .await
        .expect("dry");
    assert_eq!(
        (rep.selected, rep.would_upload, rep.uploaded),
        (3, 3, 0),
        "{rep:?}"
    );
    assert!(gh.state().uploads.is_empty() && gh.state().created_releases.is_empty());

    // real run
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("run");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (3, 0, 0),
        "{rep:?}"
    );
    let names = gh.assets("open-data");
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.iter().all(|n| n.contains("Data_File")), "{names:?}");
    assert!(
        names.contains(&format!("{}-Data_File.csv", &sha1[..12])),
        "{names:?}"
    );
    assert_eq!(gh.assets("odbl-data").len(), 1);
    assert!(gh.assets("gov-data").is_empty() && gh.assets("nc-data").is_empty());
    assert!(
        gh.assets("gone-data").is_empty(),
        "a retired source is not mirrored"
    );
    assert!(gh.asset("open-data", &names[0]).digest.is_some());
    let row: (Option<String>, Option<String>, bool, bool) = sqlx::query_as(
        "SELECT mirror_url, mirror_asset, mirror_verified_at IS NOT NULL, local FROM ops.artifacts WHERE id = $1",
    )
    .bind(id1)
    .fetch_one(&pool)
    .await
    .expect("row");
    assert_eq!(
        row.0.as_deref(),
        Some(
            format!(
                "https://github.com/{SRC_REPO}/releases/download/open-data/{}-Data_File.csv",
                &sha1[..12]
            )
            .as_str()
        )
    );
    assert!(row.2 && row.3);
    let unverified: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ops.artifacts WHERE mirror_verified_at IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(
        unverified, 3,
        "the unclear, non-commercial and gazette-shared artifacts are never recorded"
    );

    // the metadata, README and NOTICE are committed
    let meta = std::fs::read_to_string(work.join("metadata/open-data.jsonl")).expect("metadata");
    assert_eq!(meta.lines().count(), 2);
    let first: serde_json::Value =
        serde_json::from_str(meta.lines().next().expect("line")).expect("json");
    assert_eq!(first["licence"], "cc-by-4.0");
    assert!(
        first["url"].as_str().expect("url").starts_with(
            "https://github.com/test-org/archive-sources/releases/download/open-data/"
        )
    );
    let notice = std::fs::read_to_string(work.join("NOTICE.md")).expect("notice");
    assert!(
        notice.contains("Attribution of open-data") && notice.contains("odbl-data"),
        "{notice}"
    );
    assert!(!notice.contains("gov-data") && !notice.contains("nc-data"));
    assert!(work.join(".github/workflows/verify.yml").exists());
    assert_eq!(
        git(&bare, &["rev-list", "--count", "main"]).trim(),
        "3",
        "one commit per source"
    );

    // idempotent: a second run has nothing to do
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("again");
    assert_eq!((rep.selected, rep.uploaded), (0, 0), "{rep:?}");

    // naming a retired source is refused, not silently empty
    let mut only_gone = opts.clone();
    only_gone.sources = vec!["gone-data".to_owned()];
    let err = srcmirror::run_with(&pool, &store, &only_gone, &gh)
        .await
        .expect_err("retired source");
    assert!(format!("{err:#}").contains("retired"), "{err:#}");

    // ── a source retired after its files were published keeps its credit ──
    // Its release assets stay public, so the README and NOTICE rebuilt by the
    // next commit (for any other source) must still attribute it.
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id = 'odbl-data'")
        .execute(&pool)
        .await
        .expect("retire odbl");
    let a4: &[u8] = b"col\n6\n7\n8\n9\n";
    seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/dl/Data File.csv?v=3",
        a4,
    )
    .await;
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("after retire");
    assert_eq!((rep.selected, rep.uploaded), (1, 1), "{rep:?}");
    assert_eq!(gh.assets("open-data").len(), 3);
    assert_eq!(
        gh.assets("odbl-data").len(),
        1,
        "the retired source's asset stays"
    );
    assert_eq!(
        git(&bare, &["rev-list", "--count", "main"]).trim(),
        "4",
        "the new file was committed"
    );
    let notice = std::fs::read_to_string(work.join("NOTICE.md")).expect("notice");
    assert!(
        notice.contains("## open-data") && notice.contains("## odbl-data"),
        "a retired source with published files keeps its attribution: {notice}"
    );
    let readme = std::fs::read_to_string(work.join("README.md")).expect("readme");
    assert!(
        readme.contains("[odbl-data](metadata/odbl-data.jsonl)"),
        "{readme}"
    );
    let odbl_meta =
        std::fs::read_to_string(work.join("metadata/odbl-data.jsonl")).expect("odbl metadata");
    assert_eq!(odbl_meta.lines().count(), 1, "its asset is still listed");

    // ── prune: dry run first; only verified, unshared blobs go ──
    let dry = srcprune::run(
        &pool,
        &store,
        &srcprune::PruneOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .await
    .expect("dry");
    assert_eq!((dry.candidates, dry.pruned), (4, 4), "{dry:?}");
    assert!(
        store
            .exists(
                Ns::Raw,
                &lanka_ingest::docs::files::blob_ref(&sha1, 0)
                    .expect("ref")
                    .key
            )
            .await
            .expect("exists")
    );
    let rep = srcprune::run(&pool, &store, &srcprune::PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!((rep.pruned, rep.errors.len()), (4, 0), "{rep:?}");
    let blob1 = lanka_ingest::docs::files::blob_ref(&sha1, 0).expect("ref");
    assert!(!store.exists(Ns::Raw, &blob1.key).await.expect("exists"));
    // the unclear, non-commercial and gazette-shared blobs are untouched
    for d in [g1, n1, shared] {
        let r = lanka_ingest::docs::files::blob_ref(&sha(d), 0).expect("ref");
        assert!(
            store.exists(Ns::Raw, &r.key).await.expect("exists"),
            "{d:?} must stay"
        );
    }
    let local: bool = sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE id = $1")
        .bind(id1)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(!local);

    // ── the read-through: served by a local HTTP server, verified ──
    let routes: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let base = serve(Arc::clone(&routes)).await;
    sqlx::query("UPDATE ops.artifacts SET mirror_url = $2 WHERE id = $1")
        .bind(id1)
        .bind(format!("{base}/open-data/a1.csv"))
        .execute(&pool)
        .await
        .expect("url");
    routes
        .lock()
        .expect("routes")
        .insert("/open-data/a1.csv".to_owned(), b"col\n9\n9\n".to_vec());
    let err = srcrt::raw_bytes(&pool, &store, &sha1)
        .await
        .expect_err("wrong bytes");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(!store.exists(Ns::Raw, &blob1.key).await.expect("exists"));
    routes
        .lock()
        .expect("routes")
        .insert("/open-data/a1.csv".to_owned(), a1.to_vec());
    let bytes = srcrt::raw_bytes(&pool, &store, &sha1)
        .await
        .expect("read-through");
    assert_eq!(bytes.as_ref(), a1);
    let local: bool = sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE id = $1")
        .bind(id1)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(local);
    // an artifact that was never mirrored and is gone from the store is an error, not a refetch
    let r = lanka_ingest::docs::files::blob_ref(&sha(g1), 0).expect("ref");
    store.delete(Ns::Raw, &r.key).await.expect("delete");
    let err = srcrt::raw_bytes(&pool, &store, &sha(g1))
        .await
        .expect_err("gone");
    assert!(
        format!("{err:#}").contains("neither in the store nor verified"),
        "{err:#}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_is_chunked_under_the_asset_limit_and_one_bad_blob_fails_only_itself() {
    with_database("archchunk", run_source_chunks).await;
}

async fn run_source_chunks(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("chunk");
    let store = FsStore::new(root.join("store"));
    seed_source(&pool, "big", "cc0-1.0", "open", "bulk", false).await;
    let datas: [&'static [u8]; 4] = [b"one", b"two two", b"three three three", b"four"];
    let mut ids = Vec::new();
    for (i, d) in datas.iter().enumerate() {
        ids.push(
            seed_artifact(
                &pool,
                &store,
                "big",
                &format!("https://example.org/f{i}.csv"),
                d,
            )
            .await,
        );
    }
    // the third blob is damaged on disk
    let r = lanka_ingest::docs::files::blob_ref(&ids[2].1, 0).expect("ref");
    std::fs::write(store.path(Ns::Raw, &r.key).expect("path"), b"damaged").expect("damage");
    let (bare, work) = make_repo(&root);
    let mut opts = SourcesOptions::new(&work);
    opts.github_repo = SRC_REPO.to_owned();
    opts.clone_url = Some(bare.to_string_lossy().into_owned());
    opts.max_assets = 2;
    let gh = FakeGh::default();
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("run");
    assert_eq!((rep.uploaded, rep.failed), (3, 1), "{rep:?}");
    assert!(
        rep.errors[0].contains(&format!("#{}", ids[2].0)),
        "{:?}",
        rep.errors
    );
    assert_eq!(gh.assets("big").len(), 2);
    assert_eq!(gh.assets("big-2").len(), 1);
    // restore the blob: the next run mirrors only it, into the chunk with room
    std::fs::write(store.path(Ns::Raw, &r.key).expect("path"), datas[2]).expect("restore");
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("rerun");
    assert_eq!(
        (rep.selected, rep.uploaded, rep.failed),
        (1, 1, 0),
        "{rep:?}"
    );
    assert_eq!(gh.assets("big-2").len(), 2);
    // --source and --limit
    let mut o = opts.clone();
    o.sources = vec!["nonexistent".to_owned()];
    assert!(srcmirror::run_with(&pool, &store, &o, &gh).await.is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn source_mirror_waits_for_database_then_stops_and_recovery_adopts() {
    with_database("src_outage", run_source_outage).await;
}

async fn run_source_outage(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("srcoutage");
    let store = FsStore::new(root.join("store"));
    seed_source(
        &pool,
        "open-data",
        "cc-by-4.0",
        "attribution",
        "bulk",
        false,
    )
    .await;
    seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/a.csv",
        b"col\n1\n",
    )
    .await;
    seed_artifact(
        &pool,
        &store,
        "open-data",
        "https://example.org/b.csv",
        b"col\n2\n",
    )
    .await;

    let (bare, work) = make_repo(&root);
    let mut opts = SourcesOptions::new(&work);
    opts.github_repo = SRC_REPO.to_owned();
    opts.clone_url = Some(bare.to_string_lossy().into_owned());
    opts.concurrency = 1;
    opts.db_retry_waits = vec![std::time::Duration::from_millis(5); 5];
    let gh = FakeGh::default();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let dead_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(20))
        .connect_lazy(&format!(
            "postgres://lanka:unused@127.0.0.1:{port}/postgres"
        ))
        .expect("lazy pool");

    let err = srcmirror::run_with_record_pool(&pool, &dead_pool, &store, &opts, &gh)
        .await
        .expect_err("closed-port record pool must stop source mirror");
    let msg = format!("{err:#}");
    assert!(msg.contains("database unavailable for 8 minutes:"), "{msg}");
    assert!(
        msg.contains("1 files uploaded but not recorded will be adopted on the next run"),
        "{msg}"
    );
    assert_eq!(gh.state().uploads.len(), 1);

    // recovery run adopts the uploaded artifact without re-uploading
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("recovery run");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (1, 1, 0),
        "{rep:?}"
    );
    assert!(rep.message.contains("1 adopted"), "{}", rep.message);
    assert_eq!(gh.state().uploads.len(), 2);

    let _ = std::fs::remove_dir_all(&root);
}

// ── extracts rebuilt on demand ─────────────────────────────────────────────

mod extract_support {
    use async_trait::async_trait;
    use lanka_ingest::connector::{
        Connector, DiscoverCtx, Discovery, ExtractCtx, Fetched, OutputSink, StdCtx,
    };
    use lanka_ingest::extract::{ExtractOut, ExtractRef, Record};
    use std::collections::BTreeMap;

    /// A connector whose extraction is a pure function of the file bytes: one
    /// record per line. `nondeterministic` makes it embed a counter.
    pub struct Lines {
        pub source: &'static str,
        pub version: &'static str,
        pub nondeterministic: bool,
    }

    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[async_trait]
    impl Connector for Lines {
        fn source_id(&self) -> &str {
            self.source
        }
        fn version(&self) -> &str {
            self.version
        }
        async fn discover(&self, _: &DiscoverCtx<'_>) -> anyhow::Result<Discovery> {
            anyhow::bail!("not used")
        }
        async fn extract(
            &self,
            _: &ExtractCtx<'_>,
            fetched: &[Fetched],
        ) -> anyhow::Result<Vec<ExtractOut>> {
            let mut recs = Vec::new();
            for (ai, f) in fetched.iter().enumerate() {
                let text = String::from_utf8(f.read()?)?;
                for (i, line) in text.lines().enumerate() {
                    let mut fields = BTreeMap::new();
                    fields.insert("v".to_owned(), line.to_owned());
                    if self.nondeterministic {
                        fields.insert(
                            "n".to_owned(),
                            COUNTER
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                                .to_string(),
                        );
                    }
                    recs.push(Record {
                        table_id: "t".to_owned(),
                        record_idx: u32::try_from(i)?,
                        path: format!("row:{i}"),
                        fields,
                        artifact_idx: u32::try_from(ai)?,
                    });
                }
            }
            Ok(vec![ExtractOut::Records(recs)])
        }
        fn standardise(
            &self,
            _: &StdCtx<'_>,
            _: &[ExtractRef],
            _: &mut dyn OutputSink,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }

    pub fn encode(out: &ExtractOut, extractor: &str, ver: &str, source: &str) -> Vec<u8> {
        lanka_ingest::extract::to_parquet(
            out,
            &[
                ("extractor", extractor),
                ("extractor_ver", ver),
                ("source", source),
            ],
        )
        .expect("parquet")
    }

    pub fn records(lines: &str) -> ExtractOut {
        ExtractOut::Records(
            lines
                .lines()
                .enumerate()
                .map(|(i, l)| Record {
                    table_id: "t".to_owned(),
                    record_idx: u32::try_from(i).expect("idx"),
                    path: format!("row:{i}"),
                    fields: BTreeMap::from([("v".to_owned(), l.to_owned())]),
                    artifact_idx: 0,
                })
                .collect(),
        )
    }
}

/// Inserts an extract row (and its artifact link) for the blob `enc`.
async fn seed_extract(
    pool: &PgPool,
    store: &FsStore,
    (source, extractor, ver): (&str, &str, &str),
    artifact_id: i64,
    enc: Vec<u8>,
    reader: Option<&str>,
) -> i64 {
    let (b, _) = store
        .put_cas(Ns::Extract, Bytes::from(enc))
        .await
        .expect("extract blob");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ops.extracts (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key, reader)
         VALUES ($1, $2, 'records', $3, $4, 1, $5, $6, $7) RETURNING id",
    )
    .bind(b.sha256.as_slice())
    .bind(source)
    .bind(extractor)
    .bind(ver)
    .bind(i64::try_from(b.bytes).expect("bytes"))
    .bind(&b.key)
    .bind(reader)
    .fetch_one(pool)
    .await
    .expect("extract");
    sqlx::query(
        "INSERT INTO ops.extract_artifacts (extract_id, idx, artifact_id, key, url)
         VALUES ($1, 0, $2, 'k', 'https://example.org/f.csv')",
    )
    .bind(id)
    .bind(artifact_id)
    .execute(pool)
    .await
    .expect("link");
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn extracts_are_rebuilt_proven_and_pruned_only_when_rebuildable() {
    with_database("archextr", run_extracts).await;
}

#[allow(clippy::too_many_lines)]
async fn run_extracts(url: String) {
    use extract_support::{Lines, encode, records};
    use lanka_ingest::srcarchive::extracts::{self, ProveOptions};
    use lanka_ingest::{Env, Registry};

    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("extr");
    let store = FsStore::new(root.join("store"));
    let reg_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
    let reg = Registry::load(&reg_dir).expect("registry");
    let profile =
        lanka_core::Profile::load(lanka_core::Profile::discover(&reg_dir).expect("profile path"))
            .expect("profile");
    reg.sync(&pool, &profile).await.expect("sync");
    let env = Env {
        pool: &pool,
        registry: &reg,
        profile: &profile,
        store: &store,
    };

    // a real source (it has a connector in the registry); its connector's identity
    let src = "hdx-cod-ps-lka";
    let real = lanka_ingest::connector::connector_for(&reg, src)
        .expect("connector")
        .expect("some");
    let (extractor, ver) = (real.extractor().to_owned(), real.version().to_owned());
    let data: &'static [u8] = b"alpha\nbeta\ngamma\n";
    let (aid, asha) = seed_artifact(&pool, &store, src, "https://example.org/f.csv", data).await;
    let raw_key = lanka_ingest::docs::files::blob_ref(&asha, 0)
        .expect("ref")
        .key;

    // the mock connector reproduces exactly what an extractor "mock" wrote for these bytes
    let mock = Lines {
        source: "mock",
        version: "1.0.0",
        nondeterministic: false,
    };
    let written = encode(&records("alpha\nbeta\ngamma"), "mock", "1.0.0", src);
    let x_mock = seed_extract(
        &pool,
        &store,
        (src, "mock", "1.0.0"),
        aid,
        written.clone(),
        None,
    )
    .await;
    let meta = extracts::meta(&pool, x_mock).await.expect("meta");
    assert!(meta.never_rebuildable().is_none() && !meta.proven());

    // ── rebuild: bit-identical bytes come back, proven by the sha256 ──
    let rebuilt = extracts::rebuild(&env, &mock, &meta)
        .await
        .expect("rebuild");
    assert_eq!(rebuilt, written);
    // a connector that moved on cannot rebuild what an older version wrote
    let newer = Lines {
        source: "mock",
        version: "2.0.0",
        nondeterministic: false,
    };
    let err = extracts::rebuild(&env, &newer, &meta)
        .await
        .expect_err("version");
    assert!(
        format!("{err:#}").contains("cannot be rebuilt bit-identically"),
        "{err:#}"
    );
    // a non-deterministic extraction is detected, not trusted
    let flaky = Lines {
        source: "mock",
        version: "1.0.0",
        nondeterministic: true,
    };
    let err = extracts::rebuild(&env, &flaky, &meta)
        .await
        .expect_err("flaky");
    assert!(format!("{err:#}").contains("not reproducible"), "{err:#}");

    // ── read-through: a missing blob is rebuilt, verified and cached ──
    let blob = lanka_store::BlobRef {
        ns: Ns::Extract,
        key: meta.store_key.clone(),
        sha256: meta.sha256.as_slice().try_into().expect("sha"),
        bytes: 0,
    };
    store.delete(Ns::Extract, &blob.key).await.expect("delete");
    sqlx::query("UPDATE ops.extracts SET local = false WHERE id = $1")
        .bind(x_mock)
        .execute(&pool)
        .await
        .expect("flag");
    let got = extracts::extract_bytes(&env, &mock, x_mock, &blob)
        .await
        .expect("extract_bytes");
    assert_eq!(got.as_ref(), written.as_slice());
    assert!(store.exists(Ns::Extract, &blob.key).await.expect("exists"));
    let local: bool = sqlx::query_scalar("SELECT local FROM ops.extracts WHERE id = $1")
        .bind(x_mock)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(local);
    // …and an extract that cannot be rebuilt says so instead of inventing data
    store.delete(Ns::Extract, &blob.key).await.expect("delete");
    let err = extracts::extract_bytes(&env, &flaky, x_mock, &blob)
        .await
        .expect_err("flaky read-through");
    assert!(
        format!("{err:#}").contains("is not in the store"),
        "{err:#}"
    );
    assert!(
        !store.exists(Ns::Extract, &blob.key).await.expect("exists"),
        "nothing wrong is cached"
    );

    // the artifact itself gone from the store and not on GitHub: the rebuild fails loudly
    store.delete(Ns::Raw, &raw_key).await.expect("delete raw");
    let err = extracts::rebuild(&env, &mock, &meta)
        .await
        .expect_err("artifact gone");
    assert!(
        format!("{err:#}").contains("neither in the store nor verified"),
        "{err:#}"
    );
    store
        .put_cas(Ns::Raw, Bytes::from_static(data))
        .await
        .expect("restore");

    // ── prune: only proven extracts, with the connector still at that version ──
    let ex = extractor.as_str();
    let vr = ver.as_str();
    let x_real = seed_extract(
        &pool,
        &store,
        (src, ex, vr),
        aid,
        encode(&records("one\ntwo"), ex, vr, src),
        None,
    )
    .await;
    let x_unproven = seed_extract(
        &pool,
        &store,
        (src, ex, vr),
        aid,
        encode(&records("three"), ex, vr, src),
        None,
    )
    .await;
    let x_ocr = seed_extract(
        &pool,
        &store,
        (src, ex, vr),
        aid,
        encode(&records("four"), ex, vr, src),
        Some("ocr"),
    )
    .await;
    let x_appr = seed_extract(
        &pool,
        &store,
        (src, ex, vr),
        aid,
        encode(&records("five"), ex, vr, src),
        Some("pdftotext"),
    )
    .await;
    sqlx::query("UPDATE ops.extracts SET approved_at = now(), approved_by = 'owner' WHERE id = $1")
        .bind(x_appr)
        .execute(&pool)
        .await
        .expect("approve");
    let x_old = seed_extract(
        &pool,
        &store,
        (src, ex, "0.0.1"),
        aid,
        encode(&records("six"), ex, "0.0.1", src),
        None,
    )
    .await;
    for id in [x_real, x_ocr, x_appr, x_old, x_mock] {
        sqlx::query(
            "UPDATE ops.extracts SET rebuild_verified_at = now(), rebuild_extractor_ver = extractor_ver WHERE id = $1",
        )
        .bind(id)
        .execute(&pool)
        .await
        .expect("proof");
    }
    // x_mock was proven for extractor "mock", which is not the connector of `src`: it stays

    let dry = extracts::prune(
        &env,
        &extracts::PruneOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .await
    .expect("dry");
    assert_eq!(dry.pruned, 1, "{dry:?}");
    assert!(
        store
            .exists(
                Ns::Extract,
                &lanka_store::Ns::Extract.cas_key(&sha32(&pool, x_real).await)
            )
            .await
            .expect("exists")
    );
    let rep = extracts::prune(&env, &extracts::PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!(rep.pruned, 1, "only x_real: {rep:?}");
    let state: Vec<(i64, bool)> = sqlx::query_as("SELECT id, local FROM ops.extracts ORDER BY id")
        .fetch_all(&pool)
        .await
        .expect("state");
    let local_of = |id: i64| state.iter().find(|s| s.0 == id).expect("row").1;
    assert!(!local_of(x_real));
    for id in [x_mock, x_unproven, x_ocr, x_appr, x_old] {
        assert!(local_of(id), "x{id} must stay");
    }

    // an artifact that is neither local nor verified on GitHub makes its extracts unprunable
    sqlx::query("UPDATE ops.artifacts SET local = false WHERE id = $1")
        .bind(aid)
        .execute(&pool)
        .await
        .expect("flag");
    sqlx::query("UPDATE ops.extracts SET local = true WHERE id = $1")
        .bind(x_real)
        .execute(&pool)
        .await
        .expect("flag");
    let rep = extracts::prune(&env, &extracts::PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!(rep.candidates, 0, "{rep:?}");

    // ── prove: the connector that wrote it must still exist at that version ──
    let rep = extracts::prove(
        &env,
        &ProveOptions {
            dry_run: true,
            ..Default::default()
        },
    )
    .await
    .expect("prove dry");
    assert_eq!(
        (rep.candidates, rep.proven, rep.skipped),
        (1, 1, 0),
        "only the unproven extract of the current connector is eligible: {rep:?}"
    );
    let rep = extracts::prove(
        &env,
        &ProveOptions {
            sources: vec![src.to_owned()],
            limit: Some(1),
            ..Default::default()
        },
    )
    .await
    .expect("prove");
    assert_eq!(
        (rep.proven, rep.not_reproducible),
        (0, 1),
        "the real connector does not reproduce a fake artifact, so nothing is recorded: {rep:?}"
    );
    let proven: bool = sqlx::query_scalar(
        "SELECT rebuild_verified_at IS NOT NULL FROM ops.extracts WHERE id = $1",
    )
    .bind(x_unproven)
    .fetch_one(&pool)
    .await
    .expect("proven");
    assert!(!proven);

    let _ = std::fs::remove_dir_all(&root);
}

async fn sha32(pool: &PgPool, id: i64) -> [u8; 32] {
    let v: Vec<u8> = sqlx::query_scalar("SELECT sha256 FROM ops.extracts WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("sha");
    v.as_slice().try_into().expect("32 bytes")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_owners_artifact_that_a_live_source_uses_is_still_planned() {
    with_database("archsrcshared", run_retired_shared_artifact).await;
}

/// `ops.artifacts` is one row per sha256, owned by the source that fetched it
/// first. A retired owner's artifact that a live source's extract read or run
/// fetched is still mirrored; one only retired sources use is dropped.
async fn run_retired_shared_artifact(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("srcshared");
    let store = FsStore::new(root.join("store"));
    for id in ["gone-a", "gone-b", "live-src"] {
        seed_source(&pool, id, "cc-by-4.0", "attribution", "bulk", false).await;
    }
    let (by_extract, _) = seed_artifact(
        &pool,
        &store,
        "gone-a",
        "https://example.org/e.csv",
        b"read by a live extract",
    )
    .await;
    let (by_run, _) = seed_artifact(
        &pool,
        &store,
        "gone-a",
        "https://example.org/r.csv",
        b"fetched by a live run",
    )
    .await;
    let (by_retired, _) = seed_artifact(
        &pool,
        &store,
        "gone-a",
        "https://example.org/d.csv",
        b"used only by retired sources",
    )
    .await;
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id IN ('gone-a', 'gone-b')")
        .execute(&pool)
        .await
        .expect("retire");
    // live-src's extract read `by_extract`; gone-b's extract read `by_retired`
    for (n, (source, artifact)) in [("live-src", by_extract), ("gone-b", by_retired)]
        .into_iter()
        .enumerate()
    {
        sqlx::query(
            "WITH x AS (INSERT INTO ops.extracts
                          (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key)
                        VALUES (decode(lpad(to_hex($3::int), 64, '0'), 'hex'), $1, 'records', 'csv',
                                '1.0.0', 1, 1, 'k' || $3)
                        RETURNING id)
             INSERT INTO ops.extract_artifacts (extract_id, idx, artifact_id, key, url)
             SELECT id, 0, $2, 'k', 'https://example.org' FROM x",
        )
        .bind(source)
        .bind(artifact)
        .bind(i32::try_from(n + 1).expect("n"))
        .execute(&pool)
        .await
        .expect("extract reads artifact");
    }
    // live-src's run fetched `by_run`; gone-b's run fetched `by_retired`
    for (source, artifact) in [("live-src", by_run), ("gone-b", by_retired)] {
        sqlx::query(
            "WITH r AS (INSERT INTO ops.ingestion_runs (source_id, trigger, status, engine_version)
                        VALUES ($1, 'test', 'succeeded', 'test') RETURNING id)
             INSERT INTO ops.run_artifacts (run_id, artifact_id) SELECT id, $2 FROM r",
        )
        .bind(source)
        .bind(artifact)
        .execute(&pool)
        .await
        .expect("run fetched artifact");
    }

    let (rows, excluded) = srcmirror::load(&pool, &[]).await.expect("load");
    let row = |id: i64| rows.iter().find(|r| r.id == id).expect("row");
    for id in [by_extract, by_run] {
        let r = row(id);
        assert!(r.retired && r.live_use && !r.dropped(), "{r:?}");
        assert!(r.wants_upload(srcmirror::Target::Public), "{r:?}");
    }
    let r = row(by_retired);
    assert!(r.retired && !r.live_use && r.dropped(), "{r:?}");
    assert!(!r.wants_upload(srcmirror::Target::Public), "{r:?}");
    let plan = srcmirror::plan(&rows, excluded);
    assert_eq!(
        (plan.allowed_artifacts, plan.retired_artifacts),
        (2, 1),
        "{plan:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

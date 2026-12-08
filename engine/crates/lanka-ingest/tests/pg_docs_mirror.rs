//! `lanka docs mirror`, `prune-local` and the read-through against a real
//! Postgres, a temporary bare git repository and an in-memory GitHub.
//!
//! Gated like `pg_docs.rs`: runs only when `LANKA_TEST_DATABASE_URL` points at
//! a server where the user may CREATE DATABASE.
//!
//! Covered: one asset per PDF in per-month, per-language releases; an asset
//! that already has the right digest is adopted, one with a wrong digest is
//! replaced, an upload that comes back with a wrong digest is deleted and
//! retried; a row is verified only after the digest matched; the month's text
//! and manifest are published, the metadata, README and verify workflow are
//! committed; the old tar release is retired; a second run does nothing;
//! chunking; a damaged local blob fails that file only; prune deletes only
//! verified, unshared blobs; the read-through fetches a pruned blob back,
//! verified.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::gh::{Asset, Gh, GhError, Release};
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, PruneOptions};
use lanka_ingest::docs::readthrough;
use lanka_ingest::jobs::{self, NewJob};
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;

mod common;
use common::{COLLECTION, FakeGh, git, make_repo, read, seed_doc, seed_file, sha, with_database};

const REPO: &str = "test-org/archive";

/// An archived file: the blob in the store, the row `ok`.
async fn archive(
    pool: &PgPool,
    store: &FsStore,
    doc: &str,
    lang: &str,
    data: &'static [u8],
    text: Option<&'static str>,
) -> lanka_store::BlobRef {
    seed_file(pool, doc, lang, "pending").await;
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(data))
        .await
        .expect("raw");
    let (tsha, tstatus) = match text {
        Some(t) => (
            Some(
                store
                    .put_cas(Ns::Text, Bytes::from_static(t.as_bytes()))
                    .await
                    .expect("text")
                    .0
                    .hex(),
            ),
            "text",
        ),
        None => (None, "none"),
    };
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', sha256 = $3, bytes = $4, pages = 2,
                text_status = $5, text_sha256 = $6 WHERE doc_id = $1 AND lang = $2",
    )
    .bind(doc)
    .bind(lang)
    .bind(b.hex())
    .bind(i64::try_from(data.len()).expect("len"))
    .bind(tstatus)
    .bind(tsha)
    .execute(pool)
    .await
    .expect("mark ok");
    b
}

fn options(work: &Path, root: &Path) -> MirrorOptions {
    let mut o = MirrorOptions::new(work);
    o.github_repo = REPO.to_owned();
    o.clone_url = Some(root.join("remote.git").to_string_lossy().into_owned());
    o.concurrency = 2;
    o.work_dir = Some(root.join("work"));
    o
}

// ── the full run ───────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn mirror_uploads_verifies_records_commits_and_is_idempotent() {
    with_database("mirror", run_mirror).await;
}

#[allow(clippy::too_many_lines)]
async fn run_mirror(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-mirror-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    seed_doc(&pool, "gze-2000-01", "2000", "2026-09-03").await;
    seed_doc(&pool, "gze-2001-01", "2001", "2026-09-20").await;
    seed_doc(&pool, "gze-2002-01", "2002", "2026-10-02").await;
    seed_doc(&pool, "gze-1999-01", "1999", "2026-08-05").await; // no files at all
    let pdf_a: &[u8] = b"%PDF-1.4 first gazette, english";
    let pdf_b: &[u8] = b"%PDF-1.4 first gazette, sinhala";
    let pdf_c: &[u8] = b"%PDF-1.4 second gazette, english";
    archive(
        &pool,
        &store,
        "gze-2000-01",
        "en",
        pdf_a,
        Some("page one\u{c}page two"),
    )
    .await;
    archive(&pool, &store, "gze-2000-01", "si", pdf_b, None).await;
    archive(&pool, &store, "gze-2001-01", "en", pdf_c, None).await;
    seed_file(&pool, "gze-2001-01", "ta", "missing").await;
    seed_file(&pool, "gze-2002-01", "en", "pending").await; // not archived: not mirrored

    let (bare, work) = make_repo(&root);
    let remote_commits = || {
        git(&bare, &["rev-list", "--count", "main"])
            .trim()
            .to_owned()
    };
    let opts = options(&work, &root);

    // GitHub already has: the old tar release, one asset with the right digest
    // (adopted), one with a wrong digest (replaced); the first upload of the
    // sinhala file comes back with a wrong digest (deleted, retried)
    let gh = FakeGh::default();
    gh.preseed("2026-09", "gazettes-2026-09.tar", &"1".repeat(64), 99);
    gh.preseed(
        "gazettes-2026-09-en",
        "gze-2000-01_en.pdf",
        &sha(pdf_a),
        pdf_a.len() as u64,
    );
    gh.preseed(
        "gazettes-2026-09-en",
        "gze-2001-01_en.pdf",
        &"f".repeat(64),
        pdf_c.len() as u64,
    );
    gh.state()
        .corrupt_once
        .insert("gze-2000-01_si.pdf".to_owned());

    // ── dry run: reads GitHub, changes nothing ──
    let mut dry = opts.clone();
    dry.dry_run = true;
    let rep = mirror::run_with(&pool, &store, COLLECTION, &dry, &gh)
        .await
        .expect("dry run");
    assert_eq!(
        (rep.files_selected, rep.adopted, rep.would_upload),
        (3, 1, 2),
        "{rep:?}"
    );
    assert_eq!(rep.uploaded, 0);
    assert!(gh.state().uploads.is_empty() && gh.state().created_releases.is_empty());
    assert!(gh.state().deleted_assets.is_empty() && gh.state().deleted_releases.is_empty());
    assert_eq!(remote_commits(), "1");
    let verified: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs.files WHERE mirror_verified_at IS NOT NULL")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(verified, 0);

    // ── the real run ──
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("mirror");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (2, 1, 0),
        "{rep:?}"
    );
    assert_eq!(
        rep.months.len(),
        1,
        "only 2026-09 has archived files: {rep:?}"
    );
    let m = &rep.months[0];
    assert!(m.committed && m.text_published && m.legacy_retired, "{m:?}");
    assert_eq!(
        gh.assets("gazettes-2026-09-en"),
        ["gze-2000-01_en.pdf", "gze-2001-01_en.pdf"]
    );
    assert_eq!(gh.assets("gazettes-2026-09-si"), ["gze-2000-01_si.pdf"]);
    assert_eq!(
        gh.assets("text-2026-09"),
        ["manifest-2026-09.jsonl", "text-2026-09.tar.gz"]
    );
    // the adopted asset was not uploaded; the wrong one and the corrupt upload were deleted
    {
        let st = gh.state();
        assert!(
            !st.uploads.iter().any(|(_, n)| n == "gze-2000-01_en.pdf"),
            "{:?}",
            st.uploads
        );
        assert!(st.deleted_assets.contains(&"gze-2001-01_en.pdf".to_owned()));
        assert!(st.deleted_assets.contains(&"gze-2000-01_si.pdf".to_owned()));
        assert_eq!(
            st.uploads
                .iter()
                .filter(|(_, n)| n == "gze-2000-01_si.pdf")
                .count(),
            2
        );
        // the old tar release is gone, the new layout is complete
        assert_eq!(st.deleted_releases, ["2026-09"]);
        assert!(!st.releases.contains_key("2026-09"));
    }

    // rows: verified against GitHub's digest, with the stable URL
    let rows: Vec<(String, String, String, String, String, bool)> = sqlx::query_as(
        "SELECT doc_id, lang, mirror_url, mirror_tag, mirror_sha256, local FROM docs.files
          WHERE mirror_verified_at IS NOT NULL ORDER BY doc_id, lang",
    )
    .fetch_all(&pool)
    .await
    .expect("rows");
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0].2,
        format!(
            "https://github.com/{REPO}/releases/download/gazettes-2026-09-en/gze-2000-01_en.pdf"
        )
    );
    assert_eq!(rows[0].4, sha(pdf_a));
    assert!(rows.iter().all(|r| r.5), "still local until pruned");
    let unverified: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files WHERE status = 'ok' AND mirror_verified_at IS NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(unverified, 0);

    // git: one commit with the metadata, month file, README and the verify workflow
    assert_eq!(remote_commits(), "2");
    assert_eq!(
        git(&bare, &["log", "-1", "--format=%s", "main"]).trim(),
        "data: mirror 2026-09"
    );
    let tree = git(&bare, &["ls-tree", "-r", "--name-only", "main"]);
    for f in [
        "months/2026-09.json",
        "metadata/documents/2026.jsonl",
        "metadata/revisions/2026.jsonl",
        "README.md",
        ".github/workflows/verify.yml",
        ".github/scripts/verify.py",
    ] {
        assert!(tree.lines().any(|l| l == f), "{f} not in {tree}");
    }
    let docs = read(&work.join("metadata/documents/2026.jsonl"));
    let first: serde_json::Value =
        serde_json::from_str(docs.lines().nth(1).expect("line")).expect("json");
    assert_eq!(first["doc_id"], "gze-2000-01");
    let en = first["files"]
        .as_array()
        .expect("files")
        .iter()
        .find(|f| f["lang"] == "en")
        .expect("en");
    assert_eq!(en["sha256"], sha(pdf_a));
    assert_eq!(en["release"], "gazettes-2026-09-en");
    assert_eq!(en["asset"], "gze-2000-01_en.pdf");
    assert_eq!(
        en["url"],
        format!(
            "https://github.com/{REPO}/releases/download/gazettes-2026-09-en/gze-2000-01_en.pdf"
        )
    );
    let month: serde_json::Value =
        serde_json::from_str(&read(&work.join("months/2026-09.json"))).expect("month");
    assert_eq!(month["files"]["ok"], 3);
    assert_eq!(month["files"]["mirrored"], 3);
    assert_eq!(month["manifest"]["release"], "text-2026-09");
    let ma = gh.asset("text-2026-09", "manifest-2026-09.jsonl");
    assert_eq!(
        ma.digest.as_deref(),
        Some(
            format!(
                "sha256:{}",
                month["manifest"]["sha256"].as_str().expect("sha")
            )
            .as_str()
        )
    );
    let ta = gh.asset("text-2026-09", "text-2026-09.tar.gz");
    assert_eq!(ta.size, month["text"]["bytes"].as_u64().expect("bytes"));
    let readme = read(&work.join("README.md"));
    assert!(
        readme.contains("<!-- stats:start -->") && readme.contains("| 2026 | 4 | 3 | 3 |"),
        "{readme}"
    );
    assert!(read(&work.join(".github/workflows/verify.yml")).contains("verify.py"));
    let body = git(&bare, &["log", "-1", "--format=%B%an%ae", "main"]);
    assert!(!body.to_lowercase().contains("co-authored"), "{body}");

    // ── a second run has nothing to do ──
    let uploads = gh.state().uploads.len();
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("second run");
    assert_eq!(
        (rep.files_selected, rep.uploaded, rep.adopted),
        (0, 0, 0),
        "{rep:?}"
    );
    assert_eq!(gh.state().uploads.len(), uploads);
    assert_eq!(remote_commits(), "2");

    // ── a new file in an old month: uploaded, the text and manifest refreshed ──
    seed_doc(&pool, "gze-2003-01", "2003", "2026-09-25").await;
    archive(
        &pool,
        &store,
        "gze-2003-01",
        "en",
        b"%PDF-1.4 a late one",
        Some("late text"),
    )
    .await;
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("third run");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (1, 0, 0),
        "{rep:?}"
    );
    assert!(rep.months[0].text_published && !rep.months[0].legacy_retired);
    assert_eq!(gh.assets("gazettes-2026-09-en").len(), 3);
    let month: serde_json::Value =
        serde_json::from_str(&read(&work.join("months/2026-09.json"))).expect("month");
    assert_eq!(month["files"]["mirrored"], 4);
    assert_eq!(
        gh.asset("text-2026-09", "manifest-2026-09.jsonl")
            .digest
            .as_deref(),
        Some(
            format!(
                "sha256:{}",
                month["manifest"]["sha256"].as_str().expect("sha")
            )
            .as_str()
        )
    );
    assert_eq!(remote_commits(), "3");

    let _ = std::fs::remove_dir_all(&root);
}

// ── chunking, a damaged blob, --limit ──────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn releases_are_chunked_and_one_bad_blob_fails_only_its_file() {
    with_database("chunks", run_chunks).await;
}

async fn run_chunks(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf = std::env::temp_dir().join(format!("lanka-chunk-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));
    let datas: [&'static [u8]; 4] = [b"%PDF aa", b"%PDF bb", b"%PDF cc", b"%PDF dd"];
    let mut blobs = Vec::new();
    for (i, d) in datas.iter().enumerate() {
        let id = format!("gze-30{i:02}-01");
        seed_doc(
            &pool,
            &id,
            &format!("30{i:02}"),
            &format!("2026-05-0{}", i + 1),
        )
        .await;
        blobs.push(archive(&pool, &store, &id, "en", d, None).await);
    }
    let (bare, work) = make_repo(&root);
    let mut opts = options(&work, &root);
    opts.max_assets = 2;
    let gh = FakeGh::default();

    // the third blob is damaged on disk: that file fails, the others are mirrored
    let path = store.path(Ns::Raw, &blobs[2].key).expect("path");
    std::fs::write(&path, b"damaged").expect("damage");
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("run");
    assert_eq!((rep.uploaded, rep.failed), (3, 1), "{rep:?}");
    assert!(rep.errors[0].contains("gze-3002-01"), "{:?}", rep.errors);
    assert_eq!(
        gh.assets("gazettes-2026-05-en"),
        ["gze-3000-01_en.pdf", "gze-3001-01_en.pdf"]
    );
    assert_eq!(gh.assets("gazettes-2026-05-en-2"), ["gze-3003-01_en.pdf"]);
    let unverified: Vec<String> =
        sqlx::query_scalar("SELECT doc_id FROM docs.files WHERE mirror_verified_at IS NULL")
            .fetch_all(&pool)
            .await
            .expect("rows");
    assert_eq!(unverified, ["gze-3002-01"]);
    // the metadata only links what is verified
    let docs = read(&work.join("metadata/documents/2026.jsonl"));
    let bad: serde_json::Value =
        serde_json::from_str(docs.lines().nth(2).expect("line")).expect("json");
    assert_eq!(bad["doc_id"], "gze-3002-01");
    assert!(bad["files"][0].get("url").is_none());

    // restore the blob: the next run mirrors only it, into the chunk with room
    std::fs::write(&path, datas[2]).expect("restore");
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("rerun");
    assert_eq!(
        (rep.files_selected, rep.uploaded, rep.failed),
        (1, 1, 0),
        "{rep:?}"
    );
    assert_eq!(
        gh.assets("gazettes-2026-05-en-2"),
        ["gze-3002-01_en.pdf", "gze-3003-01_en.pdf"]
    );
    let n = git(&bare, &["rev-list", "--count", "main"]);
    assert_eq!(n.trim(), "3");

    // --limit and --month
    seed_doc(&pool, "gze-3100-01", "3100", "2026-06-02").await;
    archive(&pool, &store, "gze-3100-01", "en", b"%PDF june", None).await;
    seed_doc(&pool, "gze-3101-01", "3101", "2026-07-02").await;
    archive(&pool, &store, "gze-3101-01", "en", b"%PDF july", None).await;
    let mut o = opts.clone();
    o.months = vec!["2026-07".to_owned()];
    let rep = mirror::run_with(&pool, &store, COLLECTION, &o, &gh)
        .await
        .expect("month");
    assert_eq!(rep.files_selected, 1);
    assert_eq!(gh.assets("gazettes-2026-07-en"), ["gze-3101-01_en.pdf"]);
    assert!(gh.assets("gazettes-2026-06-en").is_empty());
    let mut o = opts.clone();
    o.limit = Some(0);
    let rep = mirror::run_with(&pool, &store, COLLECTION, &o, &gh)
        .await
        .expect("limit");
    assert_eq!(rep.files_selected, 0);

    let _ = std::fs::remove_dir_all(&root);
}

// ── prune safety and the read-through ──────────────────────────────────────

/// `/a` redirects to `/b`, `/b` serves `body`.
async fn serve(body: &'static [u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = l.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let resp = if req.starts_with("GET /a ") {
                    b"HTTP/1.1 302 Found\r\nLocation: /b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                } else {
                    let mut r = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(body);
                    r
                };
                let _ = s.write_all(&resp).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn prune_deletes_only_verified_unshared_blobs_and_the_read_through_restores_them() {
    with_database("prune", run_prune).await;
}

#[allow(clippy::too_many_lines)]
async fn run_prune(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf = std::env::temp_dir().join(format!("lanka-prune-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = FsStore::new(root.join("store"));
    let served: &'static [u8] = b"%PDF-1.4 verified and pruned";
    let base = serve(served).await;

    let a = archive_doc(&pool, &store, "gze-4000-01", "en", served, "2026-09-01").await;
    let b = archive_doc(
        &pool,
        &store,
        "gze-4001-01",
        "en",
        b"%PDF not verified",
        "2026-09-02",
    )
    .await;
    // C and D are two files with the same bytes; only C is verified
    let c = archive_doc(
        &pool,
        &store,
        "gze-4002-01",
        "en",
        b"%PDF shared bytes",
        "2026-09-03",
    )
    .await;
    let d = archive_doc(
        &pool,
        &store,
        "gze-4003-01",
        "en",
        b"%PDF shared bytes",
        "2026-09-04",
    )
    .await;
    assert_eq!(c.hex(), d.hex());
    // E was verified against an older version of the file
    let e = archive_doc(
        &pool,
        &store,
        "gze-4004-01",
        "en",
        b"%PDF changed since",
        "2026-09-05",
    )
    .await;
    for (doc, verified_sha) in [
        ("gze-4000-01", a.hex()),
        ("gze-4002-01", c.hex()),
        ("gze-4004-01", "e".repeat(64)),
    ] {
        sqlx::query(
            "UPDATE docs.files SET mirror_repo = 'o/r', mirror_tag = 't', mirror_asset = 'x.pdf',
                    mirror_asset_id = 1, mirror_url = $2, mirror_sha256 = $3, mirror_verified_at = now()
              WHERE doc_id = $1",
        )
        .bind(doc)
        .bind(format!("{base}/a"))
        .bind(verified_sha)
        .execute(&pool)
        .await
        .expect("verify");
    }

    // dry run: reports, deletes nothing
    let rep = prune::run(
        &pool,
        &store,
        COLLECTION,
        &PruneOptions {
            dry_run: true,
            ..PruneOptions::default()
        },
    )
    .await
    .expect("dry");
    assert_eq!((rep.candidates, rep.pruned), (1, 1), "{rep:?}");
    assert!(store.exists(Ns::Raw, &a.key).await.expect("exists"));

    let rep = prune::run(&pool, &store, COLLECTION, &PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!((rep.pruned, rep.errors.len()), (1, 0), "{rep:?}");
    assert_eq!(rep.bytes_freed, served.len() as u64);
    assert!(
        !store.exists(Ns::Raw, &a.key).await.expect("exists"),
        "A is pruned"
    );
    for (name, blob) in [("B", &b), ("C/D shared", &c), ("E", &e)] {
        assert!(
            store.exists(Ns::Raw, &blob.key).await.expect("exists"),
            "{name} must stay"
        );
    }
    let local: Vec<(String, bool)> =
        sqlx::query_as("SELECT doc_id, local FROM docs.files ORDER BY doc_id")
            .fetch_all(&pool)
            .await
            .expect("flags");
    assert_eq!(
        local
            .iter()
            .map(|(d, l)| (d.as_str(), *l))
            .collect::<Vec<_>>(),
        [
            ("gze-4000-01", false),
            ("gze-4001-01", true),
            ("gze-4002-01", true),
            ("gze-4003-01", true),
            ("gze-4004-01", true)
        ]
    );
    // a second prune has nothing left
    let rep = prune::run(&pool, &store, COLLECTION, &PruneOptions::default())
        .await
        .expect("prune again");
    assert_eq!(rep.candidates, 0);
    // the text is never touched
    let any_text = root.join("store/text");
    assert!(!any_text.exists() || any_text.is_dir());

    // read-through: the pruned PDF comes back from its GitHub URL, verified
    let bytes = readthrough::pdf(&pool, &store, "gze-4000-01", "en")
        .await
        .expect("read-through");
    assert_eq!(bytes.as_ref(), served);
    assert!(store.exists(Ns::Raw, &a.key).await.expect("exists"));
    let flag: bool =
        sqlx::query_scalar("SELECT local FROM docs.files WHERE doc_id = 'gze-4000-01'")
            .fetch_one(&pool)
            .await
            .expect("flag");
    assert!(flag);
    // a file that is neither local nor mirrored cannot be read back
    store.delete(Ns::Raw, &b.key).await.expect("delete");
    let err = readthrough::pdf(&pool, &store, "gze-4001-01", "en")
        .await
        .expect_err("not mirrored");
    assert!(
        format!("{err:#}").contains("neither in the store nor mirrored"),
        "{err:#}"
    );
    // a mirror that serves other bytes is refused and not cached
    store.delete(Ns::Raw, &a.key).await.expect("delete");
    sqlx::query("UPDATE docs.files SET mirror_url = $1 WHERE doc_id = 'gze-4000-01'")
        .bind(format!("{}/a", serve(b"%PDF-1.4 something else").await))
        .execute(&pool)
        .await
        .expect("repoint");
    let err = readthrough::pdf(&pool, &store, "gze-4000-01", "en")
        .await
        .expect_err("wrong bytes");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(!store.exists(Ns::Raw, &a.key).await.expect("exists"));

    let _ = std::fs::remove_dir_all(&root);
}

async fn archive_doc(
    pool: &PgPool,
    store: &FsStore,
    doc: &str,
    lang: &str,
    data: &'static [u8],
    issued: &str,
) -> lanka_store::BlobRef {
    seed_doc(pool, doc, doc.trim_start_matches("gze-"), issued).await;
    archive(pool, store, doc, lang, data, None).await
}

// ── clone recovery and refused token ────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn diverged_clone_resets_to_origin_and_rebuilds_discarded_months() {
    with_database("diverge", run_diverged_clone).await;
}

async fn run_diverged_clone(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-diverge-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-5000-01",
        "en",
        b"%PDF-1.4 diverged test",
        "2026-09-10",
    )
    .await;

    let (bare, work) = make_repo(&root);
    let opts = options(&work, &root);
    let gh = FakeGh::default();

    // first run commits and pushes months/2026-09.json
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("initial mirror");
    assert_eq!((rep.uploaded, rep.failed), (1, 0), "{rep:?}");

    // push an unrelated commit to origin from a second clone
    let other = root.join("other");
    let clone = Command::new("git")
        .arg("clone")
        .arg(&bare)
        .arg(&other)
        .output()
        .expect("git clone");
    assert!(
        clone.status.success(),
        "{}",
        String::from_utf8_lossy(&clone.stderr)
    );
    git(&other, &["config", "user.email", "other@example.org"]);
    git(&other, &["config", "user.name", "Other Clone"]);
    git(&other, &["config", "commit.gpgsign", "false"]);
    std::fs::write(other.join("REMOTE.md"), "pushed from elsewhere\n").expect("remote file");
    git(&other, &["add", "REMOTE.md"]);
    git(&other, &["commit", "-m", "docs: remote update"]);
    git(&other, &["push", "origin", "main"]);

    // make an unpushed local commit changing months/2026-09.json
    std::fs::write(work.join("months/2026-09.json"), "{\"stale\": true}\n").expect("local edit");
    git(&work, &["add", "months/2026-09.json"]);
    git(&work, &["commit", "-m", "data: unpushed local commit"]);

    // the next mirror resets the clone to origin and checkpoints 2026-09 again
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("recover from divergence");
    assert_eq!(rep.failed, 0, "{rep:?}");
    assert_eq!(
        git(&work, &["rev-parse", "HEAD"]).trim(),
        git(&work, &["rev-parse", "@{u}"]).trim(),
    );
    assert!(work.join("REMOTE.md").exists());
    assert!(
        rep.months.iter().any(|m| m.month == "2026-09"),
        "discarded month should be checkpointed again: {rep:?}"
    );
    let month: serde_json::Value =
        serde_json::from_str(&read(&work.join("months/2026-09.json"))).expect("month json");
    assert_eq!(month["month"], "2026-09");
    assert_eq!(month["files"]["mirrored"], 1);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn staged_changes_in_clone_are_reset_and_do_not_fail_run() {
    with_database("staged", run_staged_changes).await;
}

async fn run_staged_changes(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-staged-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-5100-01",
        "en",
        b"%PDF-1.4 staged test",
        "2026-09-12",
    )
    .await;

    let (_bare, work) = make_repo(&root);
    let opts = options(&work, &root);
    let gh = FakeGh::default();

    // stage an uncommitted edit before running
    std::fs::write(work.join("NOTICE.md"), "halfway edit\n").expect("write");
    git(&work, &["add", "NOTICE.md"]);
    assert_eq!(
        git(&work, &["diff", "--cached", "--name-only"]).trim(),
        "NOTICE.md"
    );

    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("run with staged change");
    assert_eq!((rep.uploaded, rep.failed), (1, 0), "{rep:?}");
    assert!(
        git(&work, &["diff", "--cached", "--name-only"])
            .trim()
            .is_empty()
    );
    assert_eq!(read(&work.join("NOTICE.md")), "licence\n");

    let _ = std::fs::remove_dir_all(&root);
}

#[derive(Default)]
struct RefusingGh {
    write_attempts: AtomicUsize,
}

impl RefusingGh {
    fn refuse(&self) -> GhError {
        self.write_attempts.fetch_add(1, Ordering::Relaxed);
        GhError::Http {
            status: 403,
            message: "Resource not accessible by personal access token".into(),
        }
    }
}

#[async_trait]
impl Gh for RefusingGh {
    async fn release_by_tag(&self, _tag: &str) -> Result<Option<Release>, GhError> {
        Ok(None)
    }

    async fn create_release(
        &self,
        _tag: &str,
        _title: &str,
        _notes: &str,
    ) -> Result<Release, GhError> {
        Err(self.refuse())
    }

    async fn list_assets(&self, _release_id: u64) -> Result<Vec<Asset>, GhError> {
        Ok(Vec::new())
    }

    async fn get_asset(&self, _asset_id: u64) -> Result<Asset, GhError> {
        Err(GhError::NotFound)
    }

    async fn upload_asset(
        &self,
        _release_id: u64,
        _name: &str,
        _path: &Path,
    ) -> Result<Asset, GhError> {
        Err(self.refuse())
    }

    async fn delete_asset(&self, _asset_id: u64) -> Result<(), GhError> {
        Err(self.refuse())
    }

    async fn rename_asset(&self, _asset_id: u64, _name: &str) -> Result<Asset, GhError> {
        Err(self.refuse())
    }

    async fn delete_release(&self, _release_id: u64, _tag: &str) -> Result<(), GhError> {
        Err(self.refuse())
    }

    async fn repo_is_private(&self) -> Result<bool, GhError> {
        Ok(false)
    }

    async fn download_asset(&self, _asset_id: u64, _dest: &Path) -> Result<(), GhError> {
        Err(GhError::NotFound)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_token_stops_run_immediately() {
    with_database("refused", run_refused_token).await;
}

async fn run_refused_token(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-refused-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    for (i, (lang, issued)) in [
        ("en", "2026-09-01"),
        ("si", "2026-09-02"),
        ("ta", "2026-09-03"),
        ("en", "2026-10-01"),
        ("si", "2026-10-02"),
        ("ta", "2026-10-03"),
    ]
    .into_iter()
    .enumerate()
    {
        let doc_id = format!("gze-520{i}-01");
        seed_doc(&pool, &doc_id, &format!("520{i}"), issued).await;
        let data: &'static [u8] = match i {
            0 => b"%PDF 0",
            1 => b"%PDF 1",
            2 => b"%PDF 2",
            3 => b"%PDF 3",
            4 => b"%PDF 4",
            _ => b"%PDF 5",
        };
        archive(&pool, &store, &doc_id, lang, data, None).await;
    }

    let (bare, work) = make_repo(&root);
    let opts = options(&work, &root); // concurrency = 2
    let gh = RefusingGh::default();

    let err = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect_err("403 must abort the run");
    let msg = format!("{err:#}");
    assert!(msg.contains("LANKA_ARCHIVE_GITHUB_TOKEN"), "{msg}");
    assert!(msg.contains(REPO), "{msg}");
    assert!(
        msg.contains("Resource not accessible by personal access token"),
        "{msg}"
    );
    let attempts = gh.write_attempts.load(Ordering::Relaxed);
    assert!(
        (1..=opts.concurrency).contains(&attempts),
        "expected 1..={} write attempts, got {attempts}",
        opts.concurrency
    );
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "1");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn enqueue_archive_job_dedupes_while_queued() {
    with_database("enqueue_archive", run_enqueue_archive).await;
}

async fn run_enqueue_archive(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");

    let job = NewJob::docs_archive("20261207", "manual");
    let (id1, created1) = jobs::enqueue(&pool, &job).await.expect("first enqueue");
    let (id2, created2) = jobs::enqueue(&pool, &job).await.expect("second enqueue");
    assert!(created1);
    assert!(!created2);
    assert_eq!(id1, id2);
}

#[tokio::test(flavor = "multi_thread")]
async fn clone_hardening_rebuilds_only_local_and_uncommitted_months() {
    with_database("hardening", run_clone_hardening).await;
}

async fn run_clone_hardening(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-hardening-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    for (doc, issued, body) in [
        ("gze-6001-01", "2026-08-10", b"%PDF-1.4 aug" as &[u8]),
        ("gze-6002-01", "2026-09-10", b"%PDF-1.4 sep" as &[u8]),
        ("gze-6003-01", "2026-10-10", b"%PDF-1.4 oct" as &[u8]),
    ] {
        archive_doc(&pool, &store, doc, "en", body, issued).await;
    }

    let (bare, work) = make_repo(&root);
    let opts = options(&work, &root);
    let gh = FakeGh::default();
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("initial mirror");
    assert_eq!((rep.uploaded, rep.failed), (3, 0), "{rep:?}");

    // origin-only update to months/2026-08.json
    let other = root.join("other");
    assert!(
        Command::new("git")
            .arg("clone")
            .arg(&bare)
            .arg(&other)
            .output()
            .expect("git clone")
            .status
            .success()
    );
    git(&other, &["config", "user.email", "other@example.org"]);
    git(&other, &["config", "user.name", "Other Clone"]);
    git(&other, &["config", "commit.gpgsign", "false"]);
    let aug = format!("{}\n", read(&other.join("months/2026-08.json")));
    std::fs::write(other.join("months/2026-08.json"), aug).expect("origin edit");
    git(&other, &["add", "months/2026-08.json"]);
    git(&other, &["commit", "-m", "data: origin update 2026-08"]);
    git(&other, &["push", "origin", "main"]);

    // local unpushed commit on 2026-09 + uncommitted edit on 2026-10
    std::fs::write(work.join("months/2026-09.json"), "{\"stale\": true}\n").expect("local 09");
    git(&work, &["add", "months/2026-09.json"]);
    git(&work, &["commit", "-m", "data: local unpushed 2026-09"]);
    std::fs::write(work.join("months/2026-10.json"), "{\"dirty\": true}\n").expect("dirty 10");

    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("hardened mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    let months: Vec<&str> = rep.months.iter().map(|m| m.month.as_str()).collect();
    assert_eq!(months, ["2026-09", "2026-10"], "{rep:?}");

    let _ = std::fs::remove_dir_all(&root);
}

// ── database outage retry and recovery ──────────────────────────────────────

fn closed_port_pool() -> PgPool {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("local addr").port();
    drop(listener);
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(20))
        .connect_lazy(&format!(
            "postgres://lanka:unused@127.0.0.1:{port}/postgres"
        ))
        .expect("lazy closed-port pool")
}

#[tokio::test(flavor = "multi_thread")]
async fn record_outage_stops_run_after_retries_and_recovery_adopts() {
    with_database("db_outage", run_record_outage).await;
}

async fn run_record_outage(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-outage-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-7001-01",
        "en",
        b"%PDF-1.4 outage one",
        "2026-09-01",
    )
    .await;
    archive_doc(
        &pool,
        &store,
        "gze-7002-01",
        "en",
        b"%PDF-1.4 outage two",
        "2026-09-02",
    )
    .await;

    let (bare, work) = make_repo(&root);
    let mut opts = options(&work, &root);
    opts.concurrency = 1;
    opts.db_retry_waits = vec![std::time::Duration::from_millis(5); 5];
    let gh = FakeGh::default();
    let dead_pool = closed_port_pool();

    let started = std::time::Instant::now();
    let err = mirror::run_with_record_pool(&pool, &dead_pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect_err("closed-port record pool must stop the run");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "injected waits must finish under a second, took {:?}",
        started.elapsed()
    );
    let msg = format!("{err:#}");
    assert!(
        msg.contains("database unavailable for 8 minutes:"),
        "missing unavailable prefix: {msg}"
    );
    assert!(
        msg.contains("1 files uploaded but not recorded will be adopted on the next run"),
        "missing unrecorded count: {msg}"
    );
    assert_eq!(
        gh.state().uploads.len(),
        1,
        "run must stop after the first file rather than uploading the rest"
    );
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "1");
    let verified: i64 =
        sqlx::query_scalar("SELECT count(*) FROM docs.files WHERE mirror_verified_at IS NOT NULL")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(verified, 0);

    // recovery run with the real pool adopts the first file without re-uploading
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("recovery run");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (1, 1, 0),
        "{rep:?}"
    );
    assert!(
        rep.message.contains("1 adopted"),
        "final message should include adopted count: {}",
        rep.message
    );
    let pdf_uploads: Vec<_> = gh
        .state()
        .uploads
        .iter()
        .filter(|(_, n)| n.ends_with(".pdf"))
        .cloned()
        .collect();
    assert_eq!(
        pdf_uploads.len(),
        2,
        "first file must be adopted, not uploaded again: {pdf_uploads:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn transient_record_failures_retry_without_reuploading() {
    with_database("db_retry", run_transient_record_failures).await;
}

async fn run_transient_record_failures(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-dbretry-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-7101-01",
        "en",
        b"%PDF-1.4 transient retry",
        "2026-09-05",
    )
    .await;

    sqlx::query("CREATE SEQUENCE test_transient_attempts")
        .execute(&pool)
        .await
        .expect("seq");
    sqlx::query(
        "CREATE FUNCTION test_fail_twice() RETURNS trigger AS $$
         DECLARE
             n bigint := nextval('test_transient_attempts');
         BEGIN
             IF n = 1 THEN
                 RAISE EXCEPTION 'sorry, too many clients already' USING ERRCODE = '53300';
             ELSIF n = 2 THEN
                 RAISE EXCEPTION 'the database system is starting up' USING ERRCODE = '57P03';
             END IF;
             RETURN NEW;
         END;
         $$ LANGUAGE plpgsql",
    )
    .execute(&pool)
    .await
    .expect("fn");
    sqlx::query(
        "CREATE TRIGGER trg_test_fail_twice
         BEFORE UPDATE ON docs.files
         FOR EACH ROW EXECUTE FUNCTION test_fail_twice()",
    )
    .execute(&pool)
    .await
    .expect("trigger");

    let (_bare, work) = make_repo(&root);
    let mut opts = options(&work, &root);
    opts.concurrency = 1;
    opts.db_retry_waits = vec![std::time::Duration::from_millis(5); 5];
    let gh = FakeGh::default();

    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("third record attempt should succeed");
    assert_eq!(
        (rep.uploaded, rep.adopted, rep.failed),
        (1, 0, 0),
        "{rep:?}"
    );
    let pdf_uploads: Vec<_> = gh
        .state()
        .uploads
        .iter()
        .filter(|(_, n)| n.ends_with(".pdf"))
        .cloned()
        .collect();
    assert_eq!(
        pdf_uploads.len(),
        1,
        "file must not be uploaded more than once: {pdf_uploads:?}"
    );
    let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM test_transient_attempts")
        .fetch_one(&pool)
        .await
        .expect("attempts");
    assert_eq!(attempts, 3, "expected 2 failed attempts + 1 success");
    let verified: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files WHERE doc_id = 'gze-7101-01' AND mirror_verified_at IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("verified count");
    assert_eq!(verified, 1);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn unique_violation_on_record_is_not_retried_and_fails_only_that_file() {
    with_database("db_unique", run_unique_violation).await;
}

async fn run_unique_violation(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-unique-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-7201-01",
        "en",
        b"%PDF-1.4 unique fail",
        "2026-09-06",
    )
    .await;
    archive_doc(
        &pool,
        &store,
        "gze-7202-01",
        "en",
        b"%PDF-1.4 unique ok",
        "2026-09-07",
    )
    .await;

    sqlx::query("CREATE SEQUENCE test_unique_attempts")
        .execute(&pool)
        .await
        .expect("seq");
    sqlx::query(
        "CREATE FUNCTION test_fail_unique() RETURNS trigger AS $$
         BEGIN
             IF NEW.doc_id = 'gze-7201-01' THEN
                 PERFORM nextval('test_unique_attempts');
                 RAISE EXCEPTION 'duplicate key value violates unique constraint'
                     USING ERRCODE = '23505';
             END IF;
             RETURN NEW;
         END;
         $$ LANGUAGE plpgsql",
    )
    .execute(&pool)
    .await
    .expect("fn");
    sqlx::query(
        "CREATE TRIGGER trg_test_fail_unique
         BEFORE UPDATE ON docs.files
         FOR EACH ROW EXECUTE FUNCTION test_fail_unique()",
    )
    .execute(&pool)
    .await
    .expect("trigger");

    let (_bare, work) = make_repo(&root);
    let mut opts = options(&work, &root);
    opts.concurrency = 1;
    // long waits guarantee the test would time out if 23505 were retried
    opts.db_retry_waits = vec![std::time::Duration::from_secs(60); 5];
    let gh = FakeGh::default();

    let started = std::time::Instant::now();
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("unique violation must keep per-file failure behaviour");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "unique violation must not sleep/retry"
    );
    assert_eq!((rep.uploaded, rep.failed), (1, 1), "{rep:?}");
    assert!(
        rep.errors[0].contains("gze-7201-01"),
        "expected per-file error: {:?}",
        rep.errors
    );
    let attempts: i64 = sqlx::query_scalar("SELECT last_value FROM test_unique_attempts")
        .fetch_one(&pool)
        .await
        .expect("attempts");
    assert_eq!(attempts, 1, "unique violation must not be retried");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn checkpoint_db_outage_retries_and_stops_run() {
    with_database("cp_outage", run_checkpoint_outage).await;
}

async fn run_checkpoint_outage(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-cpoutage-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("work")).expect("work");
    let store = FsStore::new(root.join("store"));

    archive_doc(
        &pool,
        &store,
        "gze-7301-01",
        "en",
        b"%PDF-1.4 checkpoint outage",
        "2026-09-08",
    )
    .await;

    let (_bare, work) = make_repo(&root);
    let mut opts = options(&work, &root);
    opts.db_retry_waits = vec![std::time::Duration::from_millis(5); 5];
    let gh = FakeGh::default();

    // first run verifies the file and commits months/2026-09.json
    let rep = mirror::run_with(&pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect("initial run");
    assert_eq!((rep.uploaded, rep.failed), (1, 0), "{rep:?}");

    // dirty months/2026-09.json so the next run selects 0 files and goes straight to checkpoint
    std::fs::write(work.join("months/2026-09.json"), "{\"dirty\": true}\n").expect("dirty");
    let dead_pool = closed_port_pool();
    let err = mirror::run_with_record_pool(&pool, &dead_pool, &store, COLLECTION, &opts, &gh)
        .await
        .expect_err("checkpoint DB outage must stop the run");
    let msg = format!("{err:#}");
    assert!(msg.contains("database unavailable for 8 minutes:"), "{msg}");
    assert!(
        msg.contains("0 files uploaded but not recorded will be adopted on the next run"),
        "{msg}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sweep_evicts_by_age_and_cap_and_guards_unverified_and_shared_blobs() {
    with_database("cache_sweep", run_cache_sweep).await;
}

#[allow(clippy::too_many_lines)]
async fn run_cache_sweep(url: String) {
    use lanka_ingest::docs::prune::SweepOptions;
    use std::time::{Duration, SystemTime};

    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf = std::env::temp_dir().join(format!("lanka-sweep-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let store = FsStore::new(root.join("store"));

    let set_age = |ns: Ns, key: &str, age: Duration| {
        let path = store.local_path(ns, key).expect("local path");
        let f = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open blob");
        let ts = SystemTime::now()
            .checked_sub(age)
            .expect("valid past timestamp");
        f.set_modified(ts).expect("set_modified");
    };

    // 1. Three verified PDFs: one 3 days old, two fresh (2 h and 1 h old).
    let b_old = archive_doc(
        &pool,
        &store,
        "gze-8001-01",
        "en",
        &[b'A'; 100],
        "2026-09-01",
    )
    .await;
    let b_fresh1 = archive_doc(
        &pool,
        &store,
        "gze-8002-01",
        "en",
        &[b'B'; 100],
        "2026-09-02",
    )
    .await;
    let b_fresh2 = archive_doc(
        &pool,
        &store,
        "gze-8003-01",
        "en",
        &[b'C'; 100],
        "2026-09-03",
    )
    .await;
    // 2. Unverified old PDF (10 days old): must never be deleted.
    let b_unverified = archive_doc(
        &pool,
        &store,
        "gze-8004-01",
        "en",
        &[b'U'; 100],
        "2026-09-04",
    )
    .await;
    // 3. Verified old PDF shared with an unverified ops.artifacts row: must never be deleted.
    let b_shared_art = archive_doc(
        &pool,
        &store,
        "gze-8005-01",
        "en",
        &[b'S'; 100],
        "2026-09-05",
    )
    .await;
    // 4. Verified old PDF shared with a portrait (direct sha256 and derivative): must never be deleted.
    let b_portrait = archive_doc(
        &pool,
        &store,
        "gze-8006-01",
        "en",
        &[b'P'; 100],
        "2026-09-06",
    )
    .await;
    let b_portrait_deriv = archive_doc(
        &pool,
        &store,
        "gze-8007-01",
        "en",
        &[b'D'; 100],
        "2026-09-07",
    )
    .await;
    // 5. Verified PDF marked local=true whose blob is already gone from disk.
    let b_absent = archive_doc(
        &pool,
        &store,
        "gze-8008-01",
        "en",
        &[b'X'; 100],
        "2026-09-08",
    )
    .await;
    store
        .delete(Ns::Raw, &b_absent.key)
        .await
        .expect("remove absent blob");

    // Mark all except gze-8004-01 as verified on GitHub, matching each file's intended age
    // (the sweep measures cache age from max(verified_at, mtime)).
    for (doc, blob, verified_age) in [
        ("gze-8001-01", &b_old, "3 days"),
        ("gze-8002-01", &b_fresh1, "2 hours"),
        ("gze-8003-01", &b_fresh2, "1 hour"),
        ("gze-8005-01", &b_shared_art, "10 days"),
        ("gze-8006-01", &b_portrait, "10 days"),
        ("gze-8007-01", &b_portrait_deriv, "10 days"),
        ("gze-8008-01", &b_absent, "10 days"),
    ] {
        sqlx::query(
            "UPDATE docs.files SET mirror_repo = 'o/r', mirror_tag = 't', mirror_asset = 'x.pdf',
                    mirror_asset_id = 1, mirror_url = 'https://example.invalid/x.pdf',
                    mirror_sha256 = $2, mirror_verified_at = now() - $3::interval
              WHERE doc_id = $1",
        )
        .bind(doc)
        .bind(blob.hex())
        .bind(verified_age)
        .execute(&pool)
        .await
        .expect("verify pdf");
    }

    // Seed an unverified ops.artifacts row sharing b_shared_art's blob.
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ('cc-by-4.0', 'attribution', 'bulk', false) ON CONFLICT (id) DO NOTHING",
    )
    .execute(&pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
            cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ('sweep-src', 'Pub', 'Sweep Source', 'https://example.org', 'csv', 'https://example.org/x',
                 'none', 'cc-by-4.0', 'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', '{}', '\\x00')",
    )
    .execute(&pool)
    .await
    .expect("source");
    sqlx::query(
        "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, archive_path)
         VALUES ($1, 'sweep-src', 'https://example.org/shared.pdf', now(), 100, 'application/pdf', $2)",
    )
    .bind(b_shared_art.sha256.as_slice())
    .bind(b_shared_art.rel_path())
    .execute(&pool)
    .await
    .expect("shared artifact");

    // Seed a verified source artifact whose blob is already absent, and a verified old one present.
    let (b_src_old, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(&[b'R'; 120]))
        .await
        .expect("src old");
    let (b_src_absent, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(&[b'Z'; 80]))
        .await
        .expect("src absent");
    store
        .delete(Ns::Raw, &b_src_absent.key)
        .await
        .expect("remove absent src");
    for (u, blob, verified_age) in [
        ("https://example.org/old.csv", &b_src_old, "4 days"),
        ("https://example.org/absent.csv", &b_src_absent, "4 days"),
    ] {
        sqlx::query(
            "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, archive_path,
                mirror_repo, mirror_tag, mirror_asset, mirror_asset_id, mirror_url, mirror_sha256, mirror_verified_at, local)
             VALUES ($1, 'sweep-src', $2, now(), $3, 'text/csv', $4,
                'o/s', 'sweep-src', 'a.csv', 1, 'https://example.invalid/a.csv', $5, now() - $6::interval, true)",
        )
        .bind(blob.sha256.as_slice())
        .bind(u)
        .bind(i64::try_from(blob.bytes).expect("bytes"))
        .bind(blob.rel_path())
        .bind(blob.hex())
        .bind(verified_age)
        .execute(&pool)
        .await
        .expect("verified artifact");
    }

    // Seed a portrait referencing b_portrait (direct) and b_portrait_deriv (derivative).
    sqlx::query(
        "INSERT INTO civic.persons (person_key, name, short_name)
         VALUES ('test-person', 'Test Person', 'T. Person')",
    )
    .execute(&pool)
    .await
    .expect("person");
    sqlx::query(
        "INSERT INTO civic.person_media
            (person_key, role, sha256, derivatives, width, height, source_url, licence, licence_url, artist, verified_at)
         VALUES ('test-person', 'portrait', $1, $2, 100, 100, 'https://commons.wikimedia.org/x',
                 'CC-BY-4.0', 'https://creativecommons.org/licenses/by/4.0/', 'Author', now())",
    )
    .bind(b_portrait.hex())
    .bind(serde_json::json!({ "96": b_portrait_deriv.hex() }))
    .execute(&pool)
    .await
    .expect("portrait");

    // Seed a verified text blob that is already absent so text_local repair is checked too.
    let (b_text_absent, _) = store
        .put_cas(Ns::Text, Bytes::from_static(b"absent text body"))
        .await
        .expect("text blob");
    store
        .delete(Ns::Text, &b_text_absent.key)
        .await
        .expect("remove absent text");
    sqlx::query(
        "INSERT INTO docs.text_archives
            (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
             manifest_asset, manifest_sha256, manifest_bytes, verified_at)
         VALUES ('2026-09', 'o/r', 'text-2026-09', 'text-2026-09.tar.gz', 1,
                 'https://example.invalid/t.tar.gz', repeat('a', 64), 10, 1,
                 'manifest-2026-09.jsonl', repeat('b', 64), 10, now())",
    )
    .execute(&pool)
    .await
    .expect("text archive");
    sqlx::query(
        "UPDATE docs.files SET text_status = 'text', text_sha256 = $1, text_mirror_month = '2026-09', text_mirror_scope = 'public',
                text_mirror_sha256 = $1, text_mirror_verified_at = now(), text_local = true
          WHERE doc_id = 'gze-8002-01'",
    )
    .bind(b_text_absent.hex())
    .execute(&pool)
    .await
    .expect("verify text");

    // Assign file mtimes.
    let day = Duration::from_secs(86_400);
    let hour = Duration::from_secs(3_600);
    set_age(Ns::Raw, &b_old.key, 3 * day);
    set_age(Ns::Raw, &b_fresh1.key, 2 * hour);
    set_age(Ns::Raw, &b_fresh2.key, hour);
    set_age(Ns::Raw, &b_unverified.key, 10 * day);
    set_age(Ns::Raw, &b_shared_art.key, 10 * day);
    set_age(Ns::Raw, &b_portrait.key, 10 * day);
    set_age(Ns::Raw, &b_portrait_deriv.key, 10 * day);
    set_age(Ns::Raw, &b_src_old.key, 4 * day);

    // Dry run first: reports candidate counts, candidate bytes, and what would be evicted without
    // deleting files or changing DB flags.
    let dry = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: true,
            older_than: Some(2 * day),
            keep_bytes: Some(2 * 1024 * 1024 * 1024),
        },
    )
    .await
    .expect("dry sweep");
    assert_eq!(dry.skipped, None);
    assert_eq!(dry.pdfs.candidates, 4, "{dry:?}");
    assert_eq!(dry.pdfs.candidate_bytes, 300, "{dry:?}");
    assert_eq!(dry.pdfs.pruned, 1, "{dry:?}");
    assert_eq!(dry.pdfs.already_absent, 1, "{dry:?}");
    assert_eq!(dry.sources.candidates, 2, "{dry:?}");
    assert_eq!(dry.sources.candidate_bytes, 120, "{dry:?}");
    assert_eq!(dry.sources.pruned, 1, "{dry:?}");
    assert_eq!(dry.candidate_bytes, 420, "{dry:?}");
    assert!(store.exists(Ns::Raw, &b_old.key).await.expect("dry kept"));
    assert!(
        store
            .exists(Ns::Raw, &b_src_old.key)
            .await
            .expect("dry kept")
    );

    // First sweep with approved defaults (2 days, 2 GiB):
    // - deletes b_old (PDF, 3d old) and b_src_old (source, 4d old)
    // - repairs already_absent flags for b_absent (PDF), b_text_absent (text), b_src_absent (source)
    // - keeps both fresh PDFs (b_fresh1, b_fresh2), unverified, artifact-shared and portrait blobs
    let rep = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(2 * 1024 * 1024 * 1024),
        },
    )
    .await
    .expect("default sweep");
    assert_eq!(rep.skipped, None);
    assert_eq!(rep.errors, Vec::<String>::new());
    assert_eq!(rep.pdfs.pruned, 1, "{rep:?}");
    assert_eq!(rep.pdfs.already_absent, 1, "{rep:?}");
    assert_eq!(rep.text.pruned, 0, "{rep:?}");
    assert_eq!(rep.text.already_absent, 1, "{rep:?}");
    assert_eq!(rep.sources.pruned, 1, "{rep:?}");
    assert_eq!(rep.sources.already_absent, 1, "{rep:?}");
    assert_eq!(rep.remaining_bytes, 200, "two fresh 100B PDFs stay");

    assert!(!store.exists(Ns::Raw, &b_old.key).await.expect("exists"));
    assert!(!store.exists(Ns::Raw, &b_src_old.key).await.expect("exists"));
    for (label, blob) in [
        ("fresh1", &b_fresh1),
        ("fresh2", &b_fresh2),
        ("unverified", &b_unverified),
        ("shared artifact", &b_shared_art),
        ("portrait", &b_portrait),
        ("portrait derivative", &b_portrait_deriv),
    ] {
        assert!(
            store.exists(Ns::Raw, &blob.key).await.expect("exists"),
            "{label} must remain on disk"
        );
    }

    // Verify DB local flags were repaired for all absent and evicted rows.
    let absent_pdf_local: bool =
        sqlx::query_scalar("SELECT local FROM docs.files WHERE doc_id = 'gze-8008-01'")
            .fetch_one(&pool)
            .await
            .expect("absent pdf");
    let absent_text_local: bool =
        sqlx::query_scalar("SELECT text_local FROM docs.files WHERE doc_id = 'gze-8002-01'")
            .fetch_one(&pool)
            .await
            .expect("absent text");
    let absent_src_local: bool = sqlx::query_scalar(
        "SELECT local FROM ops.artifacts WHERE url = 'https://example.org/absent.csv'",
    )
    .fetch_one(&pool)
    .await
    .expect("absent src");
    assert!(!absent_pdf_local && !absent_text_local && !absent_src_local);

    // Second sweep with keep_bytes = 150 (below the two fresh 100B files' combined 200B):
    // deletes ONLY the older of the two fresh files (b_fresh1); b_fresh2 stays.
    let rep2 = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(150),
        },
    )
    .await
    .expect("cap sweep");
    assert_eq!(rep2.pruned, 1, "{rep2:?}");
    assert_eq!(rep2.remaining_bytes, 100, "{rep2:?}");
    assert!(!store.exists(Ns::Raw, &b_fresh1.key).await.expect("exists"));
    assert!(store.exists(Ns::Raw, &b_fresh2.key).await.expect("exists"));
    // Guarded blobs still untouched.
    for blob in [&b_unverified, &b_shared_art, &b_portrait, &b_portrait_deriv] {
        assert!(store.exists(Ns::Raw, &blob.key).await.expect("exists"));
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sweep_uses_max_of_verified_at_and_mtime_for_pdfs_text_and_sources() {
    with_database("sweep_ver_age", run_cache_sweep_verified_age).await;
}

#[allow(clippy::too_many_lines)]
async fn run_cache_sweep_verified_age(url: String) {
    use lanka_ingest::docs::prune::SweepOptions;
    use std::time::{Duration, SystemTime};

    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-sweep-age-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let store = FsStore::new(root.join("store"));

    let day = Duration::from_secs(86_400);
    let set_mtime_90d = |ns: Ns, key: &str| {
        let path = store.local_path(ns, key).expect("local path");
        let f = std::fs::File::options()
            .write(true)
            .open(&path)
            .expect("open blob");
        f.set_modified(SystemTime::now() - 90 * day)
            .expect("set_modified");
    };

    // PDFs: both have 90-day-old mtimes; one verified 1 h ago (keep), one verified 3 d ago (delete).
    let pdf_recent = archive_doc(
        &pool,
        &store,
        "gze-8101-01",
        "en",
        &[b'R'; 100],
        "2026-09-01",
    )
    .await;
    let pdf_old = archive_doc(
        &pool,
        &store,
        "gze-8102-01",
        "en",
        &[b'O'; 100],
        "2026-09-02",
    )
    .await;
    for (doc, blob, age) in [
        ("gze-8101-01", &pdf_recent, "1 hour"),
        ("gze-8102-01", &pdf_old, "3 days"),
    ] {
        sqlx::query(
            "UPDATE docs.files SET mirror_repo = 'o/r', mirror_tag = 't', mirror_asset = 'x.pdf',
                    mirror_asset_id = 1, mirror_url = 'https://example.invalid/x.pdf',
                    mirror_sha256 = $2, mirror_verified_at = now() - $3::interval
              WHERE doc_id = $1",
        )
        .bind(doc)
        .bind(blob.hex())
        .bind(age)
        .execute(&pool)
        .await
        .expect("verify pdf");
        set_mtime_90d(Ns::Raw, &blob.key);
    }

    // Text: both have 90-day-old mtimes; one verified 1 h ago (keep), one verified 3 d ago (delete).
    let (txt_recent, _) = store
        .put_cas(Ns::Text, Bytes::from_static(b"recent text"))
        .await
        .expect("txt recent");
    let (txt_old, _) = store
        .put_cas(Ns::Text, Bytes::from_static(b"old text"))
        .await
        .expect("txt old");
    sqlx::query(
        "INSERT INTO docs.text_archives
            (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
             manifest_asset, manifest_sha256, manifest_bytes, verified_at)
         VALUES ('2026-09', 'o/r', 'text-2026-09', 'text-2026-09.tar.gz', 1,
                 'https://example.invalid/t.tar.gz', repeat('a', 64), 10, 2,
                 'manifest-2026-09.jsonl', repeat('b', 64), 10, now())",
    )
    .execute(&pool)
    .await
    .expect("text archive");
    for (doc, blob, age) in [
        ("gze-8101-01", &txt_recent, "1 hour"),
        ("gze-8102-01", &txt_old, "3 days"),
    ] {
        sqlx::query(
            "UPDATE docs.files SET text_status = 'text', text_sha256 = $2, text_mirror_month = '2026-09', text_mirror_scope = 'public',
                    text_mirror_sha256 = $2, text_mirror_verified_at = now() - $3::interval, text_local = true
              WHERE doc_id = $1",
        )
        .bind(doc)
        .bind(blob.hex())
        .bind(age)
        .execute(&pool)
        .await
        .expect("verify text");
        set_mtime_90d(Ns::Text, &blob.key);
    }

    // Sources: both have 90-day-old mtimes; one verified 1 h ago (keep), one verified 3 d ago (delete).
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ('cc-by-4.0', 'attribution', 'bulk', false) ON CONFLICT (id) DO NOTHING",
    )
    .execute(&pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
            cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ('age-src', 'Pub', 'Age Source', 'https://example.org', 'csv', 'https://example.org/x',
                 'none', 'cc-by-4.0', 'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', '{}', '\\x00')",
    )
    .execute(&pool)
    .await
    .expect("source");
    let (src_recent, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(b"recent source bytes"))
        .await
        .expect("src recent");
    let (src_old, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(b"old source bytes"))
        .await
        .expect("src old");
    for (u, blob, age) in [
        ("https://example.org/recent.csv", &src_recent, "1 hour"),
        ("https://example.org/old.csv", &src_old, "3 days"),
    ] {
        sqlx::query(
            "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, archive_path,
                mirror_repo, mirror_tag, mirror_asset, mirror_asset_id, mirror_url, mirror_sha256, mirror_verified_at, local)
             VALUES ($1, 'age-src', $2, now() - interval '90 days', $3, 'text/csv', $4,
                'o/s', 'age-src', 'a.csv', 1, 'https://example.invalid/a.csv', $5, now() - $6::interval, true)",
        )
        .bind(blob.sha256.as_slice())
        .bind(u)
        .bind(i64::try_from(blob.bytes).expect("bytes"))
        .bind(blob.rel_path())
        .bind(blob.hex())
        .bind(age)
        .execute(&pool)
        .await
        .expect("verified artifact");
        set_mtime_90d(Ns::Raw, &blob.key);
    }

    let rep = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(2 * 1024 * 1024 * 1024),
        },
    )
    .await
    .expect("sweep");
    assert_eq!(rep.pdfs.pruned, 1, "{rep:?}");
    assert_eq!(rep.text.pruned, 1, "{rep:?}");
    assert_eq!(rep.sources.pruned, 1, "{rep:?}");

    // Verified 1 h ago (despite 90-day-old mtime) must NOT be deleted.
    assert!(store.exists(Ns::Raw, &pdf_recent.key).await.expect("pdf"));
    assert!(store.exists(Ns::Text, &txt_recent.key).await.expect("txt"));
    assert!(store.exists(Ns::Raw, &src_recent.key).await.expect("src"));

    // Verified 3 days ago MUST be deleted.
    assert!(!store.exists(Ns::Raw, &pdf_old.key).await.expect("pdf old"));
    assert!(!store.exists(Ns::Text, &txt_old.key).await.expect("txt old"));
    assert!(!store.exists(Ns::Raw, &src_old.key).await.expect("src old"));

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn cache_sweep_rechecks_guard_before_delete_and_skips_missing_or_empty_root() {
    with_database("sweep_guards", run_cache_sweep_guards).await;
}

/// Test-only `BlobStore` wrapper that injects a concurrent DB write on the first
/// `exists` check, simulating an ingest adding an unverified row between
/// candidate loading and `store.delete`.
struct RaceStore {
    inner: FsStore,
    pool: PgPool,
    pdf_sha: String,
    txt_sha: String,
    src_sha: String,
    fired: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait]
impl BlobStore for RaceStore {
    async fn put_cas(&self, ns: Ns, bytes: Bytes) -> anyhow::Result<(lanka_store::BlobRef, bool)> {
        self.inner.put_cas(ns, bytes).await
    }
    async fn put_cas_file(
        &self,
        ns: Ns,
        src: &std::path::Path,
    ) -> anyhow::Result<(lanka_store::BlobRef, bool)> {
        self.inner.put_cas_file(ns, src).await
    }
    async fn adopt_tmp(
        &self,
        ns: Ns,
        tmp: &std::path::Path,
        sha256: [u8; 32],
        bytes: u64,
    ) -> anyhow::Result<(lanka_store::BlobRef, bool)> {
        self.inner.adopt_tmp(ns, tmp, sha256, bytes).await
    }
    async fn put_named(
        &self,
        ns: Ns,
        key: &str,
        src: &std::path::Path,
    ) -> anyhow::Result<lanka_store::BlobRef> {
        self.inner.put_named(ns, key, src).await
    }
    async fn get(&self, r: &lanka_store::BlobRef) -> anyhow::Result<Bytes> {
        self.inner.get(r).await
    }
    async fn reader(&self, ns: Ns, key: &str) -> anyhow::Result<lanka_store::BoxAsyncRead> {
        self.inner.reader(ns, key).await
    }
    async fn exists(&self, ns: Ns, key: &str) -> anyhow::Result<bool> {
        if !self.fired.swap(true, Ordering::SeqCst) {
            // Simulate concurrent ingests adding unverified references after load_*_candidates:
            // 1. unverified docs.files sibling sharing pdf_sha and txt_sha
            // 2. unverified docs.files row sharing src_sha
            sqlx::query(
                "INSERT INTO docs.documents (doc_id, collection, number, issued_on, title, upstream_id, meta_hash)
                 VALUES ('gze-race-sib', 'lk-gazette-extraordinary', '9999', '2026-09-10', '{\"en\":\"sib\"}', 'ur', 'hr')",
            )
            .execute(&self.pool)
            .await?;
            sqlx::query(
                "INSERT INTO docs.files (doc_id, lang, upstream_path, status, sha256, bytes, fetched_at, text_sha256, local, text_local)
                 VALUES ('gze-race-sib', 'en', 'sib.pdf', 'ok', $1, 100, now(), $2, true, true),
                        ('gze-race-sib', 'si', 'sib2.pdf', 'ok', $3, 100, now(), NULL, true, false)",
            )
            .bind(&self.pdf_sha)
            .bind(&self.txt_sha)
            .bind(&self.src_sha)
            .execute(&self.pool)
            .await?;
        }
        self.inner.exists(ns, key).await
    }
    async fn delete(&self, ns: Ns, key: &str) -> anyhow::Result<()> {
        self.inner.delete(ns, key).await
    }
    fn local_path(&self, ns: Ns, key: &str) -> Option<PathBuf> {
        self.inner.local_path(ns, key)
    }
    fn local_root(&self) -> Option<&std::path::Path> {
        self.inner.local_root()
    }
    fn tmp_file(&self, hint: &str) -> anyhow::Result<PathBuf> {
        self.inner.tmp_file(hint)
    }
}

#[allow(clippy::too_many_lines)]
async fn run_cache_sweep_guards(url: String) {
    use lanka_ingest::docs::prune::SweepOptions;
    use std::time::{Duration, SystemTime};

    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root: PathBuf =
        std::env::temp_dir().join(format!("lanka-sweep-guards-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let store = FsStore::new(root.join("store"));
    let day = Duration::from_secs(86_400);

    // Seed an eligible verified old PDF, text, and source artifact.
    let b_pdf = archive_doc(
        &pool,
        &store,
        "gze-8201-01",
        "en",
        &[b'G'; 100],
        "2026-09-01",
    )
    .await;
    let (b_txt, _) = store
        .put_cas(Ns::Text, Bytes::from_static(b"guarded text"))
        .await
        .expect("txt");
    sqlx::query(
        "INSERT INTO docs.text_archives
            (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
             manifest_asset, manifest_sha256, manifest_bytes, verified_at)
         VALUES ('2026-09', 'o/r', 'text-2026-09', 'text-2026-09.tar.gz', 1,
                 'https://example.invalid/t.tar.gz', repeat('a', 64), 10, 1,
                 'manifest-2026-09.jsonl', repeat('b', 64), 10, now())",
    )
    .execute(&pool)
    .await
    .expect("text archive");
    sqlx::query(
        "UPDATE docs.files SET mirror_repo = 'o/r', mirror_tag = 't', mirror_asset = 'g.pdf',
                mirror_asset_id = 1, mirror_url = 'https://example.invalid/g.pdf',
                mirror_sha256 = $1, mirror_verified_at = now() - interval '5 days',
                text_status = 'text', text_sha256 = $2, text_mirror_month = '2026-09', text_mirror_scope = 'public',
                text_mirror_sha256 = $2, text_mirror_verified_at = now() - interval '5 days',
                local = true, text_local = true
          WHERE doc_id = 'gze-8201-01'",
    )
    .bind(b_pdf.hex())
    .bind(b_txt.hex())
    .execute(&pool)
    .await
    .expect("verify pdf+text");

    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ('cc-by-4.0', 'attribution', 'bulk', false) ON CONFLICT (id) DO NOTHING",
    )
    .execute(&pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
            cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ('guard-src', 'Pub', 'Guard Source', 'https://example.org', 'csv', 'https://example.org/x',
                 'none', 'cc-by-4.0', 'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', '{}', '\\x00')",
    )
    .execute(&pool)
    .await
    .expect("source");
    let (b_src, _) = store
        .put_cas(Ns::Raw, Bytes::from_static(b"guarded source bytes"))
        .await
        .expect("src");
    sqlx::query(
        "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, media_type, archive_path,
            mirror_repo, mirror_tag, mirror_asset, mirror_asset_id, mirror_url, mirror_sha256, mirror_verified_at, local)
         VALUES ($1, 'guard-src', 'https://example.org/g.csv', now() - interval '5 days', $2, 'text/csv', $3,
            'o/s', 'guard-src', 'g.csv', 1, 'https://example.invalid/g.csv', $4, now() - interval '5 days', true)",
    )
    .bind(b_src.sha256.as_slice())
    .bind(i64::try_from(b_src.bytes).expect("bytes"))
    .bind(b_src.rel_path())
    .bind(b_src.hex())
    .execute(&pool)
    .await
    .expect("verified artifact");

    for (ns, key) in [
        (Ns::Raw, b_pdf.key.as_str()),
        (Ns::Text, b_txt.key.as_str()),
        (Ns::Raw, b_src.key.as_str()),
    ] {
        let p = store.local_path(ns, key).expect("path");
        std::fs::File::options()
            .write(true)
            .open(&p)
            .expect("open")
            .set_modified(SystemTime::now() - 5 * day)
            .expect("set_modified");
    }

    // 1. Missing store root: flag repair must do nothing, report skipped, and keep all local flags true.
    let missing_store = FsStore::new(root.join("does-not-exist"));
    let rep_missing = prune::sweep(
        &pool,
        &missing_store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: None,
        },
    )
    .await
    .expect("missing root sweep");
    assert_eq!(rep_missing.skipped.as_deref(), Some("store_not_ready"));
    assert_eq!(rep_missing.already_absent, 0, "{rep_missing:?}");
    assert_eq!(rep_missing.pruned, 0, "{rep_missing:?}");

    // 2. Empty store root directory: flag repair must still do nothing.
    let empty_root = root.join("empty-mount");
    std::fs::create_dir_all(&empty_root).expect("mkdir empty");
    let empty_store = FsStore::new(&empty_root);
    let rep_empty = prune::sweep(
        &pool,
        &empty_store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: None,
        },
    )
    .await
    .expect("empty root sweep");
    assert_eq!(rep_empty.skipped.as_deref(), Some("store_not_ready"));
    assert_eq!(rep_empty.already_absent, 0, "{rep_empty:?}");
    assert_eq!(rep_empty.pruned, 0, "{rep_empty:?}");

    // 2b. Store root populated only with archive git clones (missing raw/ and text/):
    //     must still trip the guard and report sweep: {"skipped": "store_not_ready"}.
    let clones_root = root.join("clones-only-mount");
    std::fs::create_dir_all(clones_root.join("archive-gazettes")).expect("mkdir clone1");
    std::fs::create_dir_all(clones_root.join("archive-sources")).expect("mkdir clone2");
    let clones_store = FsStore::new(&clones_root);
    let rep_clones = prune::sweep(
        &pool,
        &clones_store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: None,
        },
    )
    .await
    .expect("clones-only root sweep");
    assert_eq!(rep_clones.skipped.as_deref(), Some("store_not_ready"));
    assert_eq!(rep_clones.already_absent, 0, "{rep_clones:?}");
    assert_eq!(rep_clones.pruned, 0, "{rep_clones:?}");
    assert_eq!(
        lanka_ingest::docs::archive::sweep_result_json(&rep_clones).expect("sweep json"),
        serde_json::json!({ "skipped": "store_not_ready" })
    );

    // 2c. Store root with non-empty raw/ but empty text/: must still trip the guard.
    std::fs::create_dir_all(clones_root.join("raw/aa")).expect("mkdir raw/aa");
    std::fs::create_dir_all(clones_root.join("text")).expect("mkdir empty text");
    let rep_half = prune::sweep(
        &pool,
        &clones_store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: None,
        },
    )
    .await
    .expect("half-ready root sweep");
    assert_eq!(rep_half.skipped.as_deref(), Some("store_not_ready"));
    assert_eq!(rep_half.already_absent, 0, "{rep_half:?}");
    assert_eq!(rep_half.pruned, 0, "{rep_half:?}");

    let (pdf_local, txt_local): (bool, bool) =
        sqlx::query_as("SELECT local, text_local FROM docs.files WHERE doc_id = 'gze-8201-01'")
            .fetch_one(&pool)
            .await
            .expect("flags");
    let src_local: bool =
        sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE source_id = 'guard-src'")
            .fetch_one(&pool)
            .await
            .expect("src flag");
    assert!(
        pdf_local && txt_local && src_local,
        "missing or empty store root must never clear local flags"
    );

    // 3. Re-check guard before delete: concurrent ingest adds unverified references after
    //    candidate load -> sweep must refuse to delete any of the three blobs.
    let race_store = RaceStore {
        inner: store.clone(),
        pool: pool.clone(),
        pdf_sha: b_pdf.hex(),
        txt_sha: b_txt.hex(),
        src_sha: b_src.hex(),
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let rep_race = prune::sweep(
        &pool,
        &race_store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: None,
        },
    )
    .await
    .expect("race sweep");
    assert_eq!(rep_race.pruned, 0, "all 3 must be skipped: {rep_race:?}");
    assert!(store.exists(Ns::Raw, &b_pdf.key).await.expect("pdf kept"));
    assert!(store.exists(Ns::Text, &b_txt.key).await.expect("txt kept"));
    assert!(store.exists(Ns::Raw, &b_src.key).await.expect("src kept"));

    let (pdf_local2, txt_local2): (bool, bool) =
        sqlx::query_as("SELECT local, text_local FROM docs.files WHERE doc_id = 'gze-8201-01'")
            .fetch_one(&pool)
            .await
            .expect("flags after race");
    let src_local2: bool =
        sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE source_id = 'guard-src'")
            .fetch_one(&pool)
            .await
            .expect("src flag after race");
    assert!(pdf_local2 && txt_local2 && src_local2);

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_job_records_skipped_sweep_when_token_is_missing() {
    with_database("archive_job_notok", run_archive_job_no_token).await;
}

async fn run_archive_job_no_token(url: String) {
    use lanka_ingest::docs::archive::{self, ArchiveConfig};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");

    // Minimal local HTTP server returning an empty RSC listing for incremental harvest.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = "1:{\"data\":[],\"pagination\":{\"page\":1,\"limit\":200,\"total\":0,\"totalPages\":0}}\n";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/x-component\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    sqlx::query(
        "UPDATE docs.collections
            SET harvest = jsonb_set(
                    jsonb_set(harvest, '{pageUrl}', to_jsonb($1::text)),
                    '{actionId}', to_jsonb('deadbeef'::text)
                )
          WHERE id = $2",
    )
    .bind(format!("http://{addr}/listing"))
    .bind(COLLECTION)
    .execute(&pool)
    .await
    .expect("point collection at local server");

    let root = std::env::temp_dir().join(format!("lanka-job-notok-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let store = FsStore::new(root.join("store"));

    let cfg = ArchiveConfig {
        token: None,
        repo: REPO.to_owned(),
        dir: root.join("archive-gazettes"),
        collection: COLLECTION.to_owned(),
        extra: Vec::new(),
        autoprune: true,
        cache_age: Duration::from_secs(2 * 86_400),
        cache_max_bytes: 2 * 1024 * 1024 * 1024,
        sources_repo: "test-org/archive-sources".to_owned(),
        sources_dir: root.join("archive-sources"),
        private_repo: None,
        private_dir: root.join("archive-private"),
        snapshot: lanka_ingest::srcarchive::snapshot::SnapshotSettings::default(),
    };

    let out = archive::run_job(&pool, &store, &cfg, None)
        .await
        .expect("run_job without token");
    assert_eq!(out["mirror"], serde_json::json!({ "skipped": "no_token" }));
    assert_eq!(out["sources"], serde_json::json!({ "skipped": "no_token" }));
    assert_eq!(out["sweep"], serde_json::json!({ "skipped": "no_token" }));
    assert_eq!(out["snapshot"], serde_json::json!({ "skipped": "off" }));

    let _ = server.await;
    let _ = std::fs::remove_dir_all(&root);
}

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

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use async_trait::async_trait;
use bytes::Bytes;
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::gh::{Asset, Gh, GhError, Release};
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::prune::{self, PruneOptions};
use lanka_ingest::docs::readthrough;
use lanka_store::{BlobStore, FsStore, Ns};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Executor, PgConnection, PgPool};

const COLLECTION: &str = "lk-gazette-extraordinary";
const REPO: &str = "test-org/archive";

// ── an in-memory GitHub ────────────────────────────────────────────────────

#[derive(Default)]
struct FakeState {
    next_id: u64,
    /// tag -> (release id, assets)
    releases: BTreeMap<String, (u64, Vec<Asset>)>,
    uploads: Vec<(String, String)>,
    deleted_assets: Vec<String>,
    deleted_releases: Vec<String>,
    created_releases: Vec<String>,
    /// the first upload of these names is reported with a wrong digest
    corrupt_once: HashSet<String>,
}

#[derive(Default)]
struct FakeGh(Mutex<FakeState>);

impl FakeGh {
    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.0.lock().expect("fake state")
    }

    fn preseed(&self, tag: &str, name: &str, digest_hex: &str, size: u64) {
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id;
        let rel = st
            .releases
            .entry(tag.to_owned())
            .or_insert((id + 1000, Vec::new()));
        rel.1.push(Asset {
            id,
            name: name.to_owned(),
            size,
            digest: Some(format!("sha256:{digest_hex}")),
            state: "uploaded".to_owned(),
        });
    }

    fn assets(&self, tag: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .state()
            .releases
            .get(tag)
            .map(|r| r.1.iter().map(|a| a.name.clone()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    fn asset(&self, tag: &str, name: &str) -> Asset {
        self.state().releases[tag]
            .1
            .iter()
            .find(|a| a.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{tag}/{name} not on the fake"))
    }
}

#[async_trait]
impl Gh for FakeGh {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError> {
        Ok(self.state().releases.get(tag).map(|r| Release {
            id: r.0,
            tag_name: tag.to_owned(),
        }))
    }

    async fn create_release(&self, tag: &str, _t: &str, _n: &str) -> Result<Release, GhError> {
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id + 1000;
        st.releases.insert(tag.to_owned(), (id, Vec::new()));
        st.created_releases.push(tag.to_owned());
        Ok(Release {
            id,
            tag_name: tag.to_owned(),
        })
    }

    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError> {
        Ok(self
            .state()
            .releases
            .values()
            .find(|r| r.0 == release_id)
            .map(|r| r.1.clone())
            .unwrap_or_default())
    }

    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError> {
        self.state()
            .releases
            .values()
            .flat_map(|r| &r.1)
            .find(|a| a.id == asset_id)
            .cloned()
            .ok_or(GhError::NotFound)
    }

    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError> {
        let data = std::fs::read(path).map_err(|e| GhError::Other(e.into()))?;
        let mut st = self.state();
        st.next_id += 1;
        let id = st.next_id;
        let corrupt = st.corrupt_once.remove(name);
        let digest = if corrupt {
            "0".repeat(64)
        } else {
            hex::encode(Sha256::digest(&data))
        };
        let (tag, rel) = st
            .releases
            .iter_mut()
            .find(|(_, r)| r.0 == release_id)
            .ok_or(GhError::NotFound)?;
        if rel.1.iter().any(|a| a.name == name) {
            return Err(GhError::AlreadyExists);
        }
        let asset = Asset {
            id,
            name: name.to_owned(),
            size: data.len() as u64,
            digest: Some(format!("sha256:{digest}")),
            state: "uploaded".to_owned(),
        };
        rel.1.push(asset.clone());
        let tag = tag.clone();
        st.uploads.push((tag, name.to_owned()));
        Ok(asset)
    }

    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError> {
        let mut st = self.state();
        let mut gone = Vec::new();
        for r in st.releases.values_mut() {
            r.1.retain(|a| {
                if a.id == asset_id {
                    gone.push(a.name.clone());
                    false
                } else {
                    true
                }
            });
        }
        st.deleted_assets.extend(gone);
        Ok(())
    }

    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError> {
        let mut st = self.state();
        st.releases.retain(|_, r| r.0 != release_id);
        st.deleted_releases.push(tag.to_owned());
        Ok(())
    }
}

// ── helpers ────────────────────────────────────────────────────────────────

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

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

async fn seed_doc(pool: &PgPool, doc_id: &str, number: &str, issued: &str) {
    sqlx::query(
        "INSERT INTO docs.documents (doc_id, collection, number, sub_number, issued_on, title,
                                    upstream_id, meta_hash)
         VALUES ($1, $2, $3, '01', $4::date, '{\"en\": \"A title\"}', $5, 'h')",
    )
    .bind(doc_id)
    .bind(COLLECTION)
    .bind(number)
    .bind(issued)
    .bind(format!("up-{doc_id}"))
    .execute(pool)
    .await
    .expect("document");
    sqlx::query(
        "INSERT INTO docs.document_revisions (doc_id, seen_at, meta_hash, record)
         VALUES ($1, now(), 'h', '{\"title\": \"A title\"}')",
    )
    .bind(doc_id)
    .execute(pool)
    .await
    .expect("revision");
}

async fn seed_file(pool: &PgPool, doc_id: &str, lang: &str, status: &str) {
    sqlx::query(
        "INSERT INTO docs.files (doc_id, lang, upstream_path, status) VALUES ($1, $2, $3, $4)",
    )
    .bind(doc_id)
    .bind(lang)
    .bind(format!("extra-gazette-content/{doc_id} ({lang}).pdf"))
    .bind(status)
    .execute(pool)
    .await
    .expect("file");
}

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

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// A bare remote and a working clone with one commit.
fn make_repo(root: &Path) -> (PathBuf, PathBuf) {
    let bare = root.join("remote.git");
    let work = root.join("archive");
    std::fs::create_dir_all(&work).expect("work dir");
    let o = Command::new("git")
        .args(["init", "--bare", "-b", "main"])
        .arg(&bare)
        .output()
        .expect("git init --bare");
    assert!(o.status.success());
    git(&work, &["init", "-b", "main"]);
    git(&work, &["config", "user.email", "archive@example.org"]);
    git(&work, &["config", "user.name", "Archive Test"]);
    git(&work, &["config", "commit.gpgsign", "false"]);
    git(
        &work,
        &["remote", "add", "origin", bare.to_str().expect("path")],
    );
    std::fs::write(work.join("NOTICE.md"), "licence\n").expect("notice");
    git(&work, &["add", "NOTICE.md"]);
    git(&work, &["commit", "-m", "docs: notice"]);
    git(&work, &["push", "-u", "origin", "main"]);
    (bare, work)
}

fn options(work: &Path, root: &Path) -> MirrorOptions {
    let mut o = MirrorOptions::new(work);
    o.github_repo = REPO.to_owned();
    o.concurrency = 2;
    o.work_dir = Some(root.join("work"));
    o
}

fn sha(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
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

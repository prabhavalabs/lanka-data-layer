//! An invariant harness over every operation that replaces a text tarball:
//! the daily archive job, `text-split --stage` (re-stage included),
//! `--promote` (interrupted included), `text-verify --upload`, the cache
//! sweep, reclassification in both directions, files that stop (and start
//! again) being ok, and new PDFs arriving in any month, staged or not.
//!
//! A small corpus (two months; public, title-only and unclassified gazettes)
//! starts in the pre-S1 state: one full public tarball per month, then the
//! gazettes are classified and the sweep evicts every text. A seeded
//! generator draws sequences of operations. Each sequence runs once cleanly,
//! counting the GitHub calls that touch text (tarball and manifest uploads,
//! deletes, renames and downloads, public and private), and then once per
//! call of every step with that call failing, in two modes: before it takes
//! effect, and after (GitHub did it, the client saw an error). After every
//! step, failed or not:
//!
//! 1. every ok text has at least one readable verified copy: in the local
//!    store, or marked verified against a recorded tarball that GitHub lists
//!    with the recorded digest and that holds the text;
//! 2. no public upload holds a text (or the text checksum) of a gazette that
//!    was title-only or unclassified when it was uploaded, and whenever any
//!    public asset still holds one (the old full tarball before the promote,
//!    a gazette reclassified after its text was published), `--check` says
//!    so.
//!
//! After the sequence a clean repair (`--stage`, `--promote`, the archive
//! job, twice) must reach a state that `--check` passes.
//!
//! Gated like the other Postgres tests (`LANKA_TEST_DATABASE_URL`).
//! `LANKA_SPLIT_HARNESS_SEQUENCES` (default 16) and `LANKA_SPLIT_HARNESS_SEED`
//! scale it; `LANKA_SPLIT_HARNESS_JOBS` (default 6) runs cases in parallel.

mod common;

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use common::{COLLECTION, FakeGh, make_repo, seed_doc, seed_file};
use futures::StreamExt;
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::gh::{Asset, Gh, GhError, Release};
use lanka_ingest::docs::mirror::{self, MirrorOptions};
use lanka_ingest::docs::textmirror::{self, CheckOptions, PrivateTarget};
use lanka_ingest::docs::textsplit::{self, CheckScope, SplitOptions};
use lanka_store::{BlobStore, FsStore, Ns};
use sha2::{Digest, Sha256};
use sqlx::{Connection, Executor, PgConnection, PgPool};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const REPO: &str = "test-org/archive";
const PRIV: &str = "test-org/archive-private";
const MONTHS: [&str; 2] = ["2026-10", "2026-11"];

// ── failure injection ──────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// The call fails before it takes effect.
    Before,
    /// GitHub does it; the client sees an error.
    After,
}

#[derive(Default)]
struct Ctl {
    /// Text calls of the current step.
    calls: u64,
    /// Fail the n-th text call of the current step.
    fail_at: Option<(u64, Mode)>,
    /// Texts (content, sha256) of gazettes title-only or unclassified when
    /// the current step started.
    secret: Vec<(Vec<u8>, String)>,
    /// Public uploads that held one of them.
    leaks: Vec<String>,
    /// Whether the failure fired.
    fired: bool,
}

impl Ctl {
    /// Counts a text call; true when it must fail.
    fn hit(&mut self) -> Option<Mode> {
        self.calls += 1;
        match self.fail_at {
            Some((n, m)) if n == self.calls => {
                self.fired = true;
                Some(m)
            }
            _ => None,
        }
    }
}

fn is_text(name: &str) -> bool {
    name.starts_with("text-") || name.starts_with("manifest-")
}

fn http500() -> GhError {
    GhError::Http {
        status: 500,
        message: "injected failure".into(),
    }
}

/// A GitHub double that counts (and can fail) the calls touching text.
struct FailGh {
    inner: Arc<FakeGh>,
    ctl: Arc<Mutex<Ctl>>,
    public: bool,
}

impl FailGh {
    fn name_of(&self, id: u64) -> Option<String> {
        self.inner
            .state()
            .releases
            .values()
            .flat_map(|r| &r.1)
            .find(|a| a.id == id)
            .map(|a| a.name.clone())
    }

    fn hit(&self, name: Option<&str>) -> Option<Mode> {
        if name.is_some_and(is_text) {
            self.ctl.lock().expect("ctl").hit()
        } else {
            None
        }
    }
}

fn tar_members(gz: &[u8]) -> Vec<Vec<u8>> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(gz));
    let Ok(entries) = ar.entries() else {
        return Vec::new();
    };
    entries
        .filter_map(|e| {
            let mut e = e.ok()?;
            let mut v = Vec::new();
            e.read_to_end(&mut v).ok()?;
            Some(v)
        })
        .collect()
}

/// Whether `data` (a tarball or a manifest) holds one of `secret`.
fn leaks(name: &str, data: &[u8], secret: &[(Vec<u8>, String)]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    for (_, sha) in secret {
        if text.contains(sha.as_str()) {
            return Some(format!("{name} holds the checksum {sha}"));
        }
    }
    if name.ends_with(".tar.gz") {
        for m in tar_members(data) {
            if secret.iter().any(|(t, _)| *t == m) {
                return Some(format!(
                    "{name} holds the text {:?}",
                    String::from_utf8_lossy(&m)
                ));
            }
        }
    }
    None
}

#[async_trait]
impl Gh for FailGh {
    async fn release_by_tag(&self, tag: &str) -> Result<Option<Release>, GhError> {
        self.inner.release_by_tag(tag).await
    }
    async fn create_release(&self, tag: &str, t: &str, n: &str) -> Result<Release, GhError> {
        self.inner.create_release(tag, t, n).await
    }
    async fn list_assets(&self, release_id: u64) -> Result<Vec<Asset>, GhError> {
        self.inner.list_assets(release_id).await
    }
    async fn get_asset(&self, asset_id: u64) -> Result<Asset, GhError> {
        self.inner.get_asset(asset_id).await
    }
    async fn upload_asset(
        &self,
        release_id: u64,
        name: &str,
        path: &Path,
    ) -> Result<Asset, GhError> {
        if self.public && is_text(name) {
            let data = std::fs::read(path).map_err(|e| GhError::Other(e.into()))?;
            let mut c = self.ctl.lock().expect("ctl");
            if let Some(l) = leaks(name, &data, &c.secret) {
                c.leaks.push(l);
            }
        }
        match self.hit(Some(name)) {
            Some(Mode::Before) => Err(http500()),
            Some(Mode::After) => {
                self.inner.upload_asset(release_id, name, path).await?;
                Err(http500())
            }
            None => self.inner.upload_asset(release_id, name, path).await,
        }
    }
    async fn delete_asset(&self, asset_id: u64) -> Result<(), GhError> {
        let name = self.name_of(asset_id);
        match self.hit(name.as_deref()) {
            Some(Mode::Before) => Err(http500()),
            Some(Mode::After) => {
                self.inner.delete_asset(asset_id).await?;
                Err(http500())
            }
            None => self.inner.delete_asset(asset_id).await,
        }
    }
    async fn rename_asset(&self, asset_id: u64, name: &str) -> Result<Asset, GhError> {
        match self.hit(Some(name)) {
            Some(Mode::Before) => Err(http500()),
            Some(Mode::After) => {
                self.inner.rename_asset(asset_id, name).await?;
                Err(http500())
            }
            None => self.inner.rename_asset(asset_id, name).await,
        }
    }
    async fn delete_release(&self, release_id: u64, tag: &str) -> Result<(), GhError> {
        self.inner.delete_release(release_id, tag).await
    }
    async fn repo_is_private(&self) -> Result<bool, GhError> {
        self.inner.repo_is_private().await
    }
    async fn list_releases(&self) -> Result<Vec<Release>, GhError> {
        self.inner.list_releases().await
    }
    async fn download_asset(&self, asset_id: u64, dest: &Path) -> Result<(), GhError> {
        let name = self.name_of(asset_id);
        if self.hit(name.as_deref()).is_some() {
            return Err(http500());
        }
        self.inner.download_asset(asset_id, dest).await
    }
}

/// The public release assets over HTTP (the public read-through downloads
/// `https://github.com/<repo>/releases/download/<tag>/<asset>`; the harness
/// points the recorded URLs here). Each download is a text call.
async fn serve(gh: Arc<FakeGh>, ctl: Arc<Mutex<Ctl>>) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = l.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let gh = Arc::clone(&gh);
            let ctl = Arc::clone(&ctl);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let mut parts = path.rsplit('/');
                let (asset, tag) = (
                    parts.next().unwrap_or_default().to_owned(),
                    parts.next().unwrap_or_default().to_owned(),
                );
                let fail = is_text(&asset) && ctl.lock().expect("ctl").hit().is_some();
                let body = if fail {
                    None
                } else {
                    let st = gh.state();
                    st.releases
                        .get(&tag)
                        .and_then(|r| r.1.iter().find(|a| a.name == asset))
                        .and_then(|a| st.blobs.get(&a.id).cloned())
                };
                let resp = match body {
                    Some(body) => {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&body);
                        r
                    }
                    None if fail => b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = s.write_all(&resp).await;
            });
        }
    });
    format!("http://{addr}")
}

// ── operations ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Public,
    TitleOnly,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Daily,
    Stage,
    Promote,
    Verify,
    Sweep,
    /// A gazette of a public kind becomes title-only (the n-th such).
    ToPrivate(usize),
    /// A title-only or unclassified gazette becomes public.
    ToPublic(usize),
    /// A new gazette with its text arrives in a month.
    NewPdf(usize, Class),
    /// An ok file stops being ok.
    Unok(usize),
    /// A file that is not ok is ok again.
    Reok(usize),
}

/// xorshift64*: deterministic, no dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).expect("usize")
    }
}

fn draw(rng: &mut Rng) -> Op {
    // weighted towards the operations that replace tarballs
    match rng.below(16) {
        0 | 1 => Op::Daily,
        2..=4 => Op::Stage,
        5 | 6 => Op::Promote,
        7 => Op::Verify,
        8 | 9 => Op::Sweep,
        10 => Op::ToPrivate(rng.below(4)),
        11 => Op::ToPublic(rng.below(4)),
        12 | 13 => Op::NewPdf(
            rng.below(MONTHS.len()),
            [Class::Public, Class::TitleOnly, Class::Unknown][rng.below(3)],
        ),
        14 => Op::Unok(rng.below(6)),
        _ => Op::Reok(rng.below(4)),
    }
}

fn sequences(n: usize, seed: u64) -> Vec<Vec<Op>> {
    let mut rng = Rng(seed | 1);
    let mut out = vec![
        // the reviewer's B4 case: stage, evict, reclassify, re-stage
        vec![Op::Stage, Op::Sweep, Op::ToPrivate(0), Op::Stage, Op::Sweep],
        // the owner's path
        vec![Op::Stage, Op::Sweep, Op::Promote, Op::Daily, Op::Sweep],
        // new PDFs in a staged month, then the daily job and the sweep
        vec![
            Op::Stage,
            Op::NewPdf(1, Class::Public),
            Op::NewPdf(1, Class::TitleOnly),
            Op::Daily,
            Op::Sweep,
            Op::Stage,
            Op::Sweep,
        ],
        // a public text leaves for a reason that is not its kind
        vec![
            Op::Daily,
            Op::Sweep,
            Op::Unok(0),
            Op::Daily,
            Op::Sweep,
            Op::Reok(0),
        ],
        // text-verify --upload and a promoted month reclassified
        vec![
            Op::Stage,
            Op::Promote,
            Op::Sweep,
            Op::ToPublic(0),
            Op::Verify,
            Op::Sweep,
            Op::Daily,
        ],
    ];
    // a file no longer ok when its month is first staged: its text is in the
    // old public tarball only, which the promote deletes (one per file)
    out.extend((0..4).map(|i| vec![Op::Unok(i), Op::Stage, Op::Promote, Op::Reok(0)]));
    // re-stages after the staged tarball changed (the restage path when the
    // recorded `.next` asset is gone, now that a deleted asset answers 404)
    out.extend([
        vec![Op::Stage, Op::NewPdf(0, Class::Public), Op::Stage],
        vec![Op::Stage, Op::ToPrivate(0), Op::Stage],
        vec![Op::Stage, Op::ToPublic(0), Op::Stage],
    ]);
    let fixed = out.len();
    while out.len() < n {
        let len = 4 + rng.below(3);
        out.push((0..len).map(|_| draw(&mut rng)).collect());
    }
    out.truncate(n.max(fixed));
    out
}

struct World {
    pool: PgPool,
    store: FsStore,
    root: PathBuf,
    work: PathBuf,
    pub_fake: Arc<FakeGh>,
    priv_fake: Arc<FakeGh>,
    pub_gh: FailGh,
    priv_gh: FailGh,
    ctl: Arc<Mutex<Ctl>>,
    base: String,
    new_docs: usize,
}

fn text_of(doc: &str) -> String {
    format!("the text of {doc}")
}

fn kind_of(c: Class) -> Option<&'static str> {
    match c {
        Class::Public => Some("appointments"),
        Class::TitleOnly => Some("land_acquisition"),
        Class::Unknown => None,
    }
}

async fn gazette(pool: &PgPool, store: &FsStore, doc: &str, month: &str, kind: Option<&str>) {
    let number = doc.split('-').nth(1).expect("number");
    seed_doc(pool, doc, number, &format!("{month}-07")).await;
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
        .put_cas(Ns::Text, Bytes::from(text_of(doc).into_bytes()))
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
}

/// The corpus: per month a public gazette, a title-only one and an
/// unclassified one (and a second public one in the first month).
const CORPUS: [(&str, usize, Class); 7] = [
    ("gze-4101-01", 0, Class::Public),
    ("gze-4102-01", 0, Class::TitleOnly),
    ("gze-4103-01", 0, Class::Unknown),
    ("gze-4104-01", 0, Class::Public),
    ("gze-4201-01", 1, Class::Public),
    ("gze-4202-01", 1, Class::TitleOnly),
    ("gze-4203-01", 1, Class::Unknown),
];

fn mirror_opts(w: &World) -> MirrorOptions {
    let mut o = MirrorOptions::new(&w.work);
    o.github_repo = REPO.to_owned();
    o.clone_url = Some(w.root.join("remote.git").to_string_lossy().into_owned());
    o.concurrency = 2;
    o.work_dir = Some(w.root.join("mwork"));
    o.private_repo = Some(PRIV.to_owned());
    o
}

fn split_opts(w: &World) -> SplitOptions {
    SplitOptions {
        collection: COLLECTION.to_owned(),
        months: Vec::new(),
        work: w.root.join("split"),
        dry_run: false,
    }
}

fn target(w: &World) -> PrivateTarget<'_> {
    PrivateTarget {
        gh: &w.priv_gh,
        repo: PRIV,
    }
}

/// The recorded public URLs point at the harness's server.
async fn local_urls(w: &World) {
    sqlx::query("UPDATE docs.text_archives SET url = replace(url, 'https://github.com', $1)")
        .bind(&w.base)
        .execute(&w.pool)
        .await
        .expect("urls");
}

async fn setup(url: &str, root: PathBuf) -> World {
    let pool = db::connect(url, PoolRole::Ingest).await.expect("pool");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("root");
    let store = FsStore::new(root.join("store"));
    let (_bare, work) = make_repo(&root);
    let pub_fake = Arc::new(FakeGh::default());
    let priv_fake = Arc::new(FakeGh::private());
    let ctl = Arc::new(Mutex::new(Ctl::default()));
    let base = serve(Arc::clone(&pub_fake), Arc::clone(&ctl)).await;
    let w = World {
        pub_gh: FailGh {
            inner: Arc::clone(&pub_fake),
            ctl: Arc::clone(&ctl),
            public: true,
        },
        priv_gh: FailGh {
            inner: Arc::clone(&priv_fake),
            ctl: Arc::clone(&ctl),
            public: false,
        },
        pool,
        store,
        root,
        work,
        pub_fake,
        priv_fake,
        ctl,
        base,
        new_docs: 0,
    };
    // pre-S1: every gazette public, one full public tarball per month
    for (doc, m, _) in CORPUS {
        gazette(&w.pool, &w.store, doc, MONTHS[m], Some("appointments")).await;
    }
    let mut o = mirror_opts(&w);
    o.private_repo = None;
    let rep = mirror::run_with(&w.pool, &w.store, COLLECTION, &o, &w.pub_gh)
        .await
        .expect("legacy mirror");
    assert_eq!(rep.failed, 0, "{rep:?}");
    // every text evicted
    let pruned = textmirror::prune(&w.pool, &w.store, COLLECTION, &[], None, false)
        .await
        .expect("prune");
    assert_eq!(pruned.pruned, CORPUS.len());
    // then classified
    for (doc, _, c) in CORPUS {
        sqlx::query("UPDATE docs.documents SET kind = $2 WHERE doc_id = $1")
            .bind(doc)
            .bind(kind_of(c))
            .execute(&w.pool)
            .await
            .expect("classify");
    }
    local_urls(&w).await;
    w
}

/// Texts of gazettes title-only or unclassified now (any status).
async fn secret_texts(w: &World) -> Vec<(Vec<u8>, String)> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT f.doc_id, f.text_sha256 FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE f.text_sha256 IS NOT NULL AND docs.required_text_scope(d.kind) = 'private'",
    )
    .fetch_all(&w.pool)
    .await
    .expect("secret");
    rows.into_iter()
        .map(|(d, s)| (text_of(&d).into_bytes(), s))
        .collect()
}

async fn nth_doc(w: &World, sql: &str, i: usize) -> Option<String> {
    let docs: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_all(&w.pool)
        .await
        .expect("docs");
    (!docs.is_empty()).then(|| docs[i % docs.len()].clone())
}

/// Runs one operation; its error (an injected failure, a refusal) is the
/// operation's outcome, not the harness's.
async fn run_op(w: &mut World, op: Op) -> String {
    match op {
        Op::Daily => {
            let mut o = mirror_opts(w);
            o.months = MONTHS.iter().map(|m| (*m).to_owned()).collect();
            match mirror::run_with_private(
                &w.pool,
                &w.pool,
                &w.store,
                COLLECTION,
                &o,
                &w.pub_gh,
                Some(&w.priv_gh),
            )
            .await
            {
                Ok(r) if r.failed == 0 => "ok".to_owned(),
                Ok(r) => format!("failed: {:?}", r.errors),
                Err(e) => format!("error: {e:#}"),
            }
        }
        Op::Stage => match textsplit::stage(
            &w.pool,
            &w.store,
            &w.pub_gh,
            REPO,
            Some(target(w)),
            &split_opts(w),
        )
        .await
        {
            Ok(r) => format!(
                "{:?}",
                r.months
                    .iter()
                    .map(|m| (m.outcome.clone(), m.detail.clone()))
                    .collect::<Vec<_>>()
            ),
            Err(e) => format!("error: {e:#}"),
        },
        Op::Promote => {
            match textsplit::promote(&w.pool, &w.pub_gh, REPO, Some(target(w)), &split_opts(w))
                .await
            {
                Ok(r) => format!(
                    "{:?}",
                    r.months
                        .iter()
                        .map(|m| (m.outcome.clone(), m.detail.clone()))
                        .collect::<Vec<_>>()
                ),
                Err(e) => format!("error: {e:#}"),
            }
        }
        Op::Verify => match textmirror::check_months_with_private(
            &w.pool,
            &w.store,
            &w.pub_gh,
            REPO,
            Some(target(w)),
            &CheckOptions {
                collection: COLLECTION.to_owned(),
                months: Vec::new(),
                work: w.root.join("vwork"),
                record_rows: true,
                upload: true,
                dry_run: false,
            },
        )
        .await
        {
            Ok(r) => format!(
                "{:?}",
                r.iter().map(|m| m.outcome.clone()).collect::<Vec<_>>()
            ),
            Err(e) => format!("error: {e:#}"),
        },
        Op::Sweep => match textmirror::prune(&w.pool, &w.store, COLLECTION, &[], None, false).await
        {
            Ok(r) => format!("pruned {}", r.pruned),
            Err(e) => format!("error: {e:#}"),
        },
        Op::ToPrivate(i) | Op::ToPublic(i) => {
            let (sql, kind) = if matches!(op, Op::ToPrivate(_)) {
                (
                    "SELECT doc_id FROM docs.documents WHERE docs.required_text_scope(kind) = 'public' ORDER BY doc_id",
                    Some("weekly_legal"),
                )
            } else {
                (
                    "SELECT doc_id FROM docs.documents WHERE docs.required_text_scope(kind) = 'private' ORDER BY doc_id",
                    Some("appointments"),
                )
            };
            let Some(doc) = nth_doc(w, sql, i).await else {
                return "none".to_owned();
            };
            sqlx::query("UPDATE docs.documents SET kind = $2 WHERE doc_id = $1")
                .bind(&doc)
                .bind(kind)
                .execute(&w.pool)
                .await
                .expect("reclassify");
            doc
        }
        Op::NewPdf(m, c) => {
            w.new_docs += 1;
            let doc = format!("gze-{}-01", 4500 + w.new_docs);
            gazette(&w.pool, &w.store, &doc, MONTHS[m], kind_of(c)).await;
            doc
        }
        Op::Unok(i) | Op::Reok(i) => {
            let (sql, status) = if matches!(op, Op::Unok(_)) {
                (
                    "SELECT doc_id FROM docs.files WHERE status = 'ok' ORDER BY doc_id",
                    "corrupt",
                )
            } else {
                (
                    "SELECT doc_id FROM docs.files WHERE status <> 'ok' ORDER BY doc_id",
                    "ok",
                )
            };
            let Some(doc) = nth_doc(w, sql, i).await else {
                return "none".to_owned();
            };
            sqlx::query("UPDATE docs.files SET status = $2 WHERE doc_id = $1")
                .bind(&doc)
                .bind(status)
                .execute(&w.pool)
                .await
                .expect("status");
            doc
        }
    }
}

// ── the invariants ─────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct TextRow {
    doc_id: String,
    text_sha256: String,
    mirror_sha: Option<String>,
    scope: Option<String>,
    verified: bool,
    asset: Option<String>,
    asset_id: Option<i64>,
    tag: Option<String>,
    sha256: Option<String>,
    bytes: Option<i64>,
}

/// The bytes GitHub holds for the recorded asset, when it matches the record.
fn recorded_blob(gh: &FakeGh, r: &TextRow) -> Option<Vec<u8>> {
    let (tag, asset, sha, bytes) = (
        r.tag.as_ref()?,
        r.asset.as_ref()?,
        r.sha256.as_ref()?,
        r.bytes?,
    );
    let st = gh.state();
    let assets = &st.releases.get(tag)?.1;
    // by name (the public read-through's URL); by id only for a promote
    // interrupted between its rename and its record (the next promote
    // records the stable name)
    let a = assets.iter().find(|a| a.name == *asset).or_else(|| {
        assets.iter().find(|a| {
            r.asset_id
                .is_some_and(|i| i64::try_from(a.id).ok() == Some(i))
        })
    })?;
    if !a.matches(sha, u64::try_from(bytes).ok()?) {
        return None;
    }
    let data = st.blobs.get(&a.id)?.clone();
    (hex::encode(Sha256::digest(&data)) == *sha).then_some(data)
}

async fn invariants(w: &World) -> Vec<String> {
    let mut bad = Vec::new();
    // 1. every ok text: local, or verified in a recorded tarball GitHub holds
    let rows: Vec<TextRow> = sqlx::query_as(
        "SELECT f.doc_id, f.text_sha256, f.text_mirror_sha256 AS mirror_sha,
                f.text_mirror_scope AS scope, f.text_mirror_verified_at IS NOT NULL AS verified,
                a.asset, a.asset_id, a.tag, a.sha256, a.bytes
           FROM docs.files f
           LEFT JOIN docs.text_archives a ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
          WHERE f.status = 'ok' AND f.text_sha256 IS NOT NULL ORDER BY f.doc_id",
    )
    .fetch_all(&w.pool)
    .await
    .expect("rows");
    for r in &rows {
        let local = w
            .store
            .exists(
                Ns::Text,
                &textmirror::text_ref(&r.text_sha256).expect("ref").key,
            )
            .await
            .expect("exists");
        if local {
            continue;
        }
        let gh = match r.scope.as_deref() {
            Some("public") => &w.pub_fake,
            Some("private") => &w.priv_fake,
            _ => {
                bad.push(format!("{}: text lost (not local, not marked)", r.doc_id));
                continue;
            }
        };
        let ok = r.verified
            && r.mirror_sha.as_deref() == Some(r.text_sha256.as_str())
            && recorded_blob(gh, r).is_some_and(|data| {
                tar_members(&data)
                    .iter()
                    .any(|m| hex::encode(Sha256::digest(m)) == r.text_sha256)
            });
        if !ok {
            bad.push(format!(
                "{}: text lost: not local, marked {:?} against {:?}/{:?}, which GitHub does not hold with the recorded digest",
                r.doc_id, r.scope, r.tag, r.asset
            ));
        }
    }
    // 2a. no public upload held text title-only at the time
    bad.extend(
        w.ctl
            .lock()
            .expect("ctl")
            .leaks
            .iter()
            .map(|l| format!("leak: {l}")),
    );
    // 2b. title-only text still in a public asset: --check must say so
    let secret = secret_texts(w).await;
    let held: Vec<String> = {
        let st = w.pub_fake.state();
        st.releases
            .values()
            .flat_map(|r| &r.1)
            .filter(|a| is_text(&a.name))
            .filter_map(|a| leaks(&a.name, &st.blobs[&a.id], &secret))
            .collect()
    };
    if !held.is_empty() {
        let c = textsplit::check(
            &w.pool,
            Some((&w.pub_gh, REPO)),
            Some(target(w)),
            &split_opts(w),
            CheckScope {
                public: true,
                github: true,
            },
        )
        .await;
        if c.as_ref().is_ok_and(|c| c.ok) {
            bad.push(format!(
                "--check passes while public assets hold title-only text: {held:?}"
            ));
        }
    }
    bad
}

/// Runs `ops`, failing the `fail`-th text call of step `step`. Returns the
/// text calls per step, and the violations (with the trace that led there).
async fn run_case(
    url: String,
    root: PathBuf,
    ops: Vec<Op>,
    fail: Option<(usize, u64, Mode)>,
    repair: bool,
) -> (Vec<u64>, Vec<String>) {
    let mut w = setup(&url, root.clone()).await;
    let mut calls = Vec::new();
    let mut trace = Vec::new();
    let mut violations = Vec::new();
    let mut all: Vec<(Op, bool)> = ops.iter().map(|o| (*o, false)).collect();
    if repair {
        all.extend(
            [
                Op::Stage,
                Op::Promote,
                Op::Daily,
                Op::Stage,
                Op::Promote,
                Op::Daily,
            ]
            .into_iter()
            .map(|o| (o, true)),
        );
    }
    for (i, (op, is_repair)) in all.iter().enumerate() {
        let secret = secret_texts(&w).await;
        {
            let mut c = w.ctl.lock().expect("ctl");
            c.calls = 0;
            c.secret = secret;
            c.fail_at = fail.and_then(|(s, n, m)| (s == i).then_some((n, m)));
        }
        // only the owner promotes: no other step deletes the stable public
        // tarball of a staged month
        let mut staged = Vec::new();
        for m in MONTHS {
            if textmirror::month_staged(&w.pool, m).await.expect("staged") {
                staged.push(textmirror::tar_name(m));
            }
        }
        let deleted_before = w.pub_fake.state().deleted_assets.len();
        local_urls(&w).await;
        let out = run_op(&mut w, *op).await;
        local_urls(&w).await;
        if *op != Op::Promote {
            let st = w.pub_fake.state();
            for name in st.deleted_assets[deleted_before..]
                .iter()
                .filter(|n| staged.contains(n))
            {
                violations.push(format!(
                    "{op:?} deleted {name}, the stable tarball of a staged month"
                ));
            }
        }
        let n = {
            let mut c = w.ctl.lock().expect("ctl");
            c.fail_at = None;
            c.calls
        };
        calls.push(n);
        trace.push(format!(
            "{op:?}{} -> {out}",
            if *is_repair { " (repair)" } else { "" }
        ));
        for v in invariants(&w).await {
            violations.push(format!("{v}\n    after: {}", trace.join("\n           ")));
        }
        if !violations.is_empty() {
            break;
        }
    }
    if repair && violations.is_empty() {
        local_urls(&w).await;
        let c = textsplit::check(
            &w.pool,
            Some((&w.pub_gh, REPO)),
            Some(target(&w)),
            &split_opts(&w),
            CheckScope {
                public: true,
                github: true,
            },
        )
        .await
        .expect("check");
        if !c.ok {
            violations.push(format!(
                "the repair does not reach a passing --check: {:?}\n    after: {}",
                c.problems,
                trace.join("\n           ")
            ));
        }
    }
    w.pool.close().await;
    let _ = std::fs::remove_dir_all(&root);
    (calls, violations)
}

// ── the driver ─────────────────────────────────────────────────────────────

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

struct Dbs {
    admin_url: String,
    base: String,
    template: String,
}

impl Dbs {
    async fn admin(&self) -> PgConnection {
        PgConnection::connect(&self.admin_url)
            .await
            .expect("connect admin")
    }

    /// A fresh database, copied from the migrated template.
    async fn fresh(&self, name: &str) -> String {
        let mut a = self.admin().await;
        a.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
        ))))
        .await
        .expect("drop");
        a.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE {name} TEMPLATE {}",
            self.template
        ))))
        .await
        .expect("create from template");
        format!("{}/{name}", self.base)
    }

    async fn remove(&self, name: &str) {
        let mut a = self.admin().await;
        a.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {name} WITH (FORCE)"
        ))))
        .await
        .expect("drop");
    }
}

/// Text calls per step, and the violations.
type Outcome = (Vec<u64>, Vec<String>);

#[derive(Clone)]
struct Case {
    seq: usize,
    ops: Vec<Op>,
    fail: Option<(usize, u64, Mode)>,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[allow(clippy::too_many_lines)]
async fn every_text_tarball_replace_keeps_a_readable_copy_and_publishes_no_title_only_text() {
    let Ok(admin_url) = std::env::var("LANKA_TEST_DATABASE_URL") else {
        eprintln!("skipping: LANKA_TEST_DATABASE_URL not set");
        return;
    };
    let started = std::time::Instant::now();
    let pid = std::process::id();
    let dbs = Arc::new(Dbs {
        base: admin_url
            .rsplit_once('/')
            .map_or(admin_url.as_str(), |(b, _)| b)
            .to_owned(),
        template: format!("lanka_it_harness_tpl_{pid}"),
        admin_url: admin_url.clone(),
    });
    {
        let mut a = dbs.admin().await;
        for q in [
            format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", dbs.template),
            format!("CREATE DATABASE {}", dbs.template),
        ] {
            a.execute(sqlx::raw_sql(sqlx::AssertSqlSafe(q)))
                .await
                .expect("template");
        }
        let url = format!("{}/{}", dbs.base, dbs.template);
        let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
        db::migrate(&pool).await.expect("migrate");
        pool.close().await;
    }
    let n = usize::try_from(env_num("LANKA_SPLIT_HARNESS_SEQUENCES", 16)).expect("n");
    let seed = env_num("LANKA_SPLIT_HARNESS_SEED", 0x5eed_0031);
    let jobs = usize::try_from(env_num("LANKA_SPLIT_HARNESS_JOBS", 6)).expect("jobs");
    let mut seqs = sequences(n, seed);
    // LANKA_SPLIT_HARNESS_ONLY=<i>: one sequence (to debug a violation)
    if let Some(i) = std::env::var("LANKA_SPLIT_HARNESS_ONLY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        seqs = vec![seqs[i].clone()];
    }
    let tmp = std::env::temp_dir().join(format!("lanka-split-harness-{pid}"));

    let run = |c: Case, slot: usize| {
        let dbs = Arc::clone(&dbs);
        let tmp = tmp.clone();
        async move {
            let name = format!("lanka_it_harness_{pid}_{slot}");
            let url = dbs.fresh(&name).await;
            let root = tmp.join(format!("c{slot}"));
            let out = tokio::spawn(run_case(url, root, c.ops.clone(), c.fail, true)).await;
            dbs.remove(&name).await;
            (c, out.expect("case panicked"))
        }
    };

    // the clean runs: calls per step
    let mut slot = 0usize;
    let clean: Vec<(Case, Outcome)> =
        futures::stream::iter(seqs.iter().enumerate().map(|(i, ops)| Case {
            seq: i,
            ops: ops.clone(),
            fail: None,
        }))
        .map(|c| {
            slot += 1;
            run(c, slot)
        })
        .buffer_unordered(jobs)
        .collect()
        .await;
    let mut failures: Vec<String> = Vec::new();
    let mut cases = Vec::new();
    let mut points = 0u64;
    for (c, (calls, v)) in &clean {
        for x in v {
            failures.push(format!("sequence {} (clean): {x}", c.seq));
        }
        for (step, n) in calls.iter().enumerate().take(c.ops.len()) {
            for k in 1..=*n {
                points += 1;
                for mode in [Mode::Before, Mode::After] {
                    cases.push(Case {
                        seq: c.seq,
                        ops: c.ops.clone(),
                        fail: Some((step, k, mode)),
                    });
                }
            }
        }
    }
    let total = cases.len();
    let mut slot = 1000usize;
    let results: Vec<(Case, Outcome)> = futures::stream::iter(cases)
        .map(|c| {
            slot += 1;
            run(c, slot)
        })
        .buffer_unordered(jobs)
        .collect()
        .await;
    let mut by_seq: BTreeMap<usize, usize> = BTreeMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (c, (_, v)) in &results {
        for x in v {
            *by_seq.entry(c.seq).or_default() += 1;
            let first = x.lines().next().unwrap_or_default().to_owned();
            if seen.insert(first) {
                failures.push(format!(
                    "sequence {} {:?} failing {:?}: {x}",
                    c.seq, c.ops, c.fail
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    {
        let mut a = dbs.admin().await;
        let _ = a
            .execute(sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                dbs.template
            ))))
            .await;
    }
    eprintln!(
        "harness: {} sequences, {points} failure points, {total} failing runs + {} clean, {:.0}s",
        seqs.len(),
        clean.len(),
        started.elapsed().as_secs_f64()
    );
    assert!(
        failures.is_empty(),
        "{} distinct violations (per sequence: {by_seq:?}):\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

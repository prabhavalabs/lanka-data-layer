//! Private archive repository (batch 2, T5): denied-licence source artifacts,
//! `inputs/` mirror and fetch, non-rebuildable extracts, private-repo guard,
//! authenticated read-through, and #95 cache sweep integration.
//!
//! Gated like `pg_docs_mirror.rs`: Postgres tests run when
//! `LANKA_TEST_DATABASE_URL` points at a server where the user may CREATE DATABASE.

mod common;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use bytes::Bytes;
use common::{FakeGh, git, make_repo, sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::docs::prune::{self, SweepOptions};
use lanka_ingest::srcarchive::extracts::{self, MirrorOptions as ExtractMirrorOptions};
use lanka_ingest::srcarchive::inputs::{
    self, FetchInputsOptions, INPUTS_MANIFEST, INPUTS_TAG, MirrorInputsOptions,
};
use lanka_ingest::srcarchive::mirror::{self as srcmirror, SourcesOptions};
use lanka_ingest::srcarchive::private::{PrivateRepoConfig, PrivateSource};
use lanka_ingest::srcarchive::{prune as srcprune, readthrough as srcrt};
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const PUB_REPO: &str = "test-org/archive-sources";
const PRIV_REPO: &str = "test-org/archive-private";

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lanka-priv-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch");
    d
}

async fn seed_source(
    pool: &PgPool,
    id: &str,
    licence_id: &str,
    status: &str,
    redistribution: &str,
    non_commercial: bool,
) {
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ($1, $2::catalog.licence_status, $3, $4)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(licence_id)
    .bind(status)
    .bind(redistribution)
    .bind(non_commercial)
    .execute(pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth, licence_id,
            cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ($1, 'The Publisher', $2, 'https://example.org', 'csv', 'https://example.org/x', 'none', $3,
            'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active', $4, '\\x00')
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(id)
    .bind(format!("Title of {id}"))
    .bind(licence_id)
    .bind(serde_json::json!({ "licence": { "id": licence_id, "attribution": format!("Attribution of {id}") } }))
    .execute(pool)
    .await
    .expect("source");
}

async fn seed_artifact(
    pool: &PgPool,
    store: &FsStore,
    source_id: &str,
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
    .bind(source_id)
    .bind(url)
    .bind(i64::try_from(data.len()).expect("len"))
    .bind(b.rel_path())
    .fetch_one(pool)
    .await
    .expect("artifact");
    (id, b.hex())
}

/// Minimal mock GitHub API server for private release assets:
/// - `GET /repos/{repo}/releases/assets/{id}` requires `Accept: application/octet-stream`
///   and `Authorization: Bearer <token>`, then answers `302 Found` to `/signed/{id}`.
/// - `GET /signed/{id}` refuses any request carrying `Authorization` and returns the
///   registered bytes.
async fn serve_private_api(
    token: &'static str,
    assets: Arc<Mutex<HashMap<u64, Vec<u8>>>>,
) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let assets = Arc::clone(&assets);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let lower = req.to_ascii_lowercase();
                let path = req.split_whitespace().nth(1).unwrap_or("/");
                let want_auth = format!("authorization: bearer {}", token.to_ascii_lowercase());
                let resp = if let Some(id_str) =
                    path.strip_prefix(&format!("/repos/{PRIV_REPO}/releases/assets/"))
                {
                    if !lower.contains("accept: application/octet-stream")
                        || !lower.contains(&want_auth)
                    {
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"message\":\"bad token\"}".to_vec()
                    } else if id_str.parse::<u64>().is_ok() {
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: /signed/{id_str}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .into_bytes()
                    } else {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                } else if let Some(id_str) = path.strip_prefix("/signed/") {
                    if lower.contains("authorization:") {
                        b"HTTP/1.1 400 Bad Request\r\nContent-Length: 11\r\nConnection: close\r\n\r\nauth leaked".to_vec()
                    } else if let Some(body) = id_str
                        .parse::<u64>()
                        .ok()
                        .and_then(|id| assets.lock().expect("assets").get(&id).cloned())
                    {
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&body);
                        r
                    } else {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_vec()
                    }
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec()
                };
                let _ = sock.write_all(&resp).await;
            });
        }
    });
    format!("http://{addr}")
}

// ── Acceptance (1), (2), (3), (6): source routing, private guard, read-through ──

#[tokio::test(flavor = "multi_thread")]
async fn denied_sources_go_only_to_private_repo_and_read_through_verifies() {
    with_database("privsrc", run_private_sources).await;
}

#[allow(clippy::too_many_lines)]
async fn run_private_sources(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("src");
    let store = FsStore::new(root.join("store"));

    seed_source(&pool, "open-src", "cc-by-4.0", "attribution", "bulk", false).await;
    seed_source(
        &pool,
        "gov-unstated",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;

    let open_bytes: &[u8] = b"district,pop\ncolombo,2300000\n";
    let gov_bytes: &[u8] = b"district,secret_table\nkandy,42\n";
    let (open_id, open_sha) = seed_artifact(
        &pool,
        &store,
        "open-src",
        "https://example.org/open.csv",
        open_bytes,
    )
    .await;
    let (gov_id, gov_sha) = seed_artifact(
        &pool,
        &store,
        "gov-unstated",
        "https://gov.example.lk/report.csv",
        gov_bytes,
    )
    .await;

    let (_pub_bare, pub_work) = make_repo(&root.join("pub"));
    let (_priv_bare, priv_work) = make_repo(&root.join("priv"));

    // ── Acceptance (6): with private archive off, only open-licence artifacts mirror ──
    assert!(PrivateRepoConfig::from_values(store.root(), None, None, None, None).is_none());
    assert!(PrivateRepoConfig::from_values(store.root(), Some(""), None, None, None).is_none());

    let gh_pub = FakeGh::default();
    let mut pub_opts = SourcesOptions::new(&pub_work);
    pub_opts.github_repo = PUB_REPO.to_owned();
    let pub_rep = srcmirror::run_with(&pool, &store, &pub_opts, &gh_pub)
        .await
        .expect("public mirror");
    assert_eq!(
        (pub_rep.selected, pub_rep.uploaded, pub_rep.failed),
        (1, 1, 0),
        "{pub_rep:?}"
    );
    // Open artifact reached public repo ONLY; denied artifact NEVER reached public repo.
    assert_eq!(gh_pub.assets("open-src").len(), 1);
    assert!(
        gh_pub.assets("gov-unstated").is_empty(),
        "denied-licence file must never reach public repo"
    );
    let gov_verified: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT mirror_verified_at FROM ops.artifacts WHERE id = $1")
            .bind(gov_id)
            .fetch_one(&pool)
            .await
            .expect("gov row");
    assert!(gov_verified.is_none());

    // ── Acceptance (2): a repository GitHub reports as public is refused before any upload ──
    let gh_public_mistake = FakeGh::default(); // is_private = false
    let priv_opts = SourcesOptions::private(&priv_work, PRIV_REPO);
    let err = srcmirror::run_with(&pool, &store, &priv_opts, &gh_public_mistake)
        .await
        .expect_err("public repo must be refused for private mirror");
    assert!(
        format!("{err:#}").contains("public (not private)"),
        "{err:#}"
    );
    assert!(
        gh_public_mistake.state().uploads.is_empty()
            && gh_public_mistake.state().created_releases.is_empty(),
        "refusal must happen before any release or upload"
    );

    // ── Acceptance (1): lk-gov-unstated goes to the private repo; open-src stays public only ──
    let gh_priv = FakeGh::private();
    let priv_rep = srcmirror::run_with(&pool, &store, &priv_opts, &gh_priv)
        .await
        .expect("private mirror");
    assert_eq!(
        (priv_rep.selected, priv_rep.uploaded, priv_rep.failed),
        (1, 1, 0),
        "{priv_rep:?}"
    );
    assert_eq!(gh_priv.assets("gov-unstated").len(), 1);
    assert!(
        gh_priv.assets("open-src").is_empty(),
        "open-licence artifact must not be uploaded to private repo"
    );

    // Database records distinct mirror_repo values.
    let repos: Vec<(i64, Option<String>, Option<i64>)> =
        sqlx::query_as("SELECT id, mirror_repo, mirror_asset_id FROM ops.artifacts ORDER BY id")
            .fetch_all(&pool)
            .await
            .expect("repos");
    assert_eq!(repos[0].0, open_id);
    assert_eq!(repos[0].1.as_deref(), Some(PUB_REPO));
    assert_eq!(repos[1].0, gov_id);
    assert_eq!(repos[1].1.as_deref(), Some(PRIV_REPO));
    let gov_asset_id = u64::try_from(repos[1].2.expect("asset_id")).expect("u64");

    // Each repository's README/NOTICE/metadata only lists its own sources.
    let pub_readme = std::fs::read_to_string(pub_work.join("README.md")).expect("pub readme");
    assert!(pub_readme.contains("open-src") && !pub_readme.contains("gov-unstated"));
    let priv_readme = std::fs::read_to_string(priv_work.join("README.md")).expect("priv readme");
    assert!(
        priv_readme.contains("# archive-private")
            && priv_readme.contains("gov-unstated")
            && !priv_readme.contains("open-src"),
        "{priv_readme}"
    );
    assert!(priv_work.join("metadata/gov-unstated.jsonl").exists());
    assert!(!priv_work.join("metadata/open-src.jsonl").exists());

    // Prune the verified private artifact so read-through must fetch it back.
    let pr = srcprune::run(&pool, &store, &srcprune::PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!((pr.pruned, pr.errors.len()), (2, 0), "{pr:?}");
    let gov_blob = lanka_ingest::docs::files::blob_ref(&gov_sha, 0).expect("ref");
    assert!(!store.exists(Ns::Raw, &gov_blob.key).await.expect("exists"));
    let _ = open_sha;

    // ── Acceptance (3): authenticated read-through rejects wrong hash and caches nothing ──
    let api_assets: Arc<Mutex<HashMap<u64, Vec<u8>>>> = Arc::default();
    let api_base = serve_private_api("secret-pat", Arc::clone(&api_assets)).await;
    let api_src = PrivateSource::Api {
        api_base: &api_base,
        repo: PRIV_REPO,
        token: "secret-pat",
    };

    // Wrong bytes served for the private asset -> refused, nothing cached, local stays false.
    api_assets
        .lock()
        .expect("lock")
        .insert(gov_asset_id, b"tampered bytes with wrong hash!".to_vec());
    let err = srcrt::raw_bytes_with(&pool, &store, &gov_sha, Some(&api_src))
        .await
        .expect_err("wrong hash must be refused");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(
        !store.exists(Ns::Raw, &gov_blob.key).await.expect("exists"),
        "tampered private asset must not be cached"
    );
    let local: bool = sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE id = $1")
        .bind(gov_id)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(!local);

    // Also verify wrong hash refusal via Gh double.
    gh_priv
        .state()
        .download_override
        .insert(gov_asset_id, b"corrupt via fake gh".to_vec());
    let err = srcrt::raw_bytes_with(&pool, &store, &gov_sha, Some(&PrivateSource::Gh(&gh_priv)))
        .await
        .expect_err("corrupt fake gh download must be refused");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(!store.exists(Ns::Raw, &gov_blob.key).await.expect("exists"));
    gh_priv.state().download_override.clear();

    // Correct bytes served through authenticated API (with 302 redirect stripping auth) -> cached!
    api_assets
        .lock()
        .expect("lock")
        .insert(gov_asset_id, gov_bytes.to_vec());
    let restored = srcrt::raw_bytes_with(&pool, &store, &gov_sha, Some(&api_src))
        .await
        .expect("private read-through");
    assert_eq!(restored.as_ref(), gov_bytes);
    assert!(store.exists(Ns::Raw, &gov_blob.key).await.expect("exists"));
    let local: bool = sqlx::query_scalar("SELECT local FROM ops.artifacts WHERE id = $1")
        .bind(gov_id)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(local);

    let _ = std::fs::remove_dir_all(&root);
}

// ── Acceptance (4) + (2): mirror-inputs and fetch-inputs round-trip ────────

#[tokio::test]
async fn mirror_inputs_then_fetch_inputs_reproduces_files_byte_for_byte() {
    let root = scratch("inputs");
    let src_dir = root.join("inputs-src");
    let dst_dir = root.join("inputs-dst");
    std::fs::create_dir_all(src_dir.join("copernicus-dem")).expect("mkdir");
    std::fs::create_dir_all(src_dir.join("w1/nested")).expect("mkdir");
    std::fs::write(
        src_dir.join("copernicus-dem/tile.tif"),
        b"\x00\x01TIFF-DATA\xff",
    )
    .expect("w1");
    std::fs::write(
        src_dir.join("w1/nested/layer.gpkg"),
        b"SQLite format 3\x00payload",
    )
    .expect("w2");
    std::fs::write(src_dir.join("README.txt"), b"hand-placed inputs\n").expect("w3");
    // macOS metadata file should be ignored cleanly.
    std::fs::write(src_dir.join(".DS_Store"), b"junk").expect("ds");

    // Refused when GitHub reports the repo as public.
    let gh_pub = FakeGh::default();
    let opts = MirrorInputsOptions::new(&src_dir, PRIV_REPO);
    let err = inputs::mirror_inputs_with(&opts, &gh_pub)
        .await
        .expect_err("public repo must be refused for mirror-inputs");
    assert!(
        format!("{err:#}").contains("public (not private)"),
        "{err:#}"
    );
    assert!(
        gh_pub.state().uploads.is_empty() && gh_pub.state().created_releases.is_empty(),
        "no uploads or releases before private check"
    );

    // Mirror into private repo (with optional git clone to verify metadata/inputs.jsonl commit).
    let (bare, work) = make_repo(&root.join("repo"));
    let mut priv_opts = MirrorInputsOptions::new(&src_dir, PRIV_REPO);
    priv_opts.repo_dir = Some(work.clone());
    let gh = FakeGh::private();

    let rep = inputs::mirror_inputs_with(&priv_opts, &gh)
        .await
        .expect("mirror-inputs");
    assert_eq!(
        (rep.files, rep.uploaded, rep.adopted, rep.failed),
        (3, 3, 0, 0),
        "{rep:?}"
    );
    assert!(rep.manifest_uploaded && rep.committed, "{rep:?}");
    let assets = gh.assets(INPUTS_TAG);
    assert!(assets.contains(&INPUTS_MANIFEST.to_owned()), "{assets:?}");
    assert_eq!(assets.len(), 4, "3 input files + inputs.jsonl: {assets:?}");
    assert!(work.join("metadata/inputs.jsonl").exists());
    assert_eq!(git(&bare, &["rev-list", "--count", "main"]).trim(), "2");

    // Second run is idempotent: adopts all, uploads nothing.
    let uploads_before = gh.state().uploads.len();
    let rep2 = inputs::mirror_inputs_with(&priv_opts, &gh)
        .await
        .expect("mirror-inputs second");
    assert_eq!(
        (rep2.uploaded, rep2.adopted, rep2.failed),
        (0, 3, 0),
        "{rep2:?}"
    );
    assert_eq!(gh.state().uploads.len(), uploads_before);

    // Tampered download during fetch-inputs is refused and leaves no corrupt file behind.
    let tile_asset = gh.state().releases[INPUTS_TAG]
        .1
        .iter()
        .find(|a| a.name.ends_with("tile.tif"))
        .expect("tile asset")
        .id;
    gh.state()
        .download_override
        .insert(tile_asset, b"corrupt-tile-bytes".to_vec());
    let fetch_opts = FetchInputsOptions::new(&dst_dir, PRIV_REPO);
    let err = inputs::fetch_inputs_with(&fetch_opts, &gh)
        .await
        .expect_err("corrupt input must be refused");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(
        !dst_dir.join("copernicus-dem/tile.tif").exists(),
        "corrupt file must not be written to destination"
    );
    gh.state().download_override.clear();

    // Clean fetch-inputs into an empty directory reproduces every file byte for byte.
    let _ = std::fs::remove_dir_all(&dst_dir);
    let frec = inputs::fetch_inputs_with(&fetch_opts, &gh)
        .await
        .expect("fetch-inputs");
    assert_eq!(
        (frec.files, frec.downloaded, frec.already_present),
        (3, 3, 0),
        "{frec:?}"
    );
    for rel in [
        "copernicus-dem/tile.tif",
        "w1/nested/layer.gpkg",
        "README.txt",
    ] {
        assert_eq!(
            std::fs::read(dst_dir.join(rel)).expect("dst"),
            std::fs::read(src_dir.join(rel)).expect("src"),
            "{rel} must match byte for byte"
        );
    }
    assert!(!dst_dir.join(".DS_Store").exists());

    // Second fetch-inputs skips already-matching files.
    let frec2 = inputs::fetch_inputs_with(&fetch_opts, &gh)
        .await
        .expect("fetch-inputs again");
    assert_eq!(
        (frec2.files, frec2.downloaded, frec2.already_present),
        (3, 0, 3),
        "{frec2:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ── Acceptance (5) + (2): manual extract uploaded, swept by #95, read back ──

struct NeverCalledConnector;

#[async_trait]
impl lanka_ingest::connector::Connector for NeverCalledConnector {
    fn source_id(&self) -> &'static str {
        "never"
    }
    fn version(&self) -> &'static str {
        "1.0.0"
    }
    async fn discover(
        &self,
        _ctx: &lanka_ingest::connector::DiscoverCtx<'_>,
    ) -> anyhow::Result<lanka_ingest::connector::Discovery> {
        panic!("connector must not be called for a mirrored extract")
    }
    async fn extract(
        &self,
        _ctx: &lanka_ingest::connector::ExtractCtx<'_>,
        _fetched: &[lanka_ingest::connector::Fetched],
    ) -> anyhow::Result<Vec<lanka_ingest::extract::ExtractOut>> {
        panic!("connector must not be called for a mirrored extract")
    }
    fn standardise(
        &self,
        _ctx: &lanka_ingest::connector::StdCtx<'_>,
        _extracts: &[lanka_ingest::extract::ExtractRef],
        _sink: &mut dyn lanka_ingest::connector::OutputSink,
    ) -> anyhow::Result<()> {
        panic!("connector must not be called for a mirrored extract")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_extract_is_mirrored_swept_only_after_verification_and_read_back() {
    with_database("privext", run_private_extracts).await;
}

#[allow(clippy::too_many_lines)]
async fn run_private_extracts(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("ext");
    let store = FsStore::new(root.join("store"));

    seed_source(
        &pool,
        "manual-src",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;

    let insert_extract = |data: Vec<u8>, reader: Option<&'static str>, approved: bool| {
        let pool = pool.clone();
        let store = store.clone();
        async move {
            let (b, _) = store
                .put_cas(Ns::Extract, Bytes::from(data))
                .await
                .expect("put extract");
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO ops.extracts
                   (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key, reader,
                    approved_by, approved_at)
                 VALUES ($1, 'manual-src', 'records', 'manual_ext', '1.0.0', 1, $2, $3, $4,
                         CASE WHEN $5 THEN 'owner' ELSE NULL END,
                         CASE WHEN $5 THEN now() ELSE NULL END)
                 RETURNING id",
            )
            .bind(b.sha256.as_slice())
            .bind(i64::try_from(b.bytes).expect("bytes"))
            .bind(&b.key)
            .bind(reader)
            .bind(approved)
            .fetch_one(&pool)
            .await
            .expect("insert extract");
            (id, b)
        }
    };

    let manual_bytes = b"PAR1-manual-hand-corrected-extract-bytes-PAR1".to_vec();
    let approved_bytes = b"PAR1-reviewer-approved-extract-bytes-PAR1".to_vec();
    let deterministic_bytes = b"PAR1-deterministic-rebuildable-extract-PAR1".to_vec();

    let (x_manual, blob_manual) = insert_extract(manual_bytes.clone(), Some("manual"), false).await;
    let (x_approved, blob_approved) =
        insert_extract(approved_bytes.clone(), Some("pdftotext"), true).await;
    let (x_det, blob_det) =
        insert_extract(deterministic_bytes.clone(), Some("calamine"), false).await;

    // ── Before verification: #95's sweep MUST NOT touch any of them ──
    let sw_before = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(Duration::ZERO),
            keep_bytes: Some(0),
        },
    )
    .await
    .expect("sweep before verify");
    assert_eq!(sw_before.extracts.pruned, 0, "{sw_before:?}");
    assert!(
        store
            .exists(Ns::Extract, &blob_manual.key)
            .await
            .expect("ex")
    );
    assert!(
        store
            .exists(Ns::Extract, &blob_approved.key)
            .await
            .expect("ex")
    );
    assert!(store.exists(Ns::Extract, &blob_det.key).await.expect("ex"));

    // ── Private repo guard: public repo refused before any upload ──
    let gh_pub = FakeGh::default();
    let pub_err = extracts::mirror_with(
        &pool,
        &store,
        &ExtractMirrorOptions::new(PRIV_REPO),
        &gh_pub,
    )
    .await
    .expect_err("public repo must be refused for mirror-extracts");
    assert!(
        format!("{pub_err:#}").contains("public (not private)"),
        "{pub_err:#}"
    );
    assert!(gh_pub.state().uploads.is_empty() && gh_pub.state().created_releases.is_empty());

    // ── Mirror non-rebuildable extracts to the private repo ──
    let (_bare, work) = make_repo(&root.join("repo"));
    let mut eopts = ExtractMirrorOptions::new(PRIV_REPO);
    eopts.repo_dir = Some(work.clone());
    let gh = FakeGh::private();

    let rep = extracts::mirror_with(&pool, &store, &eopts, &gh)
        .await
        .expect("mirror extracts");
    assert_eq!(
        (rep.selected, rep.uploaded, rep.adopted, rep.failed),
        (2, 2, 0, 0),
        "{rep:?}"
    );
    assert!(rep.committed, "{rep:?}");
    assert_eq!(gh.assets(extracts::EXTRACTS_TAG).len(), 2);
    assert!(work.join("metadata/extracts.jsonl").exists());

    // Deterministic extract was NOT mirrored; manual and approved extracts WERE mirrored.
    let m_manual = extracts::meta(&pool, x_manual).await.expect("meta manual");
    let m_approved = extracts::meta(&pool, x_approved)
        .await
        .expect("meta approved");
    let m_det = extracts::meta(&pool, x_det).await.expect("meta det");
    assert!(m_manual.is_mirrored() && m_approved.is_mirrored() && !m_det.is_mirrored());
    assert_eq!(m_manual.mirror_repo.as_deref(), Some(PRIV_REPO));
    assert_eq!(m_manual.mirror_tag.as_deref(), Some(extracts::EXTRACTS_TAG));

    // ── #95 sweep respects max(verified_at, mtime): an old file mtime with a fresh
    //    mirror_verified_at still stays for the full cache window ──
    let day = Duration::from_secs(86_400);
    let manual_path = store
        .local_path(Ns::Extract, &blob_manual.key)
        .expect("local path");
    std::fs::File::options()
        .write(true)
        .open(&manual_path)
        .expect("open")
        .set_modified(SystemTime::now() - 5 * day)
        .expect("set_modified");
    let sw_fresh = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(1_000_000),
        },
    )
    .await
    .expect("sweep fresh");
    assert_eq!(
        (sw_fresh.extracts.candidates, sw_fresh.extracts.pruned),
        (2, 0),
        "{sw_fresh:?}"
    );
    assert!(
        store
            .exists(Ns::Extract, &blob_manual.key)
            .await
            .expect("ex")
    );

    // Once mirror_verified_at is also older than 2 days, #95's sweep evicts only
    // x_manual via extract_blob_safe_to_delete, leaving fresh x_approved and
    // unmirrored x_det untouched.
    sqlx::query(
        "UPDATE ops.extracts SET mirror_verified_at = now() - interval '5 days' WHERE id = $1",
    )
    .bind(x_manual)
    .execute(&pool)
    .await
    .expect("age verified_at");
    let sw_aged = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(1_000_000),
        },
    )
    .await
    .expect("sweep aged");
    assert_eq!(
        (sw_aged.extracts.candidates, sw_aged.extracts.pruned),
        (2, 1),
        "{sw_aged:?}"
    );
    assert!(
        !store
            .exists(Ns::Extract, &blob_manual.key)
            .await
            .expect("ex"),
        "aged verified manual extract must be pruned by sweep"
    );
    assert!(
        store
            .exists(Ns::Extract, &blob_approved.key)
            .await
            .expect("ex"),
        "fresh verified approved extract must stay in cache"
    );
    assert!(
        store.exists(Ns::Extract, &blob_det.key).await.expect("ex"),
        "unmirrored deterministic extract must remain untouched"
    );
    let manual_local: bool = sqlx::query_scalar("SELECT local FROM ops.extracts WHERE id = $1")
        .bind(x_manual)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(!manual_local);

    // And with cap=0, the remaining verified approved extract is evicted too.
    let sw_cap = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(0),
        },
    )
    .await
    .expect("sweep cap");
    assert_eq!(
        (sw_cap.extracts.candidates, sw_cap.extracts.pruned),
        (1, 1),
        "{sw_cap:?}"
    );
    assert!(
        !store
            .exists(Ns::Extract, &blob_approved.key)
            .await
            .expect("ex")
    );
    assert!(store.exists(Ns::Extract, &blob_det.key).await.expect("ex"));

    // ── Read-through of pruned manual extract: rejects wrong hash, restores right bytes ──
    let reg_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
    let reg = lanka_ingest::Registry::load(&reg_dir).expect("registry");
    let profile =
        lanka_core::Profile::load(lanka_core::Profile::discover(&reg_dir).expect("profile path"))
            .expect("profile");
    let env = lanka_ingest::Env {
        pool: &pool,
        registry: &reg,
        profile: &profile,
        store: &store,
    };

    let manual_asset_id = u64::try_from(m_manual.mirror_asset_id.expect("aid")).expect("u64");
    gh.state()
        .download_override
        .insert(manual_asset_id, b"tampered-extract-bytes".to_vec());
    let err = extracts::extract_bytes_with(
        &env,
        &NeverCalledConnector,
        x_manual,
        &blob_manual,
        Some(&PrivateSource::Gh(&gh)),
    )
    .await
    .expect_err("tampered extract download must be refused");
    assert!(format!("{err:#}").contains("not adopted"), "{err:#}");
    assert!(
        !store
            .exists(Ns::Extract, &blob_manual.key)
            .await
            .expect("ex")
    );
    gh.state().download_override.clear();

    let got = extracts::extract_bytes_with(
        &env,
        &NeverCalledConnector,
        x_manual,
        &blob_manual,
        Some(&PrivateSource::Gh(&gh)),
    )
    .await
    .expect("read back manual extract");
    assert_eq!(got.as_ref(), manual_bytes.as_slice());
    assert!(
        store
            .exists(Ns::Extract, &blob_manual.key)
            .await
            .expect("ex")
    );
    let manual_local: bool = sqlx::query_scalar("SELECT local FROM ops.extracts WHERE id = $1")
        .bind(x_manual)
        .fetch_one(&pool)
        .await
        .expect("local");
    assert!(manual_local);

    // Sanity check: confirm the sha helper matches our test blob.
    assert_eq!(blob_manual.hex(), sha(&manual_bytes));

    let _ = std::fs::remove_dir_all(&root);
}

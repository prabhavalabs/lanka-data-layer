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
use lanka_ingest::docs::archive::{ArchiveConfig, DEFAULT_COLLECTION};
use lanka_ingest::docs::mirror::DEFAULT_REPO as GAZETTES_DEFAULT_REPO;
use lanka_ingest::docs::prune::{self, SweepOptions};
use lanka_ingest::srcarchive::extracts::{self, MirrorOptions as ExtractMirrorOptions};
use lanka_ingest::srcarchive::inputs::{
    self, FetchInputsOptions, INPUTS_MANIFEST, INPUTS_TAG, MirrorInputsOptions,
};
use lanka_ingest::srcarchive::mirror::{self as srcmirror, SourcesOptions};
use lanka_ingest::srcarchive::private::{
    PrivateRepoConfig, PrivateSource, validate_private_dir_disjoint,
};
use lanka_ingest::srcarchive::{
    DEFAULT_REPO as SOURCES_DEFAULT_REPO, prune as srcprune, readthrough as srcrt,
};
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

    // Sources dropped from the registry (registry sync marks them retired):
    // their files go to neither the public nor the private archive.
    seed_source(
        &pool,
        "gone-open",
        "cc-by-4.0",
        "attribution",
        "bulk",
        false,
    )
    .await;
    seed_source(
        &pool,
        "gone-gov",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    seed_artifact(
        &pool,
        &store,
        "gone-open",
        "https://example.org/gone.csv",
        b"retired,open\n1,2\n",
    )
    .await;
    seed_artifact(
        &pool,
        &store,
        "gone-gov",
        "https://gov.example.lk/gone.csv",
        b"retired,denied\n3,4\n",
    )
    .await;
    sqlx::query(
        "UPDATE catalog.sources SET status = 'retired' WHERE id IN ('gone-open', 'gone-gov')",
    )
    .execute(&pool)
    .await
    .expect("retire sources");

    let (pub_bare, pub_work) = make_repo(&root.join("pub"));
    let (priv_bare, priv_work) = make_repo(&root.join("priv"));

    // ── Acceptance (6): with private archive off, only open-licence artifacts mirror ──
    assert!(PrivateRepoConfig::from_values(store.root(), None, None, None, None).is_none());
    assert!(PrivateRepoConfig::from_values(store.root(), Some(""), None, None, None).is_none());

    let gh_pub = FakeGh::default();
    let mut pub_opts = SourcesOptions::new(&pub_work);
    pub_opts.github_repo = PUB_REPO.to_owned();
    pub_opts.clone_url = Some(pub_bare.to_string_lossy().into_owned());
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
    assert!(
        gh_pub.assets("gone-open").is_empty(),
        "a retired source is not mirrored to the public repo"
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
    let mut priv_opts = SourcesOptions::private(&priv_work, PRIV_REPO);
    priv_opts.clone_url = Some(priv_bare.to_string_lossy().into_owned());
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
    // N1: visibility checked at start, before upload batch, and before commit/push.
    assert!(
        gh_priv.state().repo_is_private_calls >= 3,
        "expected repeated private visibility checks, got {}",
        gh_priv.state().repo_is_private_calls
    );
    assert_eq!(gh_priv.assets("gov-unstated").len(), 1);
    assert!(
        gh_priv.assets("open-src").is_empty(),
        "open-licence artifact must not be uploaded to private repo"
    );
    assert!(
        gh_priv.assets("gone-gov").is_empty() && gh_priv.assets("gone-open").is_empty(),
        "a retired source is not mirrored to the private repo"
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

    // A source retired after its files reached the private repo keeps its
    // licence section there: the repo still holds its assets.
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id = 'gov-unstated'")
        .execute(&pool)
        .await
        .expect("retire gov-unstated");
    seed_source(
        &pool,
        "gov-other",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    seed_artifact(
        &pool,
        &store,
        "gov-other",
        "https://gov.example.lk/other.csv",
        b"district,other_table\ngalle,7\n",
    )
    .await;
    let priv_rep = srcmirror::run_with(&pool, &store, &priv_opts, &gh_priv)
        .await
        .expect("private mirror after retire");
    assert_eq!(
        (priv_rep.selected, priv_rep.uploaded, priv_rep.failed),
        (1, 1, 0),
        "{priv_rep:?}"
    );
    assert_eq!(gh_priv.assets("gov-other").len(), 1);
    assert_eq!(gh_priv.assets("gov-unstated").len(), 1);
    let priv_notice = std::fs::read_to_string(priv_work.join("NOTICE.md")).expect("priv notice");
    assert!(
        priv_notice.contains("## gov-other") && priv_notice.contains("## gov-unstated"),
        "{priv_notice}"
    );
    let priv_readme = std::fs::read_to_string(priv_work.join("README.md")).expect("priv readme");
    assert!(
        priv_readme.contains("[gov-unstated](metadata/gov-unstated.jsonl)")
            && priv_readme.contains("[gov-other](metadata/gov-other.jsonl)"),
        "{priv_readme}"
    );
    assert!(priv_work.join("metadata/gov-unstated.jsonl").exists());

    // N8: public verify workflow is scheduled; private verify workflow is workflow_dispatch only.
    let pub_wf =
        std::fs::read_to_string(pub_work.join(".github/workflows/verify.yml")).expect("pub wf");
    assert!(
        pub_wf.contains("schedule:") && pub_wf.contains("the repository is public"),
        "{pub_wf}"
    );
    let priv_wf =
        std::fs::read_to_string(priv_work.join(".github/workflows/verify.yml")).expect("priv wf");
    assert!(
        priv_wf.contains("workflow_dispatch:")
            && !priv_wf.contains("schedule:")
            && !priv_wf.contains("cron:")
            && !priv_wf.contains("the repository is public"),
        "{priv_wf}"
    );

    // Prune the verified private artifact so read-through must fetch it back.
    let pr = srcprune::run(&pool, &store, &srcprune::PruneOptions::default())
        .await
        .expect("prune");
    assert_eq!((pr.pruned, pr.errors.len()), (3, 0), "{pr:?}");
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
    priv_opts.clone_url = Some(bare.to_string_lossy().into_owned());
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
    // The sweep only runs once `raw/` and `text/` are mounted and non-empty.
    for ns in ["raw", "text"] {
        let dir = root.join("store").join(ns);
        std::fs::create_dir_all(&dir).expect("ns dir");
        std::fs::write(dir.join(".keep"), b"").expect("sentinel");
    }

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

    // A retired source (dropped from the registry): its manual extract is
    // never newly uploaded to the private repository.
    seed_source(
        &pool,
        "gone-src",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    let (b_gone, _) = store
        .put_cas(
            Ns::Extract,
            Bytes::from_static(b"PAR1-retired-source-manual-extract-PAR1"),
        )
        .await
        .expect("put retired extract");
    let x_gone: i64 = sqlx::query_scalar(
        "INSERT INTO ops.extracts
           (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key, reader)
         VALUES ($1, 'gone-src', 'records', 'manual_ext', '1.0.0', 1, $2, $3, 'manual')
         RETURNING id",
    )
    .bind(b_gone.sha256.as_slice())
    .bind(i64::try_from(b_gone.bytes).expect("bytes"))
    .bind(&b_gone.key)
    .fetch_one(&pool)
    .await
    .expect("insert retired extract");
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id = 'gone-src'")
        .execute(&pool)
        .await
        .expect("retire gone-src");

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
    let (bare, work) = make_repo(&root.join("repo"));
    let mut eopts = ExtractMirrorOptions::new(PRIV_REPO);
    eopts.repo_dir = Some(work.clone());
    eopts.clone_url = Some(bare.to_string_lossy().into_owned());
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
    let m_gone = extracts::meta(&pool, x_gone).await.expect("meta retired");
    assert!(
        !m_gone.is_mirrored(),
        "a retired source's extract is not uploaded to the private repo"
    );

    // Retiring a source keeps the extracts it already has in the private repo,
    // and a later run uploads nothing for it (nor for the other retired one).
    sqlx::query("UPDATE catalog.sources SET status = 'retired' WHERE id = 'manual-src'")
        .execute(&pool)
        .await
        .expect("retire manual-src");
    let rep_retired = extracts::mirror_with(&pool, &store, &eopts, &gh)
        .await
        .expect("mirror extracts after retiring");
    assert_eq!(
        (rep_retired.selected, rep_retired.uploaded),
        (0, 0),
        "{rep_retired:?}"
    );
    assert_eq!(gh.assets(extracts::EXTRACTS_TAG).len(), 2);
    assert!(
        extracts::meta(&pool, x_manual)
            .await
            .expect("meta manual after retiring")
            .is_mirrored()
    );
    sqlx::query("UPDATE catalog.sources SET status = 'active' WHERE id = 'manual-src'")
        .execute(&pool)
        .await
        .expect("restore manual-src");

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

    // ── An empty or unmounted `extract/` must not evict or clear flags ──
    let ext_dir = root.join("store").join("extract");
    let ext_off = root.join("store").join("extract.off");
    std::fs::rename(&ext_dir, &ext_off).expect("unmount extract");
    let sw_missing = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(0),
        },
    )
    .await
    .expect("sweep without extract dir");
    std::fs::create_dir_all(&ext_dir).expect("empty extract dir");
    let sw_empty = prune::sweep(
        &pool,
        &store,
        &SweepOptions {
            dry_run: false,
            older_than: Some(2 * day),
            keep_bytes: Some(0),
        },
    )
    .await
    .expect("sweep with empty extract dir");
    for sw in [&sw_missing, &sw_empty] {
        assert_eq!(sw.skipped, None, "{sw:?}");
        assert_eq!(
            sw.extracts.skipped.as_deref(),
            Some(prune::SKIP_STORE_NOT_READY),
            "{sw:?}"
        );
        assert_eq!(
            (
                sw.extracts.candidates,
                sw.extracts.already_absent,
                sw.extracts.pruned
            ),
            (2, 0, 0),
            "{sw:?}"
        );
    }
    let still_local: i64 =
        sqlx::query_scalar("SELECT count(*) FROM ops.extracts WHERE id = ANY($1) AND local")
            .bind([x_manual, x_approved].as_slice())
            .fetch_one(&pool)
            .await
            .expect("local flags");
    assert_eq!(
        still_local, 2,
        "extract local flags must survive an unmounted extract/"
    );
    std::fs::remove_dir(&ext_dir).expect("drop empty extract dir");
    std::fs::rename(&ext_off, &ext_dir).expect("remount extract");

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

// ── B1 + N1: origin pinning, directory overlap refusal, mid-run visibility flip ──

#[tokio::test(flavor = "multi_thread")]
async fn private_run_refuses_public_origin_and_overlapping_private_dir() {
    with_database("privb1", run_b1_and_n1).await;
}

#[allow(clippy::too_many_lines)]
async fn run_b1_and_n1(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("b1");
    let store = FsStore::new(root.join("store"));

    seed_source(
        &pool,
        "denied-src",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    let denied_bytes: &[u8] = b"secret,row\n1,2\n";
    let _ = seed_artifact(
        &pool,
        &store,
        "denied-src",
        "https://gov.example.lk/denied.csv",
        denied_bytes,
    )
    .await;

    // Seed a non-rebuildable extract too.
    let ext_bytes = b"PAR1-manual-b1-test-PAR1".to_vec();
    let (ext_blob, _) = store
        .put_cas(Ns::Extract, Bytes::from(ext_bytes))
        .await
        .expect("put extract");
    sqlx::query(
        "INSERT INTO ops.extracts
           (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key, reader)
         VALUES ($1, 'denied-src', 'records', 'manual_ext', '1.0.0', 1, $2, $3, 'manual')",
    )
    .bind(ext_blob.sha256.as_slice())
    .bind(i64::try_from(ext_blob.bytes).expect("bytes"))
    .bind(&ext_blob.key)
    .execute(&pool)
    .await
    .expect("insert extract");

    let (pub_bare, pub_work) = make_repo(&root.join("archive-sources"));
    let (priv_bare, priv_work) = make_repo(&root.join("archive-private"));
    let pub_head_before = git(&pub_bare, &["rev-parse", "main"]).trim().to_owned();
    let pub_count_before = git(&pub_bare, &["rev-list", "--count", "main"])
        .trim()
        .to_owned();

    // 1. B1: private sources mirror pointed at the public repo clone (origin = pub_bare):
    //    refused with BOTH clone_url = None (production path) and clone_url = Some(priv_bare).
    for clone_url in [None, Some(priv_bare.to_string_lossy().into_owned())] {
        let gh = FakeGh::private();
        let mut opts = SourcesOptions::private(&pub_work, PRIV_REPO);
        opts.clone_url = clone_url;
        let err = srcmirror::run_with(&pool, &store, &opts, &gh)
            .await
            .expect_err("private run with public origin must be refused");
        assert!(
            format!("{err:#}").contains("origin URL")
                || format!("{err:#}").contains("refusing clone"),
            "{err:#}"
        );
        assert_eq!(
            git(&pub_bare, &["rev-parse", "main"]).trim(),
            pub_head_before,
            "public bare repo HEAD must remain unchanged"
        );
        assert_eq!(
            git(&pub_bare, &["rev-list", "--count", "main"]).trim(),
            pub_count_before,
            "public bare repo commit count must remain unchanged"
        );
        assert!(
            !pub_work.join("metadata/denied-src.jsonl").exists(),
            "no private metadata may be written to the public clone"
        );
    }

    // 2. B1: private extracts mirror pointed at the public repo clone -> refused, public history unchanged.
    {
        let gh = FakeGh::private();
        let mut eopts = ExtractMirrorOptions::new(PRIV_REPO);
        eopts.repo_dir = Some(pub_work.clone());
        eopts.clone_url = Some(priv_bare.to_string_lossy().into_owned());
        let err = extracts::mirror_with(&pool, &store, &eopts, &gh)
            .await
            .expect_err("private extracts mirror with public origin must be refused");
        assert!(format!("{err:#}").contains("origin URL"), "{err:#}");
        assert_eq!(
            git(&pub_bare, &["rev-parse", "main"]).trim(),
            pub_head_before
        );
        assert!(!pub_work.join("metadata/extracts.jsonl").exists());
    }

    // 3. B1: private mirror-inputs pointed at the public repo clone -> refused, public history unchanged.
    {
        let inputs_dir = root.join("inputs-b1");
        std::fs::create_dir_all(&inputs_dir).expect("mkdir");
        std::fs::write(inputs_dir.join("a.bin"), b"input-bytes").expect("write");
        let gh = FakeGh::private();
        let mut iopts = MirrorInputsOptions::new(&inputs_dir, PRIV_REPO);
        iopts.repo_dir = Some(pub_work.clone());
        iopts.clone_url = Some(priv_bare.to_string_lossy().into_owned());
        let err = inputs::mirror_inputs_with(&iopts, &gh)
            .await
            .expect_err("private mirror-inputs with public origin must be refused");
        assert!(format!("{err:#}").contains("origin URL"), "{err:#}");
        assert_eq!(
            git(&pub_bare, &["rev-parse", "main"]).trim(),
            pub_head_before
        );
        assert!(!pub_work.join("metadata/inputs.jsonl").exists());
    }

    // 4. B1: pointing the private dir at the sources dir (or inside/above/symlink) is refused.
    let gazettes_dir = root.join("archive-gazettes");
    std::fs::create_dir_all(&gazettes_dir).expect("mkdir");
    let cfg = ArchiveConfig {
        token: Some("tok".to_owned()),
        repo: GAZETTES_DEFAULT_REPO.to_owned(),
        dir: gazettes_dir.clone(),
        collection: DEFAULT_COLLECTION.to_owned(),
        extra: Vec::new(),
        autoprune: false,
        cache_age: Duration::from_secs(2 * 86_400),
        cache_max_bytes: 2 * 1024 * 1024 * 1024,
        sources_repo: SOURCES_DEFAULT_REPO.to_owned(),
        sources_dir: pub_work.clone(),
        private_repo: Some(PRIV_REPO.to_owned()),
        private_dir: pub_work.clone(),
        snapshot: lanka_ingest::srcarchive::snapshot::SnapshotSettings::default(),
    };
    let err = cfg
        .validate_private_archive()
        .expect_err("private_dir == sources_dir must be refused");
    assert!(format!("{err:#}").contains("overlaps"), "{err:#}");
    assert!(
        validate_private_dir_disjoint(
            &pub_work.join("sub"),
            &[("sources", &pub_work), ("gazettes", &gazettes_dir)]
        )
        .is_err()
    );
    assert!(
        validate_private_dir_disjoint(
            &root,
            &[("sources", &pub_work), ("gazettes", &gazettes_dir)]
        )
        .is_err()
    );

    // 5. N1: if repo flips public after the initial check, the commit/push is refused.
    let priv_head_before = git(&priv_bare, &["rev-parse", "main"]).trim().to_owned();
    let gh_flip = FakeGh::private();
    // Call 1 = start of run, call 2 = before source batch, call 3 = before commit -> flips false!
    gh_flip.state().flip_public_after_calls = Some(2);
    let mut flip_opts = SourcesOptions::private(&priv_work, PRIV_REPO);
    flip_opts.clone_url = Some(priv_bare.to_string_lossy().into_owned());
    let rep = srcmirror::run_with(&pool, &store, &flip_opts, &gh_flip)
        .await
        .expect("returns report with commit failure");
    assert_eq!(rep.failed, 1, "{rep:?}");
    assert!(
        rep.errors[0].contains("public (not private)"),
        "{:?}",
        rep.errors
    );
    assert_eq!(
        git(&priv_bare, &["rev-parse", "main"]).trim(),
        priv_head_before,
        "flipping public mid-run must prevent any git push"
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ── B1: a push goes to the private repository's own URL, whatever the clone's config says ──

#[tokio::test(flavor = "multi_thread")]
async fn private_push_ignores_push_remote_and_refuses_url_rewrites() {
    with_database("privpin", run_push_pinning).await;
}

/// Every ref and every file reachable in a bare repository, for before/after comparisons.
fn bare_snapshot(bare: &std::path::Path) -> (String, String) {
    let refs = git(bare, &["for-each-ref", "--format=%(refname) %(objectname)"]);
    let files = git(bare, &["log", "--all", "--name-only", "--format="]);
    (refs, files)
}

#[allow(clippy::too_many_lines)]
async fn run_push_pinning(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("pin");
    let store = FsStore::new(root.join("store"));

    seed_source(
        &pool,
        "denied-one",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    let _ = seed_artifact(
        &pool,
        &store,
        "denied-one",
        "https://gov.example.lk/one.csv",
        b"secret,one\n1,2\n",
    )
    .await;

    let (pub_bare, _pub_work) = make_repo(&root.join("archive-sources"));
    let (priv_bare, priv_work) = make_repo(&root.join("archive-private"));
    let pub_before = bare_snapshot(&pub_bare);
    let pub_bare_s = pub_bare.to_string_lossy().into_owned();
    let priv_bare_s = priv_bare.to_string_lossy().into_owned();

    // The private clone's origin is right, but a plain `git push` would go to
    // the public repository: a second remote is the push default for the
    // repository and for the branch.
    git(&priv_work, &["remote", "add", "public", &pub_bare_s]);
    git(&priv_work, &["config", "remote.pushDefault", "public"]);
    git(&priv_work, &["config", "branch.main.pushRemote", "public"]);

    let gh = FakeGh::private();
    let mut opts = SourcesOptions::private(&priv_work, PRIV_REPO);
    opts.clone_url = Some(priv_bare_s.clone());
    let rep = srcmirror::run_with(&pool, &store, &opts, &gh)
        .await
        .expect("private mirror");
    assert_eq!((rep.uploaded, rep.failed), (1, 0), "{rep:?}");
    assert_eq!(
        bare_snapshot(&pub_bare),
        pub_before,
        "a push-remote override must never carry private metadata to the public repository"
    );
    let priv_files = git(&priv_bare, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(
        priv_files.contains("metadata/denied-one.jsonl"),
        "the private metadata is pushed to the private repository: {priv_files}"
    );
    assert_eq!(
        git(&priv_bare, &["rev-parse", "main"]).trim(),
        git(&priv_work, &["rev-parse", "HEAD"]).trim()
    );

    // A URL rewrite that sends pushes for the private repository to the
    // public one is refused before anything is pushed.
    seed_source(
        &pool,
        "denied-two",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    let _ = seed_artifact(
        &pool,
        &store,
        "denied-two",
        "https://gov.example.lk/two.csv",
        b"secret,two\n3,4\n",
    )
    .await;
    git(
        &priv_work,
        &[
            "config",
            &format!("url.{pub_bare_s}.pushInsteadOf"),
            &priv_bare_s,
        ],
    );
    let gh2 = FakeGh::private();
    let msg = match srcmirror::run_with(&pool, &store, &opts, &gh2).await {
        Err(e) => format!("{e:#}"),
        Ok(rep) => {
            assert!(rep.failed > 0, "a rewritten push URL must fail: {rep:?}");
            rep.errors.join("\n")
        }
    };
    assert!(
        msg.contains("refusing") && (msg.contains("push URL") || msg.contains("rewrites")),
        "{msg}"
    );
    assert_eq!(
        bare_snapshot(&pub_bare),
        pub_before,
        "a URL rewrite must never carry private metadata to the public repository"
    );
    let priv_files = git(&priv_bare, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(!priv_files.contains("metadata/denied-two.jsonl"));

    let _ = std::fs::remove_dir_all(&root);
}

// ── N3: readthrough chooses private path from mirror_repo, never falls back ──

#[tokio::test(flavor = "multi_thread")]
async fn readthrough_uses_mirror_repo_and_fails_without_token_never_falling_back() {
    with_database("privn3", run_n3).await;
}

async fn run_n3(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("n3");
    let store = FsStore::new(root.join("store"));

    seed_source(
        &pool,
        "priv-src",
        "lk-gov-unstated",
        "permission_unclear",
        "api",
        false,
    )
    .await;
    seed_source(&pool, "pub-src", "cc-by-4.0", "attribution", "bulk", false).await;

    let priv_bytes: &[u8] = b"private-payload-n3";
    let pub_bytes: &[u8] = b"public-payload-n3";
    let (priv_id, priv_sha) = seed_artifact(
        &pool,
        &store,
        "priv-src",
        "https://gov.example.lk/priv.csv",
        priv_bytes,
    )
    .await;
    let (pub_id, pub_sha) = seed_artifact(
        &pool,
        &store,
        "pub-src",
        "https://open.example.org/pub.csv",
        pub_bytes,
    )
    .await;

    // Spin up a local HTTP server that counts every request it receives.
    let hits: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
    let hits_srv = Arc::clone(&hits);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let hits_srv = Arc::clone(&hits_srv);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let body = if req.starts_with("GET /pub.csv ") {
                    pub_bytes
                } else {
                    priv_bytes
                };
                let mut resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                resp.extend_from_slice(body);
                let _ = s.write_all(&resp).await;
            });
        }
    });
    let base = format!("http://{addr}");

    // Mark both rows mirrored and prune them locally.
    sqlx::query(
        "UPDATE ops.artifacts
            SET mirror_repo = $2, mirror_tag = 't', mirror_asset = 'a.csv', mirror_asset_id = 77,
                mirror_url = $3, mirror_sha256 = $4, mirror_verified_at = now(), local = false
          WHERE id = $1",
    )
    .bind(priv_id)
    .bind(PRIV_REPO)
    .bind(format!("{base}/priv.csv"))
    .bind(&priv_sha)
    .execute(&pool)
    .await
    .expect("mark priv mirrored");
    sqlx::query(
        "UPDATE ops.artifacts
            SET mirror_repo = $2, mirror_tag = 't', mirror_asset = 'b.csv', mirror_asset_id = 78,
                mirror_url = $3, mirror_sha256 = $4, mirror_verified_at = now(), local = false
          WHERE id = $1",
    )
    .bind(pub_id)
    .bind(PUB_REPO)
    .bind(format!("{base}/pub.csv"))
    .bind(&pub_sha)
    .execute(&pool)
    .await
    .expect("mark pub mirrored");

    let priv_blob = lanka_ingest::docs::files::blob_ref(&priv_sha, 0).expect("ref");
    let pub_blob = lanka_ingest::docs::files::blob_ref(&pub_sha, 0).expect("ref");
    store.delete(Ns::Raw, &priv_blob.key).await.expect("del");
    store.delete(Ns::Raw, &pub_blob.key).await.expect("del");

    // Private row with LANKA_ARCHIVE_PRIVATE_REPO unset (None) and NO token:
    // MUST fail with the clear error and MUST NEVER fall back to mirror_url!
    let err = srcrt::ensure_local_with_token_env(
        &pool,
        &store,
        &priv_sha,
        None,
        SOURCES_DEFAULT_REPO,
        None,
        "/nonexistent/lanka-gh-binary",
    )
    .await
    .expect_err("private row without token must fail");
    assert!(
        format!("{err:#}").contains("private archive asset needs LANKA_ARCHIVE_GITHUB_TOKEN"),
        "{err:#}"
    );
    assert_eq!(
        hits.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "private row must NEVER fall back to the public mirror_url"
    );

    // Public row keeps the public HTTP fetch path unchanged.
    let got_pub = srcrt::ensure_local_with_token_env(
        &pool,
        &store,
        &pub_sha,
        None,
        SOURCES_DEFAULT_REPO,
        None,
        "/nonexistent/lanka-gh-binary",
    )
    .await
    .expect("public read-through");
    assert_eq!(
        store.get(&got_pub).await.expect("bytes").as_ref(),
        pub_bytes
    );
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&root);
}

// ── N4: fetch_inputs symlinks, existing mismatch, missing manifest digest ──

#[tokio::test]
async fn fetch_inputs_refuses_symlinks_existing_mismatches_and_missing_digests() {
    let root = scratch("n4");
    let src_dir = root.join("src");
    std::fs::create_dir_all(src_dir.join("sub")).expect("mkdir");
    std::fs::write(src_dir.join("sub/file.bin"), b"expected-bytes").expect("w");

    let gh = FakeGh::private();
    let mirror_opts = MirrorInputsOptions::new(&src_dir, PRIV_REPO);
    inputs::mirror_inputs_with(&mirror_opts, &gh)
        .await
        .expect("mirror");

    // 1. Destination file already exists with DIFFERENT content -> refused, NOT overwritten.
    let dst_mismatch = root.join("dst-mismatch");
    std::fs::create_dir_all(dst_mismatch.join("sub")).expect("mkdir");
    std::fs::write(dst_mismatch.join("sub/file.bin"), b"local-modified-content").expect("w");
    let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_mismatch, PRIV_REPO), &gh)
        .await
        .expect_err("mismatched existing file must be refused");
    assert!(
        format!("{err:#}").contains("already exists with different content"),
        "{err:#}"
    );
    assert_eq!(
        std::fs::read(dst_mismatch.join("sub/file.bin")).expect("read"),
        b"local-modified-content",
        "existing mismatched file must not be overwritten"
    );

    // 2. Symlink checks (dest_dir symlink, intermediate dir symlink, live & dangling file symlinks).
    #[cfg(unix)]
    {
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).expect("mkdir");
        let outside_file = outside.join("victim.bin");
        std::fs::write(&outside_file, b"untouched").expect("w");

        // 2a. dest_dir itself is a symlink -> refused.
        let sym_root = root.join("dst-sym-root");
        std::os::unix::fs::symlink(&outside, &sym_root).expect("symlink");
        let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&sym_root, PRIV_REPO), &gh)
            .await
            .expect_err("symlink dest_dir must be refused");
        assert!(format!("{err:#}").contains("symlink"), "{err:#}");

        // 2b. intermediate directory component is a symlink -> refused.
        let dst_mid = root.join("dst-sym-mid");
        std::fs::create_dir_all(&dst_mid).expect("mkdir");
        std::os::unix::fs::symlink(&outside, dst_mid.join("sub")).expect("symlink");
        let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_mid, PRIV_REPO), &gh)
            .await
            .expect_err("intermediate symlink dir must be refused");
        assert!(format!("{err:#}").contains("symlink"), "{err:#}");
        assert!(!outside.join("file.bin").exists());

        // 2c. destination file is a live symlink -> refused, target untouched.
        let dst_live = root.join("dst-sym-live");
        std::fs::create_dir_all(dst_live.join("sub")).expect("mkdir");
        std::os::unix::fs::symlink(&outside_file, dst_live.join("sub/file.bin")).expect("symlink");
        let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_live, PRIV_REPO), &gh)
            .await
            .expect_err("live file symlink must be refused");
        assert!(format!("{err:#}").contains("symlink"), "{err:#}");
        assert_eq!(std::fs::read(&outside_file).expect("read"), b"untouched");

        // 2d. destination file is a dangling symlink -> refused, target not created.
        let dst_dangling = root.join("dst-sym-dangling");
        std::fs::create_dir_all(dst_dangling.join("sub")).expect("mkdir");
        let dangling_target = outside.join("created-via-dangling.bin");
        std::os::unix::fs::symlink(&dangling_target, dst_dangling.join("sub/file.bin"))
            .expect("symlink");
        let err =
            inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_dangling, PRIV_REPO), &gh)
                .await
                .expect_err("dangling file symlink must be refused");
        assert!(format!("{err:#}").contains("symlink"), "{err:#}");
        assert!(!dangling_target.exists());
    }

    // 3. Manifest asset with digest = None -> refused (never skipped).
    let dst_nodigest = root.join("dst-nodigest");
    {
        let mut st = gh.state();
        let manifest = st
            .releases
            .get_mut(INPUTS_TAG)
            .expect("rel")
            .1
            .iter_mut()
            .find(|a| a.name == INPUTS_MANIFEST)
            .expect("manifest");
        manifest.digest = None;
    }
    let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_nodigest, PRIV_REPO), &gh)
        .await
        .expect_err("manifest asset without digest must be refused");
    assert!(
        format!("{err:#}").contains("no valid sha256 digest"),
        "{err:#}"
    );

    // 4. Manifest JSONL entry with empty sha256 -> refused.
    let bad_manifest_bytes = format!(
        "{{\"path\":\"sub/file.bin\",\"sha256\":\"\",\"bytes\":14,\"release\":\"inputs\",\"asset\":\"x\",\"asset_id\":1,\"url\":\"https://github.com/{PRIV_REPO}/releases/download/inputs/x\"}}\n"
    )
    .into_bytes();
    let bad_manifest_sha = sha(&bad_manifest_bytes);
    {
        let mut st = gh.state();
        let manifest = st
            .releases
            .get_mut(INPUTS_TAG)
            .expect("rel")
            .1
            .iter_mut()
            .find(|a| a.name == INPUTS_MANIFEST)
            .expect("manifest");
        manifest.size = bad_manifest_bytes.len() as u64;
        manifest.digest = Some(format!("sha256:{bad_manifest_sha}"));
        let mid = manifest.id;
        st.blobs.insert(mid, bad_manifest_bytes);
    }
    let dst_badentry = root.join("dst-badentry");
    let err = inputs::fetch_inputs_with(&FetchInputsOptions::new(&dst_badentry, PRIV_REPO), &gh)
        .await
        .expect_err("manifest entry without digest must be refused");
    assert!(
        format!("{err:#}").contains("missing or invalid sha256 digest"),
        "{err:#}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_sources_extract_that_a_live_run_uses_is_still_mirrored() {
    with_database("privretshared", run_retired_shared_extract).await;
}

/// `ops.extracts` is one row per sha256, owned by the source that wrote it
/// first. When that source is retired but a run of a live source produced or
/// reused the same extract, the extract is still uploaded (the archive gate
/// requires it); one used only by retired sources' runs is not.
async fn run_retired_shared_extract(url: String) {
    let pool = db::connect(&url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    let root = scratch("retshared");
    let store = FsStore::new(root.join("store"));
    for (id, status) in [
        ("gone-a", "retired"),
        ("gone-b", "retired"),
        ("live-src", "active"),
    ] {
        seed_source(
            &pool,
            id,
            "lk-gov-unstated",
            "permission_unclear",
            "api",
            false,
        )
        .await;
        sqlx::query("UPDATE catalog.sources SET status = $2 WHERE id = $1")
            .bind(id)
            .bind(status)
            .execute(&pool)
            .await
            .expect("status");
    }
    let mut ids = Vec::new();
    for data in [
        &b"PAR1-retired-owner-live-user-extract-PAR1"[..],
        &b"PAR1-retired-owner-retired-user-extract-PAR1"[..],
    ] {
        let (b, _) = store
            .put_cas(Ns::Extract, Bytes::copy_from_slice(data))
            .await
            .expect("put extract");
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO ops.extracts
               (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key, reader)
             VALUES ($1, 'gone-a', 'records', 'manual_ext', '1.0.0', 1, $2, $3, 'manual')
             RETURNING id",
        )
        .bind(b.sha256.as_slice())
        .bind(i64::try_from(b.bytes).expect("bytes"))
        .bind(&b.key)
        .fetch_one(&pool)
        .await
        .expect("insert extract");
        ids.push(id);
    }
    let (x_shared, x_dropped) = (ids[0], ids[1]);
    for (source, extract) in [("live-src", x_shared), ("gone-b", x_dropped)] {
        sqlx::query(
            "WITH r AS (INSERT INTO ops.ingestion_runs (source_id, trigger, status, engine_version)
                        VALUES ($1, 'test', 'succeeded', 'test') RETURNING id)
             INSERT INTO ops.run_extracts (run_id, extract_id) SELECT id, $2 FROM r",
        )
        .bind(source)
        .bind(extract)
        .execute(&pool)
        .await
        .expect("run uses extract");
    }

    let (bare, work) = make_repo(&root.join("repo"));
    let mut eopts = ExtractMirrorOptions::new(PRIV_REPO);
    eopts.repo_dir = Some(work.clone());
    eopts.clone_url = Some(bare.to_string_lossy().into_owned());
    let gh = FakeGh::private();
    let rep = extracts::mirror_with(&pool, &store, &eopts, &gh)
        .await
        .expect("mirror extracts");
    assert_eq!((rep.selected, rep.uploaded), (1, 1), "{rep:?}");
    assert!(
        extracts::meta(&pool, x_shared)
            .await
            .expect("meta shared")
            .is_mirrored(),
        "a retired owner's extract that a live run uses is mirrored"
    );
    assert!(
        !extracts::meta(&pool, x_dropped)
            .await
            .expect("meta dropped")
            .is_mirrored(),
        "an extract only retired sources use is not"
    );
    let _ = std::fs::remove_dir_all(&root);
}

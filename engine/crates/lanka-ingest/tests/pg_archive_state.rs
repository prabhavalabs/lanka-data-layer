//! `lanka archive export-state | import-state` (ADR 0028 and 0029) against two
//! real Postgres databases: the owner's ("mac") and production's ("prod").
//!
//! Gated like `pg_docs_mirror.rs`: runs only when `LANKA_TEST_DATABASE_URL`
//! points at a server where the user may CREATE DATABASE.
//!
//! Covered: rows are matched by natural key and equal hash; a different hash is
//! a mismatch and nothing is written; a newer verification in production is
//! never replaced; rows production has and the export lacks are untouched
//! (their `local` flag too); missing `docs.text_archives` rows are inserted and
//! an existing different one is left alone; `local` flags follow the target's
//! own store, not the exporter's; a dry run reports the real counts and writes
//! nothing; a second import changes nothing; a gzip export reads back. The
//! private extract mirror (`ops.extracts.mirror_*`) moves under the same rules,
//! and a format-1 export (written before it was carried) still imports.

mod common;

use bytes::Bytes;
use common::{seed_doc, seed_file, sha, with_database};
use lanka_core::db::{self, PoolRole};
use lanka_ingest::archive_state::{self, KeyKind, State};
use lanka_store::{BlobStore, FsStore, Ns};
use sqlx::PgPool;

const REPO: &str = "test-org/archive-gazettes";
const COLLECTION: &str = "lk-gazette-extraordinary";

async fn migrated(url: &str) -> PgPool {
    let pool = db::connect(url, PoolRole::Ingest).await.expect("pool");
    db::migrate(&pool).await.expect("migrate");
    pool
}

fn pdf(n: u32) -> Vec<u8> {
    format!("%PDF number {n}").into_bytes()
}

fn text(n: u32) -> Vec<u8> {
    format!("text of gazette {n}").into_bytes()
}

/// A document with one English file (blob hashes only; nothing in a store).
async fn gazette(pool: &PgPool, n: u32, pdf_sha: &str, text_sha: &str) {
    let doc = format!("gze-{n:04}-01");
    seed_doc(pool, &doc, &n.to_string(), "2026-09-03").await;
    seed_file(pool, &doc, "en", "pending").await;
    sqlx::query(
        "UPDATE docs.files SET status = 'ok', sha256 = $2, bytes = 10, text_status = 'text',
                text_sha256 = $3 WHERE doc_id = $1 AND lang = 'en'",
    )
    .bind(&doc)
    .bind(pdf_sha)
    .bind(text_sha)
    .execute(pool)
    .await
    .expect("file");
}

async fn archive(pool: &PgPool, month: &str, tar_sha: &str) {
    sqlx::query(
        "INSERT INTO docs.text_archives (month, repo, tag, asset, asset_id, url, sha256, bytes,
            files, manifest_asset, manifest_sha256, manifest_bytes, verified_at)
         VALUES ($1, $2, $3, $4, 1, $5, $6, 100, 2, $7, $8, 10, '2026-12-01T10:00:00Z')",
    )
    .bind(month)
    .bind(REPO)
    .bind(format!("text-{month}"))
    .bind(format!("text-{month}.tar.gz"))
    .bind(format!(
        "https://github.com/{REPO}/releases/download/text-{month}/text-{month}.tar.gz"
    ))
    .bind(tar_sha)
    .bind(format!("manifest-{month}.jsonl"))
    .bind(sha(format!("manifest {month}").as_bytes()))
    .execute(pool)
    .await
    .expect("archive");
}

async fn pdf_verified(pool: &PgPool, n: u32, tag: &str, at: &str) {
    sqlx::query(
        "UPDATE docs.files SET mirror_repo = $2, mirror_tag = $3, mirror_asset = $4,
                mirror_asset_id = 7, mirror_url = $5, mirror_sha256 = sha256,
                mirror_verified_at = $6::timestamptz
          WHERE doc_id = $1 AND lang = 'en'",
    )
    .bind(format!("gze-{n:04}-01"))
    .bind(REPO)
    .bind(tag)
    .bind(format!("gze-{n:04}-01_en.pdf"))
    .bind(format!(
        "https://github.com/{REPO}/releases/download/{tag}/gze-{n:04}-01_en.pdf"
    ))
    .bind(at)
    .execute(pool)
    .await
    .expect("verified");
}

async fn text_verified(pool: &PgPool, n: u32, month: &str, at: &str) {
    sqlx::query(
        "UPDATE docs.files SET text_mirror_month = $2, text_mirror_scope = 'public', text_mirror_sha256 = text_sha256,
                text_mirror_verified_at = $3::timestamptz
          WHERE doc_id = $1 AND lang = 'en'",
    )
    .bind(format!("gze-{n:04}-01"))
    .bind(month)
    .bind(at)
    .execute(pool)
    .await
    .expect("text verified");
}

async fn source(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO catalog.licences (id, status, redistribution, non_commercial)
         VALUES ('cc-by-4.0', 'attribution'::catalog.licence_status, 'bulk', false)
         ON CONFLICT (id) DO NOTHING",
    )
    .execute(pool)
    .await
    .expect("licence");
    sqlx::query(
        "INSERT INTO catalog.sources (id, publisher, title, homepage, access_method, endpoint, auth,
            licence_id, cadence, geo_levels, geo_join, themes, priority, effort, status, spec, spec_sha256)
         VALUES ('open-data', 'P', 'T', 'https://example.org', 'csv', 'https://example.org/x', 'none',
            'cc-by-4.0', 'annual', '{national}', 'none', '{ECON}', 'P1', 'S', 'active',
            '{\"licence\": {\"id\": \"cc-by-4.0\"}}', '\\x00')",
    )
    .execute(pool)
    .await
    .expect("source");
}

async fn artifact(pool: &PgPool, sha_hex: &str, verified: bool) -> i64 {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ops.artifacts (sha256, source_id, url, fetched_at, bytes, archive_path)
         VALUES (decode($1, 'hex'), 'open-data', $2, now(), 5, $3) RETURNING id",
    )
    .bind(sha_hex)
    .bind(format!("https://example.org/{sha_hex}"))
    .bind(format!("raw/{}", &sha_hex[..2]))
    .fetch_one(pool)
    .await
    .expect("artifact");
    if verified {
        sqlx::query(
            "UPDATE ops.artifacts SET mirror_repo = 'test-org/archive-sources', mirror_tag = 'open-data',
                    mirror_asset = 'a.csv', mirror_asset_id = 9, mirror_url = 'https://github.com/x/a.csv',
                    mirror_sha256 = encode(sha256, 'hex'), mirror_verified_at = '2026-12-02T10:00:00Z'
              WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("verified");
    }
    id
}

async fn extract(pool: &PgPool, sha_hex: &str, ver: &str, proven: bool) -> i64 {
    let raw = <[u8; 32]>::try_from(hex::decode(sha_hex).expect("hex")).expect("32 bytes");
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ops.extracts (sha256, source_id, shape, extractor, extractor_ver, rows, bytes, store_key)
         VALUES (decode($1, 'hex'), 'open-data', 'cells', 'x', $2, 1, 5, $3) RETURNING id",
    )
    .bind(sha_hex)
    .bind(ver)
    .bind(Ns::Extract.cas_key(&raw))
    .fetch_one(pool)
    .await
    .expect("extract");
    if proven {
        sqlx::query(
            "UPDATE ops.extracts SET rebuild_verified_at = '2026-12-03T10:00:00Z',
                    rebuild_extractor_ver = extractor_ver WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("proven");
    }
    id
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct FileRow {
    doc_id: String,
    mirror_tag: Option<String>,
    verified: bool,
    local: bool,
    text_month: Option<String>,
    text_verified: bool,
    text_local: bool,
}

async fn files(pool: &PgPool) -> Vec<FileRow> {
    sqlx::query_as(
        "SELECT doc_id, mirror_tag, mirror_verified_at IS NOT NULL AS verified, local,
                text_mirror_month AS text_month, text_mirror_verified_at IS NOT NULL AS text_verified,
                text_local
           FROM docs.files ORDER BY doc_id",
    )
    .fetch_all(pool)
    .await
    .expect("files")
}

#[tokio::test(flavor = "multi_thread")]
async fn import_updates_only_matching_rows_and_recomputes_local() {
    with_database("stmac", |mac_url| async move {
        with_database("stprod", move |prod_url| async move {
            run(mac_url, prod_url).await;
        })
        .await;
    })
    .await;
}

#[allow(clippy::too_many_lines)]
async fn run(mac_url: String, prod_url: String) {
    let mac = migrated(&mac_url).await;
    let prod = migrated(&prod_url).await;
    let root = std::env::temp_dir().join(format!("lanka-state-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = FsStore::new(root.join("prod-store"));
    let (a1, a2) = (sha(b"tar one"), sha(b"tar two"));

    // ── the owner's database: everything verified ──
    for n in [1, 2, 3, 5, 6, 7] {
        gazette(&mac, n, &sha(&pdf(n)), &sha(&text(n))).await;
    }
    archive(&mac, "2026-09", &a1).await;
    archive(&mac, "2026-10", &a2).await;
    for n in [1, 2, 3, 5, 6, 7] {
        pdf_verified(&mac, n, "gazettes-2026-09-en", "2026-12-01T12:00:00Z").await;
        let month = if n == 7 { "2026-10" } else { "2026-09" };
        text_verified(&mac, n, month, "2026-12-01T12:00:00Z").await;
    }
    source(&mac).await;
    let (s1, s2) = (sha(b"source one"), sha(b"source two"));
    artifact(&mac, &s1, true).await;
    artifact(&mac, &s2, true).await;
    let (x1, x2) = (sha(b"extract one"), sha(b"extract two"));
    extract(&mac, &x1, "1.0", true).await;
    extract(&mac, &x2, "1.0", true).await;

    // ── production: restored mid-backfill, grown since ──
    gazette(&prod, 1, &sha(&pdf(1)), &sha(&text(1))).await; // same hashes, unverified
    gazette(&prod, 2, &sha(b"other bytes"), &sha(&text(2))).await; // PDF hash differs
    gazette(&prod, 3, &sha(&pdf(3)), &sha(&text(3))).await;
    pdf_verified(&prod, 3, "gazettes-2026-11-en", "2026-12-04T09:00:00Z").await; // newer than the export
    gazette(&prod, 4, &sha(&pdf(4)), &sha(&text(4))).await; // production only
    gazette(&prod, 6, &sha(&pdf(6)), &sha(&text(6))).await; // blobs present in its store
    gazette(&prod, 7, &sha(&pdf(7)), &sha(&text(7))).await; // its month's archive differs here
    archive(&prod, "2026-10", &sha(b"a different tarball")).await;
    source(&prod).await;
    let id1 = artifact(&prod, &s1, false).await;
    let id2 = artifact(&prod, &sha(b"not source two"), false).await; // same id, other hash
    let e1 = extract(&prod, &x1, "1.0", false).await;
    let e2 = extract(&prod, &x2, "2.0", false).await; // other extractor version
    let e3 = extract(&prod, &sha(b"extract three"), "1.0", false).await; // production only
    assert_eq!((id1, id2, e1, e2, e3), (1, 2, 1, 2, 3));
    // the server's store holds only gazette 6's blobs and extract 1
    let (b, _) = store
        .put_cas(Ns::Raw, Bytes::from(pdf(6)))
        .await
        .expect("raw");
    assert_eq!(b.hex(), sha(&pdf(6)));
    store
        .put_cas(Ns::Text, Bytes::from(text(6)))
        .await
        .expect("text");
    store
        .put_cas(Ns::Extract, Bytes::from_static(b"extract one"))
        .await
        .expect("extract");
    let before = files(&prod).await;

    // ── export (gzip and plain), read back ──
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let exp = archive_state::export(&mac, &mut gz).await.expect("export");
    let bytes = gz.finish().expect("gzip");
    assert_eq!(
        (
            exp.gazette_pdfs,
            exp.gazette_texts,
            exp.artifacts,
            exp.extracts,
            exp.text_archives
        ),
        (6, 6, 2, 2, 2)
    );
    let state = State::parse(bytes.as_slice()).expect("parse gzip");
    assert_eq!(state.gazette_pdfs.len(), 6);
    let mut plain = Vec::new();
    archive_state::export(&mac, &mut plain)
        .await
        .expect("export plain");
    assert_eq!(
        State::parse(plain.as_slice())
            .expect("plain")
            .artifacts
            .len(),
        2
    );

    // ── dry run: the real counts, nothing written ──
    let dry = archive_state::import(&prod, &store, &state, true)
        .await
        .expect("dry");
    assert!(dry.dry_run);
    assert_eq!(files(&prod).await, before, "a dry run writes nothing");
    let archives: i64 = sqlx::query_scalar("SELECT count(*) FROM docs.text_archives")
        .fetch_one(&prod)
        .await
        .expect("n");
    assert_eq!(archives, 1, "the dry run inserted no archive");

    // ── the real import ──
    let rep = archive_state::import(&prod, &store, &state, false)
        .await
        .expect("import");
    println!("{}", rep.table());
    assert_eq!(rep.archives_inserted, 1, "2026-09 was missing");
    assert_eq!(rep.archives_mismatched, 1, "2026-10 differs in production");
    // PDFs: 1, 6, 7 updated; 2 mismatched; 3 current (newer here); 5 missing
    let p = &rep.gazette_pdfs;
    assert_eq!(
        (
            p.exported,
            p.updated,
            p.mismatched,
            p.skipped_current,
            p.skipped_missing
        ),
        (6, 3, 1, 1, 1)
    );
    // text: 1, 2, 3, 6 updated; 5 missing; 7 mismatched (its archive differs here)
    let t = &rep.gazette_texts;
    assert_eq!(
        (
            t.updated,
            t.mismatched,
            t.skipped_missing,
            t.skipped_current
        ),
        (4, 1, 1, 0)
    );
    // source files: id 1 updated, id 2 has another hash
    assert_eq!((rep.artifacts.updated, rep.artifacts.mismatched), (1, 1));
    // extracts: 1 updated, 2 has another extractor version
    assert_eq!((rep.extracts.updated, rep.extracts.mismatched), (1, 1));
    assert_eq!(dry.gazette_pdfs, rep.gazette_pdfs, "dry run = real counts");
    assert_eq!(dry.gazette_texts, rep.gazette_texts);
    assert_eq!(dry.artifacts, rep.artifacts);
    assert_eq!(dry.extracts, rep.extracts);
    assert_eq!(dry.archives_inserted, rep.archives_inserted);

    let after = files(&prod).await;
    let by = |d: &str| after.iter().find(|r| r.doc_id == d).expect("row").clone();
    // gazette 1: verified, text verified in 2026-09, blobs absent here -> local false
    let g1 = by("gze-0001-01");
    assert!(g1.verified && !g1.local && g1.text_verified && !g1.text_local);
    assert_eq!(g1.mirror_tag.as_deref(), Some("gazettes-2026-09-en"));
    assert_eq!(g1.text_month.as_deref(), Some("2026-09"));
    // gazette 2: PDF hash differs -> untouched (still local); its text is the same -> verified
    let g2 = by("gze-0002-01");
    assert!(!g2.verified && g2.local && g2.text_verified);
    // gazette 3: production's newer verification is kept (tag unchanged)
    assert_eq!(
        by("gze-0003-01").mirror_tag.as_deref(),
        Some("gazettes-2026-11-en")
    );
    // gazette 4: only in production: untouched, flags included
    let (b4, a4) = (
        before.iter().find(|r| r.doc_id == "gze-0004-01"),
        after.iter().find(|r| r.doc_id == "gze-0004-01"),
    );
    assert_eq!(b4, a4);
    let g4 = by("gze-0004-01");
    assert!(g4.local && g4.text_local && !g4.verified);
    // gazette 6: its blobs are in the server's store -> local stays true
    let g6 = by("gze-0006-01");
    assert!(g6.verified && g6.local && g6.text_verified && g6.text_local);
    // gazette 7: PDF verified, text left unverified (the archive differs)
    let g7 = by("gze-0007-01");
    assert!(g7.verified && !g7.text_verified && g7.text_month.is_none());
    let arts: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id, mirror_verified_at IS NOT NULL, local FROM ops.artifacts ORDER BY id",
    )
    .fetch_all(&prod)
    .await
    .expect("arts");
    assert_eq!(arts, [(1, true, false), (2, false, true)]);
    let exts: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id, rebuild_verified_at IS NOT NULL, local FROM ops.extracts ORDER BY id",
    )
    .fetch_all(&prod)
    .await
    .expect("exts");
    assert_eq!(exts, [(1, true, true), (2, false, true), (3, false, true)]);

    // ── idempotent: a second import writes nothing ──
    let again = archive_state::import(&prod, &store, &state, false)
        .await
        .expect("again");
    assert_eq!(again.updated(), 0);
    assert_eq!(again.gazette_pdfs.skipped_current, 4);
    assert_eq!(files(&prod).await, after);

    // ── the keys a snapshot clean-up would remove, and the status ──
    let keys = archive_state::prunable_keys(&prod, COLLECTION, KeyKind::Pdf)
        .await
        .expect("keys");
    assert_eq!(keys.len(), 4, "gazettes 1, 3, 6 and 7: {keys:?}");
    assert!(keys.iter().all(|k| k.starts_with("raw/")));
    let tkeys = archive_state::prunable_keys(&prod, COLLECTION, KeyKind::Text)
        .await
        .expect("keys");
    assert_eq!(tkeys.len(), 4, "texts of gazettes 1, 2, 3 and 6: {tkeys:?}");
    assert!(
        tkeys
            .iter()
            .all(|k| k.starts_with("text/") && k.ends_with(".txt"))
    );
    let st = archive_state::status(&prod, COLLECTION)
        .await
        .expect("status");
    assert_eq!(st.files_pending, 0);
    assert_eq!(st.files_unverified, 2, "gazettes 2 and 4");
    assert!(st.kv().contains("files_unverified=2"));
    let _ = std::fs::remove_dir_all(&root);
}

/// Marks an extract verified in the private archive.
async fn extract_mirrored(pool: &PgPool, id: i64, tag: &str, at: &str) {
    sqlx::query(
        "UPDATE ops.extracts SET mirror_repo = 'test-org/archive-private', mirror_tag = $2,
                mirror_asset = encode(sha256, 'hex') || '.parquet', mirror_asset_id = 40 + id,
                mirror_url = 'https://github.com/test-org/archive-private/releases/download/'
                             || $2 || '/' || encode(sha256, 'hex') || '.parquet',
                mirror_verified_at = $3::timestamptz
          WHERE id = $1",
    )
    .bind(id)
    .bind(tag)
    .bind(at)
    .execute(pool)
    .await
    .expect("mirrored");
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct MirrorRow {
    id: i64,
    mirror_repo: Option<String>,
    mirror_tag: Option<String>,
    mirror_asset: Option<String>,
    mirror_asset_id: Option<i64>,
    mirror_url: Option<String>,
    mirror_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    local: bool,
}

async fn mirrors(pool: &PgPool) -> Vec<MirrorRow> {
    sqlx::query_as(
        "SELECT id, mirror_repo, mirror_tag, mirror_asset, mirror_asset_id, mirror_url,
                mirror_verified_at, local
           FROM ops.extracts ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .expect("mirrors")
}

/// The export without its `extract_mirror` records, under a format-1 header:
/// what an engine from before the extract mirror was carried wrote.
fn as_format_one(export: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(export).expect("utf-8");
    let mut out = String::new();
    for line in text.lines() {
        let mut v: serde_json::Value = serde_json::from_str(line).expect("json");
        match v["t"].as_str() {
            Some("extract_mirror") => continue,
            Some("header") => v["format"] = 1.into(),
            _ => {}
        }
        out += &v.to_string();
        out.push('\n');
    }
    out.into_bytes()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_extract_mirror_moves_update_only() {
    with_database("stxmac", |mac_url| async move {
        with_database("stxprod", move |prod_url| async move {
            run_extract_mirror(mac_url, prod_url).await;
        })
        .await;
    })
    .await;
}

#[allow(clippy::too_many_lines)]
async fn run_extract_mirror(mac_url: String, prod_url: String) {
    let mac = migrated(&mac_url).await;
    let prod = migrated(&prod_url).await;
    let root = std::env::temp_dir().join(format!("lanka-state-xm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = FsStore::new(root.join("prod-store"));
    let x: Vec<String> = (1..=5)
        .map(|n| sha(format!("ocr extract {n}").as_bytes()))
        .collect();

    // ── the owner's database: 1-3 and 5 mirrored, 3 also proven, 4 neither ──
    source(&mac).await;
    for (i, s) in x.iter().enumerate() {
        let id = extract(&mac, s, "1.0", i == 2).await;
        assert_eq!(id, i64::try_from(i).expect("id") + 1);
    }
    for id in [1, 2, 3, 5] {
        extract_mirrored(&mac, id, "extracts", "2026-12-05T10:00:00Z").await;
    }

    // ── production: 1 unmirrored, 2 mirrored later, 3 other bytes, no 5 ──
    source(&prod).await;
    extract(&prod, &x[0], "1.0", false).await;
    extract(&prod, &x[1], "1.0", false).await;
    extract_mirrored(&prod, 2, "extracts-2", "2026-12-07T10:00:00Z").await;
    extract(&prod, &sha(b"other bytes"), "1.0", false).await;
    extract(&prod, &x[3], "1.0", false).await;
    // the server's store holds extract 1 only
    store
        .put_cas(Ns::Extract, Bytes::from_static(b"ocr extract 1"))
        .await
        .expect("extract blob");
    let before = mirrors(&prod).await;
    assert!(before.iter().all(|r| r.local), "rows start local");

    let mut plain = Vec::new();
    let exp = archive_state::export(&mac, &mut plain)
        .await
        .expect("export");
    assert_eq!((exp.extracts, exp.extract_mirrors), (1, 4));
    let state = State::parse(plain.as_slice()).expect("parse");
    assert_eq!(state.extract_mirrors.len(), 4);

    // ── an export from before the extract mirror was carried still imports ──
    let old = State::parse(as_format_one(&plain).as_slice()).expect("format 1");
    assert!(old.extract_mirrors.is_empty());
    let rep1 = archive_state::import(&prod, &store, &old, true)
        .await
        .expect("format-1 import");
    assert_eq!(rep1.extract_mirrors, archive_state::KindReport::default());
    assert_eq!(
        rep1.extracts.mismatched, 1,
        "extract 3 has other bytes here"
    );
    assert_eq!(mirrors(&prod).await, before, "a dry run writes nothing");

    // ── dry run: the real counts, nothing written ──
    let dry = archive_state::import(&prod, &store, &state, true)
        .await
        .expect("dry");
    assert_eq!(mirrors(&prod).await, before, "a dry run writes nothing");
    let table = dry.table();
    assert!(
        table.lines().any(|l| l.starts_with("extract mirror")),
        "{table}"
    );

    // ── the real import ──
    let rep = archive_state::import(&prod, &store, &state, false)
        .await
        .expect("import");
    println!("{}", rep.table());
    let k = &rep.extract_mirrors;
    // 1 updated; 2 current (newer here); 3 mismatched; 5 missing
    assert_eq!(
        (
            k.exported,
            k.updated,
            k.skipped_current,
            k.mismatched,
            k.skipped_missing
        ),
        (4, 1, 1, 1, 1)
    );
    // local: 1 stays (its blob is here), 2 is cleared (not here); 3 is not matched
    assert_eq!((k.local_set, k.local_cleared), (0, 1));
    assert_eq!(
        dry.extract_mirrors, rep.extract_mirrors,
        "dry run = real counts"
    );
    assert_eq!(dry.updated(), rep.updated());

    let after = mirrors(&prod).await;
    let src = mirrors(&mac).await;
    // extract 1: every mirror column as the owner's database has it
    let (m1, p1) = (&src[0], &after[0]);
    assert_eq!(
        (
            &p1.mirror_repo,
            &p1.mirror_tag,
            &p1.mirror_asset,
            p1.mirror_asset_id,
            &p1.mirror_url,
            p1.mirror_verified_at
        ),
        (
            &m1.mirror_repo,
            &m1.mirror_tag,
            &m1.mirror_asset,
            m1.mirror_asset_id,
            &m1.mirror_url,
            m1.mirror_verified_at
        )
    );
    assert!(p1.mirror_asset_id.is_some() && p1.local);
    // extract 2: production's newer verification is kept, its local flag recomputed
    assert_eq!(
        MirrorRow {
            local: false,
            ..before[1].clone()
        },
        after[1]
    );
    assert_eq!(after[1].mirror_tag.as_deref(), Some("extracts-2"));
    // extract 3: other bytes here, untouched; extract 4: not exported, untouched
    assert_eq!(after[2], before[2]);
    assert_eq!(after[3], before[3]);

    // ── idempotent: a second import writes nothing ──
    let again = archive_state::import(&prod, &store, &state, false)
        .await
        .expect("again");
    assert_eq!(again.extract_mirrors.updated, 0);
    assert_eq!(again.extract_mirrors.skipped_current, 2);
    assert_eq!(mirrors(&prod).await, after);

    // ── an older export never replaces a newer verification ──
    extract_mirrored(&mac, 1, "extracts", "2026-12-01T10:00:00Z").await;
    let mut older = Vec::new();
    archive_state::export(&mac, &mut older)
        .await
        .expect("older export");
    let older = State::parse(older.as_slice()).expect("older");
    let rep = archive_state::import(&prod, &store, &older, false)
        .await
        .expect("older import");
    assert_eq!(rep.extract_mirrors.updated, 0);
    assert_eq!(mirrors(&prod).await, after);
    let _ = std::fs::remove_dir_all(&root);
}

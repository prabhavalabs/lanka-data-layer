//! Gazette text on GitHub (ADR 0029, 13 §1.4): each month's extracted text is
//! one tarball `text-YYYY-MM.tar.gz` in the release `text-YYYY-MM` of the
//! gazette archive, next to `manifest-YYYY-MM.jsonl`, which lists every file of
//! the month with its text sha256.
//!
//! **Verified** means: GitHub's `digest` and size of the tarball equal the
//! sha256 and size of the tarball *we built from our own text blobs*, and the
//! manifest asset (built from the database, listing every member with its
//! text sha256) matched the same way. Every member of such a tarball is then
//! recorded in `docs.files.text_mirror_*`: the tarball is deterministic
//! (sorted names, fixed mtimes, no ownership), so a digest match proves the
//! tarball holds exactly the text blobs we hashed into it.
//!
//! * [`build_archive`] builds the tarball of a month from the store (reading
//!   through GitHub for blobs that were pruned);
//! * [`record`] writes the verification into the database;
//! * [`check_month`] recognises (or, with `upload`, repairs) a month that is
//!   already on GitHub, without touching git: this is how the releases that
//!   existed before this migration become verified;
//! * [`text_bytes`] is the read-through every reader of `Ns::Text` uses: a
//!   missing blob is fetched back by downloading the month's tarball
//!   (verified against `docs.text_archives`), extracting the member and
//!   checking its text sha256 before it is cached;
//! * [`prune`] deletes local text blobs only when every row using them is
//!   verified.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use chrono::{DateTime, NaiveDate, Utc};
use lanka_store::{BlobRef, BlobStore, Ns};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use super::gh::Gh;
use super::harvest::load_collection;
use super::mirror::{
    Ctx, DocRec, asset_url, human_bytes, manifest_lines, month_name, month_range, mtime_of,
    put_verified, sha_file, sha_hex, text_name, text_release_notes, text_tag, to_jsonl,
    write_tar_gz,
};
use super::readthrough::download_verified;

/// One file's text inside a month's tarball.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub doc_id: String,
    pub lang: String,
    pub text_sha256: String,
}

/// A month's tarball, built and hashed.
#[derive(Debug)]
pub struct Built {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub members: Vec<Member>,
}

pub fn text_ref(sha_hex: &str) -> Result<BlobRef> {
    let raw = hex::decode(sha_hex).context("text sha256 is not hex")?;
    let sha256: [u8; 32] = raw
        .try_into()
        .map_err(|_| anyhow!("text sha256 is not 32 bytes"))?;
    Ok(BlobRef {
        ns: Ns::Text,
        key: Ns::Text.cas_key(&sha256),
        sha256,
        bytes: 0,
    })
}

// ── building ───────────────────────────────────────────────────────────────

/// The members a month's tarball holds: one per archived file with text.
#[must_use]
pub fn members_of(docs: &[DocRec]) -> Vec<(Member, NaiveDate)> {
    let mut v: Vec<(Member, NaiveDate)> = docs
        .iter()
        .flat_map(|d| {
            d.files
                .iter()
                .filter(|f| f.status == "ok")
                .filter_map(move |f| {
                    Some((
                        Member {
                            name: text_name(&d.doc_id, &f.lang),
                            doc_id: d.doc_id.clone(),
                            lang: f.lang.clone(),
                            text_sha256: f.text_sha256.clone()?,
                        },
                        d.issued_on,
                    ))
                })
        })
        .collect();
    v.sort_by(|a, b| a.0.name.cmp(&b.0.name));
    v
}

/// Builds `text-<month>.tar.gz` in `work` from the text blobs of `docs`.
/// `None` when the month has no text.
pub async fn build_archive(
    pool: &PgPool,
    store: &dyn BlobStore,
    docs: &[DocRec],
    month: &str,
    work: &Path,
) -> Result<Option<Built>> {
    let members = members_of(docs);
    if members.is_empty() {
        return Ok(None);
    }
    let mut entries: Vec<(String, u64, Vec<u8>)> = Vec::with_capacity(members.len());
    for (m, issued) in &members {
        let text = text_bytes(pool, store, &m.text_sha256)
            .await
            .with_context(|| {
                format!(
                    "{} {}: reading text blob {}",
                    m.doc_id, m.lang, m.text_sha256
                )
            })?;
        entries.push((m.name.clone(), mtime_of(*issued), text.to_vec()));
    }
    std::fs::create_dir_all(work)?;
    let path = work.join(format!("text-{month}.tar.gz"));
    write_tar_gz(&path, &entries)?;
    let (sha256, bytes) = sha_file(&path)?;
    Ok(Some(Built {
        path,
        sha256,
        bytes,
        members: members.into_iter().map(|(m, _)| m).collect(),
    }))
}

/// The manifest of a month: bytes and sha256.
pub fn manifest_of(docs: &[DocRec]) -> Result<(Vec<u8>, String)> {
    let manifest = to_jsonl(&manifest_lines(docs))?;
    let sha = sha_hex(&manifest);
    Ok((manifest, sha))
}

// ── recording ──────────────────────────────────────────────────────────────

/// What GitHub holds for a verified asset.
#[derive(Debug, Clone)]
pub struct Held {
    pub name: String,
    pub asset_id: u64,
    pub sha256: String,
    pub bytes: u64,
}

/// Records a verified tarball and its manifest, and marks exactly the members
/// of the tarball as verified (every other file of the month is cleared).
pub async fn record(
    pool: &PgPool,
    repo: &str,
    month: &str,
    built: &Built,
    tar: &Held,
    manifest: &Held,
) -> Result<usize> {
    ensure!(
        tar.sha256.eq_ignore_ascii_case(&built.sha256) && tar.bytes == built.bytes,
        "{month}: refusing to record a tarball that is not the one built"
    );
    let tag = text_tag(month);
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO docs.text_archives
           (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
            manifest_asset, manifest_sha256, manifest_bytes, verified_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())
         ON CONFLICT (month) DO UPDATE SET
            repo = EXCLUDED.repo, tag = EXCLUDED.tag, asset = EXCLUDED.asset,
            asset_id = EXCLUDED.asset_id, url = EXCLUDED.url, sha256 = EXCLUDED.sha256,
            bytes = EXCLUDED.bytes, files = EXCLUDED.files,
            manifest_asset = EXCLUDED.manifest_asset, manifest_sha256 = EXCLUDED.manifest_sha256,
            manifest_bytes = EXCLUDED.manifest_bytes, verified_at = EXCLUDED.verified_at",
    )
    .bind(month)
    .bind(repo)
    .bind(&tag)
    .bind(&tar.name)
    .bind(i64::try_from(tar.asset_id).unwrap_or(i64::MAX))
    .bind(asset_url(repo, &tag, &tar.name))
    .bind(&built.sha256)
    .bind(i64::try_from(built.bytes)?)
    .bind(i32::try_from(built.members.len())?)
    .bind(&manifest.name)
    .bind(&manifest.sha256)
    .bind(i64::try_from(manifest.bytes)?)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL,
                text_mirror_verified_at = NULL
          WHERE text_mirror_month = $1",
    )
    .bind(month)
    .execute(&mut *tx)
    .await?;
    let docs: Vec<String> = built.members.iter().map(|m| m.doc_id.clone()).collect();
    let langs: Vec<String> = built.members.iter().map(|m| m.lang.clone()).collect();
    let shas: Vec<String> = built
        .members
        .iter()
        .map(|m| m.text_sha256.clone())
        .collect();
    let n = sqlx::query(
        "UPDATE docs.files f SET text_mirror_month = $1, text_mirror_sha256 = m.sha,
                text_mirror_verified_at = now()
           FROM unnest($2::text[], $3::text[], $4::text[]) AS m(doc_id, lang, sha)
          WHERE f.doc_id = m.doc_id AND f.lang = m.lang AND f.text_sha256 = m.sha",
    )
    .bind(month)
    .bind(&docs)
    .bind(&langs)
    .bind(&shas)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// Is any file of the month with text not (or no longer) verified on GitHub?
pub async fn needs_record(pool: &PgPool, collection: &str, month: &str) -> Result<bool> {
    let (from, to) = month_range(month)?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (
           SELECT 1 FROM docs.files f JOIN docs.documents d USING (doc_id)
            WHERE d.collection = $1 AND d.issued_on >= $2 AND d.issued_on < $3
              AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
              AND (f.text_mirror_verified_at IS NULL OR f.text_mirror_sha256 IS DISTINCT FROM f.text_sha256))",
    )
    .bind(collection)
    .bind(from)
    .bind(to)
    .fetch_one(pool)
    .await?)
}

// ── recognising what is already on GitHub ──────────────────────────────────

/// What `check_month` found for one month.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MonthCheck {
    pub month: String,
    pub files_with_text: usize,
    pub tarball_bytes: u64,
    pub tarball_sha256: String,
    /// The release exists and the tarball asset has exactly our digest.
    pub tarball_matches: bool,
    pub manifest_matches: bool,
    /// Rows marked verified by this run (0 in a dry run).
    pub recorded: usize,
    /// `recognised`, `uploaded`, `would_record`, `would_upload`, `mismatch`,
    /// `no_release`, `no_text` or `unreadable`.
    pub outcome: String,
    pub detail: Option<String>,
}

/// Recognises the text release of `month`: builds our tarball and manifest and
/// compares them with the assets GitHub holds. `record_rows` marks the files
/// verified when both match; `upload` publishes what does not match (replacing
/// a wrong asset). With neither, nothing is written anywhere.
pub(crate) async fn check_month(
    ctx: &Ctx<'_>,
    collection: &str,
    month: &str,
    work: &Path,
    record_rows: bool,
    upload: bool,
) -> Result<MonthCheck> {
    let col = load_collection(ctx.pool, collection).await?;
    let (from, to) = month_range(month)?;
    let docs = super::mirror::load_docs(ctx.pool, &col, from, to).await?;
    let mut out = MonthCheck {
        month: month.to_owned(),
        ..MonthCheck::default()
    };
    let built = match build_archive(ctx.pool, ctx.store, &docs, month, work).await {
        Ok(Some(b)) => b,
        Ok(None) => {
            "no_text".clone_into(&mut out.outcome);
            return Ok(out);
        }
        Err(e) => {
            "unreadable".clone_into(&mut out.outcome);
            out.detail = Some(format!("{e:#}"));
            return Ok(out);
        }
    };
    out.files_with_text = built.members.len();
    out.tarball_bytes = built.bytes;
    out.tarball_sha256.clone_from(&built.sha256);
    let (manifest, manifest_sha) = manifest_of(&docs)?;
    let tag = text_tag(month);
    let tname = format!("text-{month}.tar.gz");
    let mname = format!("manifest-{month}.jsonl");

    // looking must not create the release: only `upload` may
    let lookup = Ctx::new(
        ctx.pool,
        ctx.store,
        ctx.gh,
        ctx.repo,
        ctx.dry_run || !upload,
    );
    let rel = lookup
        .release(
            &tag,
            &format!("Text and manifest, {}", month_name(month)?),
            &text_release_notes(month),
        )
        .await?;
    let result: Result<()> = async {
        let Some(rel) = rel else {
            "no_release".clone_into(&mut out.outcome);
            return Ok(());
        };
        {
            let st = rel.lock().await;
            out.tarball_matches = st
                .assets
                .get(&tname)
                .is_some_and(|a| a.matches(&built.sha256, built.bytes));
            out.manifest_matches = st
                .assets
                .get(&mname)
                .is_some_and(|a| a.matches(&manifest_sha, manifest.len() as u64));
        }
        if out.tarball_matches && out.manifest_matches {
            "recognised".clone_into(&mut out.outcome);
        } else if !upload {
            "mismatch".clone_into(&mut out.outcome);
            return Ok(());
        } else if ctx.dry_run {
            "would_upload".clone_into(&mut out.outcome);
            return Ok(());
        } else {
            let mpath = work.join(&mname);
            std::fs::write(&mpath, &manifest)?;
            put_verified(
                ctx.gh,
                &rel,
                &mname,
                &mpath,
                &manifest_sha,
                manifest.len() as u64,
            )
            .await?;
            put_verified(
                ctx.gh,
                &rel,
                &tname,
                &built.path,
                &built.sha256,
                built.bytes,
            )
            .await?;
            "uploaded".clone_into(&mut out.outcome);
        }
        if record_rows && !ctx.dry_run {
            let st = rel.lock().await;
            let (Some(ta), Some(ma)) = (st.assets.get(&tname), st.assets.get(&mname)) else {
                bail!("{month}: assets vanished from the listing");
            };
            let tar = Held {
                name: tname.clone(),
                asset_id: ta.id,
                sha256: built.sha256.clone(),
                bytes: built.bytes,
            };
            let man = Held {
                name: mname.clone(),
                asset_id: ma.id,
                sha256: manifest_sha.clone(),
                bytes: manifest.len() as u64,
            };
            drop(st);
            out.recorded = record(ctx.pool, ctx.repo, month, &built, &tar, &man).await?;
        }
        Ok(())
    }
    .await;
    let _ = std::fs::remove_file(&built.path);
    let _ = std::fs::remove_file(work.join(&mname));
    result.map_err(|e| e.context(format!("{month}: checking the text release")))?;
    Ok(out)
}

/// Months with archived text, oldest first (`months` filters when non-empty).
pub async fn months_with_text(
    pool: &PgPool,
    collection: &str,
    months: &[String],
    only_unverified: bool,
) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT to_char(d.issued_on, 'YYYY-MM') AS m
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
            AND (NOT $3 OR f.text_mirror_verified_at IS NULL OR f.text_mirror_sha256 IS DISTINCT FROM f.text_sha256)
          ORDER BY m",
    )
    .bind(collection)
    .bind(months)
    .bind(only_unverified)
    .fetch_all(pool)
    .await?)
}

/// Options of [`check_months`].
#[derive(Debug, Clone, Default)]
pub struct CheckOptions {
    pub collection: String,
    /// Empty = every month with text.
    pub months: Vec<String>,
    pub work: PathBuf,
    /// Mark the files verified when the release matches.
    pub record_rows: bool,
    /// Publish what does not match.
    pub upload: bool,
    /// Read-only: nothing is created, uploaded or recorded.
    pub dry_run: bool,
}

/// `lanka docs text-verify`: [`check_month`] over several months with a real
/// GitHub (or a fake one in tests).
pub async fn check_months(
    pool: &PgPool,
    store: &dyn BlobStore,
    gh: &dyn Gh,
    repo: &str,
    o: &CheckOptions,
) -> Result<Vec<MonthCheck>> {
    for m in &o.months {
        month_range(m)?;
    }
    let list = if o.months.is_empty() {
        months_with_text(pool, &o.collection, &[], false).await?
    } else {
        o.months.clone()
    };
    let ctx = Ctx::new(pool, store, gh, repo, o.dry_run);
    let mut out = Vec::new();
    for m in &list {
        let c = check_month(&ctx, &o.collection, m, &o.work, o.record_rows, o.upload).await?;
        eprintln!(
            "text: {m}: {} ({} files, {})",
            c.outcome,
            c.files_with_text,
            human_bytes(c.tarball_bytes)
        );
        out.push(c);
    }
    Ok(out)
}

// ── the read-through ───────────────────────────────────────────────────────

/// The bytes of a text blob: from the store, or read back from the month's
/// tarball on GitHub (verified) when the blob was pruned.
pub async fn text_bytes(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<Bytes> {
    let r = text_ref(sha_hex)?;
    if store.exists(Ns::Text, &r.key).await? {
        return store.get(&r).await;
    }
    hydrate(pool, store, sha_hex).await?;
    store
        .get(&r)
        .await
        .with_context(|| format!("text {sha_hex} was not in the month's tarball"))
}

#[derive(sqlx::FromRow)]
struct ArchiveRow {
    month: String,
    url: String,
    sha256: String,
    bytes: i64,
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    doc_id: String,
    lang: String,
    text_sha256: String,
}

/// Downloads the verified tarball of the month that holds text `sha_hex`,
/// extracts every member that a verified row expects (each checked against its
/// text sha256), caches them in the store and marks the rows local. Fails when
/// no verified tarball holds the blob, or the requested member is wrong.
async fn hydrate(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<()> {
    let a: ArchiveRow = sqlx::query_as(
        "SELECT a.month, a.url, a.sha256, a.bytes
           FROM docs.files f JOIN docs.text_archives a ON a.month = f.text_mirror_month
          WHERE f.text_sha256 = $1 AND f.text_mirror_sha256 = $1
            AND f.text_mirror_verified_at IS NOT NULL
          ORDER BY a.month LIMIT 1",
    )
    .bind(sha_hex)
    .fetch_optional(pool)
    .await?
    .with_context(|| {
        format!("text {sha_hex} is neither in the store nor in a verified GitHub tarball")
    })?;
    tracing::info!(month = %a.month, url = %a.url, "text not in the store: reading the month's tarball from GitHub");
    let http = super::client(Duration::from_secs(600))?;
    let (tmp, _, _) = download_verified(store, &http, &a.url, &a.sha256, a.bytes).await?;
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT doc_id, lang, text_sha256 FROM docs.files
          WHERE text_mirror_month = $1 AND text_mirror_verified_at IS NOT NULL
            AND text_mirror_sha256 = text_sha256",
    )
    .bind(&a.month)
    .fetch_all(pool)
    .await?;
    let wanted: std::collections::HashMap<String, String> = rows
        .iter()
        .map(|r| (text_name(&r.doc_id, &r.lang), r.text_sha256.clone()))
        .collect();
    let tmp2 = tmp.clone();
    let members = tokio::task::spawn_blocking(move || read_members(&tmp2, &wanted)).await?;
    let _ = std::fs::remove_file(&tmp);
    let members = members?;
    let mut got_target = false;
    for (sha, data) in members {
        let (blob, _) = store.put_cas(Ns::Text, Bytes::from(data)).await?;
        if blob.hex() == sha_hex {
            got_target = true;
        }
        sqlx::query(
            "UPDATE docs.files SET text_local = true
              WHERE text_sha256 = $1 AND text_mirror_sha256 = $1 AND text_mirror_verified_at IS NOT NULL",
        )
        .bind(&sha)
        .execute(pool)
        .await?;
    }
    ensure!(
        got_target,
        "{}: the verified tarball has no member with text sha256 {sha_hex}",
        a.month
    );
    Ok(())
}

/// Reads the tarball: the members named in `wanted` whose content hashes to
/// the expected text sha256 (a member that does not is an error).
fn read_members(
    path: &Path,
    wanted: &std::collections::HashMap<String, String>,
) -> Result<Vec<(String, Vec<u8>)>> {
    let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    let mut out = Vec::new();
    for e in ar.entries()? {
        let mut e = e?;
        let name = e.path()?.to_string_lossy().into_owned();
        let Some(want) = wanted.get(&name) else {
            continue;
        };
        let mut data = Vec::with_capacity(usize::try_from(e.size()).unwrap_or(0));
        e.read_to_end(&mut data)?;
        let got = hex::encode(Sha256::digest(&data));
        ensure!(
            got == *want,
            "tarball member {name} has text sha256 {got}, the database says {want}"
        );
        out.push((got, data));
    }
    Ok(out)
}

// ── prune ──────────────────────────────────────────────────────────────────

/// What `prune` did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TextPruneReport {
    pub candidates: usize,
    pub candidate_bytes: u64,
    pub pruned: usize,
    pub already_absent: usize,
    pub bytes_freed: u64,
    pub freed: String,
    pub errors: Vec<String>,
}

pub(crate) struct TextCandidate {
    pub sha: String,
    pub verified_at: DateTime<Utc>,
}

pub(crate) async fn load_text_candidates(
    pool: &PgPool,
    collection: Option<&str>,
    months: &[String],
    sql_limit: Option<usize>,
) -> Result<Vec<TextCandidate>> {
    let rows: Vec<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT f.text_sha256, max(f.text_mirror_verified_at)
           FROM docs.files f JOIN docs.documents d USING (doc_id)
           JOIN docs.text_archives a ON a.month = f.text_mirror_month
          WHERE ($1::text IS NULL OR d.collection = $1)
            AND f.text_sha256 IS NOT NULL AND f.text_local
            AND f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
            -- every file that uses this text must be verified too
            AND NOT EXISTS (SELECT 1 FROM docs.files o
                             WHERE o.text_sha256 = f.text_sha256
                               AND NOT (o.text_mirror_verified_at IS NOT NULL
                                        AND o.text_mirror_sha256 = o.text_sha256))
          GROUP BY f.text_sha256
          ORDER BY min(d.issued_on), f.text_sha256
          LIMIT $3",
    )
    .bind(collection)
    .bind(months)
    .bind(sql_limit.map_or(i64::MAX, |l| i64::try_from(l).unwrap_or(i64::MAX)))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(sha, verified_at)| TextCandidate {
            sha,
            verified_at: verified_at.unwrap_or_else(Utc::now),
        })
        .collect())
}

/// Re-checks the text deletion guard for a single `text_sha256` immediately
/// before deleting the blob, protecting against a concurrent ingest adding an
/// unverified sibling row between load and delete.
pub(crate) async fn text_blob_safe_to_delete(pool: &PgPool, sha: &str) -> Result<bool> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM docs.files f
               JOIN docs.text_archives a ON a.month = f.text_mirror_month
              WHERE f.text_sha256 = $1
                AND f.text_local
                AND f.text_mirror_verified_at IS NOT NULL
                AND f.text_mirror_sha256 = f.text_sha256
         )
         AND NOT EXISTS (
             SELECT 1 FROM docs.files o
              WHERE o.text_sha256 = $1
                AND NOT (o.text_mirror_verified_at IS NOT NULL
                         AND o.text_mirror_sha256 = o.text_sha256)
         )",
    )
    .bind(sha)
    .fetch_one(pool)
    .await?;
    Ok(ok)
}

pub(crate) async fn clear_text_local(pool: &PgPool, sha: &str) -> Result<()> {
    sqlx::query(
        "UPDATE docs.files SET text_local = false
          WHERE text_sha256 = $1 AND text_mirror_verified_at IS NOT NULL
            AND text_mirror_sha256 = text_sha256",
    )
    .bind(sha)
    .execute(pool)
    .await?;
    Ok(())
}

pub(crate) async fn clear_text_local_batch(pool: &PgPool, shas: &[String]) -> Result<()> {
    for chunk in shas.chunks(super::prune::ABSENT_BATCH) {
        sqlx::query(
            "UPDATE docs.files SET text_local = false
              WHERE text_sha256 = ANY($1) AND text_mirror_verified_at IS NOT NULL
                AND text_mirror_sha256 = text_sha256",
        )
        .bind(chunk)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Deletes local text blobs whose every row is verified in a GitHub tarball
/// (`text_mirror_verified_at` set and `text_mirror_sha256` = the file's current
/// `text_sha256`, tarball recorded in `docs.text_archives`). `months` filters
/// by the issue month of the files; nothing else is touched.
pub async fn prune(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    months: &[String],
    limit: Option<usize>,
    dry_run: bool,
) -> Result<TextPruneReport> {
    prune_with(pool, store, collection, months, limit, dry_run, None, None).await
}

/// Like [`prune`], with optional cache age and byte-cap eviction rules.
#[allow(clippy::too_many_arguments)]
pub async fn prune_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    collection: &str,
    months: &[String],
    limit: Option<usize>,
    dry_run: bool,
    older_than: Option<Duration>,
    keep_bytes: Option<u64>,
) -> Result<TextPruneReport> {
    let bounded = older_than.is_some() || keep_bytes.is_some();
    let candidates = load_text_candidates(
        pool,
        Some(collection),
        months,
        if bounded { None } else { limit },
    )
    .await?;
    let mut rep = TextPruneReport {
        candidates: candidates.len(),
        ..TextPruneReport::default()
    };
    if !candidates.is_empty()
        && !super::prune::store_namespaces_ready_for_repair(store, &[Ns::Text])
    {
        rep.freed = human_bytes(0);
        return Ok(rep);
    }
    let mut absent: Vec<String> = Vec::new();
    let mut present: Vec<(String, String, u64, std::time::SystemTime)> = Vec::new();
    for c in candidates {
        let r = text_ref(&c.sha)?;
        if store.exists(Ns::Text, &r.key).await? {
            let (size, mtime) = super::prune::file_meta(store, Ns::Text, &r.key, 0, c.verified_at);
            rep.candidate_bytes += size;
            present.push((c.sha, r.key, size, mtime));
        } else {
            rep.already_absent += 1;
            absent.push(c.sha);
        }
    }
    if !dry_run && !absent.is_empty() {
        clear_text_local_batch(pool, &absent).await?;
    }
    if bounded {
        present.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)));
    }
    let now = std::time::SystemTime::now();
    let mut remaining_bytes: u64 = present.iter().map(|(_, _, sz, _)| *sz).sum();
    for (sha, key, size, mtime) in present {
        if !super::prune::should_evict(now, mtime, remaining_bytes, older_than, keep_bytes) {
            break;
        }
        if limit.is_some_and(|l| rep.pruned >= l) {
            break;
        }
        if !dry_run {
            if !text_blob_safe_to_delete(pool, &sha).await? {
                tracing::info!(
                    sha,
                    "skipping text delete: guard no longer holds before delete"
                );
                remaining_bytes = remaining_bytes.saturating_sub(size);
                continue;
            }
            if let Err(e) = store.delete(Ns::Text, &key).await {
                rep.errors.push(format!("{sha}: {e:#}"));
                continue;
            }
            clear_text_local(pool, &sha).await?;
        }
        remaining_bytes = remaining_bytes.saturating_sub(size);
        rep.pruned += 1;
        rep.bytes_freed += size;
    }
    rep.freed = human_bytes(rep.bytes_freed);
    Ok(rep)
}

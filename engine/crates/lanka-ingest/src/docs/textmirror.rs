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
//!
//! **Scopes (PDPA safeguard, migration 0031).** The text of the title-only
//! kinds ([`lanka_core::docs_search::TITLE_ONLY_KINDS`], and every gazette
//! whose kind is still unknown) is never public. Each month has up to two
//! tarballs: the public one in the gazette archive, holding only the text of
//! the other kinds, and a private one of the same name in `archive-private`
//! (`LANKA_ARCHIVE_PRIVATE_REPO`), holding only the title-only text. A file
//! counts as archived only when its text is verified in the tarball of the
//! scope its kind requires ([`required_text_scope`]); the cache sweep evicts
//! nothing else. Without a private archive the title-only text is kept in the
//! store and never evicted.

use std::collections::HashMap;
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
    Ctx, DocRec, TarGzWriter, asset_url, human_bytes, manifest_lines, month_name, month_range,
    mtime_of, put_verified, sha_file, sha_hex, text_name, text_release_notes, text_tag, to_jsonl,
};
use super::readthrough::download_verified;
use crate::srcarchive::private::{PrivateSource, download_blob_from_env, download_blob_verified};

/// Where a file's text is archived: the public gazette archive or the
/// private one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Public,
    Private,
}

impl Scope {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Private => "private",
        }
    }
}

/// The scope the text of a gazette of `kind` must be archived in: private for
/// the title-only kinds and for a gazette not yet classified (`None`), public
/// otherwise. The SQL twin is `docs.required_text_scope(kind)` (migration
/// 0031); a test keeps the two equal.
#[must_use]
pub fn required_text_scope(kind: Option<&str>) -> Scope {
    match kind {
        Some(k) if !lanka_core::docs_search::TITLE_ONLY_KINDS.contains(&k) => Scope::Public,
        _ => Scope::Private,
    }
}

/// The asset name of a month's tarball.
#[must_use]
pub fn tar_name(month: &str) -> String {
    format!("text-{month}.tar.gz")
}

/// The asset name of a month's manifest.
#[must_use]
pub fn manifest_name(month: &str) -> String {
    format!("manifest-{month}.jsonl")
}

/// The temporary name a staged public tarball is uploaded under until the
/// owner promotes it (`lanka docs text-split --promote`).
#[must_use]
pub fn next_tar_name(month: &str) -> String {
    format!("text-{month}.next.tar.gz")
}

/// The temporary name of a staged public manifest.
#[must_use]
pub fn next_manifest_name(month: &str) -> String {
    format!("manifest-{month}.next.jsonl")
}

/// The private archive the title-only text goes to: its repository and the
/// GitHub client for it.
#[derive(Clone, Copy)]
pub struct PrivateTarget<'a> {
    pub gh: &'a dyn Gh,
    pub repo: &'a str,
}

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

/// The members a month's tarball of `scope` holds: one per archived file with
/// text whose gazette's kind requires that scope. This is the only place a
/// tarball's members are chosen: a title-only file can never be a member of
/// a public tarball.
#[must_use]
pub fn members_of(docs: &[DocRec], scope: Scope) -> Vec<(Member, NaiveDate)> {
    let mut v: Vec<(Member, NaiveDate)> = docs
        .iter()
        .filter(|d| required_text_scope(d.kind.as_deref()) == scope)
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

/// The last check before a public tarball is uploaded: every member must be a
/// file of a gazette of `docs` whose kind requires the public scope. Checked
/// against the documents' kinds, not against the partition that chose the
/// members ([`members_of`]), so a bug there cannot publish title-only text.
pub(crate) fn ensure_public_members(
    month: &str,
    members: &[Member],
    docs: &[DocRec],
) -> Result<()> {
    let kinds: HashMap<&str, Option<&str>> = docs
        .iter()
        .map(|d| (d.doc_id.as_str(), d.kind.as_deref()))
        .collect();
    for m in members {
        let kind = kinds.get(m.doc_id.as_str()).with_context(|| {
            format!(
                "{month}: public member {} is not a gazette of the month; refusing",
                m.name
            )
        })?;
        ensure!(
            required_text_scope(*kind) == Scope::Public,
            "{month}: the title-only member {} reached the public tarball; refusing",
            m.name
        );
    }
    Ok(())
}

/// Builds `text-<month>.tar.gz` of `scope` in `work/<scope>/` from the text
/// blobs of `docs`. `None` when the month has no text of that scope.
pub async fn build_archive(
    pool: &PgPool,
    store: &dyn BlobStore,
    docs: &[DocRec],
    month: &str,
    work: &Path,
    scope: Scope,
) -> Result<Option<Built>> {
    build_from(
        pool,
        store,
        docs,
        month,
        work,
        scope,
        &HashMap::new(),
        false,
        None,
    )
    .await
}

/// [`build_archive`] taking the text of members whose sha256 is a key of
/// `have` from there instead of the store (the text split reads a month's
/// old tarball once). `allow_empty` builds a tarball without members when
/// the month has none of that scope (a month whose text is all title-only
/// still gets a public tarball, so the old full one is replaced). `private`
/// reads text evicted from the store back from a private tarball (the
/// archive's GitHub client; without it, the environment token).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn build_from(
    pool: &PgPool,
    store: &dyn BlobStore,
    docs: &[DocRec],
    month: &str,
    work: &Path,
    scope: Scope,
    have: &HashMap<String, Vec<u8>>,
    allow_empty: bool,
    private: Option<&PrivateSource<'_>>,
) -> Result<Option<Built>> {
    let members = members_of(docs, scope);
    if members.is_empty() && !allow_empty {
        return Ok(None);
    }
    let dir = work.join(scope.as_str());
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(tar_name(month));
    // Each text goes into the tarball as it is read: one member in memory,
    // not the month (the bytes are those of `write_tar_gz` over the same list).
    let mut tar = TarGzWriter::create(&path)?;
    let written: Result<()> = async {
        for (m, issued) in &members {
            if let Some(t) = have.get(&m.text_sha256) {
                tar.append(&m.name, mtime_of(*issued), t)?;
            } else {
                let text = text_bytes_with(pool, store, &m.text_sha256, private)
                    .await
                    .with_context(|| {
                        format!(
                            "{} {}: reading text blob {}",
                            m.doc_id, m.lang, m.text_sha256
                        )
                    })?;
                tar.append(&m.name, mtime_of(*issued), &text)?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(e) = written {
        drop(tar);
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    tar.finish()?;
    let (sha256, bytes) = sha_file(&path)?;
    Ok(Some(Built {
        path,
        sha256,
        bytes,
        members: members.into_iter().map(|(m, _)| m).collect(),
    }))
}

/// The manifest of a month in `scope`: bytes and sha256. The public one lists
/// every file but no text checksum of a title-only kind; the private one
/// lists only the files of the title-only kinds.
pub fn manifest_of(docs: &[DocRec], scope: Scope) -> Result<(Vec<u8>, String)> {
    let lines = match scope {
        Scope::Public => manifest_lines(docs),
        Scope::Private => super::mirror::private_manifest_lines(docs),
    };
    let manifest = to_jsonl(&lines)?;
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

/// Records a verified tarball of `scope` and its manifest, and marks exactly
/// the members of the tarball as verified in that scope (every other file of
/// the month verified in that scope is cleared).
pub async fn record(
    pool: &PgPool,
    repo: &str,
    month: &str,
    scope: Scope,
    built: &Built,
    tar: &Held,
    manifest: &Held,
) -> Result<usize> {
    let mut tx = pool.begin().await?;
    let n = record_tx(&mut tx, repo, month, scope, built, tar, manifest).await?;
    tx.commit().await?;
    Ok(n)
}

/// [`record`] inside the caller's transaction.
pub(crate) async fn record_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    repo: &str,
    month: &str,
    scope: Scope,
    built: &Built,
    tar: &Held,
    manifest: &Held,
) -> Result<usize> {
    ensure!(
        tar.sha256.eq_ignore_ascii_case(&built.sha256) && tar.bytes == built.bytes,
        "{month}: refusing to record a tarball that is not the one built"
    );
    let tag = text_tag(month);
    sqlx::query(
        "INSERT INTO docs.text_archives
           (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
            manifest_asset, manifest_sha256, manifest_bytes, verified_at, scope)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), $13)
         ON CONFLICT (month, scope) DO UPDATE SET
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
    .bind(scope.as_str())
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL,
                text_mirror_verified_at = NULL, text_mirror_scope = NULL
          WHERE text_mirror_month = $1 AND text_mirror_scope = $2",
    )
    .bind(month)
    .bind(scope.as_str())
    .execute(&mut **tx)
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
                text_mirror_verified_at = now(), text_mirror_scope = $5
           FROM unnest($2::text[], $3::text[], $4::text[]) AS m(doc_id, lang, sha)
          WHERE f.doc_id = m.doc_id AND f.lang = m.lang AND f.text_sha256 = m.sha",
    )
    .bind(month)
    .bind(&docs)
    .bind(&langs)
    .bind(&shas)
    .bind(scope.as_str())
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// Clears the verification of every file recorded in the month's tarball of
/// `scope` (before that tarball is replaced).
pub(crate) async fn clear_scope_marks(pool: &PgPool, month: &str, scope: Scope) -> Result<u64> {
    Ok(sqlx::query(
        "UPDATE docs.files SET text_mirror_month = NULL, text_mirror_sha256 = NULL,
                text_mirror_verified_at = NULL, text_mirror_scope = NULL
          WHERE text_mirror_month = $1 AND text_mirror_scope = $2",
    )
    .bind(month)
    .bind(scope.as_str())
    .execute(pool)
    .await?
    .rows_affected())
}

/// Puts in the store the text of every file recorded in the month's tarball
/// of `scope` that is not there yet, read back (verified) from that tarball
/// while it still exists. Called before the tarball is replaced: replacing it
/// clears these rows' marks (see [`clear_scope_marks`]), and a row that
/// leaves the tarball (its kind moved to the other scope, its text changed)
/// whose text the cache sweep had evicted would otherwise have no copy left
/// anywhere. Unmarked but local, the sweep never evicts it. `private` reads a
/// private tarball (the archive's GitHub client). Fails, before anything is
/// deleted, when one cannot be read. `have` (members of the recorded tarball
/// by text sha256, already verified by the caller) is used before GitHub.
/// `staying` (the members of a new tarball of `scope`, already verified on
/// GitHub, that the caller is about to record) skips every row it holds with
/// the same text: [`record_tx`] marks those again. Returns how many texts
/// were read back.
pub(crate) async fn keep_scope_texts(
    pool: &PgPool,
    store: &dyn BlobStore,
    month: &str,
    scope: Scope,
    private: Option<&PrivateSource<'_>>,
    have: Option<&HashMap<String, Vec<u8>>>,
    staying: Option<&[Member]>,
) -> Result<usize> {
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT doc_id, lang, text_sha256 FROM docs.files
          WHERE text_mirror_month = $1 AND text_mirror_scope = $2 AND text_sha256 IS NOT NULL
          ORDER BY doc_id, lang",
    )
    .bind(month)
    .bind(scope.as_str())
    .fetch_all(pool)
    .await?;
    let stays = |r: &MemberRow| {
        staying.is_some_and(|ms| {
            ms.iter().any(|m| {
                m.doc_id == r.doc_id
                    && m.lang == r.lang
                    && m.text_sha256.eq_ignore_ascii_case(&r.text_sha256)
            })
        })
    };
    let mut read = 0;
    for r in rows.iter().filter(|r| !stays(r)) {
        if store
            .exists(Ns::Text, &text_ref(&r.text_sha256)?.key)
            .await?
        {
            continue;
        }
        if let Some(t) = have.and_then(|h| h.get(&r.text_sha256)) {
            let (blob, _) = store.put_cas(Ns::Text, Bytes::from(t.clone())).await?;
            ensure!(
                blob.hex().eq_ignore_ascii_case(&r.text_sha256),
                "{month}: {} {}: the tarball member is not its text",
                r.doc_id,
                r.lang
            );
            // local again, like a read-through: once its rows are verified
            // again the cache sweep may evict it (it considers only rows
            // marked local, so an unmarked blob would stay on disk for good)
            sqlx::query("UPDATE docs.files SET text_local = true WHERE text_sha256 = $1")
                .bind(&r.text_sha256)
                .execute(pool)
                .await?;
            read += 1;
            continue;
        }
        text_bytes_with(pool, store, &r.text_sha256, private)
            .await
            .with_context(|| {
                format!(
                    "{month}: {} {}: its text is recorded in the {} tarball about to be replaced \
                     and cannot be read back into the store; refusing to replace it",
                    r.doc_id,
                    r.lang,
                    scope.as_str()
                )
            })?;
        read += 1;
    }
    Ok(read)
}

/// The asset name the month's archive row of `scope` records, if any.
pub(crate) async fn recorded_asset(
    pool: &PgPool,
    month: &str,
    scope: Scope,
) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT asset FROM docs.text_archives WHERE month = $1 AND scope = $2")
            .bind(month)
            .bind(scope.as_str())
            .fetch_optional(pool)
            .await?,
    )
}

/// Is the month's public tarball staged by `lanka docs text-split --stage`
/// and not promoted yet (its archive row records the `.next` name)? Such a
/// month is left to `--stage` and `--promote`: the daily job and
/// `text-verify` publish none of its text (a new text stays in the store,
/// unverified, so the sweep never evicts it).
pub async fn month_staged(pool: &PgPool, month: &str) -> Result<bool> {
    Ok(recorded_asset(pool, month, Scope::Public).await?.as_deref()
        == Some(next_tar_name(month).as_str()))
}

/// SQL: the month `$m` (a text expression) has a public tarball that holds
/// more text files than are still verified in it. A member whose mark moved
/// (its title-only text verified in the private archive by a run that failed
/// before it replaced the public tarball) or was cleared (a replace that
/// failed after the guard) leaves the old tarball recorded with members it no
/// longer accounts for: it may still hold title-only text, and nothing else
/// would revisit the month. Such a month is rebuilt like any other.
#[must_use]
pub(crate) fn stale_public_sql(m: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM docs.text_archives sa
                  WHERE sa.month = {m} AND sa.scope = 'public'
                    AND sa.files > (SELECT count(*) FROM docs.files sf
                                     WHERE sf.text_mirror_month = sa.month
                                       AND sf.text_mirror_scope = 'public'
                                       AND sf.text_mirror_verified_at IS NOT NULL
                                       AND sf.text_mirror_sha256 = sf.text_sha256))"
    )
}

/// Months (of `months`, or all when empty) whose public tarball is stale
/// ([`stale_public_sql`]).
pub async fn stale_public_months(pool: &PgPool, months: &[String]) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT a.month FROM docs.text_archives a
          WHERE a.scope = 'public' AND {}
            AND (cardinality($1::text[]) = 0 OR a.month = ANY($1))
          ORDER BY a.month",
        stale_public_sql("a.month")
    )))
    .bind(months)
    .fetch_all(pool)
    .await?)
}

/// Is any file of the month with text not (or no longer) verified on GitHub,
/// or verified in a tarball of another scope than its kind requires?
/// A month whose public tarball is stale ([`stale_public_sql`]) needs it too.
pub async fn needs_record(pool: &PgPool, collection: &str, month: &str) -> Result<bool> {
    let (from, to) = month_range(month)?;
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT EXISTS (
           SELECT 1 FROM docs.files f JOIN docs.documents d USING (doc_id)
            WHERE d.collection = $1 AND d.issued_on >= $2 AND d.issued_on < $3
              AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
              AND (f.text_mirror_verified_at IS NULL OR f.text_mirror_sha256 IS DISTINCT FROM f.text_sha256
                   OR f.text_mirror_scope IS DISTINCT FROM docs.required_text_scope(d.kind)))
           OR {}",
        stale_public_sql("$4")
    )))
    .bind(collection)
    .bind(from)
    .bind(to)
    .bind(month)
    .fetch_one(pool)
    .await?)
}

/// Months already split (the private archive holds a tarball of the month)
/// in which a text is not where its kind now requires it: a title-only text
/// not verified in the private archive, or a verified text recorded in the
/// other scope. This is what a gazette reclassified after its month was
/// archived leaves behind; the daily archive job revisits these months, and
/// every month whose public tarball is stale ([`stale_public_sql`]). A
/// month whose public tarball is staged but not promoted (`.next`) is left
/// to `lanka docs text-split --stage`, so the job never takes the owner's
/// promote step. `months` filters when non-empty.
pub async fn months_to_resplit(
    pool: &PgPool,
    collection: &str,
    months: &[String],
) -> Result<Vec<String>> {
    let mut out: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT m FROM (
           SELECT to_char(d.issued_on, 'YYYY-MM') AS m, docs.required_text_scope(d.kind) AS need,
                  f.text_mirror_scope AS scope,
                  coalesce(f.text_mirror_verified_at IS NOT NULL
                           AND f.text_mirror_sha256 = f.text_sha256, false) AS verified
             FROM docs.files f JOIN docs.documents d USING (doc_id)
            WHERE d.collection = $1 AND f.status = 'ok' AND f.text_sha256 IS NOT NULL) x
          WHERE ((need = 'private' AND NOT (verified AND scope = 'private'))
                 OR (verified AND scope IS DISTINCT FROM need))
            AND EXISTS (SELECT 1 FROM docs.text_archives a WHERE a.month = x.m AND a.scope = 'private')
            AND NOT EXISTS (SELECT 1 FROM docs.text_archives a
                             WHERE a.month = x.m AND a.scope = 'public' AND a.asset LIKE '%.next.tar.gz')
            AND (cardinality($2::text[]) = 0 OR x.m = ANY($2))
          ORDER BY m",
    )
    .bind(collection)
    .bind(months)
    .fetch_all(pool)
    .await?;
    // a stale public tarball (split or not), unless staged
    for m in stale_public_months(pool, months).await? {
        if !out.contains(&m) && !month_staged(pool, &m).await? {
            out.push(m);
        }
    }
    out.sort();
    Ok(out)
}

/// Makes sure the text of every title-only file of `docs` survives the
/// replacement of the month's public tarball: a text that is not verified in
/// the private archive is read into the store (through the read-through, from
/// the tarball that still holds it), where the cache sweep never evicts it
/// because it is not archived in its scope. Returns how many such texts are
/// held. Fails, before anything public is replaced, when one cannot be read.
pub(crate) async fn keep_title_only(
    pool: &PgPool,
    store: &dyn BlobStore,
    docs: &[DocRec],
) -> Result<usize> {
    let members = members_of(docs, Scope::Private);
    if members.is_empty() {
        return Ok(0);
    }
    let names: Vec<String> = members.iter().map(|(m, _)| m.doc_id.clone()).collect();
    let langs: Vec<String> = members.iter().map(|(m, _)| m.lang.clone()).collect();
    let verified: Vec<(String, String)> = sqlx::query_as(
        "SELECT f.doc_id, f.lang FROM docs.files f
           JOIN docs.text_archives a ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
           JOIN unnest($1::text[], $2::text[]) AS m(doc_id, lang) ON m.doc_id = f.doc_id AND m.lang = f.lang
          WHERE f.text_mirror_scope = 'private' AND f.text_mirror_verified_at IS NOT NULL
            AND f.text_mirror_sha256 = f.text_sha256",
    )
    .bind(&names)
    .bind(&langs)
    .fetch_all(pool)
    .await?;
    let verified: std::collections::HashSet<(String, String)> = verified.into_iter().collect();
    let mut held = 0;
    for (m, _) in &members {
        if verified.contains(&(m.doc_id.clone(), m.lang.clone())) {
            continue;
        }
        text_bytes(pool, store, &m.text_sha256)
            .await
            .with_context(|| {
                format!(
                    "{} {}: the title-only text is neither in the private archive nor readable; \
                     refusing to replace the public tarball that may hold it",
                    m.doc_id, m.lang
                )
            })?;
        held += 1;
    }
    Ok(held)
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
    /// With `upload`: title-only texts verified in the private archive by
    /// this run, and those held in the store instead (no private archive).
    pub title_only_private: usize,
    pub title_only_held: usize,
    /// `recognised`, `uploaded`, `would_record`, `would_upload`, `mismatch`,
    /// `no_release`, `no_text`, `unreadable` or `staged` (staged by the text
    /// split and not promoted: left to it).
    pub outcome: String,
    pub detail: Option<String>,
}

/// Recognises the public text release of `month`: builds our public tarball
/// and manifest (no title-only text) and compares them with the assets GitHub
/// holds. `record_rows` marks the files verified when both match; `upload`
/// publishes what does not match (replacing a wrong asset, but only once every
/// title-only text of the month is kept: verified in the private archive or
/// held in the store). With neither, nothing is written anywhere.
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
    if (record_rows || upload) && month_staged(ctx.pool, month).await? {
        // left to `lanka docs text-split --stage` and `--promote`
        "staged".clone_into(&mut out.outcome);
        return Ok(out);
    }
    let any_text = !members_of(&docs, Scope::Private).is_empty();
    let src = ctx.private.map(|p| PrivateSource::Gh(p.gh));
    let built = match build_from(
        ctx.pool,
        ctx.store,
        &docs,
        month,
        work,
        Scope::Public,
        &HashMap::new(),
        any_text,
        src.as_ref(),
    )
    .await
    {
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
    if let Err(e) = ensure_public_members(month, &built.members, &docs) {
        let _ = std::fs::remove_file(&built.path);
        return Err(e);
    }
    out.files_with_text = built.members.len();
    out.tarball_bytes = built.bytes;
    out.tarball_sha256.clone_from(&built.sha256);
    let (manifest, manifest_sha) = manifest_of(&docs, Scope::Public)?;
    let tag = text_tag(month);
    let tname = tar_name(month);
    let mname = manifest_name(month);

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
            // replacing the public tarball drops the title-only text it may
            // still hold: with a private archive, upload and verify the
            // private copy first (refusing when a title-only text of the month
            // is not verified there); without one, hold that text in the store
            let kept = super::mirror::secure_title_only(ctx, month, &docs, work).await?;
            out.title_only_private = kept.private;
            out.title_only_held = kept.held;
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
            super::mirror::put_verified_text_tar(
                ctx.pool,
                ctx.store,
                ctx.gh,
                &rel,
                month,
                Scope::Public,
                &tname,
                None,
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
            out.recorded =
                record(ctx.pool, ctx.repo, month, Scope::Public, &built, &tar, &man).await?;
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
/// GitHub (or a fake one in tests), without a private archive.
pub async fn check_months(
    pool: &PgPool,
    store: &dyn BlobStore,
    gh: &dyn Gh,
    repo: &str,
    o: &CheckOptions,
) -> Result<Vec<MonthCheck>> {
    check_months_with_private(pool, store, gh, repo, None, o).await
}

/// [`check_months`] with the private archive (`LANKA_ARCHIVE_PRIVATE_REPO`):
/// `--upload` puts a month's title-only text there before it replaces the
/// public tarball. Only the default collection writes private tarballs (see
/// [`super::mirror::run_with_private`]).
pub async fn check_months_with_private(
    pool: &PgPool,
    store: &dyn BlobStore,
    gh: &dyn Gh,
    repo: &str,
    private: Option<PrivateTarget<'_>>,
    o: &CheckOptions,
) -> Result<Vec<MonthCheck>> {
    for m in &o.months {
        month_range(m)?;
    }
    if let Some(p) = private {
        ensure!(
            p.repo != repo,
            "refusing private archive {}: it is the public archive repository",
            p.repo
        );
    }
    let list = if o.months.is_empty() {
        months_with_text(pool, &o.collection, &[], false).await?
    } else {
        o.months.clone()
    };
    let default_collection = o.collection == lanka_core::health::DEFAULT_ARCHIVE_COLLECTION;
    let mut ctx = Ctx::new(pool, store, gh, repo, o.dry_run)
        .with_private(private.filter(|_| default_collection));
    if private.is_some() && !default_collection {
        ctx.private_off = Some(super::mirror::PRIVATE_DEFAULT_COLLECTION_ONLY.to_owned());
    }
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
/// tarball on GitHub (verified) when the blob was pruned. A text verified only
/// in the private archive is downloaded through the GitHub API with the
/// archive token (`LANKA_ARCHIVE_GITHUB_TOKEN`).
pub async fn text_bytes(pool: &PgPool, store: &dyn BlobStore, sha_hex: &str) -> Result<Bytes> {
    text_bytes_with(pool, store, sha_hex, None).await
}

/// [`text_bytes`] with an explicit source for private tarballs (tests pass a
/// GitHub double).
pub async fn text_bytes_with(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    private: Option<&PrivateSource<'_>>,
) -> Result<Bytes> {
    let r = text_ref(sha_hex)?;
    if store.exists(Ns::Text, &r.key).await? {
        return store.get(&r).await;
    }
    hydrate(pool, store, sha_hex, private).await?;
    store
        .get(&r)
        .await
        .with_context(|| format!("text {sha_hex} was not in the month's tarball"))
}

#[derive(sqlx::FromRow)]
struct ArchiveRow {
    month: String,
    scope: String,
    repo: String,
    tag: String,
    asset: String,
    asset_id: Option<i64>,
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
async fn hydrate(
    pool: &PgPool,
    store: &dyn BlobStore,
    sha_hex: &str,
    private: Option<&PrivateSource<'_>>,
) -> Result<()> {
    // the archive row of the tarball that holds the text in the file's own
    // scope; a public one first (no token needed) when both hold it
    let a: ArchiveRow = sqlx::query_as(
        "SELECT a.month, a.scope, a.repo, a.tag, a.asset, a.asset_id, a.url, a.sha256, a.bytes
           FROM docs.files f
           JOIN docs.text_archives a ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
          WHERE f.text_sha256 = $1 AND f.text_mirror_sha256 = $1
            AND f.text_mirror_verified_at IS NOT NULL
          ORDER BY (a.scope = 'private'), a.month LIMIT 1",
    )
    .bind(sha_hex)
    .fetch_optional(pool)
    .await?
    .with_context(|| {
        format!("text {sha_hex} is neither in the store nor in a verified GitHub tarball")
    })?;
    let tmp = if a.scope == Scope::Private.as_str() {
        tracing::info!(month = %a.month, repo = %a.repo, "text not in the store: reading the month's private tarball");
        let asset_id = a.asset_id.and_then(|id| u64::try_from(id).ok());
        let (tmp, _, _) = match private {
            Some(src) => {
                let id = match (asset_id, src) {
                    (Some(id), _) => id,
                    (None, PrivateSource::Gh(gh)) => {
                        crate::srcarchive::private::resolve_asset_id(*gh, &a.tag, &a.asset).await?
                    }
                    (None, PrivateSource::Api { .. }) => {
                        bail!("{}: private text archive has no asset id", a.month)
                    }
                };
                download_blob_verified(store, src, id, &a.sha256, a.bytes).await?
            }
            None => {
                download_blob_from_env(
                    store,
                    &a.repo,
                    Some(&a.tag),
                    Some(&a.asset),
                    asset_id,
                    &a.sha256,
                    a.bytes,
                )
                .await?
            }
        };
        tmp
    } else {
        tracing::info!(month = %a.month, url = %a.url, "text not in the store: reading the month's tarball from GitHub");
        let http = super::client(Duration::from_secs(600))?;
        let (tmp, _, _) = download_verified(store, &http, &a.url, &a.sha256, a.bytes).await?;
        tmp
    };
    let rows: Vec<MemberRow> = sqlx::query_as(
        "SELECT doc_id, lang, text_sha256 FROM docs.files
          WHERE text_mirror_month = $1 AND text_mirror_scope = $2
            AND text_mirror_verified_at IS NOT NULL AND text_mirror_sha256 = text_sha256",
    )
    .bind(&a.month)
    .bind(&a.scope)
    .fetch_all(pool)
    .await?;
    let wanted: std::collections::HashMap<String, String> = rows
        .iter()
        .map(|r| (text_name(&r.doc_id, &r.lang), r.text_sha256.clone()))
        .collect();
    // The members stream from the reader to the store through a small
    // channel: a few texts in memory at a time, not the month.
    let tmp2 = tmp.clone();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<(String, Vec<u8>)>(4);
    let reader = tokio::task::spawn_blocking(move || {
        read_members(&tmp2, &wanted, &mut |sha, data| {
            tx.blocking_send((sha, data))
                .map_err(|_| anyhow!("the text store stopped reading"))
        })
    });
    let mut got_target = false;
    let stored: Result<()> = async {
        while let Some((sha, data)) = rx.recv().await {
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
        Ok(())
    }
    .await;
    drop(rx);
    let read = reader.await;
    let _ = std::fs::remove_file(&tmp);
    stored?;
    read??;
    ensure!(
        got_target,
        "{}: the verified tarball has no member with text sha256 {sha_hex}",
        a.month
    );
    Ok(())
}

/// Every member of a tarball, keyed by the sha256 of its content.
pub(crate) fn read_all_members(path: &Path) -> Result<HashMap<String, Vec<u8>>> {
    let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
    let mut out = HashMap::new();
    for e in ar.entries()? {
        let mut e = e?;
        let mut data = Vec::with_capacity(usize::try_from(e.size()).unwrap_or(0));
        e.read_to_end(&mut data)?;
        out.insert(hex::encode(Sha256::digest(&data)), data);
    }
    Ok(out)
}

/// Reads the tarball: hands `each` the members named in `wanted` whose
/// content hashes to the expected text sha256, one at a time and in archive
/// order (a member that does not hash as expected is an error).
fn read_members(
    path: &Path,
    wanted: &std::collections::HashMap<String, String>,
    each: &mut dyn FnMut(String, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(f)));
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
        each(got, data)?;
    }
    Ok(())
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

#[doc(hidden)]
pub struct TextCandidate {
    pub sha: String,
    pub verified_at: DateTime<Utc>,
}

#[doc(hidden)]
pub async fn load_text_candidates(
    pool: &PgPool,
    collection: Option<&str>,
    months: &[String],
    sql_limit: Option<usize>,
) -> Result<Vec<TextCandidate>> {
    let rows: Vec<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT f.text_sha256, max(f.text_mirror_verified_at)
           FROM docs.files f JOIN docs.documents d USING (doc_id)
           JOIN docs.text_archives a
             ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
          WHERE ($1::text IS NULL OR d.collection = $1)
            AND f.text_sha256 IS NOT NULL AND f.text_local
            AND f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
            AND f.text_mirror_scope = docs.required_text_scope(d.kind)
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
            -- every file that uses this text must be verified too, in the
            -- scope its own kind requires (title-only text: the private archive)
            AND NOT EXISTS (SELECT 1 FROM docs.files o JOIN docs.documents od ON od.doc_id = o.doc_id
                             WHERE o.text_sha256 = f.text_sha256
                               AND NOT (o.text_mirror_verified_at IS NOT NULL
                                        AND o.text_mirror_sha256 = o.text_sha256
                                        AND o.text_mirror_scope = docs.required_text_scope(od.kind)))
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
#[doc(hidden)]
pub async fn text_blob_safe_to_delete(pool: &PgPool, sha: &str) -> Result<bool> {
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM docs.files f
               JOIN docs.documents d ON d.doc_id = f.doc_id
               JOIN docs.text_archives a
                 ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
              WHERE f.text_sha256 = $1
                AND f.text_local
                AND f.text_mirror_verified_at IS NOT NULL
                AND f.text_mirror_sha256 = f.text_sha256
                AND f.text_mirror_scope = docs.required_text_scope(d.kind)
         )
         AND NOT EXISTS (
             SELECT 1 FROM docs.files o JOIN docs.documents od ON od.doc_id = o.doc_id
              WHERE o.text_sha256 = $1
                AND NOT (o.text_mirror_verified_at IS NOT NULL
                         AND o.text_mirror_sha256 = o.text_sha256
                         AND o.text_mirror_scope = docs.required_text_scope(od.kind))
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
/// of the scope its kind requires (`text_mirror_verified_at` set,
/// `text_mirror_sha256` = the file's current `text_sha256`, tarball recorded in
/// `docs.text_archives`, and title-only text only in the private archive). `months` filters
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

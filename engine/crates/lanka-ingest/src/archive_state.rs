//! Moving the "verified on GitHub" state from one database to another
//! (ADR 0028 and 0029, 07 §9.11): `lanka archive export-state | import-state`.
//!
//! The long archive work (gazette PDF mirror, text verification, source file
//! mirror, extract proofs) writes its verification into the owner's database.
//! Production is restored from a dump taken earlier and has grown rows of its
//! own since, so it must never be overwritten wholesale. This module exports
//! the verification as JSON lines and applies it to another database as an
//! **update only**:
//!
//! * a row is matched by its natural key (`doc_id` + `lang`, artifact id,
//!   extract id) **and** the hash must be the same in both databases (the
//!   PDF's `sha256`, the text's `text_sha256`, the artifact's and the
//!   extract's `sha256`); a row whose hash differs is reported as a mismatch
//!   and left alone, because the verification is about those bytes. The same
//!   holds for the private-archive copy of a non-rebuildable extract
//!   (`ops.extracts.mirror_*`, migration 0028), which is exported as its own
//!   record so that an extract can carry a proof, a mirror, or both;
//! * a verification is never downgraded: a row that is already verified at the
//!   same time or later (for the same bytes) is left as it is;
//! * rows the export does not contain are never touched, rows the database
//!   does not have are never created (but `docs.text_archives` rows that are
//!   missing are inserted, an existing one with another hash is a mismatch);
//! * the `local` flags are **not** copied: for every matched row they are
//!   recomputed from what the target's own store holds, so they are true on
//!   the server whatever the Mac had.
//!
//! The whole import is one transaction, so `--dry-run` runs exactly the same
//! statements and rolls back: its counts are the real run's counts.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use lanka_store::{BlobStore, Ns};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};

use crate::docs::files::blob_ref;
use crate::docs::textmirror::text_ref;

/// Bumped when a record changes shape or a kind of record is added; `import`
/// reads every format from [`OLDEST_FORMAT`] to this one and refuses others.
///
/// 2: the `extract_mirror` record (`ops.extracts.mirror_*`, migration 0028).
pub const FORMAT: u32 = 2;
/// The oldest format `import` still reads: a format-1 file has no
/// `extract_mirror` records, and imports as it always did.
pub const OLDEST_FORMAT: u32 = 1;
const CHUNK: usize = 1000;

// ── records ────────────────────────────────────────────────────────────────

/// One line of the export.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Rec {
    Header {
        format: u32,
        exported_at: DateTime<Utc>,
    },
    TextArchive(TextArchive),
    GazettePdf(GazettePdf),
    GazetteText(GazetteText),
    Artifact(Artifact),
    Extract(Extract),
    ExtractMirror(ExtractMirror),
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct TextArchive {
    pub month: String,
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub asset_id: Option<i64>,
    pub url: String,
    pub sha256: String,
    pub bytes: i64,
    pub files: i32,
    pub manifest_asset: String,
    pub manifest_sha256: String,
    pub manifest_bytes: i64,
    pub verified_at: DateTime<Utc>,
    /// `public` (archive-gazettes) or `private` (archive-private, the text of
    /// the title-only kinds; migration 0031). Files written before 0031 have
    /// no scope: they are public.
    #[serde(default = "public_scope")]
    pub scope: String,
}

fn public_scope() -> String {
    "public".to_owned()
}

/// A gazette PDF verified on GitHub (`docs.files.mirror_*`).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct GazettePdf {
    pub doc_id: String,
    pub lang: String,
    pub sha256: String,
    pub mirror_repo: String,
    pub mirror_tag: String,
    pub mirror_asset: String,
    pub mirror_asset_id: Option<i64>,
    pub mirror_url: String,
    pub mirror_sha256: String,
    pub mirror_verified_at: DateTime<Utc>,
}

/// A gazette text verified in a month's tarball (`docs.files.text_mirror_*`).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct GazetteText {
    pub doc_id: String,
    pub lang: String,
    pub text_sha256: String,
    pub text_mirror_month: String,
    pub text_mirror_sha256: String,
    pub text_mirror_verified_at: DateTime<Utc>,
    /// The sha256 of the month's tarball the text is a member of: the import
    /// only links a file to the archive row it has the same bytes of.
    pub archive_sha256: String,
    /// The scope of that tarball (see [`TextArchive::scope`]).
    #[serde(default = "public_scope")]
    pub text_mirror_scope: String,
}

/// A source file verified on GitHub (`ops.artifacts.mirror_*`).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Artifact {
    pub id: i64,
    pub sha256: String,
    pub mirror_repo: String,
    pub mirror_tag: String,
    pub mirror_asset: String,
    pub mirror_asset_id: Option<i64>,
    pub mirror_url: String,
    pub mirror_sha256: String,
    pub mirror_verified_at: DateTime<Utc>,
}

/// An extract proven rebuildable (`ops.extracts.rebuild_*`).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Extract {
    pub id: i64,
    pub sha256: String,
    pub extractor_ver: String,
    pub rebuild_verified_at: DateTime<Utc>,
    pub rebuild_extractor_ver: String,
}

/// A non-rebuildable extract verified in the private archive
/// (`ops.extracts.mirror_*`, migration 0028). There is no `mirror_sha256`
/// column: the copy is verified against the extract's own `sha256`, and an
/// extract row never changes its bytes.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ExtractMirror {
    pub id: i64,
    pub sha256: String,
    pub mirror_repo: String,
    pub mirror_tag: String,
    pub mirror_asset: String,
    pub mirror_asset_id: Option<i64>,
    pub mirror_url: String,
    pub mirror_verified_at: DateTime<Utc>,
}

// ── export ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExportReport {
    pub text_archives: usize,
    pub gazette_pdfs: usize,
    pub gazette_texts: usize,
    pub artifacts: usize,
    pub extracts: usize,
    pub extract_mirrors: usize,
}

fn put<W: Write, T: Serialize>(out: &mut W, rec: &T) -> Result<()> {
    serde_json::to_writer(&mut *out, rec)?;
    out.write_all(b"\n")?;
    Ok(())
}

/// Writes the verification state of `pool`'s database as JSON lines. Only
/// verified rows whose verification still matches the row's own hash are
/// exported (a stale verification proves nothing about the current bytes).
pub async fn export<W: Write>(pool: &PgPool, out: &mut W) -> Result<ExportReport> {
    let mut rep = ExportReport::default();
    put(
        out,
        &Rec::Header {
            format: FORMAT,
            exported_at: Utc::now(),
        },
    )?;
    let archives: Vec<TextArchive> = sqlx::query_as(
        "SELECT month, repo, tag, asset, asset_id, url, sha256, bytes, files,
                manifest_asset, manifest_sha256, manifest_bytes, verified_at, scope
           FROM docs.text_archives ORDER BY month, scope",
    )
    .fetch_all(pool)
    .await?;
    for a in archives {
        put(out, &Rec::TextArchive(a))?;
        rep.text_archives += 1;
    }
    let pdfs: Vec<GazettePdf> = sqlx::query_as(
        "SELECT doc_id, lang, sha256, mirror_repo, mirror_tag, mirror_asset, mirror_asset_id,
                mirror_url, mirror_sha256, mirror_verified_at
           FROM docs.files
          WHERE mirror_verified_at IS NOT NULL AND sha256 IS NOT NULL AND mirror_sha256 = sha256
          ORDER BY doc_id, lang",
    )
    .fetch_all(pool)
    .await?;
    for p in pdfs {
        put(out, &Rec::GazettePdf(p))?;
        rep.gazette_pdfs += 1;
    }
    let texts: Vec<GazetteText> = sqlx::query_as(
        "SELECT f.doc_id, f.lang, f.text_sha256, f.text_mirror_month, f.text_mirror_sha256,
                f.text_mirror_verified_at, a.sha256 AS archive_sha256, f.text_mirror_scope
           FROM docs.files f
           JOIN docs.text_archives a ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
          WHERE f.text_mirror_verified_at IS NOT NULL AND f.text_sha256 IS NOT NULL
            AND f.text_mirror_sha256 = f.text_sha256
          ORDER BY f.doc_id, f.lang",
    )
    .fetch_all(pool)
    .await?;
    for t in texts {
        put(out, &Rec::GazetteText(t))?;
        rep.gazette_texts += 1;
    }
    let arts: Vec<Artifact> = sqlx::query_as(
        "SELECT id, encode(sha256, 'hex') AS sha256, mirror_repo, mirror_tag, mirror_asset,
                mirror_asset_id, mirror_url, mirror_sha256, mirror_verified_at
           FROM ops.artifacts
          WHERE mirror_verified_at IS NOT NULL AND mirror_sha256 = encode(sha256, 'hex')
          ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    for a in arts {
        put(out, &Rec::Artifact(a))?;
        rep.artifacts += 1;
    }
    let exts: Vec<Extract> = sqlx::query_as(
        "SELECT id, encode(sha256, 'hex') AS sha256, extractor_ver, rebuild_verified_at,
                rebuild_extractor_ver
           FROM ops.extracts
          WHERE rebuild_verified_at IS NOT NULL AND rebuild_extractor_ver = extractor_ver
          ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    for e in exts {
        put(out, &Rec::Extract(e))?;
        rep.extracts += 1;
    }
    // `extracts_mirror_complete` guarantees the other columns of a verified row.
    let mirrors: Vec<ExtractMirror> = sqlx::query_as(
        "SELECT id, encode(sha256, 'hex') AS sha256, mirror_repo, mirror_tag, mirror_asset,
                mirror_asset_id, mirror_url, mirror_verified_at
           FROM ops.extracts
          WHERE mirror_verified_at IS NOT NULL
          ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    for m in mirrors {
        put(out, &Rec::ExtractMirror(m))?;
        rep.extract_mirrors += 1;
    }
    out.flush()?;
    Ok(rep)
}

// ── reading ────────────────────────────────────────────────────────────────

/// The records of an export, plain or gzip.
#[derive(Debug, Default)]
pub struct State {
    pub exported_at: Option<DateTime<Utc>>,
    pub text_archives: Vec<TextArchive>,
    pub gazette_pdfs: Vec<GazettePdf>,
    pub gazette_texts: Vec<GazetteText>,
    pub artifacts: Vec<Artifact>,
    pub extracts: Vec<Extract>,
    pub extract_mirrors: Vec<ExtractMirror>,
}

impl State {
    /// Parses JSON lines, transparently un-gzipping.
    pub fn parse(mut raw: impl Read) -> Result<Self> {
        let mut head = [0u8; 2];
        let mut buf = Vec::new();
        let n = raw.read(&mut head)?;
        buf.extend_from_slice(&head[..n]);
        raw.read_to_end(&mut buf)?;
        let text = if buf.starts_with(&[0x1f, 0x8b]) {
            let mut s = String::new();
            flate2::read::MultiGzDecoder::new(buf.as_slice())
                .read_to_string(&mut s)
                .context("un-gzipping the state file")?;
            s
        } else {
            String::from_utf8(buf).context("the state file is not UTF-8")?
        };
        Self::from_lines(text.as_bytes())
    }

    fn from_lines(r: impl BufRead) -> Result<Self> {
        let mut st = Self::default();
        for (i, line) in r.lines().enumerate() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let rec: Rec =
                serde_json::from_str(&line).with_context(|| format!("line {}", i + 1))?;
            match rec {
                Rec::Header {
                    format,
                    exported_at,
                } => {
                    ensure!(
                        (OLDEST_FORMAT..=FORMAT).contains(&format),
                        "state file format {format}, this binary reads {OLDEST_FORMAT} to {FORMAT}"
                    );
                    st.exported_at = Some(exported_at);
                }
                Rec::TextArchive(a) => st.text_archives.push(a),
                Rec::GazettePdf(p) => st.gazette_pdfs.push(p),
                Rec::GazetteText(t) => st.gazette_texts.push(t),
                Rec::Artifact(a) => st.artifacts.push(a),
                Rec::Extract(e) => st.extracts.push(e),
                Rec::ExtractMirror(m) => st.extract_mirrors.push(m),
            }
        }
        ensure!(
            st.exported_at.is_some(),
            "no header line: this is not a state file"
        );
        Ok(st)
    }
}

// ── import ─────────────────────────────────────────────────────────────────

/// What happened to one kind of row.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct KindReport {
    pub exported: usize,
    /// Verification written.
    pub updated: usize,
    /// Skipped: the database already holds this verification or a later one.
    pub skipped_current: usize,
    /// Skipped: no such row in the database (new on the Mac, or not harvested here).
    pub skipped_missing: usize,
    /// Skipped: the row exists but its hash is not the exported one.
    pub mismatched: usize,
    /// `local` flags set true / false to match the target's store.
    pub local_set: usize,
    pub local_cleared: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ImportReport {
    pub dry_run: bool,
    pub exported_at: Option<DateTime<Utc>>,
    /// `docs.text_archives` rows inserted / already identical / different (not touched).
    pub archives_inserted: usize,
    pub archives_current: usize,
    pub archives_mismatched: usize,
    pub gazette_pdfs: KindReport,
    pub gazette_texts: KindReport,
    pub artifacts: KindReport,
    pub extracts: KindReport,
    pub extract_mirrors: KindReport,
}

impl ImportReport {
    #[must_use]
    pub fn updated(&self) -> usize {
        self.archives_inserted
            + self.gazette_pdfs.updated
            + self.gazette_texts.updated
            + self.artifacts.updated
            + self.extracts.updated
            + self.extract_mirrors.updated
    }

    #[must_use]
    pub fn mismatched(&self) -> usize {
        self.archives_mismatched
            + self.gazette_pdfs.mismatched
            + self.gazette_texts.mismatched
            + self.artifacts.mismatched
            + self.extracts.mismatched
            + self.extract_mirrors.mismatched
    }

    /// A table a person can read in a terminal.
    #[must_use]
    pub fn table(&self) -> String {
        let mut s = format!(
            "{:<16}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}\n",
            "kind", "exported", "updated", "current", "missing", "mismatch", "local+", "local-"
        );
        for (name, k) in [
            ("gazette pdf", &self.gazette_pdfs),
            ("gazette text", &self.gazette_texts),
            ("source file", &self.artifacts),
            ("extract", &self.extracts),
            ("extract mirror", &self.extract_mirrors),
        ] {
            s += &format!(
                "{:<16}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}{:>9}\n",
                name,
                k.exported,
                k.updated,
                k.skipped_current,
                k.skipped_missing,
                k.mismatched,
                k.local_set,
                k.local_cleared
            );
        }
        s += &format!(
            "text archives: {} inserted, {} already present, {} different (left alone)\n",
            self.archives_inserted, self.archives_current, self.archives_mismatched
        );
        s += &format!(
            "total: {} updated, {} mismatched{}",
            self.updated(),
            self.mismatched(),
            if self.dry_run {
                " (dry run: nothing written)"
            } else {
                ""
            }
        );
        s
    }
}

type Tx<'a> = Transaction<'a, Postgres>;

/// Applies `state` to `pool`'s database. `store` is the target's own blob
/// store, used to make the `local` flags truthful. With `dry_run` the
/// transaction is rolled back after all counts are taken.
pub async fn import(
    pool: &PgPool,
    store: &dyn BlobStore,
    state: &State,
    dry_run: bool,
) -> Result<ImportReport> {
    let mut rep = ImportReport {
        dry_run,
        exported_at: state.exported_at,
        ..ImportReport::default()
    };
    let mut tx = pool.begin().await?;
    import_archives(&mut tx, &state.text_archives, &mut rep).await?;
    import_pdfs(&mut tx, &state.gazette_pdfs, &mut rep.gazette_pdfs).await?;
    import_texts(&mut tx, &state.gazette_texts, &mut rep.gazette_texts).await?;
    import_artifacts(&mut tx, &state.artifacts, &mut rep.artifacts).await?;
    import_extracts(&mut tx, &state.extracts, &mut rep.extracts).await?;
    import_extract_mirrors(&mut tx, &state.extract_mirrors, &mut rep.extract_mirrors).await?;
    local_pdfs(&mut tx, store, &state.gazette_pdfs, &mut rep.gazette_pdfs).await?;
    local_texts(&mut tx, store, &state.gazette_texts, &mut rep.gazette_texts).await?;
    local_artifacts(&mut tx, store, &state.artifacts, &mut rep.artifacts).await?;
    let proofs: Vec<_> = state
        .extracts
        .iter()
        .map(|r| (r.id, r.sha256.clone(), Some(r.extractor_ver.clone())))
        .collect();
    local_extracts(&mut tx, store, &proofs, &mut rep.extracts).await?;
    let mirrors: Vec<_> = state
        .extract_mirrors
        .iter()
        .map(|r| (r.id, r.sha256.clone(), None))
        .collect();
    local_extracts(&mut tx, store, &mirrors, &mut rep.extract_mirrors).await?;
    if dry_run {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    Ok(rep)
}

async fn import_archives(
    tx: &mut Tx<'_>,
    rows: &[TextArchive],
    rep: &mut ImportReport,
) -> Result<()> {
    for a in rows {
        let ins = sqlx::query(
            "INSERT INTO docs.text_archives
               (month, repo, tag, asset, asset_id, url, sha256, bytes, files,
                manifest_asset, manifest_sha256, manifest_bytes, verified_at, scope)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
             ON CONFLICT (month, scope) DO NOTHING",
        )
        .bind(&a.month)
        .bind(&a.repo)
        .bind(&a.tag)
        .bind(&a.asset)
        .bind(a.asset_id)
        .bind(&a.url)
        .bind(&a.sha256)
        .bind(a.bytes)
        .bind(a.files)
        .bind(&a.manifest_asset)
        .bind(&a.manifest_sha256)
        .bind(a.manifest_bytes)
        .bind(a.verified_at)
        .bind(&a.scope)
        .execute(&mut **tx)
        .await?;
        if ins.rows_affected() == 1 {
            rep.archives_inserted += 1;
            continue;
        }
        let same: bool = sqlx::query_scalar(
            "SELECT sha256 = $2 AND manifest_sha256 = $3 FROM docs.text_archives
              WHERE month = $1 AND scope = $4",
        )
        .bind(&a.month)
        .bind(&a.sha256)
        .bind(&a.manifest_sha256)
        .bind(&a.scope)
        .fetch_one(&mut **tx)
        .await?;
        if same {
            rep.archives_current += 1;
        } else {
            rep.archives_mismatched += 1;
        }
    }
    Ok(())
}

/// What one chunk's statement reports: rows written, then the rest by class.
type Counts = (i64, i64, i64, i64);

fn add(k: &mut KindReport, (updated, missing, mismatch, current): Counts) {
    let n = |v: i64| usize::try_from(v).unwrap_or(0);
    k.updated += n(updated);
    k.skipped_missing += n(missing);
    k.mismatched += n(mismatch);
    k.skipped_current += n(current);
}

async fn import_pdfs(tx: &mut Tx<'_>, rows: &[GazettePdf], k: &mut KindReport) -> Result<()> {
    k.exported = rows.len();
    for ch in rows.chunks(CHUNK) {
        let counts: Counts = sqlx::query_as(
            "WITH i AS (
               SELECT * FROM unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[],
                                    $6::text[], $7::bigint[], $8::text[], $9::text[], $10::timestamptz[])
                 AS t(doc_id, lang, sha256, repo, tag, asset, asset_id, url, mirror_sha256, verified_at)),
             c AS (
               SELECT i.*, CASE
                   WHEN f.doc_id IS NULL THEN 'missing'
                   WHEN f.sha256 IS DISTINCT FROM i.sha256 THEN 'mismatch'
                   WHEN f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
                        AND f.mirror_verified_at >= i.verified_at THEN 'current'
                   ELSE 'update' END AS class
                 FROM i LEFT JOIN docs.files f ON f.doc_id = i.doc_id AND f.lang = i.lang),
             u AS (
               UPDATE docs.files f SET mirror_repo = c.repo, mirror_tag = c.tag,
                      mirror_asset = c.asset, mirror_asset_id = c.asset_id, mirror_url = c.url,
                      mirror_sha256 = c.mirror_sha256, mirror_verified_at = c.verified_at
                 FROM c
                WHERE c.class = 'update' AND f.doc_id = c.doc_id AND f.lang = c.lang
                  AND f.sha256 = c.sha256
                RETURNING 1)
             SELECT (SELECT count(*) FROM u)::bigint,
                    count(*) FILTER (WHERE class = 'missing')::bigint,
                    count(*) FILTER (WHERE class = 'mismatch')::bigint,
                    count(*) FILTER (WHERE class = 'current')::bigint
               FROM c",
        )
        .bind(ch.iter().map(|r| r.doc_id.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.lang.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_repo.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_tag.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_asset.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_asset_id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_url.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_verified_at).collect::<Vec<_>>())
        .fetch_one(&mut **tx)
        .await
        .context("importing gazette PDF verification")?;
        add(k, counts);
    }
    Ok(())
}

async fn import_texts(tx: &mut Tx<'_>, rows: &[GazetteText], k: &mut KindReport) -> Result<()> {
    k.exported = rows.len();
    for ch in rows.chunks(CHUNK) {
        // 'mismatch' also covers a file whose month has no archive row with the
        // exported tarball hash (the archive was not inserted, or differs).
        let counts: Counts = sqlx::query_as(
            "WITH i AS (
               SELECT * FROM unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[],
                                    $6::timestamptz[], $7::text[], $8::text[])
                 AS t(doc_id, lang, text_sha256, month, mirror_sha256, verified_at, archive_sha256,
                      scope)),
             c AS (
               SELECT i.*, CASE
                   WHEN f.doc_id IS NULL THEN 'missing'
                   WHEN f.text_sha256 IS DISTINCT FROM i.text_sha256 THEN 'mismatch'
                   WHEN NOT EXISTS (SELECT 1 FROM docs.text_archives a
                                     WHERE a.month = i.month AND a.scope = i.scope
                                       AND a.sha256 = i.archive_sha256)
                        THEN 'mismatch'
                   WHEN f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
                        AND f.text_mirror_scope = i.scope
                        AND f.text_mirror_verified_at >= i.verified_at THEN 'current'
                   ELSE 'update' END AS class
                 FROM i LEFT JOIN docs.files f ON f.doc_id = i.doc_id AND f.lang = i.lang),
             u AS (
               UPDATE docs.files f SET text_mirror_month = c.month,
                      text_mirror_sha256 = c.mirror_sha256, text_mirror_verified_at = c.verified_at,
                      text_mirror_scope = c.scope
                 FROM c
                WHERE c.class = 'update' AND f.doc_id = c.doc_id AND f.lang = c.lang
                  AND f.text_sha256 = c.text_sha256
                RETURNING 1)
             SELECT (SELECT count(*) FROM u)::bigint,
                    count(*) FILTER (WHERE class = 'missing')::bigint,
                    count(*) FILTER (WHERE class = 'mismatch')::bigint,
                    count(*) FILTER (WHERE class = 'current')::bigint
               FROM c",
        )
        .bind(ch.iter().map(|r| r.doc_id.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.lang.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_month.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_verified_at).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.archive_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_scope.clone()).collect::<Vec<_>>())
        .fetch_one(&mut **tx)
        .await
        .context("importing gazette text verification")?;
        add(k, counts);
    }
    Ok(())
}

async fn import_artifacts(tx: &mut Tx<'_>, rows: &[Artifact], k: &mut KindReport) -> Result<()> {
    k.exported = rows.len();
    for ch in rows.chunks(CHUNK) {
        let counts: Counts = sqlx::query_as(
            "WITH i AS (
               SELECT * FROM unnest($1::bigint[], $2::text[], $3::text[], $4::text[], $5::text[],
                                    $6::bigint[], $7::text[], $8::text[], $9::timestamptz[])
                 AS t(id, sha256, repo, tag, asset, asset_id, url, mirror_sha256, verified_at)),
             c AS (
               SELECT i.*, CASE
                   WHEN a.id IS NULL THEN 'missing'
                   WHEN encode(a.sha256, 'hex') <> i.sha256 THEN 'mismatch'
                   WHEN a.mirror_verified_at IS NOT NULL AND a.mirror_sha256 = encode(a.sha256, 'hex')
                        AND a.mirror_verified_at >= i.verified_at THEN 'current'
                   ELSE 'update' END AS class
                 FROM i LEFT JOIN ops.artifacts a ON a.id = i.id),
             u AS (
               UPDATE ops.artifacts a SET mirror_repo = c.repo, mirror_tag = c.tag,
                      mirror_asset = c.asset, mirror_asset_id = c.asset_id, mirror_url = c.url,
                      mirror_sha256 = c.mirror_sha256, mirror_verified_at = c.verified_at
                 FROM c
                WHERE c.class = 'update' AND a.id = c.id AND encode(a.sha256, 'hex') = c.sha256
                RETURNING 1)
             SELECT (SELECT count(*) FROM u)::bigint,
                    count(*) FILTER (WHERE class = 'missing')::bigint,
                    count(*) FILTER (WHERE class = 'mismatch')::bigint,
                    count(*) FILTER (WHERE class = 'current')::bigint
               FROM c",
        )
        .bind(ch.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_repo.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_tag.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_asset.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_asset_id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_url.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_verified_at).collect::<Vec<_>>())
        .fetch_one(&mut **tx)
        .await
        .context("importing source file verification")?;
        add(k, counts);
    }
    Ok(())
}

async fn import_extracts(tx: &mut Tx<'_>, rows: &[Extract], k: &mut KindReport) -> Result<()> {
    k.exported = rows.len();
    for ch in rows.chunks(CHUNK) {
        // The proof is "a rebuild with this extractor version gave exactly this
        // sha256": it only carries over to a row of the same version.
        let counts: Counts = sqlx::query_as(
            "WITH i AS (
               SELECT * FROM unnest($1::bigint[], $2::text[], $3::text[], $4::timestamptz[], $5::text[])
                 AS t(id, sha256, extractor_ver, verified_at, rebuild_ver)),
             c AS (
               SELECT i.*, CASE
                   WHEN e.id IS NULL THEN 'missing'
                   WHEN encode(e.sha256, 'hex') <> i.sha256 OR e.extractor_ver <> i.extractor_ver
                        THEN 'mismatch'
                   WHEN e.rebuild_verified_at IS NOT NULL AND e.rebuild_extractor_ver = e.extractor_ver
                        AND e.rebuild_verified_at >= i.verified_at THEN 'current'
                   ELSE 'update' END AS class
                 FROM i LEFT JOIN ops.extracts e ON e.id = i.id),
             u AS (
               UPDATE ops.extracts e SET rebuild_verified_at = c.verified_at,
                      rebuild_extractor_ver = c.rebuild_ver
                 FROM c
                WHERE c.class = 'update' AND e.id = c.id AND encode(e.sha256, 'hex') = c.sha256
                RETURNING 1)
             SELECT (SELECT count(*) FROM u)::bigint,
                    count(*) FILTER (WHERE class = 'missing')::bigint,
                    count(*) FILTER (WHERE class = 'mismatch')::bigint,
                    count(*) FILTER (WHERE class = 'current')::bigint
               FROM c",
        )
        .bind(ch.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.extractor_ver.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.rebuild_verified_at).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.rebuild_extractor_ver.clone()).collect::<Vec<_>>())
        .fetch_one(&mut **tx)
        .await
        .context("importing extract proofs")?;
        add(k, counts);
    }
    Ok(())
}

async fn import_extract_mirrors(
    tx: &mut Tx<'_>,
    rows: &[ExtractMirror],
    k: &mut KindReport,
) -> Result<()> {
    k.exported = rows.len();
    for ch in rows.chunks(CHUNK) {
        // The copy is of these bytes: it carries over to a row of the same
        // sha256 whatever its extractor version.
        let counts: Counts = sqlx::query_as(
            "WITH i AS (
               SELECT * FROM unnest($1::bigint[], $2::text[], $3::text[], $4::text[], $5::text[],
                                    $6::bigint[], $7::text[], $8::timestamptz[])
                 AS t(id, sha256, repo, tag, asset, asset_id, url, verified_at)),
             c AS (
               SELECT i.*, CASE
                   WHEN e.id IS NULL THEN 'missing'
                   WHEN encode(e.sha256, 'hex') <> i.sha256 THEN 'mismatch'
                   WHEN e.mirror_verified_at IS NOT NULL
                        AND e.mirror_verified_at >= i.verified_at THEN 'current'
                   ELSE 'update' END AS class
                 FROM i LEFT JOIN ops.extracts e ON e.id = i.id),
             u AS (
               UPDATE ops.extracts e SET mirror_repo = c.repo, mirror_tag = c.tag,
                      mirror_asset = c.asset, mirror_asset_id = c.asset_id, mirror_url = c.url,
                      mirror_verified_at = c.verified_at
                 FROM c
                WHERE c.class = 'update' AND e.id = c.id AND encode(e.sha256, 'hex') = c.sha256
                RETURNING 1)
             SELECT (SELECT count(*) FROM u)::bigint,
                    count(*) FILTER (WHERE class = 'missing')::bigint,
                    count(*) FILTER (WHERE class = 'mismatch')::bigint,
                    count(*) FILTER (WHERE class = 'current')::bigint
               FROM c",
        )
        .bind(ch.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_repo.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_tag.clone()).collect::<Vec<_>>())
        .bind(
            ch.iter()
                .map(|r| r.mirror_asset.clone())
                .collect::<Vec<_>>(),
        )
        .bind(ch.iter().map(|r| r.mirror_asset_id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_url.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.mirror_verified_at).collect::<Vec<_>>())
        .fetch_one(&mut **tx)
        .await
        .context("importing extract mirror verification")?;
        add(k, counts);
    }
    Ok(())
}

// ── local flags ────────────────────────────────────────────────────────────
// Only rows the import matched (same hash, and for text the same tarball, for
// extracts the same extractor version) get their flag recomputed.

/// Caches `store.exists` per key (many files share one blob).
struct Present<'a> {
    store: &'a dyn BlobStore,
    ns: Ns,
    seen: HashMap<String, bool>,
}

impl<'a> Present<'a> {
    fn new(store: &'a dyn BlobStore, ns: Ns) -> Self {
        Self {
            store,
            ns,
            seen: HashMap::new(),
        }
    }

    async fn has(&mut self, key: &str) -> Result<bool> {
        if let Some(v) = self.seen.get(key) {
            return Ok(*v);
        }
        let v = self.store.exists(self.ns, key).await?;
        self.seen.insert(key.to_owned(), v);
        Ok(v)
    }
}

fn tally(k: &mut KindReport, present: bool) {
    if present {
        k.local_set += 1;
    } else {
        k.local_cleared += 1;
    }
}

async fn local_pdfs(
    tx: &mut Tx<'_>,
    store: &dyn BlobStore,
    rows: &[GazettePdf],
    k: &mut KindReport,
) -> Result<()> {
    let mut seen = Present::new(store, Ns::Raw);
    for ch in rows.chunks(CHUNK) {
        let cur: Vec<(String, String, String, bool)> = sqlx::query_as(
            "SELECT f.doc_id, f.lang, f.sha256, f.local
               FROM unnest($1::text[], $2::text[], $3::text[]) AS t(doc_id, lang, sha256)
               JOIN docs.files f ON f.doc_id = t.doc_id AND f.lang = t.lang AND f.sha256 = t.sha256",
        )
        .bind(ch.iter().map(|r| r.doc_id.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.lang.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut langs, mut flags) = (Vec::new(), Vec::new(), Vec::new());
        for (doc_id, lang, sha, local) in cur {
            let present = seen.has(&blob_ref(&sha, 0)?.key).await?;
            if present != local {
                tally(k, present);
                ids.push(doc_id);
                langs.push(lang);
                flags.push(present);
            }
        }
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE docs.files f SET local = t.local
                   FROM unnest($1::text[], $2::text[], $3::bool[]) AS t(doc_id, lang, local)
                  WHERE f.doc_id = t.doc_id AND f.lang = t.lang",
            )
            .bind(ids)
            .bind(langs)
            .bind(flags)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

async fn local_texts(
    tx: &mut Tx<'_>,
    store: &dyn BlobStore,
    rows: &[GazetteText],
    k: &mut KindReport,
) -> Result<()> {
    let mut seen = Present::new(store, Ns::Text);
    for ch in rows.chunks(CHUNK) {
        let cur: Vec<(String, String, String, bool)> = sqlx::query_as(
            "SELECT f.doc_id, f.lang, f.text_sha256, f.text_local
               FROM unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[])
                    AS t(doc_id, lang, sha256, month, archive_sha256, scope)
               JOIN docs.files f ON f.doc_id = t.doc_id AND f.lang = t.lang AND f.text_sha256 = t.sha256
              WHERE EXISTS (SELECT 1 FROM docs.text_archives a
                             WHERE a.month = t.month AND a.scope = t.scope
                               AND a.sha256 = t.archive_sha256)",
        )
        .bind(ch.iter().map(|r| r.doc_id.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.lang.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_month.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.archive_sha256.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.text_mirror_scope.clone()).collect::<Vec<_>>())
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut langs, mut flags) = (Vec::new(), Vec::new(), Vec::new());
        for (doc_id, lang, sha, local) in cur {
            let present = seen.has(&text_ref(&sha)?.key).await?;
            if present != local {
                tally(k, present);
                ids.push(doc_id);
                langs.push(lang);
                flags.push(present);
            }
        }
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE docs.files f SET text_local = t.local
                   FROM unnest($1::text[], $2::text[], $3::bool[]) AS t(doc_id, lang, local)
                  WHERE f.doc_id = t.doc_id AND f.lang = t.lang",
            )
            .bind(ids)
            .bind(langs)
            .bind(flags)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

async fn local_artifacts(
    tx: &mut Tx<'_>,
    store: &dyn BlobStore,
    rows: &[Artifact],
    k: &mut KindReport,
) -> Result<()> {
    let mut seen = Present::new(store, Ns::Raw);
    for ch in rows.chunks(CHUNK) {
        let cur: Vec<(i64, String, bool)> = sqlx::query_as(
            "SELECT a.id, t.sha256, a.local
               FROM unnest($1::bigint[], $2::text[]) AS t(id, sha256)
               JOIN ops.artifacts a ON a.id = t.id AND encode(a.sha256, 'hex') = t.sha256",
        )
        .bind(ch.iter().map(|r| r.id).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.sha256.clone()).collect::<Vec<_>>())
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut flags) = (Vec::new(), Vec::new());
        for (id, sha, local) in cur {
            let present = seen.has(&blob_ref(&sha, 0)?.key).await?;
            if present != local {
                tally(k, present);
                ids.push(id);
                flags.push(present);
            }
        }
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE ops.artifacts a SET local = t.local
                   FROM unnest($1::bigint[], $2::bool[]) AS t(id, local) WHERE a.id = t.id",
            )
            .bind(ids)
            .bind(flags)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

/// Recomputes `ops.extracts.local` for the exported extracts matched by id
/// and sha256, and by extractor version where one is given (a proof is about
/// a version; a mirror copy is about the bytes only).
async fn local_extracts(
    tx: &mut Tx<'_>,
    store: &dyn BlobStore,
    rows: &[(i64, String, Option<String>)],
    k: &mut KindReport,
) -> Result<()> {
    let mut seen = Present::new(store, Ns::Extract);
    for ch in rows.chunks(CHUNK) {
        let cur: Vec<(i64, String, bool)> = sqlx::query_as(
            "SELECT e.id, e.store_key, e.local
               FROM unnest($1::bigint[], $2::text[], $3::text[]) AS t(id, sha256, extractor_ver)
               JOIN ops.extracts e ON e.id = t.id AND encode(e.sha256, 'hex') = t.sha256
                                  AND (t.extractor_ver IS NULL OR e.extractor_ver = t.extractor_ver)",
        )
        .bind(ch.iter().map(|r| r.0).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.1.clone()).collect::<Vec<_>>())
        .bind(ch.iter().map(|r| r.2.clone()).collect::<Vec<_>>())
        .fetch_all(&mut **tx)
        .await?;
        let (mut ids, mut flags) = (Vec::new(), Vec::new());
        for (id, key, local) in cur {
            let present = seen.has(&key).await?;
            if present != local {
                tally(k, present);
                ids.push(id);
                flags.push(present);
            }
        }
        if !ids.is_empty() {
            sqlx::query(
                "UPDATE ops.extracts e SET local = t.local
                   FROM unnest($1::bigint[], $2::bool[]) AS t(id, local) WHERE e.id = t.id",
            )
            .bind(ids)
            .bind(flags)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(())
}

// ── status ─────────────────────────────────────────────────────────────────

/// How far the archive work is: what `finish-archive.sh` checks first.
#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct Status {
    /// Files still to download (`pending`, `failed`).
    pub files_pending: i64,
    pub files_ok: i64,
    /// `ok` files whose PDF is not verified on GitHub.
    pub files_unverified: i64,
    pub files_local: i64,
    /// Distinct text blobs not verified in a month's tarball.
    pub text_unverified: i64,
    pub text_verified: i64,
    pub text_local: i64,
    /// Source files: verified on GitHub / not (restricted licence or not yet).
    pub artifacts_verified: i64,
    pub artifacts_unverified: i64,
    pub artifacts_local: i64,
    pub extracts_proven: i64,
    pub extracts_local: i64,
}

pub async fn status(pool: &PgPool, collection: &str) -> Result<Status> {
    let s: Status = sqlx::query_as(
        "SELECT
           (SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.status IN ('pending', 'failed'))::bigint AS files_pending,
           (SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.status = 'ok')::bigint AS files_ok,
           (SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.status = 'ok'
               AND NOT (f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256))::bigint AS files_unverified,
           (SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.status = 'ok' AND f.local)::bigint AS files_local,
           (SELECT count(DISTINCT f.text_sha256) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.text_sha256 IS NOT NULL
               AND NOT (f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
                        AND f.text_mirror_scope = docs.required_text_scope(d.kind)))::bigint AS text_unverified,
           (SELECT count(DISTINCT f.text_sha256) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.text_sha256 IS NOT NULL
               AND f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
               AND f.text_mirror_scope = docs.required_text_scope(d.kind))::bigint AS text_verified,
           (SELECT count(DISTINCT f.text_sha256) FROM docs.files f JOIN docs.documents d USING (doc_id)
             WHERE d.collection = $1 AND f.text_sha256 IS NOT NULL AND f.text_local)::bigint AS text_local,
           (SELECT count(*) FROM ops.artifacts
             WHERE mirror_verified_at IS NOT NULL AND mirror_sha256 = encode(sha256, 'hex'))::bigint AS artifacts_verified,
           (SELECT count(*) FROM ops.artifacts
             WHERE NOT (mirror_verified_at IS NOT NULL AND mirror_sha256 = encode(sha256, 'hex')))::bigint AS artifacts_unverified,
           (SELECT count(*) FROM ops.artifacts WHERE local)::bigint AS artifacts_local,
           (SELECT count(*) FROM ops.extracts
             WHERE rebuild_verified_at IS NOT NULL AND rebuild_extractor_ver = extractor_ver)::bigint AS extracts_proven,
           (SELECT count(*) FROM ops.extracts WHERE local)::bigint AS extracts_local",
    )
    .bind(collection)
    .fetch_one(pool)
    .await?;
    Ok(s)
}

impl Status {
    /// `key=value` lines, for shell scripts.
    #[must_use]
    pub fn kv(&self) -> String {
        format!(
            "files_pending={}\nfiles_ok={}\nfiles_unverified={}\nfiles_local={}\n\
             text_unverified={}\ntext_verified={}\ntext_local={}\n\
             artifacts_verified={}\nartifacts_unverified={}\nartifacts_local={}\n\
             extracts_proven={}\nextracts_local={}",
            self.files_pending,
            self.files_ok,
            self.files_unverified,
            self.files_local,
            self.text_unverified,
            self.text_verified,
            self.text_local,
            self.artifacts_verified,
            self.artifacts_unverified,
            self.artifacts_local,
            self.extracts_proven,
            self.extracts_local
        )
    }
}

// ── prunable keys ──────────────────────────────────────────────────────────

/// Which blobs [`prunable_keys`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Pdf,
    Text,
}

/// Store keys (`raw/ab/cd/<sha>`, `text/ab/cd/<sha>.txt`) of the blobs GitHub
/// holds verified, under the same conditions as `docs prune-local` (every row
/// that uses the blob is verified, nothing else references it) but without the
/// `local` filter: it is for removing the copies a backup snapshot still
/// hard-links after the store's own copy was pruned.
pub async fn prunable_keys(pool: &PgPool, collection: &str, kind: KeyKind) -> Result<Vec<String>> {
    match kind {
        KeyKind::Pdf => {
            let shas: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT f.sha256
                   FROM docs.files f JOIN docs.documents d USING (doc_id)
                  WHERE d.collection = $1 AND f.status = 'ok' AND f.sha256 IS NOT NULL
                    AND f.mirror_verified_at IS NOT NULL AND f.mirror_sha256 = f.sha256
                    AND NOT EXISTS (SELECT 1 FROM docs.files o
                                     WHERE o.sha256 = f.sha256
                                       AND NOT (o.status = 'ok' AND o.mirror_verified_at IS NOT NULL
                                                AND o.mirror_sha256 = o.sha256))
                    AND NOT EXISTS (SELECT 1 FROM ops.artifacts a WHERE a.sha256 = decode(f.sha256, 'hex'))
                    AND NOT EXISTS (SELECT 1 FROM civic.person_media m
                                     WHERE m.sha256 = f.sha256 OR m.derivatives::text LIKE '%' || f.sha256 || '%')
                  ORDER BY 1",
            )
            .bind(collection)
            .fetch_all(pool)
            .await?;
            shas.iter()
                .map(|s| Ok(blob_ref(s, 0)?.rel_path()))
                .collect()
        }
        KeyKind::Text => {
            let shas: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT f.text_sha256
                   FROM docs.files f JOIN docs.documents d USING (doc_id)
                   JOIN docs.text_archives a
                     ON a.month = f.text_mirror_month AND a.scope = f.text_mirror_scope
                  WHERE d.collection = $1 AND f.text_sha256 IS NOT NULL
                    AND f.text_mirror_verified_at IS NOT NULL AND f.text_mirror_sha256 = f.text_sha256
                    AND f.text_mirror_scope = docs.required_text_scope(d.kind)
                    AND NOT EXISTS (SELECT 1 FROM docs.files o
                                      JOIN docs.documents od ON od.doc_id = o.doc_id
                                     WHERE o.text_sha256 = f.text_sha256
                                       AND NOT (o.text_mirror_verified_at IS NOT NULL
                                                AND o.text_mirror_sha256 = o.text_sha256
                                                AND o.text_mirror_scope = docs.required_text_scope(od.kind)))
                  ORDER BY 1",
            )
            .bind(collection)
            .fetch_all(pool)
            .await?;
            shas.iter().map(|s| Ok(text_ref(s)?.rel_path())).collect()
        }
    }
}

/// Refuses an import file that cannot be right before touching anything.
pub fn check_nonempty(st: &State) -> Result<()> {
    if st.gazette_pdfs.is_empty()
        && st.gazette_texts.is_empty()
        && st.artifacts.is_empty()
        && st.extracts.is_empty()
        && st.extract_mirrors.is_empty()
    {
        bail!("the state file holds no verification at all: refusing to import an empty export");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIRROR: &str = r#"{"t":"extract_mirror","id":4,"sha256":"ab","mirror_repo":"o/archive-private","mirror_tag":"extracts","mirror_asset":"ab-x4-s.parquet","mirror_asset_id":12,"mirror_url":"https://github.com/o/archive-private/releases/download/extracts/ab-x4-s.parquet","mirror_verified_at":"2026-12-05T10:00:00Z"}"#;
    const PROOF: &str = r#"{"t":"extract","id":3,"sha256":"cd","extractor_ver":"1.0","rebuild_verified_at":"2026-12-03T10:00:00Z","rebuild_extractor_ver":"1.0"}"#;

    fn header(format: u32) -> String {
        format!(r#"{{"t":"header","format":{format},"exported_at":"2026-12-06T10:00:00Z"}}"#)
    }

    #[test]
    fn reads_the_extract_mirror_record() {
        let st = State::parse(format!("{}\n{PROOF}\n{MIRROR}\n", header(FORMAT)).as_bytes())
            .expect("parse");
        assert_eq!(st.extracts.len(), 1);
        let m = &st.extract_mirrors[0];
        assert_eq!((m.id, m.mirror_asset_id), (4, Some(12)));
        assert_eq!(m.mirror_tag, "extracts");
        check_nonempty(&State {
            extract_mirrors: st.extract_mirrors.clone(),
            exported_at: st.exported_at,
            ..State::default()
        })
        .expect("a file with only mirrored extracts is not empty");
    }

    #[test]
    fn a_format_one_file_still_reads() {
        let st = State::parse(format!("{}\n{PROOF}\n", header(1)).as_bytes()).expect("parse");
        assert_eq!(st.extracts.len(), 1);
        assert!(st.extract_mirrors.is_empty());
    }

    #[test]
    fn a_newer_format_is_refused() {
        let err = State::parse(format!("{}\n{PROOF}\n", header(FORMAT + 1)).as_bytes())
            .expect_err("newer format");
        assert!(
            err.to_string().contains("this binary reads 1 to 2"),
            "{err}"
        );
    }

    #[test]
    fn the_table_counts_mirrored_extracts() {
        let rep = ImportReport {
            dry_run: true,
            extract_mirrors: KindReport {
                exported: 3,
                updated: 2,
                skipped_current: 1,
                ..KindReport::default()
            },
            ..ImportReport::default()
        };
        let t = rep.table();
        let row = t
            .lines()
            .find(|l| l.starts_with("extract mirror"))
            .expect("row");
        assert_eq!(
            row.split_whitespace().skip(2).collect::<Vec<_>>(),
            ["3", "2", "1", "0", "0", "0", "0"]
        );
        assert!(t.contains("total: 2 updated"), "{t}");
    }
}

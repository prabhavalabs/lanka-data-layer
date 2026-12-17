//! `lanka docs text-split`: moves the text of the title-only kinds out of the
//! public monthly tarballs of the gazette archive into the private archive
//! (PDPA interim safeguard; migration 0031).
//!
//! The daily archive job already builds both tarballs for the months it
//! touches ([`super::mirror`]). This command does the back catalogue, in three
//! steps that each work from GitHub, not from the store (so it runs on the
//! server, where most text blobs are no longer local):
//!
//! * [`stage`]: per month, download the verified public tarball (checked
//!   against its recorded sha256), partition its members by the database's
//!   kinds, upload and verify the private tarball and manifest in
//!   `archive-private`, then upload the new public tarball and manifest under
//!   the temporary names `text-M.next.tar.gz` and `manifest-M.next.jsonl`, and
//!   verify them. Only after every upload of the month is verified are the
//!   rows recorded, in one transaction: the title-only rows point at the
//!   private tarball, the public archive row at the `.next` assets. Nothing
//!   public is deleted; the old full tarball stays until the promote.
//! * [`promote`] (the owner's irreversible step): refuses unless [`check`]
//!   proves every title-only text row verified in a private tarball whose
//!   GitHub digest matches. Then per staged month it deletes the old public
//!   tarball and manifest, renames the `.next` assets to the stable names,
//!   re-reads their digests and records the stable names and URL.
//! * [`check`]: zero title-only text in any recorded public tarball, every
//!   title-only text verified in a private tarball, every month promoted,
//!   and the digests on GitHub equal to the records.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use sqlx::PgPool;

use lanka_store::BlobStore;

use super::gh::{Asset, Gh};
use super::harvest::load_collection;
use super::mirror::{
    Ctx, asset_url, gh_err, load_docs, month_name, month_range, private_text_release_notes,
    put_verified, put_verified_text_tar, text_release_notes, text_tag,
};
use super::textmirror::{
    self as tm, Held, PrivateTarget, Scope, manifest_name, next_manifest_name, next_tar_name,
    tar_name,
};
use crate::srcarchive::private::{
    PrivateSource, download_blob_verified, ensure_private_repo, resolve_asset_id,
};

/// Options shared by the three steps.
#[derive(Debug, Clone, Default)]
pub struct SplitOptions {
    pub collection: String,
    /// Empty = every month.
    pub months: Vec<String>,
    /// Scratch directory for the tarballs of one month at a time.
    pub work: PathBuf,
    /// Report only: download, upload, delete, rename and record nothing.
    pub dry_run: bool,
}

#[derive(sqlx::FromRow, Debug, Clone)]
struct ArchiveRow {
    month: String,
    repo: String,
    tag: String,
    asset: String,
    asset_id: Option<i64>,
    sha256: String,
    bytes: i64,
    manifest_asset: String,
    manifest_sha256: String,
    manifest_bytes: i64,
}

async fn archive_rows(pool: &PgPool, scope: Scope) -> Result<BTreeMap<String, ArchiveRow>> {
    let rows: Vec<ArchiveRow> = sqlx::query_as(
        "SELECT month, repo, tag, asset, asset_id, sha256, bytes, manifest_asset,
                manifest_sha256, manifest_bytes
           FROM docs.text_archives WHERE scope = $1 ORDER BY month",
    )
    .bind(scope.as_str())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.month.clone(), r)).collect())
}

/// Per month: the text files by the scope their kind requires, and where the
/// title-only ones are recorded today.
#[derive(sqlx::FromRow, Debug, Clone, Default)]
struct MonthCounts {
    month: String,
    public_members: i64,
    private_members: i64,
    /// Title-only files recorded as members of a public tarball.
    title_only_in_public: i64,
    /// Title-only files not verified in a private tarball.
    private_unverified: i64,
    /// Files not verified in the scope their kind requires.
    needs_record: i64,
    /// The recorded public tarball holds files no longer verified in it.
    stale: bool,
}

async fn month_counts(
    pool: &PgPool,
    collection: &str,
    months: &[String],
) -> Result<Vec<MonthCounts>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT x.*, {} AS stale FROM (
         SELECT to_char(d.issued_on, 'YYYY-MM') AS month,
                count(*) FILTER (WHERE docs.required_text_scope(d.kind) = 'public') AS public_members,
                count(*) FILTER (WHERE docs.required_text_scope(d.kind) = 'private') AS private_members,
                count(*) FILTER (WHERE docs.required_text_scope(d.kind) = 'private'
                                   AND f.text_mirror_scope = 'public') AS title_only_in_public,
                count(*) FILTER (WHERE docs.required_text_scope(d.kind) = 'private'
                                   AND NOT coalesce(f.text_mirror_verified_at IS NOT NULL
                                                    AND f.text_mirror_sha256 = f.text_sha256
                                                    AND f.text_mirror_scope = 'private', false))
                  AS private_unverified,
                count(*) FILTER (WHERE NOT coalesce(f.text_mirror_verified_at IS NOT NULL
                                                    AND f.text_mirror_sha256 = f.text_sha256
                                                    AND f.text_mirror_scope = docs.required_text_scope(d.kind), false))
                  AS needs_record
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
            AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))
          GROUP BY 1) x ORDER BY 1",
        tm::stale_public_sql("x.month")
    )))
    .bind(collection)
    .bind(months)
    .fetch_all(pool)
    .await?)
}

/// `docs.text_archives` is keyed by month (and scope), not by collection:
/// the split serves the default collection, whose tarballs those rows are.
fn ensure_default_collection(collection: &str) -> Result<()> {
    ensure!(
        collection == lanka_core::health::DEFAULT_ARCHIVE_COLLECTION,
        "text-split works on {} only: text archives are keyed by month, not by collection",
        lanka_core::health::DEFAULT_ARCHIVE_COLLECTION
    );
    Ok(())
}

fn n(v: i64) -> usize {
    usize::try_from(v).unwrap_or(0)
}

// ── stage ──────────────────────────────────────────────────────────────────

/// What [`stage`] did (or would do) for one month.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StageMonth {
    pub month: String,
    /// `would_stage`, `staged`, `already_staged`, `clean` (no title-only text
    /// in it), `no_public_archive` (left to the archive job) or `failed`.
    pub outcome: String,
    /// Text files that stay in the public tarball.
    pub public_members: usize,
    /// Text files of title-only kinds: the private tarball.
    pub private_members: usize,
    /// Title-only files recorded in the public tarball before this run.
    pub title_only_in_public: usize,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StageTotals {
    pub months: usize,
    pub months_to_stage: usize,
    pub months_staged: usize,
    pub months_already_staged: usize,
    pub months_clean: usize,
    pub months_without_public_archive: usize,
    pub months_failed: usize,
    /// Title-only text files over the months to stage (or staged by this run).
    pub private_members: usize,
    /// Text files that stay public, over every month listed (a clean month's
    /// text stays public as much as a staged month's).
    pub public_members: usize,
    /// Over the months to stage (or staged by this run).
    pub title_only_in_public: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StageReport {
    pub dry_run: bool,
    pub public_repo: String,
    pub private_repo: Option<String>,
    pub totals: StageTotals,
    pub months: Vec<StageMonth>,
}

/// `--stage`. A dry run reads only the database (no GitHub request) and
/// reports the members per month.
pub async fn stage(
    pool: &PgPool,
    store: &dyn BlobStore,
    public: &dyn Gh,
    public_repo: &str,
    private: Option<PrivateTarget<'_>>,
    o: &SplitOptions,
) -> Result<StageReport> {
    for m in &o.months {
        month_range(m)?;
    }
    ensure_default_collection(&o.collection)?;
    let mut rep = StageReport {
        dry_run: o.dry_run,
        public_repo: public_repo.to_owned(),
        private_repo: private.map(|p| p.repo.to_owned()),
        ..StageReport::default()
    };
    if !o.dry_run {
        let p = private
            .context("text-split --stage needs the private archive (LANKA_ARCHIVE_PRIVATE_REPO)")?;
        ensure!(
            p.repo != public_repo,
            "refusing private archive {}: it is the public archive repository",
            p.repo
        );
        ensure_private_repo(p.gh, p.repo).await?;
    }
    let publics = archive_rows(pool, Scope::Public).await?;
    let counts = month_counts(pool, &o.collection, &o.months).await?;
    let ctx = Ctx::new(pool, store, public, public_repo, o.dry_run);
    for c in counts {
        let mut sm = StageMonth {
            month: c.month.clone(),
            public_members: n(c.public_members),
            private_members: n(c.private_members),
            title_only_in_public: n(c.title_only_in_public),
            ..StageMonth::default()
        };
        let row = publics.get(&c.month);
        let staged = row.is_some_and(|r| r.asset == next_tar_name(&c.month));
        // a staged month is re-staged whenever a text of it is not verified
        // where its kind requires (new text, a reclassification, a re-stage
        // that failed after it replaced the staged tarball): the archive job
        // leaves staged months to this command
        let to_do = c.private_members > 0
            && (c.title_only_in_public > 0
                || c.private_unverified > 0
                || c.stale
                || (staged && c.needs_record > 0));
        sm.outcome = if c.private_members == 0 {
            "clean"
        } else if row.is_none() {
            "no_public_archive"
        } else if !to_do {
            if staged { "already_staged" } else { "clean" }
        } else if o.dry_run {
            "would_stage"
        } else {
            "staging"
        }
        .to_owned();
        if sm.outcome == "staging"
            && let (Some(row), Some(p)) = (row, private)
        {
            let work = o.work.join(&c.month);
            let r = stage_month(&ctx, p, &o.collection, row, &work).await;
            let _ = std::fs::remove_dir_all(&work);
            match r {
                Ok(()) => "staged".clone_into(&mut sm.outcome),
                Err(e) => {
                    "failed".clone_into(&mut sm.outcome);
                    sm.detail = Some(format!("{e:#}"));
                }
            }
            eprintln!(
                "text-split: {}: {} ({} private, {} public)",
                sm.month, sm.outcome, sm.private_members, sm.public_members
            );
        }
        let t = &mut rep.totals;
        t.months += 1;
        match sm.outcome.as_str() {
            "would_stage" => t.months_to_stage += 1,
            "staged" => t.months_staged += 1,
            "already_staged" => t.months_already_staged += 1,
            "clean" => t.months_clean += 1,
            "no_public_archive" => t.months_without_public_archive += 1,
            _ => t.months_failed += 1,
        }
        t.public_members += sm.public_members;
        if matches!(sm.outcome.as_str(), "would_stage" | "staged") {
            t.private_members += sm.private_members;
            t.title_only_in_public += sm.title_only_in_public;
        }
        rep.months.push(sm);
    }
    Ok(rep)
}

async fn asset_id_of(gh: &dyn Gh, row_id: Option<i64>, tag: &str, name: &str) -> Result<u64> {
    match row_id.and_then(|i| u64::try_from(i).ok()) {
        Some(id) => Ok(id),
        None => resolve_asset_id(gh, tag, name).await,
    }
}

async fn stage_month(
    ctx: &Ctx<'_>,
    p: PrivateTarget<'_>,
    collection: &str,
    row: &ArchiveRow,
    work: &std::path::Path,
) -> Result<()> {
    let month = row.month.as_str();
    let col = load_collection(ctx.pool, collection).await?;
    let (from, to) = month_range(month)?;
    let docs = load_docs(ctx.pool, &col, from, to).await?;
    std::fs::create_dir_all(work)?;

    // the old public tarball, verified against its record
    let id = asset_id_of(ctx.gh, row.asset_id, &row.tag, &row.asset).await?;
    let restage = row.asset == next_tar_name(month);
    let gone = restage
        && match ctx.gh.get_asset(id).await {
            Ok(a) => !a.matches(&row.sha256, u64::try_from(row.bytes).unwrap_or(0)),
            Err(super::gh::GhError::NotFound) => true,
            Err(e) => return Err(gh_err(e)),
        };
    let have = if gone {
        // an earlier re-stage deleted the staged tarball and failed before
        // its replacement was verified: the guard unmarked its rows and put
        // their text in the store first, so the month is rebuilt from there
        tracing::warn!(month, asset = %row.asset, "the staged public tarball is gone: rebuilding from the store");
        HashMap::new()
    } else {
        let (tmp, _, _) = download_blob_verified(
            ctx.store,
            &PrivateSource::Gh(ctx.gh),
            id,
            &row.sha256,
            row.bytes,
        )
        .await
        .with_context(|| format!("{month}: downloading the public tarball {}", row.asset))?;
        let tmp2 = tmp.clone();
        let have = tokio::task::spawn_blocking(move || tm::read_all_members(&tmp2)).await?;
        let _ = std::fs::remove_file(&tmp);
        have?
    };
    // text the old public tarball lacks (a month staged before, whose text
    // moved to the private tarball and was evicted) is read back into the
    // store through the private archive's client, not the environment token
    let src = PrivateSource::Gh(p.gh);
    for (m, _) in tm::members_of(&docs, Scope::Public)
        .into_iter()
        .chain(tm::members_of(&docs, Scope::Private))
    {
        if !have.contains_key(&m.text_sha256) {
            tm::text_bytes_with(ctx.pool, ctx.store, &m.text_sha256, Some(&src))
                .await
                .with_context(|| format!("{month}: {} {}: reading its text", m.doc_id, m.lang))?;
        }
    }

    // both tarballs, from the old one (and the store for text it lacks)
    let private_built = tm::build_from(
        ctx.pool,
        ctx.store,
        &docs,
        month,
        work,
        Scope::Private,
        &have,
        false,
        Some(&src),
    )
    .await?
    .with_context(|| format!("{month}: no title-only text to stage"))?;
    let public_built = tm::build_from(
        ctx.pool,
        ctx.store,
        &docs,
        month,
        work,
        Scope::Public,
        &have,
        true,
        Some(&src),
    )
    .await?
    .context("the public tarball")?;
    // a title-only member in a public tarball would be a bug: check the built set
    tm::ensure_public_members(month, &public_built.members, &docs)?;
    let (pman, pman_sha) = tm::manifest_of(&docs, Scope::Private)?;
    let (man, man_sha) = tm::manifest_of(&docs, Scope::Public)?;

    // 1. the private copy, verified
    let pctx = Ctx::new(ctx.pool, ctx.store, p.gh, p.repo, false);
    let tag = text_tag(month);
    let prel = pctx
        .release(
            &tag,
            &format!("Private text and manifest, {}", month_name(month)?),
            &private_text_release_notes(month),
        )
        .await?
        .context("release of the private text archive")?;
    let pdir = work.join("private-manifest");
    std::fs::create_dir_all(&pdir)?;
    let pman_path = pdir.join(manifest_name(month));
    std::fs::write(&pman_path, &pman)?;
    let (pm_asset, _) = put_verified(
        p.gh,
        &prel,
        &manifest_name(month),
        &pman_path,
        &pman_sha,
        pman.len() as u64,
    )
    .await?;

    // replacing a private tarball (a month split before whose title-only set
    // changed since) unmarks its rows before the old asset goes: the shared
    // guard in `put_verified_text_tar` reads every such row's text into the
    // store first, from the old private tarball while it still exists
    let (pt_asset, _) = put_verified_text_tar(
        ctx.pool,
        ctx.store,
        p.gh,
        &prel,
        month,
        Scope::Private,
        &tar_name(month),
        None,
        &private_built.path,
        &private_built.sha256,
        private_built.bytes,
    )
    .await?;

    // 2. the new public tarball and manifest, under the temporary names
    let rel = ctx
        .release(
            &tag,
            &format!("Text and manifest, {}", month_name(month)?),
            &text_release_notes(month),
        )
        .await?
        .context("release of the public text archive")?;
    let unchanged = public_built.sha256.eq_ignore_ascii_case(&row.sha256)
        && public_built.bytes == u64::try_from(row.bytes).unwrap_or(0)
        && man_sha.eq_ignore_ascii_case(&row.manifest_sha256);
    let (tar_held, man_held) = if unchanged {
        // the public tarball already holds no title-only text: keep it
        (
            Held {
                name: row.asset.clone(),
                asset_id: id,
                sha256: row.sha256.clone(),
                bytes: public_built.bytes,
            },
            Held {
                name: row.manifest_asset.clone(),
                asset_id: 0,
                sha256: row.manifest_sha256.clone(),
                bytes: u64::try_from(row.manifest_bytes).unwrap_or(0),
            },
        )
    } else {
        let mdir = work.join("public-manifest");
        std::fs::create_dir_all(&mdir)?;
        let mpath = mdir.join(next_manifest_name(month));
        std::fs::write(&mpath, &man)?;
        let (m_asset, _) = put_verified(
            ctx.gh,
            &rel,
            &next_manifest_name(month),
            &mpath,
            &man_sha,
            man.len() as u64,
        )
        .await?;
        // re-staging a staged month replaces the recorded `.next` tarball:
        // the same guard as every other replace keeps its rows' text (from
        // the tarball just read) and unmarks them before it is deleted
        let (t_asset, _) = put_verified_text_tar(
            ctx.pool,
            ctx.store,
            ctx.gh,
            &rel,
            month,
            Scope::Public,
            &next_tar_name(month),
            Some(&have),
            &public_built.path,
            &public_built.sha256,
            public_built.bytes,
        )
        .await?;
        (
            Held {
                name: next_tar_name(month),
                asset_id: t_asset.id,
                sha256: public_built.sha256.clone(),
                bytes: public_built.bytes,
            },
            Held {
                name: next_manifest_name(month),
                asset_id: m_asset.id,
                sha256: man_sha.clone(),
                bytes: man.len() as u64,
            },
        )
    };

    // 3. every upload is verified: record both in one transaction. Recording
    // clears the mark of every row of the month verified in that scope that
    // is not a member of the new tarball (a file no longer ok, a text that
    // changed, a kind that moved scope). On a first stage the public tarball
    // is the `.next` one, so the guard in `put_verified_text_tar` (which only
    // runs when the recorded asset is replaced) never saw those rows: put
    // their text in the store now, while the old tarball still exists, or
    // `--promote` would delete its only copy. A row that is a member of
    // either new tarball is marked again by the transaction below (a
    // title-only text leaving the old public tarball is a member of the
    // private one): only the rows of neither need their text in the store,
    // or a first stage would write every title-only text of the month there
    let staying: Vec<tm::Member> = public_built
        .members
        .iter()
        .chain(&private_built.members)
        .cloned()
        .collect();
    tm::keep_scope_texts(
        ctx.pool,
        ctx.store,
        month,
        Scope::Public,
        None,
        Some(&have),
        Some(&staying),
    )
    .await?;
    tm::keep_scope_texts(
        ctx.pool,
        ctx.store,
        month,
        Scope::Private,
        Some(&src),
        Some(&have),
        Some(&staying),
    )
    .await?;
    let mut tx = ctx.pool.begin().await?;
    tm::record_tx(
        &mut tx,
        p.repo,
        month,
        Scope::Private,
        &private_built,
        &Held {
            name: tar_name(month),
            asset_id: pt_asset.id,
            sha256: private_built.sha256.clone(),
            bytes: private_built.bytes,
        },
        &Held {
            name: manifest_name(month),
            asset_id: pm_asset.id,
            sha256: pman_sha.clone(),
            bytes: pman.len() as u64,
        },
    )
    .await?;
    tm::record_tx(
        &mut tx,
        &row.repo,
        month,
        Scope::Public,
        &public_built,
        &tar_held,
        &man_held,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ── check ──────────────────────────────────────────────────────────────────

/// What [`check`] found.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CheckReport {
    /// Every check passed (exit 0).
    pub ok: bool,
    /// Title-only text files (status ok, with text) in scope.
    pub title_only_files: usize,
    /// … not verified in a private tarball of the configured private archive.
    pub title_only_not_private: usize,
    /// … recorded as members of a public tarball.
    pub title_only_in_public: usize,
    /// Public tarballs still under the `.next` names (staged, not promoted).
    pub months_not_promoted: Vec<String>,
    /// Private tarballs compared with GitHub, and how many differ.
    pub private_archives_checked: usize,
    /// Public tarballs compared with GitHub.
    pub public_archives_checked: usize,
    /// Whether the GitHub side was checked.
    pub github_checked: bool,
    /// Up to 50 problems, for the operator.
    pub problems: Vec<String>,
    /// All problems (the list above is capped).
    pub problem_count: usize,
}

impl CheckReport {
    fn problem(&mut self, p: String) {
        self.problem_count += 1;
        if self.problems.len() < 50 {
            self.problems.push(p);
        }
    }
}

/// Which parts [`check`] covers.
#[derive(Debug, Clone, Copy)]
pub struct CheckScope {
    /// The public side: title-only rows recorded public, unpromoted months,
    /// the public digests on GitHub. Off for the promote's preflight, which
    /// needs only the private side.
    pub public: bool,
    /// Compare the records with GitHub (off: database only).
    pub github: bool,
}

/// `--check`.
pub async fn check(
    pool: &PgPool,
    public: Option<(&dyn Gh, &str)>,
    private: Option<PrivateTarget<'_>>,
    o: &SplitOptions,
    what: CheckScope,
) -> Result<CheckReport> {
    for m in &o.months {
        month_range(m)?;
    }
    let mut rep = CheckReport {
        github_checked: what.github,
        ..CheckReport::default()
    };
    let private_repo = private.map(|p| p.repo.to_owned());
    // title-only rows and where they are recorded
    #[derive(sqlx::FromRow)]
    struct Bad {
        doc_id: String,
        lang: String,
        scope: Option<String>,
    }
    let filter = "d.collection = $1 AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
                  AND docs.required_text_scope(d.kind) = 'private'
                  AND (cardinality($2::text[]) = 0 OR to_char(d.issued_on, 'YYYY-MM') = ANY($2))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id) WHERE {filter}"
    )))
    .bind(&o.collection)
    .bind(&o.months)
    .fetch_one(pool)
    .await?;
    rep.title_only_files = n(total);
    let bad: Vec<Bad> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT f.doc_id, f.lang, f.text_mirror_scope AS scope
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE {filter}
            AND NOT EXISTS (
                SELECT 1 FROM docs.text_archives a
                 WHERE a.month = f.text_mirror_month AND a.scope = 'private'
                   AND f.text_mirror_scope = 'private'
                   AND f.text_mirror_verified_at IS NOT NULL
                   AND f.text_mirror_sha256 = f.text_sha256
                   AND a.repo = $3)
          ORDER BY f.doc_id, f.lang"
    )))
    .bind(&o.collection)
    .bind(&o.months)
    .bind(private_repo.as_deref().unwrap_or(""))
    .fetch_all(pool)
    .await?;
    rep.title_only_not_private = bad.len();
    for b in &bad {
        let why = match b.scope.as_deref() {
            Some("public") => "in a public tarball, not in the private archive",
            Some(_) => "not verified in the configured private archive",
            None => "not archived",
        };
        rep.problem(format!("{} {}: title-only text {why}", b.doc_id, b.lang));
    }
    if private_repo.is_none() {
        rep.problem("no private archive configured (LANKA_ARCHIVE_PRIVATE_REPO)".to_owned());
    }
    if what.public {
        rep.title_only_in_public = bad
            .iter()
            .filter(|b| b.scope.as_deref() == Some("public"))
            .count();
    }

    let in_months = |m: &str| o.months.is_empty() || o.months.iter().any(|x| x == m);

    // the private tarballs on GitHub
    let privates = archive_rows(pool, Scope::Private).await?;
    if let Some(p) = private {
        if what.github {
            ensure_private_repo(p.gh, p.repo).await?;
        }
        for r in privates.values().filter(|r| in_months(&r.month)) {
            if r.repo != p.repo {
                rep.problem(format!(
                    "{}: private tarball recorded in {}, not in {}",
                    r.month, r.repo, p.repo
                ));
                continue;
            }
            if what.github {
                rep.private_archives_checked += 1;
                for e in compare_release(p.gh, r, &r.asset, &r.manifest_asset).await? {
                    rep.problem(format!("{} (private): {e}", r.month));
                }
            }
        }
    }

    if what.public {
        for m in tm::stale_public_months(pool, &o.months).await? {
            rep.problem(format!(
                "{m}: the public tarball holds text files no longer verified in it \
                 (title-only text may still be public); the archive job or --stage rebuilds it"
            ));
        }
        let publics = archive_rows(pool, Scope::Public).await?;
        for r in publics.values().filter(|r| in_months(&r.month)) {
            if r.asset != tar_name(&r.month) || r.manifest_asset != manifest_name(&r.month) {
                rep.months_not_promoted.push(r.month.clone());
                rep.problem(format!(
                    "{}: public tarball staged as {}, not promoted",
                    r.month, r.asset
                ));
                continue;
            }
            if let (true, Some((gh, _))) = (what.github, public) {
                rep.public_archives_checked += 1;
                for e in compare_release(gh, r, &r.asset, &r.manifest_asset).await? {
                    rep.problem(format!("{} (public): {e}", r.month));
                }
                let assets = release_assets(gh, &r.tag).await?;
                for name in [next_tar_name(&r.month), next_manifest_name(&r.month)] {
                    if assets.contains_key(&name) {
                        rep.problem(format!("{}: leftover staged asset {name}", r.month));
                    }
                }
            }
        }
    }
    rep.ok = rep.problem_count == 0;
    Ok(rep)
}

async fn release_assets(gh: &dyn Gh, tag: &str) -> Result<HashMap<String, Asset>> {
    let Some(rel) = gh.release_by_tag(tag).await.map_err(gh_err)? else {
        return Ok(HashMap::new());
    };
    Ok(gh
        .list_assets(rel.id)
        .await
        .map_err(gh_err)?
        .into_iter()
        .map(|a| (a.name.clone(), a))
        .collect())
}

/// The recorded tarball and manifest of `r` against GitHub: the problems.
async fn compare_release(
    gh: &dyn Gh,
    r: &ArchiveRow,
    tar: &str,
    manifest: &str,
) -> Result<Vec<String>> {
    let assets = release_assets(gh, &r.tag).await?;
    let mut out = Vec::new();
    for (name, sha, bytes) in [
        (tar, &r.sha256, r.bytes),
        (manifest, &r.manifest_sha256, r.manifest_bytes),
    ] {
        match assets.get(name) {
            None => out.push(format!("{}/{name} is missing on GitHub", r.tag)),
            Some(a) if !a.matches(sha, u64::try_from(bytes).unwrap_or(0)) => out.push(format!(
                "{}/{name}: GitHub has {} bytes, digest {:?}; recorded {bytes} bytes, sha256:{sha}",
                r.tag, a.size, a.digest
            )),
            Some(_) => {}
        }
    }
    Ok(out)
}

// ── promote ────────────────────────────────────────────────────────────────

/// What [`promote`] did (or would do) for one month.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PromoteMonth {
    pub month: String,
    /// `promoted`, `would_promote`, `cleaned` (leftover `.next` assets of a
    /// month the archive job already replaced), `would_clean` or `failed`.
    pub outcome: String,
    /// Public assets deleted (or that would be).
    pub deleted: Vec<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PromoteReport {
    pub dry_run: bool,
    pub preflight: CheckReport,
    pub promoted: usize,
    pub failed: usize,
    pub months: Vec<PromoteMonth>,
}

impl PromoteReport {
    /// Months promoted by this run (their `months/<m>.json` is behind).
    #[must_use]
    pub fn promoted_months(&self) -> Vec<String> {
        self.months
            .iter()
            .filter(|m| m.outcome == "promoted")
            .map(|m| m.month.clone())
            .collect()
    }
}

/// `--promote`: the irreversible step. Refuses, before any request that
/// changes GitHub, unless the private side of [`check`] passes over **every**
/// month of the collection (not only the selected ones): every title-only
/// text row is verified in a private tarball whose digest GitHub confirms.
pub async fn promote(
    pool: &PgPool,
    public: &dyn Gh,
    public_repo: &str,
    private: Option<PrivateTarget<'_>>,
    o: &SplitOptions,
) -> Result<PromoteReport> {
    for m in &o.months {
        month_range(m)?;
    }
    ensure_default_collection(&o.collection)?;
    let p = private
        .context("text-split --promote needs the private archive (LANKA_ARCHIVE_PRIVATE_REPO)")?;
    ensure!(
        p.repo != public_repo,
        "refusing private archive {}: it is the public archive repository",
        p.repo
    );
    let all = SplitOptions {
        months: Vec::new(),
        ..o.clone()
    };
    let pre = check(
        pool,
        Some((public, public_repo)),
        Some(p),
        &all,
        CheckScope {
            public: false,
            github: true,
        },
    )
    .await?;
    if !pre.ok {
        bail!(
            "refusing to promote: {} of {} title-only text files lack a verified private copy \
             ({} problems; first: {}). Run `lanka docs text-split --stage` and `--check` first.",
            pre.title_only_not_private,
            pre.title_only_files,
            pre.problem_count,
            pre.problems.first().map_or("-", String::as_str)
        );
    }
    let mut rep = PromoteReport {
        dry_run: o.dry_run,
        preflight: pre,
        ..PromoteReport::default()
    };
    let publics = archive_rows(pool, Scope::Public).await?;
    for r in publics.values() {
        if !(o.months.is_empty() || o.months.contains(&r.month)) {
            continue;
        }
        let staged = r.asset == next_tar_name(&r.month);
        let assets = release_assets(public, &r.tag).await?;
        let leftovers = [next_tar_name(&r.month), next_manifest_name(&r.month)]
            .into_iter()
            .any(|x| assets.contains_key(&x));
        if !staged && !leftovers {
            continue;
        }
        let mut pm = PromoteMonth {
            month: r.month.clone(),
            ..PromoteMonth::default()
        };
        let res = if staged {
            promote_month(pool, public, public_repo, r, &assets, o.dry_run, &mut pm).await
        } else {
            clean_month(public, r, &assets, o.dry_run, &mut pm).await
        };
        if let Err(e) = res {
            "failed".clone_into(&mut pm.outcome);
            pm.detail = Some(format!("{e:#}"));
            rep.failed += 1;
        } else if pm.outcome == "promoted" {
            rep.promoted += 1;
        }
        eprintln!("text-split: {}: {}", pm.month, pm.outcome);
        rep.months.push(pm);
    }
    Ok(rep)
}

/// The month's own guard, re-read just before its public assets are deleted:
/// no title-only file of the month is outside a verified private tarball.
async fn month_title_only_private(pool: &PgPool, month: &str) -> Result<bool> {
    let (from, to) = month_range(month)?;
    let bad: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.issued_on >= $1 AND d.issued_on < $2
            AND f.status = 'ok' AND f.text_sha256 IS NOT NULL
            AND docs.required_text_scope(d.kind) = 'private'
            AND NOT EXISTS (SELECT 1 FROM docs.text_archives a
                             WHERE a.month = f.text_mirror_month AND a.scope = 'private'
                               AND f.text_mirror_scope = 'private'
                               AND f.text_mirror_verified_at IS NOT NULL
                               AND f.text_mirror_sha256 = f.text_sha256)",
    )
    .bind(from)
    .bind(to)
    .fetch_one(pool)
    .await?;
    Ok(bad == 0)
}

async fn promote_month(
    pool: &PgPool,
    gh: &dyn Gh,
    repo: &str,
    r: &ArchiveRow,
    assets: &HashMap<String, Asset>,
    dry_run: bool,
    pm: &mut PromoteMonth,
) -> Result<()> {
    let month = r.month.as_str();
    ensure!(
        month_title_only_private(pool, month).await?,
        "{month}: a title-only text of the month has no verified private copy; nothing deleted"
    );
    let parts = [
        (
            next_tar_name(month),
            tar_name(month),
            r.sha256.as_str(),
            r.bytes,
        ),
        (
            next_manifest_name(month),
            manifest_name(month),
            r.manifest_sha256.as_str(),
            r.manifest_bytes,
        ),
    ];
    // everything is checked before anything is deleted
    for (next, stable, sha, bytes) in &parts {
        let b = u64::try_from(*bytes).unwrap_or(0);
        let ok = assets.get(next).is_some_and(|a| a.matches(sha, b))
            || assets.get(stable).is_some_and(|a| a.matches(sha, b));
        ensure!(
            ok,
            "{month}: neither {next} nor {stable} on GitHub matches the recorded sha256 {sha}; nothing deleted"
        );
    }
    if dry_run {
        for (next, stable, _, _) in &parts {
            if assets.contains_key(next) && assets.contains_key(stable) {
                pm.deleted.push(stable.clone());
            }
        }
        "would_promote".clone_into(&mut pm.outcome);
        return Ok(());
    }
    let mut tar_id = None;
    for (next, stable, sha, bytes) in &parts {
        let b = u64::try_from(*bytes).unwrap_or(0);
        let id = match assets.get(next) {
            Some(n) if n.matches(sha, b) => {
                if let Some(old) = assets.get(stable) {
                    // the irreversible step: the old full asset goes
                    gh.delete_asset(old.id).await.map_err(gh_err)?;
                    pm.deleted.push(stable.clone());
                }
                let renamed = gh.rename_asset(n.id, stable).await.map_err(gh_err)?;
                let a = gh.get_asset(renamed.id).await.map_err(gh_err)?;
                ensure!(
                    a.name == *stable && a.matches(sha, b),
                    "{month}: {stable} after the rename has digest {:?}, {} bytes; recorded sha256:{sha}",
                    a.digest,
                    a.size
                );
                a.id
            }
            // renamed by an earlier, interrupted promote
            _ => assets.get(stable).map(|a| a.id).context("stable asset")?,
        };
        if next.ends_with(".tar.gz") {
            tar_id = Some(id);
        }
    }
    let tag = text_tag(month);
    sqlx::query(
        "UPDATE docs.text_archives
            SET asset = $2, manifest_asset = $3, url = $4, asset_id = $5, verified_at = now()
          WHERE month = $1 AND scope = 'public'",
    )
    .bind(month)
    .bind(tar_name(month))
    .bind(manifest_name(month))
    .bind(asset_url(repo, &tag, &tar_name(month)))
    .bind(tar_id.and_then(|i| i64::try_from(i).ok()))
    .execute(pool)
    .await?;
    "promoted".clone_into(&mut pm.outcome);
    Ok(())
}

/// A month whose stable public assets are recorded (the archive job rebuilt
/// it after the stage) but whose staged `.next` assets are still there: they
/// are deleted once the stable ones match the record.
async fn clean_month(
    gh: &dyn Gh,
    r: &ArchiveRow,
    assets: &HashMap<String, Asset>,
    dry_run: bool,
    pm: &mut PromoteMonth,
) -> Result<()> {
    let month = r.month.as_str();
    let tar_ok = assets
        .get(&r.asset)
        .is_some_and(|a| a.matches(&r.sha256, u64::try_from(r.bytes).unwrap_or(0)));
    let man_ok = assets.get(&r.manifest_asset).is_some_and(|a| {
        a.matches(
            &r.manifest_sha256,
            u64::try_from(r.manifest_bytes).unwrap_or(0),
        )
    });
    ensure!(
        tar_ok && man_ok,
        "{month}: the recorded public assets do not match GitHub; leftover staged assets kept"
    );
    for name in [next_tar_name(month), next_manifest_name(month)] {
        if let Some(a) = assets.get(&name) {
            if !dry_run {
                gh.delete_asset(a.id).await.map_err(gh_err)?;
            }
            pm.deleted.push(name);
        }
    }
    pm.outcome = if dry_run { "would_clean" } else { "cleaned" }.to_owned();
    Ok(())
}

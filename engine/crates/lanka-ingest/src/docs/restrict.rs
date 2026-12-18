//! `lanka docs restrict`: the PDFs of the restricted kinds (designation and
//! freezing-order lists, [`RESTRICTED_KINDS`]) leave the public gazette
//! archive (PDPA interim safeguard, 13 §1.5). Going forward the daily mirror
//! never uploads them publicly ([`super::mirror`]); this module moves the ones
//! archived before the safeguard, in two owner steps:
//!
//! * [`stage`] copies every restricted PDF still verified in the public
//!   archive to the private archive (release `gazettes-restricted-YYYY`),
//!   taking the bytes from the store or from the public asset (sha256 and size
//!   checked) and verifying the upload against GitHub's digest. It then writes
//!   the **deletion plan**, one line per public asset with its digest and its
//!   verified private copy, as the asset `restricted-public-assets-YYYYMMDD.jsonl`
//!   of the private release `restricted-plans` (a new name every time: a plan
//!   is never replaced). Only after the plan is verified on GitHub are the
//!   rows (`docs.files.mirror_*`) re-pointed to the private copies. A file
//!   whose copy fails keeps its row on the public copy and has no plan line.
//!   It deletes nothing.
//! * [`delete_public`] deletes exactly the public assets one plan lists, each
//!   only when all of these still hold: the line names the public archive and
//!   a public PDF release, and the asset is that gazette's PDF; the gazette is
//!   of a restricted kind; no row still points at the public asset; the
//!   private copy is on GitHub with the planned digest; and the public asset
//!   still has the planned id, name, size and digest. Anything else is
//!   refused and left alone.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, NaiveDate, Utc};
use lanka_core::docs_search::RESTRICTED_KINDS;
use lanka_store::{BlobStore, Ns};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::files::blob_ref;
use super::gh::{Asset, Gh, GhError, MAX_ASSETS_PER_RELEASE};
use super::mirror::{
    Ctx, RESTRICTED_TAG_PREFIX, asset_url, assign_restricted_tag, gh_err, pdf_name, put_verified,
    refused, restricted_release_notes, sha_file, sha_hex, tag_counts, to_jsonl,
};
use crate::srcarchive::private::{download_file_verified, ensure_private_repo};

/// The private release that holds the deletion plans.
pub const PLAN_RELEASE: &str = "restricted-plans";

/// Prefix of a deletion plan's asset name.
pub const PLAN_PREFIX: &str = "restricted-public-assets-";

/// The asset name of the `n`th deletion plan written on `date`:
/// `restricted-public-assets-20261223.jsonl`, then `…-20261223-2.jsonl`.
#[must_use]
pub fn plan_name(date: NaiveDate, n: usize) -> String {
    let day = date.format("%Y%m%d");
    if n <= 1 {
        format!("{PLAN_PREFIX}{day}.jsonl")
    } else {
        format!("{PLAN_PREFIX}{day}-{n}.jsonl")
    }
}

/// One public asset to delete, with its verified private copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanLine {
    pub doc_id: String,
    pub lang: String,
    /// The PDF's sha256 (hex) and size: of the public asset and of its private copy.
    pub sha256: String,
    pub bytes: u64,
    /// The public asset.
    pub repo: String,
    pub tag: String,
    pub asset: String,
    pub asset_id: u64,
    /// Its private copy.
    pub private_repo: String,
    pub private_tag: String,
    pub private_asset: String,
    pub private_asset_id: u64,
}

#[derive(Debug, Clone)]
pub struct RestrictOptions {
    pub collection: String,
    /// `owner/name` of the public gazette archive.
    pub public_repo: String,
    /// `owner/name` of the private archive (must be private on GitHub).
    pub private_repo: String,
    /// Scratch directory for downloads and the plan file.
    pub work: PathBuf,
    /// `--stage`: read the database only. `--delete-public`: check every
    /// line against GitHub and delete nothing.
    pub dry_run: bool,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    doc_id: String,
    lang: String,
    sha256: String,
    bytes: i64,
    issued_on: NaiveDate,
    mirror_tag: String,
    mirror_asset: String,
}

/// The restricted PDFs of the collection verified in the public archive.
async fn load(pool: &PgPool, o: &RestrictOptions) -> Result<Vec<Row>> {
    Ok(sqlx::query_as(
        "SELECT f.doc_id, f.lang, f.sha256, f.bytes, d.issued_on, f.mirror_tag, f.mirror_asset
           FROM docs.files f JOIN docs.documents d USING (doc_id)
          WHERE d.collection = $1 AND d.kind = ANY($2) AND f.status = 'ok'
            AND f.sha256 IS NOT NULL AND f.bytes IS NOT NULL
            AND f.mirror_repo = $3 AND f.mirror_verified_at IS NOT NULL
            AND f.mirror_sha256 = f.sha256
            AND f.mirror_tag IS NOT NULL AND f.mirror_asset IS NOT NULL
          ORDER BY d.issued_on, f.doc_id, f.lang",
    )
    .bind(&o.collection)
    .bind(RESTRICTED_KINDS)
    .bind(&o.public_repo)
    .fetch_all(pool)
    .await?)
}

/// What [`stage`] did with one file that did not go through.
#[derive(Debug, Clone, Serialize)]
pub struct StageFailure {
    pub doc_id: String,
    pub lang: String,
    pub public_tag: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StageReport {
    pub dry_run: bool,
    pub public_repo: String,
    pub private_repo: String,
    /// Restricted PDFs verified in the public archive when the run started.
    pub files: usize,
    /// The public releases they are in.
    pub public_releases: usize,
    pub bytes: u64,
    /// Of `files`, how many have their bytes in the store (the rest are
    /// read from the public asset).
    pub in_store: usize,
    /// The private releases they go to, with the number of files each.
    pub private_releases: BTreeMap<String, usize>,
    pub uploaded: usize,
    /// Already in the private archive with the right digest.
    pub adopted: usize,
    pub failed: usize,
    /// Lines of the deletion plan (public assets that exist and match).
    pub planned: usize,
    /// Public assets already gone: copied and re-pointed, nothing to delete.
    pub public_gone: usize,
    /// The plan's asset name in the private release `restricted-plans`.
    pub plan: Option<String>,
    /// Rows re-pointed to the private copy.
    pub repointed: usize,
    /// Rows that changed while their file was copied: left as they are.
    pub not_repointed: usize,
    pub failures: Vec<StageFailure>,
    pub message: String,
}

/// A file copied to the private archive, waiting to be re-pointed.
struct Copied {
    row: Row,
    private_tag: String,
    private: Asset,
    /// The public asset, when it still exists (it goes into the plan).
    public: Option<Asset>,
}

/// Copies the restricted PDFs of the public archive to the private archive,
/// writes the deletion plan and re-points the rows (see the module docs).
#[allow(clippy::too_many_lines)]
pub async fn stage(
    pool: &PgPool,
    store: &dyn BlobStore,
    public_gh: &dyn Gh,
    private_gh: &dyn Gh,
    o: &RestrictOptions,
) -> Result<StageReport> {
    ensure!(
        o.private_repo.trim() != o.public_repo.trim() && !o.private_repo.trim().is_empty(),
        "refusing private archive {:?}: it must be named, and not be the public archive",
        o.private_repo
    );
    let rows = load(pool, o).await?;
    let mut rep = StageReport {
        dry_run: o.dry_run,
        public_repo: o.public_repo.clone(),
        private_repo: o.private_repo.clone(),
        files: rows.len(),
        public_releases: rows
            .iter()
            .map(|r| r.mirror_tag.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        ..StageReport::default()
    };
    let mut counts = tag_counts(pool).await?;
    let mut tags = Vec::with_capacity(rows.len());
    for r in &rows {
        rep.bytes += u64::try_from(r.bytes).unwrap_or(0);
        let blob = blob_ref(&r.sha256, r.bytes)?;
        if store.exists(Ns::Raw, &blob.key).await? {
            rep.in_store += 1;
        }
        let tag = assign_restricted_tag(r.issued_on.year(), &mut counts, MAX_ASSETS_PER_RELEASE);
        *rep.private_releases.entry(tag.clone()).or_default() += 1;
        tags.push(tag);
    }
    if o.dry_run {
        rep.message = format!(
            "dry run: {} restricted PDFs ({} bytes) in {} public releases would be copied to {} \
             ({} private releases); {} are in the store, {} would be read from the public asset",
            rep.files,
            rep.bytes,
            rep.public_releases,
            o.private_repo,
            rep.private_releases.len(),
            rep.in_store,
            rep.files - rep.in_store
        );
        return Ok(rep);
    }
    if rows.is_empty() {
        rep.message =
            "nothing to stage: no restricted PDF is verified in the public archive".into();
        return Ok(rep);
    }
    ensure_private_repo(private_gh, &o.private_repo).await?;
    std::fs::create_dir_all(&o.work)?;
    let pctx = Ctx::new(pool, store, private_gh, &o.private_repo, false);
    let mut public = PublicListing::default();
    let mut copied: Vec<Copied> = Vec::new();
    for (r, tag) in rows.into_iter().zip(tags) {
        match copy_one(&pctx, public_gh, &mut public, store, o, &r, &tag).await {
            Ok((c, existed)) => {
                if existed {
                    rep.adopted += 1;
                } else {
                    rep.uploaded += 1;
                }
                copied.push(c);
            }
            Err(e) => {
                if refused(&e) {
                    return Err(e.context(
                        "GitHub refused the token: nothing was re-pointed and no plan was written",
                    ));
                }
                rep.failed += 1;
                let msg = format!("{e:#}");
                eprintln!("restrict: FAILED {} {}: {msg}", r.doc_id, r.lang);
                if rep.failures.len() < 50 {
                    rep.failures.push(StageFailure {
                        doc_id: r.doc_id.clone(),
                        lang: r.lang.clone(),
                        public_tag: r.mirror_tag.clone(),
                        error: msg,
                    });
                }
            }
        }
    }

    // the plan, verified on GitHub, before any row moves
    let lines: Vec<PlanLine> = copied
        .iter()
        .filter_map(|c| {
            let p = c.public.as_ref()?;
            Some(PlanLine {
                doc_id: c.row.doc_id.clone(),
                lang: c.row.lang.clone(),
                sha256: c.row.sha256.clone(),
                bytes: u64::try_from(c.row.bytes).unwrap_or(0),
                repo: o.public_repo.clone(),
                tag: c.row.mirror_tag.clone(),
                asset: p.name.clone(),
                asset_id: p.id,
                private_repo: o.private_repo.clone(),
                private_tag: c.private_tag.clone(),
                private_asset: c.private.name.clone(),
                private_asset_id: c.private.id,
            })
        })
        .collect();
    rep.planned = lines.len();
    rep.public_gone = copied.len() - lines.len();
    if !lines.is_empty() {
        rep.plan = Some(write_plan(&pctx, private_gh, o, &lines).await?);
    }

    // only now: the rows point at the private copies
    for c in &copied {
        let n = sqlx::query(
            "UPDATE docs.files SET mirror_repo = $7, mirror_tag = $8, mirror_asset = $9,
                    mirror_asset_id = $10, mirror_url = $11, mirror_sha256 = $3,
                    mirror_verified_at = now()
              WHERE doc_id = $1 AND lang = $2 AND sha256 = $3
                AND mirror_repo = $4 AND mirror_tag = $5 AND mirror_asset = $6
                AND mirror_verified_at IS NOT NULL AND mirror_sha256 = sha256",
        )
        .bind(&c.row.doc_id)
        .bind(&c.row.lang)
        .bind(&c.row.sha256)
        .bind(&o.public_repo)
        .bind(&c.row.mirror_tag)
        .bind(&c.row.mirror_asset)
        .bind(&o.private_repo)
        .bind(&c.private_tag)
        .bind(&c.private.name)
        .bind(i64::try_from(c.private.id).unwrap_or(i64::MAX))
        .bind(asset_url(&o.private_repo, &c.private_tag, &c.private.name))
        .execute(pool)
        .await?
        .rows_affected();
        if n == 1 {
            rep.repointed += 1;
        } else {
            rep.not_repointed += 1;
            tracing::warn!(doc = %c.row.doc_id, lang = %c.row.lang, "the row changed while it was copied; not re-pointed");
        }
    }
    let _ = std::fs::remove_dir_all(&o.work);
    rep.message = format!(
        "{} restricted PDFs: {} uploaded and {} already in {}, {} failed; plan {} with {} public \
         assets to delete ({} already gone); {} rows re-pointed, {} changed meanwhile",
        rep.files,
        rep.uploaded,
        rep.adopted,
        o.private_repo,
        rep.failed,
        rep.plan.as_deref().unwrap_or("-"),
        rep.planned,
        rep.public_gone,
        rep.repointed,
        rep.not_repointed
    );
    Ok(rep)
}

/// The assets of the public releases, listed once per tag (`None`: the
/// release does not exist).
#[derive(Default)]
struct PublicListing(HashMap<String, Option<Vec<Asset>>>);

impl PublicListing {
    async fn asset(&mut self, gh: &dyn Gh, tag: &str, name: &str) -> Result<Option<Asset>> {
        if !self.0.contains_key(tag) {
            let assets = match gh.release_by_tag(tag).await.map_err(gh_err)? {
                Some(rel) => Some(gh.list_assets(rel.id).await.map_err(gh_err)?),
                None => None,
            };
            self.0.insert(tag.to_owned(), assets);
        }
        Ok(self.0[tag]
            .as_ref()
            .and_then(|v| v.iter().find(|a| a.name == name).cloned()))
    }

    fn forget(&mut self, tag: &str, id: u64) {
        if let Some(Some(v)) = self.0.get_mut(tag) {
            v.retain(|a| a.id != id);
        }
    }
}

/// Copies one file to the private archive, verified. Returns it and whether
/// the private archive already had it.
#[allow(clippy::too_many_arguments)]
async fn copy_one(
    pctx: &Ctx<'_>,
    public_gh: &dyn Gh,
    public: &mut PublicListing,
    store: &dyn BlobStore,
    o: &RestrictOptions,
    r: &Row,
    private_tag: &str,
) -> Result<(Copied, bool)> {
    let name = pdf_name(&r.doc_id, &r.lang);
    let bytes = u64::try_from(r.bytes).context("negative byte count")?;
    ensure!(
        private_tag.starts_with(RESTRICTED_TAG_PREFIX),
        "{name}: {private_tag} is not a restricted release"
    );
    // the public asset as GitHub lists it now: it must be the bytes we hold
    let pub_asset = public
        .asset(public_gh, &r.mirror_tag, &r.mirror_asset)
        .await?;
    if let Some(a) = &pub_asset {
        ensure!(
            a.matches(&r.sha256, bytes),
            "{name}: the public asset {}/{} is not the recorded file (GitHub: {} bytes, {:?}); \
             not staged",
            r.mirror_tag,
            r.mirror_asset,
            a.size,
            a.digest
        );
    }
    // the bytes: the store's copy, else the public asset, checked either way
    let blob = blob_ref(&r.sha256, r.bytes)?;
    let mut local = None;
    if store.exists(Ns::Raw, &blob.key).await?
        && let Some(p) = store.local_path(Ns::Raw, &blob.key)
    {
        let (p2, want) = (p.clone(), r.sha256.clone());
        let (got, len) = tokio::task::spawn_blocking(move || sha_file(&p2)).await??;
        if got.eq_ignore_ascii_case(&want) && len == bytes {
            local = Some(p);
        } else {
            tracing::warn!(doc = %r.doc_id, lang = %r.lang, "the store's copy does not match; reading the public asset");
        }
    }
    let (path, downloaded) = match local {
        Some(p) => (p, false),
        None => {
            let Some(a) = &pub_asset else {
                bail!("{name}: not in the store, and the public asset is gone");
            };
            let dest = o.work.join(&name);
            download_file_verified(public_gh, a.id, &dest, &r.sha256, bytes).await?;
            (dest, true)
        }
    };
    let year = r.issued_on.year();
    let res = async {
        let rel = pctx
            .release(
                private_tag,
                &format!("Restricted gazettes, {year} (private)"),
                &restricted_release_notes(year),
            )
            .await?
            .context("release of the restricted PDFs")?;
        put_verified(pctx.gh, &rel, &name, &path, &r.sha256, bytes).await
    }
    .await;
    if downloaded {
        let _ = std::fs::remove_file(&path);
    }
    let (private, existed) = res?;
    Ok((
        Copied {
            row: r.clone(),
            private_tag: private_tag.to_owned(),
            private,
            public: pub_asset,
        },
        existed,
    ))
}

/// Uploads the plan under a name no asset of `restricted-plans` has yet and
/// returns the name.
async fn write_plan(
    pctx: &Ctx<'_>,
    private_gh: &dyn Gh,
    o: &RestrictOptions,
    lines: &[PlanLine],
) -> Result<String> {
    let rel = pctx
        .release(
            PLAN_RELEASE,
            "Deletion plans of restricted public assets (private)",
            "Private: each asset lists the public gazette-archive assets of restricted gazettes \
             (designation and freezing-order lists) that `lanka docs restrict --stage` copied here, \
             with their digests and private copies. `lanka docs restrict --delete-public --plan <asset>` \
             deletes exactly those, after re-checking each one.",
        )
        .await?
        .context("release of the deletion plans")?;
    let today = Utc::now().date_naive();
    let name = {
        let st = rel.lock().await;
        (1..)
            .map(|n| plan_name(today, n))
            .find(|n| !st.assets.contains_key(n))
            .unwrap_or_default()
    };
    let data = to_jsonl(lines)?;
    let sha = sha_hex(&data);
    let path = o.work.join(&name);
    std::fs::write(&path, &data)?;
    let res = put_verified(private_gh, &rel, &name, &path, &sha, data.len() as u64).await;
    let _ = std::fs::remove_file(&path);
    let (_, existed) = res.with_context(|| format!("uploading the deletion plan {name}"))?;
    ensure!(
        !existed,
        "{name} already existed in {PLAN_RELEASE}: refusing to treat it as this run's plan"
    );
    Ok(name)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DeleteReport {
    pub dry_run: bool,
    pub plan: String,
    pub lines: usize,
    pub deleted: usize,
    /// Dry run: would be deleted.
    pub would_delete: usize,
    /// Already gone from the public archive.
    pub gone: usize,
    /// Lines refused (left alone), with the reason.
    pub refused: usize,
    pub refusals: Vec<String>,
    pub message: String,
}

/// Deletes the public assets listed in the deletion plan `plan` (an asset of
/// the private release `restricted-plans`), each only after re-checking it
/// (see the module docs). IRREVERSIBLE outside a dry run.
pub async fn delete_public(
    pool: &PgPool,
    public_gh: &dyn Gh,
    private_gh: &dyn Gh,
    plan: &str,
    o: &RestrictOptions,
) -> Result<DeleteReport> {
    ensure!(
        plan.starts_with(PLAN_PREFIX)
            && plan.ends_with(".jsonl")
            && !plan.contains('/')
            && !plan.contains(".."),
        "{plan:?} is not a deletion plan name ({PLAN_PREFIX}YYYYMMDD.jsonl)"
    );
    ensure!(
        o.private_repo.trim() != o.public_repo.trim() && !o.private_repo.trim().is_empty(),
        "refusing private archive {:?}: it must be named, and not be the public archive",
        o.private_repo
    );
    ensure_private_repo(private_gh, &o.private_repo).await?;
    let lines = read_plan(private_gh, plan, &o.work).await?;
    let mut rep = DeleteReport {
        dry_run: o.dry_run,
        plan: plan.to_owned(),
        lines: lines.len(),
        ..DeleteReport::default()
    };
    let mut public = PublicListing::default();
    for l in &lines {
        match check_line(pool, public_gh, private_gh, &mut public, o, l).await? {
            Err(why) => {
                rep.refused += 1;
                let msg = format!("{} {} ({}/{}): {why}", l.doc_id, l.lang, l.tag, l.asset);
                eprintln!("restrict: REFUSED {msg}");
                rep.refusals.push(msg);
            }
            Ok(None) => rep.gone += 1,
            Ok(Some(id)) if o.dry_run => {
                let _ = id;
                rep.would_delete += 1;
            }
            Ok(Some(id)) => {
                public_gh.delete_asset(id).await.map_err(gh_err)?;
                public.forget(&l.tag, id);
                rep.deleted += 1;
                tracing::info!(doc = %l.doc_id, lang = %l.lang, tag = %l.tag, asset = %l.asset, "public restricted asset deleted");
            }
        }
    }
    rep.message = format!(
        "{}{}: {} lines, {} deleted{}, {} already gone, {} refused",
        if o.dry_run { "dry run " } else { "" },
        plan,
        rep.lines,
        rep.deleted,
        if o.dry_run {
            format!(" ({} would be)", rep.would_delete)
        } else {
            String::new()
        },
        rep.gone,
        rep.refused
    );
    Ok(rep)
}

/// Downloads the plan, checks it against GitHub's digest and parses it.
async fn read_plan(private_gh: &dyn Gh, plan: &str, work: &Path) -> Result<Vec<PlanLine>> {
    let rel = private_gh
        .release_by_tag(PLAN_RELEASE)
        .await
        .map_err(gh_err)?
        .with_context(|| format!("the private archive has no release {PLAN_RELEASE}"))?;
    let asset = private_gh
        .list_assets(rel.id)
        .await
        .map_err(gh_err)?
        .into_iter()
        .find(|a| a.name == plan)
        .with_context(|| format!("no plan {plan} in the release {PLAN_RELEASE}"))?;
    std::fs::create_dir_all(work)?;
    let path = work.join(plan);
    private_gh
        .download_asset(asset.id, &path)
        .await
        .map_err(gh_err)
        .with_context(|| format!("downloading the plan {plan}"))?;
    let data = std::fs::read(&path);
    let _ = std::fs::remove_file(&path);
    let data = data?;
    ensure!(
        asset.matches(&sha_hex(&data), data.len() as u64),
        "the plan {plan} does not match GitHub's digest of it: refusing it"
    );
    let text = std::str::from_utf8(&data).context("the plan is not UTF-8")?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, l)| {
            serde_json::from_str::<PlanLine>(l)
                .with_context(|| format!("{plan}: line {} is not a plan line", i + 1))
        })
        .collect()
}

/// `Ok(Ok(Some(id)))`: the public asset `id` may be deleted; `Ok(Ok(None))`:
/// it is already gone; `Ok(Err(why))`: refused. `Err`: GitHub or the database
/// did not answer (the run stops).
async fn check_line(
    pool: &PgPool,
    public_gh: &dyn Gh,
    private_gh: &dyn Gh,
    public: &mut PublicListing,
    o: &RestrictOptions,
    l: &PlanLine,
) -> Result<std::result::Result<Option<u64>, String>> {
    // the line itself: a public PDF of this gazette, copied to this private archive
    if l.repo != o.public_repo {
        return Ok(Err(format!(
            "names the repository {}, not the public archive {}",
            l.repo, o.public_repo
        )));
    }
    if l.private_repo != o.private_repo || l.private_repo == l.repo {
        return Ok(Err(format!(
            "its private copy is in {}, not in the private archive {}",
            l.private_repo, o.private_repo
        )));
    }
    if l.asset != pdf_name(&l.doc_id, &l.lang)
        || !l.tag.starts_with("gazettes-")
        || l.tag.starts_with(RESTRICTED_TAG_PREFIX)
    {
        return Ok(Err(
            "is not the gazette's PDF in a public PDF release".to_owned()
        ));
    }
    // the database: a restricted gazette, and no row on the public asset
    let kind: Option<Option<String>> =
        sqlx::query_scalar("SELECT kind FROM docs.documents WHERE doc_id = $1")
            .bind(&l.doc_id)
            .fetch_optional(pool)
            .await?;
    match kind.flatten() {
        Some(k) if RESTRICTED_KINDS.contains(&k.as_str()) => {}
        k => {
            return Ok(Err(format!(
                "the gazette is not of a restricted kind (kind {k:?})"
            )));
        }
    }
    let pointing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs.files
          WHERE mirror_repo = $1
            AND (mirror_asset_id = $2 OR (mirror_tag = $3 AND mirror_asset = $4))",
    )
    .bind(&l.repo)
    .bind(i64::try_from(l.asset_id).unwrap_or(i64::MAX))
    .bind(&l.tag)
    .bind(&l.asset)
    .fetch_one(pool)
    .await?;
    if pointing > 0 {
        return Ok(Err(
            "a row still points at this public asset (it was not re-pointed): run --stage again"
                .to_owned(),
        ));
    }
    // the private copy, as GitHub reports it now
    match private_gh.get_asset(l.private_asset_id).await {
        Ok(a) if a.name == l.private_asset && a.matches(&l.sha256, l.bytes) => {}
        Ok(a) => {
            return Ok(Err(format!(
                "the private copy {} is not the planned file (GitHub: {}, {} bytes, {:?})",
                l.private_asset_id, a.name, a.size, a.digest
            )));
        }
        Err(GhError::NotFound) => {
            return Ok(Err(format!(
                "the private copy {} is gone",
                l.private_asset_id
            )));
        }
        Err(e) => return Err(gh_err(e)),
    }
    // the public asset: still the planned one
    let Some(a) = public.asset(public_gh, &l.tag, &l.asset).await? else {
        return Ok(Ok(None));
    };
    if a.id != l.asset_id {
        return Ok(Err(format!(
            "the public asset now has the id {} (planned {}): a different upload, not in the plan",
            a.id, l.asset_id
        )));
    }
    if !a.matches(&l.sha256, l.bytes) {
        return Ok(Err(format!(
            "the public asset's digest changed since the plan (GitHub: {} bytes, {:?})",
            a.size, a.digest
        )));
    }
    Ok(Ok(Some(a.id)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_names_are_dated_and_numbered() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 23).expect("date");
        assert_eq!(plan_name(d, 1), "restricted-public-assets-20261223.jsonl");
        assert_eq!(plan_name(d, 2), "restricted-public-assets-20261223-2.jsonl");
    }
}

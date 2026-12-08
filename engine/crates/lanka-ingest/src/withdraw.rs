//! `lanka dataset withdraw | restore` (migration 0032): stop serving a
//! published dataset without deleting anything.
//!
//! Withdrawing sets `catalog.datasets.withdrawn_*`, logs the action in
//! `catalog.dataset_withdrawals`, drops the dataset's rows from the disposable
//! projection `serve.area_latest` and sends `NOTIFY lanka_release`, so every
//! server swaps its catalogue at once (the 5-minute safety refresh catches a
//! missed notification). Serving reads the live flag: the dataset, its
//! indicators, every tileset that contains it and every stored analysis that
//! read it leave all listings, and a direct request answers 410 Gone with the
//! reason. Release maps, versions, observations, features and archived source
//! files are untouched, so `restore` brings the same release state back.
//!
//! # Published files
//!
//! nginx serves `/dl/(datasets|releases|tiles)/…` straight from the store
//! (`infra/v2/nginx/lanka-v2.conf`), without asking the engine. Withdrawing
//! therefore also *moves* the files that carry only this dataset out of those
//! subtrees, to `withheld/<dataset>/<original path>` in the same store (outside
//! every `/dl` alias): one atomic `rename` each, never a copy, never a delete.
//!
//! - `tiles/<tileset>/` (every build) when no dataset that is not withdrawn is
//!   in the tileset's current build;
//! - of a tileset still shared with a live dataset, the older builds that
//!   contained this dataset (the current build stays: it carries the others'
//!   data too, so the report warns that it serves this dataset until rebuilt;
//!   the tile planner leaves withdrawn datasets out, and re-running the
//!   withdrawal after the rebuild withholds the old build);
//! - `datasets/<dataset>/` (the export distributions), when present.
//!
//! `releases/<data_version>/` holds release-wide files (manifest, catalogue,
//! packs) with no per-dataset subtree: nothing there is moved. Grid layers
//! live under `grids/`, which nginx does not publish: the server stops
//! mapping a withdrawn dataset's layers instead (they answer 410).
//!
//! The moves run before the catalogue changes. When one fails, the ones
//! before it are undone in reverse order; when an undo fails too, the error
//! names where every path is. A database error after the moves undoes them
//! the same way. Tile builds publish under the same `lanka-release` lock
//! (`lanka_export::tiles::publish_lock`) and re-check the withdrawal there,
//! so no build carrying the dataset lands behind a withdrawal.
//!
//! A store that holds none of the dataset's tileset builds the database
//! knows of (neither published nor withheld) is refused as the wrong store,
//! unless `--no-files` says to change the catalogue only.
//!
//! `restore` moves everything under `withheld/<dataset>/` back to its original
//! path, merging into a directory that was recreated meanwhile and refusing a
//! file that exists at both places. Both commands are idempotent and can be
//! re-run on every machine that holds a copy of the store (the database state
//! may arrive there by a dump): a re-run moves what is still in place and
//! records only the files it moved. Every move is checked before the first
//! one is made; `--dry-run` reports them and changes nothing.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};

/// The store subtrees nginx publishes under `/dl/`.
pub const PUBLISHED: [&str; 3] = ["datasets", "releases", "tiles"];
/// Where a withdrawn dataset's files wait, under the store root: outside
/// every `/dl` alias.
pub const WITHHELD: &str = "withheld";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Withdraw,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveState {
    /// Moved by this run.
    Moved,
    /// `--dry-run`: would be moved.
    WouldMove,
    /// Already at its destination (an earlier run moved it).
    AlreadyMoved,
}

/// How a command treats the store.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Report what would change; change nothing.
    pub dry_run: bool,
    /// Change the catalogue only: plan and move no file (`--no-files`).
    pub no_files: bool,
}

/// One file or directory moved between the published store and `withheld/`.
/// Paths are relative to the store root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Move {
    pub from: String,
    pub to: String,
    pub state: MoveState,
}

/// A tileset that also carries datasets that are not withdrawn: its current
/// build is not moved, so `/dl/tiles/<id>/` still serves the withdrawn
/// dataset's features until the tileset is rebuilt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedTileset {
    pub id: String,
    /// The current build, still published.
    pub path: String,
    /// The datasets in it that are not withdrawn.
    pub with: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub dataset_id: String,
    pub action: Action,
    pub dry_run: bool,
    /// The blob store the files were looked for in.
    pub store: String,
    /// `--no-files`: no file was planned or moved.
    pub no_files: bool,
    /// The dataset was already in the requested state: only files were
    /// (re)moved, the catalogue was not changed.
    pub already: bool,
    /// The current release's version of the dataset, if any (kept either way).
    pub current_dsv: Option<String>,
    /// Tilesets whose current build contains the dataset: not served while it
    /// is withdrawn.
    pub tilesets: Vec<String>,
    /// Files moved out of (withdraw) or back into (restore) the published store.
    pub files: Vec<Move>,
    /// Tilesets shared with live datasets (withdraw), or restored tilesets
    /// whose current build carries another withdrawn dataset (restore).
    pub shared_tilesets: Vec<SharedTileset>,
    /// What the operator must still do (a shared tileset to rebuild).
    pub warnings: Vec<String>,
    /// `serve.area_latest` rows removed (withdraw) or written (restore).
    pub area_latest_rows: i64,
    pub by: String,
    pub reason: Option<String>,
    pub at: Option<DateTime<Utc>>,
}

#[derive(sqlx::FromRow)]
struct State {
    key: i32,
    withdrawn_at: Option<DateTime<Utc>>,
    withdrawn_reason: Option<String>,
}

async fn lock_state(conn: &mut PgConnection, id: &str) -> Result<State> {
    // Serialise with release trains, which refresh serve.area_latest.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('lanka-release'))")
        .execute(&mut *conn)
        .await?;
    let st: Option<State> = sqlx::query_as(
        "SELECT key, withdrawn_at, withdrawn_reason FROM catalog.datasets WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    st.with_context(|| format!("no dataset {id:?} in catalog.datasets"))
}

async fn context(conn: &mut PgConnection, id: &str) -> Result<(Option<String>, Vec<String>)> {
    let dsv: Option<String> =
        sqlx::query_scalar("SELECT dsv FROM data.current_versions WHERE dataset_id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    let tilesets: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM geo.current_tilesets WHERE $1 = ANY (dataset_ids) ORDER BY id",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok((dsv, tilesets))
}

/// A single path segment (a dataset or tileset id) that is safe to join.
fn segment(s: &str) -> Result<&str> {
    ensure!(
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "unsafe path segment {s:?}"
    );
    Ok(s)
}

/// A relative store path `ns/a/b` of a published namespace, checked.
fn published_path(p: &str) -> Result<&str> {
    let mut parts = p.split('/');
    let ns = parts.next().unwrap_or_default();
    ensure!(
        PUBLISHED.contains(&ns),
        "{p:?} is not under a published subtree"
    );
    for s in parts {
        segment(s).with_context(|| format!("store path {p:?}"))?;
    }
    Ok(p)
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

fn store_root(store: &Path) -> Result<PathBuf> {
    ensure!(
        store.is_dir(),
        "the blob store {} does not exist (LANKA_STORE_DIR / --store-dir): no file could be withheld or restored",
        store.display()
    );
    Ok(store.to_owned())
}

/// Moves `from` → `to` (relative to `root`), as planned: checked first by the
/// caller, so a conflict here means the store changed under us.
fn rename(root: &Path, from: &str, to: &str) -> Result<()> {
    let (src, dst) = (root.join(from), root.join(to));
    ensure!(
        !exists(&dst),
        "{} appeared during the move; nothing overwritten",
        dst.display()
    );
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::rename(&src, &dst).with_context(|| {
        format!(
            "moving {} to {} (an atomic rename: the store must be one filesystem)",
            src.display(),
            dst.display()
        )
    })
}

/// Moves one path (`root`, from, to): [`rename`], or a test's stand-in.
type Mover<'a> = &'a mut dyn FnMut(&Path, &str, &str) -> Result<()>;

fn run_moves(root: &Path, moves: &mut [Move]) -> Result<()> {
    run_moves_with(root, moves, &mut rename)
}

/// Runs the planned moves in order. When one fails, the moves made before it
/// are undone (in reverse order) and the error says so; when an undo fails
/// too, the error lists where every planned path is now.
fn run_moves_with(root: &Path, moves: &mut [Move], mv: Mover<'_>) -> Result<()> {
    for i in 0..moves.len() {
        if moves[i].state != MoveState::WouldMove {
            continue;
        }
        if let Err(e) = mv(root, &moves[i].from, &moves[i].to) {
            let failed = format!(
                "moving {} to {} in the store {}",
                moves[i].from,
                moves[i].to,
                root.display()
            );
            return Err(match undo_with(root, moves, mv) {
                Ok(n) => e.context(format!(
                    "{failed} failed; the {n} move(s) made before it were undone: every file is where it was"
                )),
                Err(where_) => e.context(format!("{failed} failed, and undoing failed too: {where_}")),
            });
        }
        moves[i].state = MoveState::Moved;
    }
    Ok(())
}

/// Moves back every `Moved` entry, last first (each becomes `WouldMove`
/// again). `Ok(n)`: all `n` undone. `Err`: where every planned path is now.
fn undo_with(root: &Path, moves: &mut [Move], mv: Mover<'_>) -> Result<usize, String> {
    let mut n = 0;
    let mut stuck = Vec::new();
    for m in moves
        .iter_mut()
        .rev()
        .filter(|m| m.state == MoveState::Moved)
    {
        match mv(root, &m.to, &m.from) {
            Ok(()) => {
                m.state = MoveState::WouldMove;
                n += 1;
            }
            Err(e) => stuck.push(format!("{e:#}")),
        }
    }
    if stuck.is_empty() {
        return Ok(n);
    }
    let at: Vec<String> = moves
        .iter()
        .map(|m| match m.state {
            MoveState::Moved => format!("{} is at {} (not moved back)", m.from, m.to),
            MoveState::AlreadyMoved => {
                format!("{} is at {} (moved by an earlier run)", m.from, m.to)
            }
            MoveState::WouldMove => format!("{} is in place", m.from),
        })
        .collect();
    Err(format!(
        "{}; in the store {}: {} — move them by hand, or re-run the command",
        stuck.join("; "),
        root.display(),
        at.join(", ")
    ))
}

/// Runs the database part `db` after the moves; when it fails, undoes the
/// moves so the store matches the unchanged catalogue.
async fn after_moves<T>(
    root: &Path,
    moves: &mut [Move],
    db: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    match db.await {
        Ok(v) => Ok(v),
        Err(e) => Err(match undo_with(root, moves, &mut rename) {
            Ok(n) => e.context(format!(
                "the catalogue was not changed; the {n} file move(s) were undone"
            )),
            Err(where_) => e.context(format!(
                "the catalogue was not changed, and undoing the file moves failed: {where_}"
            )),
        }),
    }
}

/// `rel` → `withheld/<id>/rel`, or already there; `None` when neither exists.
/// Both existing is a conflict: the caller stops before moving anything.
fn plan_out(root: &Path, id: &str, rel: &str) -> Result<Option<Move>> {
    let to = format!("{WITHHELD}/{id}/{rel}");
    let (src, dst) = (exists(&root.join(rel)), exists(&root.join(&to)));
    let state = match (src, dst) {
        (true, false) => MoveState::WouldMove,
        (false, true) => MoveState::AlreadyMoved,
        (false, false) => return Ok(None),
        (true, true) => bail!(
            "both {rel} and {to} exist in the store {}: resolve by hand (nothing was moved)",
            root.display()
        ),
    };
    Ok(Some(Move {
        from: rel.to_owned(),
        to,
        state,
    }))
}

#[derive(sqlx::FromRow)]
struct TilesetRow {
    id: String,
    path: String,
    current: bool,
    /// Datasets of the tileset's current build that are not withdrawn and
    /// are not this one.
    live_others: Vec<String>,
}

/// What withdrawing `id` moves out of the published store, and the tilesets
/// it cannot move because live datasets share them.
async fn plan_withdraw(
    conn: &mut PgConnection,
    root: &Path,
    id: &str,
) -> Result<(Vec<Move>, Vec<SharedTileset>)> {
    let id = segment(id)?;
    // every build (path) that ever contained the dataset, with its tileset's
    // current build and the live datasets in that current build
    let rows: Vec<TilesetRow> = sqlx::query_as(
        "SELECT DISTINCT t.id, t.path, t.path = c.path AS current,
                coalesce(ARRAY(SELECT o FROM unnest(c.dataset_ids) o
                                JOIN catalog.datasets d ON d.id = o
                               WHERE o <> $1 AND d.withdrawn_at IS NULL ORDER BY o), '{}') AS live_others
           FROM geo.tilesets t JOIN geo.current_tilesets c ON c.id = t.id
          WHERE $1 = ANY (t.dataset_ids)
          ORDER BY t.id, t.path",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut moves = Vec::new();
    let mut shared: Vec<SharedTileset> = Vec::new();
    let mut ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    ids.dedup();
    for tid in ids {
        let tid = segment(tid)?;
        let builds: Vec<&TilesetRow> = rows.iter().filter(|r| r.id == tid).collect();
        let live = builds
            .first()
            .map(|r| r.live_others.clone())
            .unwrap_or_default();
        if live.is_empty() {
            // the tileset carries no live dataset: withhold it whole
            moves.extend(plan_out(root, id, &format!("tiles/{tid}"))?);
            continue;
        }
        let current: String =
            sqlx::query_scalar("SELECT path FROM geo.current_tilesets WHERE id = $1")
                .bind(tid)
                .fetch_one(&mut *conn)
                .await?;
        if builds.iter().any(|r| r.current) {
            shared.push(SharedTileset {
                id: tid.to_owned(),
                path: current.clone(),
                with: live,
            });
        }
        for b in builds.iter().filter(|b| !b.current) {
            let rel = published_path(&b.path)?;
            ensure!(
                rel.starts_with(&format!("tiles/{tid}/")),
                "tileset {tid} build at {rel:?} is outside tiles/{tid}/"
            );
            moves.extend(plan_out(root, id, rel)?);
        }
    }
    moves.extend(plan_out(root, id, &format!("datasets/{id}"))?);
    Ok((moves, shared))
}

/// What restoring `id` moves back: every entry under `withheld/<id>/<ns>/`
/// to `<ns>/…`; into an existing directory entry by entry. A file at both
/// places is a conflict.
fn plan_restore(root: &Path, id: &str) -> Result<Vec<Move>> {
    fn walk(root: &Path, held: &str, rel: &str, out: &mut Vec<Move>) -> Result<()> {
        let (src, dst) = (root.join(held), root.join(rel));
        if !exists(&dst) {
            out.push(Move {
                from: held.to_owned(),
                to: rel.to_owned(),
                state: MoveState::WouldMove,
            });
            return Ok(());
        }
        let both_dirs = src.symlink_metadata()?.is_dir() && dst.symlink_metadata()?.is_dir();
        ensure!(
            both_dirs,
            "both {held} and {rel} exist in the store {}: resolve by hand (nothing was moved)",
            root.display()
        );
        let mut names: Vec<String> = std::fs::read_dir(&src)
            .with_context(|| format!("reading {}", src.display()))?
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<_>>()?;
        names.sort();
        for n in names {
            walk(root, &format!("{held}/{n}"), &format!("{rel}/{n}"), out)?;
        }
        Ok(())
    }
    let id = segment(id)?;
    let mut out = Vec::new();
    for ns in PUBLISHED {
        let held = format!("{WITHHELD}/{id}/{ns}");
        let Ok(entries) = std::fs::read_dir(root.join(&held)) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<std::io::Result<_>>()?;
        names.sort();
        for n in names {
            walk(root, &format!("{held}/{n}"), &format!("{ns}/{n}"), &mut out)?;
        }
    }
    Ok(out)
}

/// Removes the directories a restore emptied under `withheld/<id>/`
/// (`remove_dir` only: a directory that still holds anything stays).
fn prune_empty(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                prune_empty(&e.path());
            }
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// The history's `files`: every path this run moved, and those an earlier
/// run had moved already (`"already": true`), so each entry is complete.
fn moved_json(files: &[Move]) -> serde_json::Value {
    serde_json::Value::Array(
        files
            .iter()
            .filter_map(|m| match m.state {
                MoveState::Moved => Some(serde_json::json!({"from": m.from, "to": m.to})),
                MoveState::AlreadyMoved => {
                    Some(serde_json::json!({"from": m.from, "to": m.to, "already": true}))
                }
                MoveState::WouldMove => None,
            })
            .collect(),
    )
}

async fn log(
    conn: &mut PgConnection,
    id: &str,
    action: &str,
    reason: Option<&str>,
    by: &str,
    at: DateTime<Utc>,
    files: &[Move],
) -> Result<()> {
    sqlx::query(
        "INSERT INTO catalog.dataset_withdrawals (dataset_id, action, reason, actor, at, files)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(action)
    .bind(reason)
    .bind(by)
    .bind(at)
    .bind(moved_json(files))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn shared_warnings(id: &str, shared: &[SharedTileset]) -> Vec<String> {
    shared
        .iter()
        .map(|t| {
            format!(
                "tileset {} is shared with {}: its current build {} still serves {id}'s features \
                 under /dl/tiles/{}/ until it is rebuilt (`lanka tiles build --tileset {}`, which \
                 leaves withdrawn datasets out); then run `lanka dataset withdraw {id}` again to \
                 withhold the old build",
                t.id,
                t.with.join(", "),
                t.path,
                t.id,
                t.id
            )
        })
        .collect()
}

/// Errors when the database knows tileset builds that carry `id` but none
/// of them is in the store under `root`, published or withheld: the command
/// was given the wrong store directory, and moving nothing would look like
/// success.
async fn check_store(conn: &mut PgConnection, root: &Path, id: &str) -> Result<()> {
    let paths: Vec<String> = sqlx::query_scalar(
        "SELECT path FROM geo.tilesets WHERE $1 = ANY (dataset_ids) ORDER BY path",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let held = root.join(WITHHELD).join(id);
    let found = paths
        .iter()
        .any(|p| exists(&root.join(p)) || exists(&held.join(p)));
    ensure!(
        paths.is_empty() || found,
        "the database knows {} tileset build(s) of {id} ({}), but none is in the store {} \
         (published or under {WITHHELD}/{id}/): is it the wrong store directory \
         (LANKA_STORE_DIR / --store-dir)? Nothing was changed; pass --no-files to change \
         the catalogue only",
        paths.len(),
        paths.join(", "),
        root.display()
    );
    Ok(())
}

/// Tilesets a restore puts back whole whose current build also carries
/// another withdrawn dataset: `/dl/tiles/<id>/` serves that dataset's
/// features again until the tileset is rebuilt.
async fn restored_shared(
    conn: &mut PgConnection,
    id: &str,
    files: &[Move],
) -> Result<Vec<SharedTileset>> {
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for m in files {
        let Some(rest) = m.to.strip_prefix("tiles/") else {
            continue;
        };
        let tid = rest.split('/').next().unwrap_or_default();
        if seen.contains(&tid) {
            continue;
        }
        seen.push(tid);
        let row: Option<(String, Vec<String>)> = sqlx::query_as(
            "SELECT c.path,
                    coalesce(ARRAY(SELECT o FROM unnest(c.dataset_ids) o
                                    JOIN catalog.datasets d ON d.id = o
                                   WHERE o <> $1 AND d.withdrawn_at IS NOT NULL ORDER BY o), '{}')
               FROM geo.current_tilesets c WHERE c.id = $2",
        )
        .bind(id)
        .bind(tid)
        .fetch_optional(&mut *conn)
        .await?;
        let Some((path, others)) = row else { continue };
        // only when this restore brings the current build back
        let brings_current = files
            .iter()
            .any(|f| f.to == path || f.to == format!("tiles/{tid}"));
        if brings_current && !others.is_empty() {
            out.push(SharedTileset {
                id: tid.to_owned(),
                path,
                with: others,
            });
        }
    }
    Ok(out)
}

fn restore_warnings(id: &str, shared: &[SharedTileset]) -> Vec<String> {
    shared
        .iter()
        .map(|t| {
            let ds = t.with.join(", ");
            format!(
                "tileset {} also carries withdrawn {ds}: restoring {id} puts its current build {} \
                 back under /dl/tiles/{}/, which serves {ds}'s features until it is rebuilt \
                 (`lanka tiles build --tileset {}`, which leaves withdrawn datasets out); then run \
                 `lanka dataset withdraw` for {ds} again to withhold the old build",
                t.id, t.path, t.id, t.id
            )
        })
        .collect()
}

/// Withdraws dataset `id`: it is no longer listed or served (410 Gone), and
/// its own published files move to `withheld/<id>/` under `store`.
/// Re-running on a withdrawn dataset only withholds what is still published.
/// `dry_run` reports what would change and changes nothing.
pub async fn withdraw(
    pool: &PgPool,
    store: &Path,
    id: &str,
    reason: &str,
    by: &str,
    dry_run: bool,
) -> Result<Report> {
    let opts = Options {
        dry_run,
        no_files: false,
    };
    withdraw_with(pool, store, id, reason, by, opts).await
}

/// [`withdraw`] with every [`Options`].
#[allow(clippy::too_many_lines)]
pub async fn withdraw_with(
    pool: &PgPool,
    store: &Path,
    id: &str,
    reason: &str,
    by: &str,
    opts: Options,
) -> Result<Report> {
    let reason = reason.trim();
    ensure!(!reason.is_empty(), "a withdrawal needs a --reason");
    ensure!(!by.trim().is_empty(), "a withdrawal needs --by");
    let root = if opts.no_files {
        store.to_owned()
    } else {
        store_root(store)?
    };
    let mut tx = pool.begin().await?;
    let st = lock_state(&mut tx, id).await?;
    let (current_dsv, tilesets) = context(&mut tx, id).await?;
    let (files, shared) = if opts.no_files {
        (Vec::new(), Vec::new())
    } else {
        check_store(&mut tx, &root, id).await?;
        plan_withdraw(&mut tx, &root, id).await?
    };
    let already = st.withdrawn_at.is_some();
    let mut report = Report {
        dataset_id: id.to_owned(),
        action: Action::Withdraw,
        dry_run: opts.dry_run,
        store: root.display().to_string(),
        no_files: opts.no_files,
        already,
        current_dsv,
        tilesets,
        files,
        warnings: shared_warnings(id, &shared),
        shared_tilesets: shared,
        area_latest_rows: 0,
        by: by.to_owned(),
        reason: Some(if already {
            st.withdrawn_reason.clone().unwrap_or_default()
        } else {
            reason.to_owned()
        }),
        at: st.withdrawn_at,
    };
    if opts.dry_run {
        if !already {
            report.area_latest_rows =
                sqlx::query_scalar("SELECT count(*) FROM serve.area_latest WHERE dataset_key = $1")
                    .bind(st.key)
                    .fetch_one(&mut *tx)
                    .await?;
        }
        tx.rollback().await?;
        return Ok(report);
    }
    // files first, under the lock: a failure undoes them and leaves the
    // catalogue as it was; a re-run finds what is already moved
    run_moves(&root, &mut report.files)?;
    let files = report.files.clone();
    let key = st.key;
    let db = async move {
        if already {
            if files.iter().any(|m| m.state == MoveState::Moved) {
                let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
                    .fetch_one(&mut *tx)
                    .await?;
                log(&mut tx, id, "files", None, by, now, &files).await?;
            }
            tx.commit().await?;
            return Ok((None, 0));
        }
        let at: DateTime<Utc> = sqlx::query_scalar(
            "UPDATE catalog.datasets SET withdrawn_at = now(), withdrawn_by = $2, withdrawn_reason = $3
              WHERE id = $1 RETURNING withdrawn_at",
        )
        .bind(id)
        .bind(by)
        .bind(reason)
        .fetch_one(&mut *tx)
        .await?;
        log(&mut tx, id, "withdraw", Some(reason), by, at, &files).await?;
        let removed = sqlx::query("DELETE FROM serve.area_latest WHERE dataset_key = $1")
            .bind(key)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        sqlx::query("SELECT pg_notify('lanka_release', 'dataset-withdraw')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((Some(at), i64::try_from(removed).unwrap_or(i64::MAX)))
    };
    let (at, rows) = after_moves(&root, &mut report.files, db).await?;
    if at.is_some() {
        report.at = at;
    }
    report.area_latest_rows = rows;
    Ok(report)
}

/// Restores a withdrawn dataset: listed and served again from the current
/// release, exactly as before the withdrawal, its withheld files moved back.
/// On a dataset that is not withdrawn it only moves back files still
/// withheld (a store that missed the restore), and errors when there are none.
pub async fn restore(
    pool: &PgPool,
    store: &Path,
    id: &str,
    reason: Option<&str>,
    by: &str,
    dry_run: bool,
) -> Result<Report> {
    let opts = Options {
        dry_run,
        no_files: false,
    };
    restore_with(pool, store, id, reason, by, opts).await
}

/// [`restore`] with every [`Options`].
#[allow(clippy::too_many_lines)]
pub async fn restore_with(
    pool: &PgPool,
    store: &Path,
    id: &str,
    reason: Option<&str>,
    by: &str,
    opts: Options,
) -> Result<Report> {
    ensure!(!by.trim().is_empty(), "a restore needs --by");
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let root = if opts.no_files {
        store.to_owned()
    } else {
        store_root(store)?
    };
    let mut tx = pool.begin().await?;
    let st = lock_state(&mut tx, id).await?;
    let files = if opts.no_files {
        Vec::new()
    } else {
        check_store(&mut tx, &root, id).await?;
        plan_restore(&root, id)?
    };
    let already = st.withdrawn_at.is_none();
    if already && files.is_empty() {
        bail!("dataset {id:?} is not withdrawn");
    }
    let (current_dsv, tilesets) = context(&mut tx, id).await?;
    let shared = restored_shared(&mut tx, id, &files).await?;
    let mut report = Report {
        dataset_id: id.to_owned(),
        action: Action::Restore,
        dry_run: opts.dry_run,
        store: root.display().to_string(),
        no_files: opts.no_files,
        already,
        current_dsv,
        tilesets,
        files,
        warnings: restore_warnings(id, &shared),
        shared_tilesets: shared,
        area_latest_rows: 0,
        by: by.to_owned(),
        reason: reason.map(str::to_owned),
        at: None,
    };
    if opts.dry_run {
        tx.rollback().await?;
        return Ok(report);
    }
    run_moves(&root, &mut report.files)?;
    let files = report.files.clone();
    let db = async move {
        let at: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
            .fetch_one(&mut *tx)
            .await?;
        if already {
            log(&mut tx, id, "files", reason, by, at, &files).await?;
            tx.commit().await?;
            return Ok((at, 0));
        }
        sqlx::query(
            "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
              WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        log(&mut tx, id, "restore", reason, by, at, &files).await?;
        // Only indicator datasets have a serving projection (as in the train).
        let rows: i64 = sqlx::query_scalar(
            "SELECT coalesce(sum(serve.refresh_area_latest(c.dataset_key, c.seq)), 0)::int8
               FROM data.current_versions c JOIN catalog.datasets d ON d.id = c.dataset_id
              WHERE c.dataset_id = $1 AND d.kind = 'indicators'",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query("SELECT pg_notify('lanka_release', 'dataset-restore')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((at, rows))
    };
    let (at, rows) = after_moves(&root, &mut report.files, db).await?;
    if !opts.no_files {
        prune_empty(&root.join(WITHHELD).join(id));
    }
    report.at = Some(at);
    report.area_latest_rows = rows;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lanka-withhold-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("store");
        d
    }

    fn put(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, body).expect("write");
    }

    #[test]
    fn segments_and_paths_are_checked() {
        assert!(segment("lk-metro-proposed-lines").is_ok());
        for bad in ["", ".", "..", "a/b", "a b", "../x"] {
            assert!(segment(bad).is_err(), "{bad:?}");
        }
        assert!(published_path("tiles/x/0123456789abcdef.pmtiles").is_ok());
        assert!(published_path("raw/ab/cd").is_err());
        assert!(published_path("tiles/../raw").is_err());
    }

    #[test]
    fn a_planned_move_is_idempotent_and_refuses_a_conflict() {
        let root = store("plan");
        put(&root, "datasets/ds/dsv_1/data.csv", "a");
        let m = plan_out(&root, "ds", "datasets/ds")
            .expect("plan")
            .expect("move");
        assert_eq!(
            (m.from.as_str(), m.to.as_str(), m.state),
            (
                "datasets/ds",
                "withheld/ds/datasets/ds",
                MoveState::WouldMove
            )
        );
        let mut ms = vec![m];
        run_moves(&root, &mut ms).expect("move");
        assert_eq!(ms[0].state, MoveState::Moved);
        assert!(!exists(&root.join("datasets/ds")));
        assert_eq!(
            std::fs::read_to_string(root.join("withheld/ds/datasets/ds/dsv_1/data.csv"))
                .expect("read"),
            "a"
        );
        // again: already moved, nothing to do
        let again = plan_out(&root, "ds", "datasets/ds")
            .expect("plan")
            .expect("move");
        assert_eq!(again.state, MoveState::AlreadyMoved);
        // neither place: nothing
        assert!(plan_out(&root, "ds", "tiles/ds").expect("plan").is_none());
        // both places: refused
        put(&root, "datasets/ds/dsv_2/data.csv", "b");
        assert!(plan_out(&root, "ds", "datasets/ds").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_merges_into_a_recreated_directory_and_refuses_a_clash() {
        let root = store("restore");
        // tileset x withheld whole, one old build of shared tileset y
        put(&root, "withheld/ds/tiles/x/1111111111111111.pmtiles", "x1");
        put(
            &root,
            "withheld/ds/tiles/y/2222222222222222.pmtiles",
            "y-old",
        );
        put(&root, "tiles/y/3333333333333333.pmtiles", "y-new");
        let mut ms = plan_restore(&root, "ds").expect("plan");
        let pairs: Vec<(&str, &str)> = ms
            .iter()
            .map(|m| (m.from.as_str(), m.to.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("withheld/ds/tiles/x", "tiles/x"),
                (
                    "withheld/ds/tiles/y/2222222222222222.pmtiles",
                    "tiles/y/2222222222222222.pmtiles"
                ),
            ]
        );
        run_moves(&root, &mut ms).expect("restore");
        prune_empty(&root.join("withheld/ds"));
        assert!(
            !exists(&root.join("withheld/ds")),
            "emptied withheld dir removed"
        );
        for (p, body) in [
            ("tiles/x/1111111111111111.pmtiles", "x1"),
            ("tiles/y/2222222222222222.pmtiles", "y-old"),
            ("tiles/y/3333333333333333.pmtiles", "y-new"),
        ] {
            assert_eq!(std::fs::read_to_string(root.join(p)).expect("read"), body);
        }
        assert!(plan_restore(&root, "ds").expect("plan").is_empty());
        // a file at both places is refused before anything moves
        put(
            &root,
            "withheld/ds/tiles/x/1111111111111111.pmtiles",
            "x1 again",
        );
        assert!(plan_restore(&root, "ds").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Five planned moves (one already made by an earlier run among them).
    fn five(root: &Path) -> Vec<Move> {
        let mut ms = Vec::new();
        for i in 1..=5 {
            put(root, &format!("tiles/t{i}/000000000000000{i}.pmtiles"), "x");
            ms.push(
                plan_out(root, "ds", &format!("tiles/t{i}"))
                    .expect("plan")
                    .expect("move"),
            );
        }
        ms
    }

    #[test]
    fn a_failed_move_undoes_the_moves_before_it() {
        let root = store("undo");
        let mut ms = five(&root);
        let mut calls = 0;
        let mut mv = |r: &Path, from: &str, to: &str| -> Result<()> {
            calls += 1;
            if calls == 3 {
                bail!("injected failure");
            }
            rename(r, from, to)
        };
        let e = run_moves_with(&root, &mut ms, &mut mv).expect_err("3rd move fails");
        let msg = format!("{e:#}");
        assert!(
            msg.contains("moving tiles/t3 to withheld/ds/tiles/t3")
                && msg.contains("the 2 move(s) made before it were undone")
                && msg.contains("injected failure"),
            "{msg}"
        );
        // 3 forward calls, then 2 undo calls (t2 first, then t1)
        assert_eq!(calls, 5);
        for i in 1..=5 {
            assert!(exists(&root.join(format!("tiles/t{i}"))), "t{i} in place");
            assert!(!exists(&root.join(format!("withheld/ds/tiles/t{i}"))));
        }
        assert!(ms.iter().all(|m| m.state == MoveState::WouldMove), "{ms:?}");
        // and a clean re-run moves all five
        run_moves(&root, &mut ms).expect("re-run");
        assert!(ms.iter().all(|m| m.state == MoveState::Moved));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_undo_says_where_every_path_is() {
        let root = store("undo-fails");
        // t1 was moved by an earlier run
        put(&root, "withheld/ds/tiles/t0/0.pmtiles", "x");
        let mut ms = vec![
            plan_out(&root, "ds", "tiles/t0")
                .expect("plan")
                .expect("move"),
        ];
        ms.extend(five(&root));
        assert_eq!(ms[0].state, MoveState::AlreadyMoved);
        let mut calls = 0;
        let mut mv = |r: &Path, from: &str, to: &str| -> Result<()> {
            calls += 1;
            // the 3rd move fails, and so does undoing the 2nd (the first undo)
            if calls == 3 || calls == 4 {
                bail!("injected failure {calls}");
            }
            rename(r, from, to)
        };
        let e = run_moves_with(&root, &mut ms, &mut mv).expect_err("fails");
        let msg = format!("{e:#}");
        for want in [
            "undoing failed too",
            "injected failure 4",
            "tiles/t0 is at withheld/ds/tiles/t0 (moved by an earlier run)",
            "tiles/t2 is at withheld/ds/tiles/t2 (not moved back)",
            "tiles/t1 is in place",
            "tiles/t3 is in place",
            "tiles/t5 is in place",
            root.display().to_string().as_str(),
        ] {
            assert!(msg.contains(want), "{want:?} not in {msg}");
        }
        assert!(exists(&root.join("withheld/ds/tiles/t2")));
        assert!(exists(&root.join("tiles/t1")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_history_records_moves_already_made() {
        let ms = vec![
            Move {
                from: "a".into(),
                to: "withheld/ds/a".into(),
                state: MoveState::Moved,
            },
            Move {
                from: "b".into(),
                to: "withheld/ds/b".into(),
                state: MoveState::AlreadyMoved,
            },
            Move {
                from: "c".into(),
                to: "withheld/ds/c".into(),
                state: MoveState::WouldMove,
            },
        ];
        assert_eq!(
            moved_json(&ms),
            serde_json::json!([
                {"from": "a", "to": "withheld/ds/a"},
                {"from": "b", "to": "withheld/ds/b", "already": true},
            ])
        );
    }

    #[test]
    fn restore_refuses_a_withheld_directory_over_a_published_file() {
        let root = store("restore-kind");
        // withheld/ds/tiles/z is a directory, tiles/z a file: not mergeable
        put(&root, "withheld/ds/tiles/z/1111111111111111.pmtiles", "z");
        put(&root, "tiles/z", "a file");
        let e = plan_restore(&root, "ds").expect_err("clash");
        assert!(format!("{e:#}").contains("resolve by hand"), "{e:#}");
        // and a withheld file over a published directory
        let root2 = store("restore-kind2");
        put(&root2, "withheld/ds/tiles/z", "a file");
        put(&root2, "tiles/z/1111111111111111.pmtiles", "z");
        let e = plan_restore(&root2, "ds").expect_err("clash");
        assert!(format!("{e:#}").contains("resolve by hand"), "{e:#}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&root2);
    }
}

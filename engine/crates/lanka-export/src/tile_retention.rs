//! Retention of old tile builds (`lanka tiles prune`, and after every
//! worker `tiles` job): every build leaves its file
//! (`tiles/<id>/<sha16>.pmtiles`) and its `geo.tilesets` row behind, so
//! without this the store grows by a tileset's size on every rebuild.
//!
//! For each tileset the current build (the newest, what `geo.current_tilesets`
//! serves) is always kept, then the [`Retention::keep_previous`] builds before
//! it, then every build superseded less than [`Retention::grace`] ago: a build
//! stops being referenced only when the last cached copy of a document that
//! names it has expired. Those documents are `/v2/tiles` and
//! `/v2/tiles/{id}.json` (`max-age=300, stale-while-revalidate=86400`, so a
//! browser or CDN may use a copy for up to a day and five minutes;
//! nginx's proxy cache keeps entries 7 days, `inactive=7d`, and may serve
//! them stale while the API is down). The grace is never shorter than
//! [`MIN_GRACE`] whatever the settings say; the default is 7 days. The files
//! themselves (`/dl/tiles/…`, `max-age=31536000, immutable`) are named by
//! content: a cached copy never comes back to the server.
//!
//! A build's age here is the time since it was *superseded* (the next newer
//! build's `built_at`), not since it was built.
//!
//! Safety: everything runs in one transaction under the `lanka-release`
//! advisory lock that publishing a build and `lanka dataset withdraw |
//! restore` take, so no build becomes current, and no file moves, while old
//! ones are removed. A build is never removed when it is current; a build of
//! a tileset that carries a withdrawn dataset is left to withdraw/restore;
//! a file is deleted only when no remaining `geo.tilesets` row names it (by
//! its resolved path, so a `..` spelling or a symlink is no way around it) and
//! its canonical path is a regular file inside the store's canonical
//! `tiles/` directory (no `..`, no symlink out). A dry run reports the same
//! and writes nothing.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use lanka_store::{BlobStore, Ns};
use serde::Serialize;
use sqlx::PgPool;

/// The longest a cached `/v2/tiles` or TileJSON may still name a build:
/// `max-age=300` + `stale-while-revalidate=86400` (lanka-server's
/// `CACHE_FLOATING` and the TileJSON's `CACHE_TILE`).
pub const MIN_GRACE: std::time::Duration = std::time::Duration::from_secs(300 + 86_400);

/// How many old builds are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Retention {
    /// Builds kept before the current one, whatever their age (default 1).
    pub keep_previous: u32,
    /// Builds superseded more recently than this are kept (default 7 days,
    /// never less than [`MIN_GRACE`]).
    #[serde(serialize_with = "secs")]
    pub grace: std::time::Duration,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn secs<S: serde::Serializer>(d: &std::time::Duration, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u64(d.as_secs())
}

impl Default for Retention {
    fn default() -> Self {
        Self::new(1, std::time::Duration::from_secs(7 * 86_400))
    }
}

impl Retention {
    /// The grace is raised to [`MIN_GRACE`] when shorter.
    #[must_use]
    pub fn new(keep_previous: u32, grace: std::time::Duration) -> Self {
        Self {
            keep_previous,
            grace: grace.max(MIN_GRACE),
        }
    }

    /// `LANKA_TILES_KEEP_PREVIOUS` (default 1) and `LANKA_TILES_KEEP_DAYS`
    /// (default 7; at least [`MIN_GRACE`]); unset, empty or invalid values
    /// take the default.
    #[must_use]
    pub fn from_env() -> Self {
        Self::from_values(
            std::env::var("LANKA_TILES_KEEP_PREVIOUS").ok().as_deref(),
            std::env::var("LANKA_TILES_KEEP_DAYS").ok().as_deref(),
        )
    }

    fn from_values(previous: Option<&str>, days: Option<&str>) -> Self {
        let d = Self::default();
        let previous = previous
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|n| *n <= 1000)
            .unwrap_or(d.keep_previous);
        let grace = days
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|n| *n <= 3650)
            .map_or(d.grace, |n| std::time::Duration::from_secs(n * 86_400));
        Self::new(previous, grace)
    }
}

/// `LANKA_TILES_PRUNE` (default on): `0`, `false`, `off` or `no` stop the
/// worker from pruning after its tile builds (`lanka tiles prune` still
/// works).
#[must_use]
pub fn enabled_from_env() -> bool {
    !std::env::var("LANKA_TILES_PRUNE")
        .is_ok_and(|v| matches!(v.trim(), "0" | "false" | "off" | "no"))
}

/// One build, as the prune reads it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct BuildRow {
    pub id: String,
    pub sha16: String,
    pub path: String,
    pub bytes: i64,
    pub built_at: DateTime<Utc>,
    /// One of its datasets is withdrawn.
    pub withdrawn: bool,
}

/// Why a build is kept, or that it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Current,
    Previous,
    Grace,
    Withdrawn,
    Prune,
}

/// The verdict on each build of one tileset, `builds` newest first (the
/// order of `geo.current_tilesets`: `built_at DESC, sha16`). Also returns
/// when each was superseded (`None` for the current one).
#[must_use]
pub fn verdicts(
    builds: &[BuildRow],
    now: DateTime<Utc>,
    r: &Retention,
) -> Vec<(Verdict, Option<DateTime<Utc>>)> {
    let grace = Duration::from_std(r.grace).unwrap_or(Duration::MAX);
    builds
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let superseded = i.checked_sub(1).map(|j| builds[j].built_at);
            let v = match superseded {
                None => Verdict::Current,
                Some(_) if i <= r.keep_previous as usize => Verdict::Previous,
                Some(s) if now.signed_duration_since(s) < grace => Verdict::Grace,
                Some(_) if b.withdrawn => Verdict::Withdrawn,
                Some(_) => Verdict::Prune,
            };
            (v, superseded)
        })
        .collect()
}

/// What happened to a removed build's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOutcome {
    /// Deleted (or, in a dry run, would be).
    Deleted,
    /// Already gone; only the row is removed.
    Missing,
    /// Another remaining row names the same file: kept.
    Referenced,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pruned {
    pub id: String,
    pub sha16: String,
    pub path: String,
    pub built_at: DateTime<Utc>,
    pub superseded_at: Option<DateTime<Utc>>,
    /// Bytes on disk freed (0 unless the file is deleted).
    pub bytes: u64,
    pub file: FileOutcome,
}

/// A build the retention would remove but that is left alone.
#[derive(Debug, Clone, Serialize)]
pub struct Refused {
    pub id: String,
    pub sha16: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub retention: Retention,
    /// Rows read (every build of every tileset).
    pub builds: usize,
    /// Builds kept by the retention (current, previous, grace, withdrawn).
    pub kept: usize,
    pub pruned: Vec<Pruned>,
    pub refused: Vec<Refused>,
    /// Sum of [`Pruned::bytes`] (would be freed, in a dry run).
    pub bytes_freed: u64,
}

/// The canonical path of a build's file when it is a regular file inside
/// `tiles_dir` (canonical), `Ok(None)` when there is no file at all, and an
/// error naming why it is refused otherwise.
fn file_inside(root: &Path, tiles_dir: &Path, rel: &str) -> Result<Option<PathBuf>> {
    anyhow::ensure!(
        rel.starts_with("tiles/") && rel.ends_with(".pmtiles"),
        "not a tiles/…/*.pmtiles path"
    );
    let p = root.join(rel);
    match p.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // nothing there: but a `..` path could name a missing file
            // anywhere, so the lexical form must still be inside
            anyhow::ensure!(
                rel.split('/')
                    .all(|s| !s.is_empty() && s != "." && s != ".."),
                "path is outside the tiles directory"
            );
            return Ok(None);
        }
        Err(e) => return Err(e).with_context(|| format!("reading {}", p.display())),
        Ok(_) => {}
    }
    let c = p
        .canonicalize()
        .with_context(|| format!("resolving {}", p.display()))?;
    anyhow::ensure!(
        c.starts_with(tiles_dir) && c != tiles_dir,
        "path resolves outside the tiles directory ({})",
        c.display()
    );
    anyhow::ensure!(c.is_file(), "not a regular file");
    Ok(Some(c))
}

/// Removes the old builds the retention does not keep (see the module
/// documentation); `dry_run` reports them and changes nothing.
#[allow(clippy::too_many_lines)]
pub async fn prune(
    pool: &PgPool,
    store: &dyn BlobStore,
    r: &Retention,
    dry_run: bool,
) -> Result<PruneReport> {
    let root = store
        .local_root()
        .context("tiles need a local store")?
        .to_path_buf();
    let tiles_dir = root.join(Ns::Tile.dir());
    let tiles_canon = match tiles_dir.canonicalize() {
        Ok(c) => Some(c),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("resolving {}", tiles_dir.display())),
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('lanka-release'))")
        .execute(&mut *tx)
        .await?;
    let rows: Vec<BuildRow> = sqlx::query_as(
        "SELECT t.id, t.sha16, t.path, t.bytes, t.built_at,
                EXISTS (SELECT 1 FROM catalog.datasets d
                         WHERE d.id = ANY (t.dataset_ids) AND d.withdrawn_at IS NOT NULL) AS withdrawn
           FROM geo.tilesets t
          ORDER BY t.id, t.built_at DESC, t.sha16",
    )
    .fetch_all(&mut *tx)
    .await?;
    let now: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await?;
    let mut report = PruneReport {
        dry_run,
        retention: *r,
        builds: rows.len(),
        kept: 0,
        pruned: Vec::new(),
        refused: Vec::new(),
        bytes_freed: 0,
    };
    // the builds that go (with when they were superseded)
    let mut going: Vec<(&BuildRow, Option<DateTime<Utc>>)> = Vec::new();
    let mut start = 0;
    while start < rows.len() {
        let end = rows[start..]
            .iter()
            .position(|b| b.id != rows[start].id)
            .map_or(rows.len(), |n| start + n);
        let group = &rows[start..end];
        for (b, (v, sup)) in group.iter().zip(verdicts(group, now, r)) {
            if v == Verdict::Prune {
                going.push((b, sup));
            } else {
                report.kept += 1;
            }
        }
        start = end;
    }
    let is_going = |b: &BuildRow| {
        going
            .iter()
            .any(|(g, _)| g.id == b.id && g.sha16 == b.sha16)
    };
    // The files the remaining rows name, resolved: a going row may name one
    // of them by another spelling (`tiles/x/../a/…`) or through a symlink
    // inside `tiles/`, and comparing the text alone would delete it.
    let kept_files: std::collections::HashSet<PathBuf> = rows
        .iter()
        .filter(|o| !is_going(o))
        .filter_map(|o| root.join(&o.path).canonicalize().ok())
        .collect();
    // the files to delete, decided before anything is written
    let mut files: Vec<PathBuf> = Vec::new();
    let mut rows_out: Vec<(&str, &str)> = Vec::new();
    for (b, sup) in &going {
        let same_text = rows.iter().any(|o| !is_going(o) && o.path == b.path);
        let file = if same_text {
            Ok(None)
        } else {
            match &tiles_canon {
                Some(t) => file_inside(&root, t, &b.path),
                // no tiles directory: no file can be there, but the path
                // must still be one
                None => file_inside(&root, &tiles_dir, &b.path).map(|_| None),
            }
        };
        let file = match file {
            Ok(f) => f,
            Err(e) => {
                report.refused.push(Refused {
                    id: b.id.clone(),
                    sha16: b.sha16.clone(),
                    path: b.path.clone(),
                    reason: format!("{e:#}"),
                });
                report.kept += 1;
                continue;
            }
        };
        let referenced = same_text || file.as_ref().is_some_and(|f| kept_files.contains(f));
        let file = if referenced { None } else { file };
        let (outcome, bytes) = match (&file, referenced) {
            (_, true) => (FileOutcome::Referenced, 0),
            (None, false) => (FileOutcome::Missing, 0),
            (Some(f), false) => (FileOutcome::Deleted, std::fs::metadata(f)?.len()),
        };
        if let Some(f) = file {
            // the same file twice (two going rows naming it) is deleted once
            if !files.contains(&f) {
                files.push(f);
                report.bytes_freed += bytes;
            }
        }
        rows_out.push((&b.id, &b.sha16));
        report.pruned.push(Pruned {
            id: b.id.clone(),
            sha16: b.sha16.clone(),
            path: b.path.clone(),
            built_at: b.built_at,
            superseded_at: *sup,
            bytes,
            file: outcome,
        });
    }
    if dry_run || rows_out.is_empty() {
        tx.rollback().await?;
        return Ok(report);
    }
    let (ids, shas): (Vec<String>, Vec<String>) = rows_out
        .iter()
        .map(|(i, s)| ((*i).to_owned(), (*s).to_owned()))
        .unzip();
    let n = sqlx::query(
        "DELETE FROM geo.tilesets t USING unnest($1::text[], $2::text[]) AS g(id, sha16)
          WHERE t.id = g.id AND t.sha16 = g.sha16",
    )
    .bind(&ids)
    .bind(&shas)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    anyhow::ensure!(
        n == rows_out.len() as u64,
        "removed {n} tileset rows, expected {}",
        rows_out.len()
    );
    // The files go while the lock is held, so no build can publish the same
    // content name in between; a failure here rolls the rows back (their
    // files may be gone: a non-current row without a file is harmless and
    // the next prune removes it).
    for f in &files {
        match tokio::fs::remove_file(f).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("deleting {}", f.display())),
        }
    }
    tx.commit().await?;
    for p in &report.pruned {
        tracing::info!(tileset = %p.id, sha16 = %p.sha16, bytes = p.bytes, file = ?p.file, "old tile build removed");
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, sha: &str, days_ago: i64, now: DateTime<Utc>) -> BuildRow {
        BuildRow {
            id: id.into(),
            sha16: sha.into(),
            path: format!("tiles/{id}/{sha}.pmtiles"),
            bytes: 1,
            built_at: now - Duration::days(days_ago),
            withdrawn: false,
        }
    }

    #[test]
    fn keeps_the_current_the_previous_and_the_recently_superseded() {
        let now = Utc::now();
        let r = Retention::default();
        // built 30, 20, 10, 3 and 1 days ago; current = 1 day ago
        let b = vec![
            row("t", "e", 1, now),
            row("t", "d", 3, now),
            row("t", "c", 10, now),
            row("t", "b", 20, now),
            row("t", "a", 30, now),
        ];
        let v: Vec<Verdict> = verdicts(&b, now, &r).into_iter().map(|x| x.0).collect();
        // d: previous; c: superseded 3 days ago (by d) → grace;
        // b: superseded 10 days ago → prune; a: 20 days → prune
        assert_eq!(
            v,
            vec![
                Verdict::Current,
                Verdict::Previous,
                Verdict::Grace,
                Verdict::Prune,
                Verdict::Prune
            ]
        );
        // the age is since superseded, not since built
        let sup = verdicts(&b, now, &r)[2].1.expect("superseded");
        assert_eq!(sup, b[1].built_at);
        // keep_previous 0: only the grace keeps old builds
        let r0 = Retention::new(0, std::time::Duration::from_secs(7 * 86_400));
        let v: Vec<Verdict> = verdicts(&b, now, &r0).into_iter().map(|x| x.0).collect();
        assert_eq!(v[1], Verdict::Grace);
        // one build alone is current, never pruned
        assert_eq!(verdicts(&b[4..], now, &r0)[0].0, Verdict::Current);
        // a withdrawn build is left to withdraw/restore
        let mut w = b.clone();
        w[4].withdrawn = true;
        assert_eq!(verdicts(&w, now, &r)[4].0, Verdict::Withdrawn);
    }

    #[test]
    fn the_grace_is_never_shorter_than_the_pointer_caches() {
        assert_eq!(
            Retention::new(1, std::time::Duration::ZERO).grace,
            MIN_GRACE
        );
        let r = Retention::from_values(None, None);
        assert_eq!(r, Retention::default());
        assert_eq!(r.keep_previous, 1);
        assert_eq!(r.grace.as_secs(), 7 * 86_400);
        let r = Retention::from_values(Some(" 3 "), Some("14"));
        assert_eq!((r.keep_previous, r.grace.as_secs()), (3, 14 * 86_400));
        // 0 days is raised to the minimum; junk falls back
        assert_eq!(
            Retention::from_values(Some("0"), Some("0")).grace,
            MIN_GRACE
        );
        assert_eq!(Retention::from_values(Some("0"), None).keep_previous, 0);
        let r = Retention::from_values(Some("x"), Some("-1"));
        assert_eq!(r, Retention::default());
    }

    #[test]
    fn a_file_is_deleted_only_inside_the_tiles_directory() {
        let root = std::env::temp_dir().join(format!("lanka-retention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tiles/t")).expect("tiles");
        std::fs::create_dir_all(root.join("outside")).expect("outside");
        std::fs::write(root.join("tiles/t/a.pmtiles"), b"a").expect("a");
        std::fs::write(root.join("outside/x.pmtiles"), b"x").expect("x");
        std::os::unix::fs::symlink(
            root.join("outside/x.pmtiles"),
            root.join("tiles/t/l.pmtiles"),
        )
        .expect("symlink");
        let tiles = root.join("tiles").canonicalize().expect("canon");
        let ok = file_inside(&root, &tiles, "tiles/t/a.pmtiles").expect("inside");
        assert_eq!(ok, Some(tiles.join("t/a.pmtiles")));
        assert_eq!(
            file_inside(&root, &tiles, "tiles/t/gone.pmtiles").expect("missing"),
            None
        );
        for bad in [
            "tiles/../outside/x.pmtiles",
            "tiles/t/l.pmtiles",
            "outside/x.pmtiles",
            "/etc/passwd",
            "tiles/t",
            "tiles/../tiles/t/../../outside/missing.pmtiles",
        ] {
            assert!(file_inside(&root, &tiles, bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}

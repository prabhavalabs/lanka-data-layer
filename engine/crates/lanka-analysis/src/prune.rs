//! Stored results whose files are gone (`lanka ops prune-analyses`).
//!
//! A result is published by its `analysis.results` row, and its bytes live in
//! the blob store (`analysis/<id>/result.json` and `outputs/<output>.json`).
//! A server rebuilt from the archive gets the rows back with the database
//! snapshot but not the files, which are a cache and are not archived.
//! [`Engine::get`](crate::Engine::get) trusts the row and reads the file, so
//! such a result errors on every request; and [`Engine::run`](crate::Engine::run)
//! only computes when no row is stored. Deleting the row (its
//! `analysis.result_inputs` go with it, `ON DELETE CASCADE`) puts the result
//! back to "not stored": the next request for it computes it again under the
//! same id (the fingerprint depends only on the resolved inputs and the
//! method), and stores row and files together.
//!
//! Deleting is guarded: a wrong store (an unset or mistyped `LANKA_STORE_DIR`
//! against a database whose files are elsewhere) would make every row look
//! missing. Without `force` the prune refuses, deleting nothing, when the
//! store has no `analysis/` directory (or an empty one) or when more than
//! [`MAX_SHARE_PERCENT`]% of the rows would go. A rebuild into a new store,
//! where every file is missing by design, passes `force`.

use std::path::Path;

use anyhow::{Result, bail};
use lanka_store::{FsStore, Ns};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;

/// Without `force`, a prune that would delete more than this share of the
/// rows is refused.
pub const MAX_SHARE_PERCENT: usize = 10;

#[derive(Debug, Default, Serialize)]
pub struct PruneReport {
    /// Rows looked at.
    pub checked: usize,
    /// Results with a missing file (`result.json` or a listed output).
    pub missing: Vec<String>,
    /// Rows deleted (0 with `dry_run`).
    pub deleted: u64,
    /// Why a run without `force` refuses to delete (also set with `dry_run`,
    /// to say what a real run would do).
    pub refusal: Option<String>,
}

/// Why deleting `missing` of `checked` rows needs `force`, if it does.
fn refusal(
    checked: usize,
    missing: usize,
    analysis_dir: &Path,
    dir_has_entries: bool,
) -> Option<String> {
    if missing == 0 {
        return None;
    }
    if !dir_has_entries {
        return Some(format!(
            "{} is missing or empty, so all {missing} of {checked} stored result(s) look missing: \
             is the store (--store-dir / LANKA_STORE_DIR) the one this database's files are in? \
             After a rebuild into a new store, pass --force",
            analysis_dir.display()
        ));
    }
    if missing * 100 > checked * MAX_SHARE_PERCENT {
        return Some(format!(
            "{missing} of {checked} stored result(s) have files missing under {}, more than \
             {MAX_SHARE_PERCENT}%: check the store (--store-dir / LANKA_STORE_DIR), or pass --force",
            analysis_dir.display()
        ));
    }
    None
}

/// The store keys a stored result needs: its document and every listed output.
fn keys(id: &str, outputs: &Value) -> Vec<String> {
    let mut k = vec![format!("{id}/result.json")];
    if let Some(list) = outputs.as_array() {
        for o in list {
            if let Some(oid) = o["id"].as_str() {
                k.push(format!("{id}/outputs/{oid}.json"));
            }
        }
    }
    k
}

/// Deletes the `analysis.results` rows (all states, pinned or not) whose
/// files are not under `store_root`, so they are computed again on the next
/// request. With `dry_run` only reports them. Without `force` it deletes
/// nothing and errors when the store's `analysis/` directory is missing or
/// empty, or when more than [`MAX_SHARE_PERCENT`]% of the rows would go.
pub async fn prune_missing(
    pool: &PgPool,
    store_root: &Path,
    dry_run: bool,
    force: bool,
) -> Result<PruneReport> {
    let store = FsStore::new(store_root);
    let rows: Vec<(String, Value)> =
        sqlx::query_as("SELECT id, outputs FROM analysis.results ORDER BY id")
            .fetch_all(pool)
            .await?;
    let mut report = PruneReport {
        checked: rows.len(),
        ..PruneReport::default()
    };
    for (id, outputs) in &rows {
        let mut gone = false;
        for key in keys(id, outputs) {
            let p = store.path(Ns::Analysis, &key)?;
            if !tokio::fs::try_exists(&p).await.unwrap_or(false) {
                gone = true;
                break;
            }
        }
        if gone {
            report.missing.push(id.clone());
        }
    }
    let analysis_dir = store_root.join(Ns::Analysis.dir());
    let dir_has_entries = match std::fs::read_dir(&analysis_dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => false,
    };
    report.refusal = refusal(
        report.checked,
        report.missing.len(),
        &analysis_dir,
        dir_has_entries,
    );
    if !dry_run
        && !force
        && let Some(why) = &report.refusal
    {
        bail!("refusing to delete stored analysis results: {why}");
    }
    if !dry_run && !report.missing.is_empty() {
        report.deleted = sqlx::query("DELETE FROM analysis.results WHERE id = ANY($1)")
            .bind(&report.missing)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::{keys, refusal};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn a_missing_store_or_a_large_share_needs_force() {
        let d = Path::new("/s/analysis");
        assert_eq!(refusal(5, 0, d, false), None, "nothing to delete");
        assert!(refusal(5, 5, d, false).is_some(), "no analysis/ directory");
        assert!(
            refusal(100, 1, d, false).is_some(),
            "empty analysis/ directory"
        );
        assert_eq!(refusal(100, 10, d, true), None, "10% is allowed");
        assert!(refusal(100, 11, d, true).is_some(), "11% is not");
        assert!(refusal(3, 3, d, true).is_some(), "all of them is not");
    }

    #[test]
    fn a_result_needs_its_document_and_every_listed_output() {
        assert_eq!(
            keys(
                "an_1",
                &json!([{"id": "frame"}, {"id": "chart"}, {"kind": "x"}])
            ),
            vec![
                "an_1/result.json",
                "an_1/outputs/frame.json",
                "an_1/outputs/chart.json"
            ]
        );
        assert_eq!(keys("an_2", &json!([])), vec!["an_2/result.json"]);
    }
}

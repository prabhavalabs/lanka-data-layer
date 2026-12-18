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

use std::path::Path;

use anyhow::Result;
use lanka_store::{FsStore, Ns};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;

#[derive(Debug, Default, Serialize)]
pub struct PruneReport {
    /// Rows looked at.
    pub checked: usize,
    /// Results with a missing file (`result.json` or a listed output).
    pub missing: Vec<String>,
    /// Rows deleted (0 with `dry_run`).
    pub deleted: u64,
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
/// request. With `dry_run` only reports them.
pub async fn prune_missing(pool: &PgPool, store_root: &Path, dry_run: bool) -> Result<PruneReport> {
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
    use super::keys;
    use serde_json::json;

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

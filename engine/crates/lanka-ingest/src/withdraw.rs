//! `lanka dataset withdraw | restore` (migration 0032): stop serving a
//! published dataset without deleting anything.
//!
//! Withdrawing sets `catalog.datasets.withdrawn_*`, logs the action in
//! `catalog.dataset_withdrawals`, drops the dataset's rows from the disposable
//! projection `serve.area_latest` and sends `NOTIFY lanka_release`, so every
//! server swaps its catalogue at once (the 5-minute safety refresh catches a
//! missed notification). Serving reads the live flag: the dataset, its
//! indicators and every tileset that contains it leave all listings, and a
//! direct request answers 410 Gone with the reason. Release maps, versions,
//! observations, features, exports and archived source files are untouched,
//! so `restore` brings the same release state back.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Withdraw,
    Restore,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub dataset_id: String,
    pub action: Action,
    pub dry_run: bool,
    /// The current release's version of the dataset, if any (kept either way).
    pub current_dsv: Option<String>,
    /// Tilesets that contain the dataset: withdrawn ones are not served.
    pub tilesets: Vec<String>,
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

/// Withdraws dataset `id`: it is no longer listed or served (410 Gone).
/// `dry_run` reports what would change and changes nothing.
pub async fn withdraw(
    pool: &PgPool,
    id: &str,
    reason: &str,
    by: &str,
    dry_run: bool,
) -> Result<Report> {
    let reason = reason.trim();
    ensure!(!reason.is_empty(), "a withdrawal needs a --reason");
    ensure!(!by.trim().is_empty(), "a withdrawal needs --by");
    let mut tx = pool.begin().await?;
    let st = lock_state(&mut tx, id).await?;
    if let Some(at) = st.withdrawn_at {
        bail!(
            "dataset {id:?} is already withdrawn (since {at}: {}); `lanka dataset restore {id}` first",
            st.withdrawn_reason.unwrap_or_default()
        );
    }
    let (current_dsv, tilesets) = context(&mut tx, id).await?;
    let mut report = Report {
        dataset_id: id.to_owned(),
        action: Action::Withdraw,
        dry_run,
        current_dsv,
        tilesets,
        area_latest_rows: 0,
        by: by.to_owned(),
        reason: Some(reason.to_owned()),
        at: None,
    };
    if dry_run {
        report.area_latest_rows =
            sqlx::query_scalar("SELECT count(*) FROM serve.area_latest WHERE dataset_key = $1")
                .bind(st.key)
                .fetch_one(&mut *tx)
                .await?;
        tx.rollback().await?;
        return Ok(report);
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
    sqlx::query(
        "INSERT INTO catalog.dataset_withdrawals (dataset_id, action, reason, actor, at)
         VALUES ($1, 'withdraw', $2, $3, $4)",
    )
    .bind(id)
    .bind(reason)
    .bind(by)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    let removed = sqlx::query("DELETE FROM serve.area_latest WHERE dataset_key = $1")
        .bind(st.key)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    report.area_latest_rows = i64::try_from(removed).unwrap_or(i64::MAX);
    sqlx::query("SELECT pg_notify('lanka_release', 'dataset-withdraw')")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    report.at = Some(at);
    Ok(report)
}

/// Restores a withdrawn dataset: listed and served again from the current
/// release, exactly as before the withdrawal.
pub async fn restore(
    pool: &PgPool,
    id: &str,
    reason: Option<&str>,
    by: &str,
    dry_run: bool,
) -> Result<Report> {
    ensure!(!by.trim().is_empty(), "a restore needs --by");
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let mut tx = pool.begin().await?;
    let st = lock_state(&mut tx, id).await?;
    if st.withdrawn_at.is_none() {
        bail!("dataset {id:?} is not withdrawn");
    }
    let (current_dsv, tilesets) = context(&mut tx, id).await?;
    let mut report = Report {
        dataset_id: id.to_owned(),
        action: Action::Restore,
        dry_run,
        current_dsv,
        tilesets,
        area_latest_rows: 0,
        by: by.to_owned(),
        reason: reason.map(str::to_owned),
        at: None,
    };
    if dry_run {
        tx.rollback().await?;
        return Ok(report);
    }
    let at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE catalog.datasets SET withdrawn_at = NULL, withdrawn_by = NULL, withdrawn_reason = NULL
          WHERE id = $1 RETURNING now()",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO catalog.dataset_withdrawals (dataset_id, action, reason, actor, at)
         VALUES ($1, 'restore', $2, $3, $4)",
    )
    .bind(id)
    .bind(reason)
    .bind(by)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    // Only indicator datasets have a serving projection (as in the train).
    report.area_latest_rows = sqlx::query_scalar(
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
    report.at = Some(at);
    Ok(report)
}

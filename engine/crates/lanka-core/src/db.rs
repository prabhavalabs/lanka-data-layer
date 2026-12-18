//! Postgres pool construction and embedded migrations.

use std::time::Duration;

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, PgPool};

/// Migrations from `engine/migrations`, embedded at compile time.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, Clone, Copy)]
pub enum PoolRole {
    /// Read path (server, CLI queries): bounded statements, larger pool.
    Api,
    /// Ingestion / maintenance (CLI): no statement timeout, small pool.
    Ingest,
    /// `lanka worker`: like `Ingest`, sized for the leader session, the job
    /// listener and two sessions (job lock + run lock) per running job.
    Worker,
}

/// How long a connection may sit idle in the pool before it is closed and
/// handed back to Postgres. Short so a burst's extra connections do not stay
/// open after it; `min_connections` are kept regardless.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

impl PoolRole {
    /// The default pool size for the role. `Api` is 16: one connection is
    /// held for the catalog `LISTEN`, and every request query borrows one for
    /// the length of that statement only (5 s `statement_timeout`), so 15
    /// serve concurrent queries; two `serve` instances overlap during a
    /// blue/green switch.
    #[must_use]
    pub const fn default_max_connections(self) -> u32 {
        match self {
            Self::Api | Self::Worker => 16,
            Self::Ingest => 8,
        }
    }

    /// The environment setting that overrides the role's pool size. One per
    /// role, so a CLI run inside the worker container (`compose.sh run
    /// worker lanka …`) keeps the ingest default instead of the worker's.
    #[must_use]
    pub const fn pool_max_env(self) -> &'static str {
        match self {
            Self::Api => "LANKA_API_POOL_MAX",
            Self::Ingest => "LANKA_INGEST_POOL_MAX",
            Self::Worker => "LANKA_WORKER_POOL_MAX",
        }
    }
}

/// The pool size for `role`: its `LANKA_*_POOL_MAX` setting when set, else
/// the role's default. Compose sets these per service (07 §9.2): the sum over
/// every process, with `serve` doubled during a blue/green switch, must stay
/// under Postgres `max_connections`. A value that is not a positive integer
/// is a configuration error.
pub fn max_connections(role: PoolRole) -> Result<u32, sqlx::Error> {
    parse_pool_max(std::env::var(role.pool_max_env()).ok().as_deref(), role)
}

fn parse_pool_max(raw: Option<&str>, role: PoolRole) -> Result<u32, sqlx::Error> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(role.default_max_connections()),
        Some(v) => match v.parse::<u32>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(sqlx::Error::Configuration(
                format!("{}={v:?}: expected a positive integer", role.pool_max_env()).into(),
            )),
        },
    }
}

/// Connects a pool tuned for `role`. Prepared statements are cached per
/// connection by sqlx (every query in this crate uses bind parameters).
pub async fn connect(url: &str, role: PoolRole) -> Result<PgPool, sqlx::Error> {
    // The API binds dataset keys as constants; a custom plan per execution
    // keeps partition pruning at plan time (05 §7).
    let (app, timeout, plans, slow) = match role {
        PoolRole::Api => (
            "lanka-api",
            "5s",
            "force_custom_plan",
            Duration::from_millis(250),
        ),
        PoolRole::Ingest => ("lanka-ingest", "0", "auto", Duration::from_secs(300)),
        PoolRole::Worker => ("lanka-worker", "0", "auto", Duration::from_secs(300)),
    };
    let max = max_connections(role)?;
    let min = if matches!(role, PoolRole::Api) {
        2.min(max)
    } else {
        0
    };
    let opts: PgConnectOptions = url
        .parse::<PgConnectOptions>()?
        .application_name(app)
        .statement_cache_capacity(256)
        .options([
            ("statement_timeout", timeout),
            ("timezone", "UTC"),
            ("plan_cache_mode", plans),
        ])
        .log_slow_statements(tracing::log::LevelFilter::Warn, slow);
    PgPoolOptions::new()
        .max_connections(max)
        .min_connections(min)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(IDLE_TIMEOUT)
        .connect_with(opts)
        .await
}

/// Applies pending migrations, then re-applies ownership and grants
/// (`ops.apply_grants`, migration 0004; `app.apply_grants`, migration 0009;
/// `analysis.apply_grants`, migration 0012; `docs.apply_grants`, migration 0016; `civic.apply_grants`, migration 0018)
/// so objects created by any migration belong to `lanka_owner` and are
/// visible to the application roles.
/// Run by the migration (admin) role, never by `lanka_api`/`lanka_ingest`.
pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    MIGRATOR.run(pool).await?;
    // The data plane first, then the app plane (migration 0009, WP-28), then
    // the analysis schema (migration 0012, WP-29), then the documents archive
    // (migration 0016), then the civic record (migration 0018).
    for f in [
        "ops.apply_grants()",
        "app.apply_grants()",
        "analysis.apply_grants()",
        "docs.apply_grants()",
        "civic.apply_grants()",
    ] {
        let has: bool = sqlx::query_scalar("SELECT to_regprocedure($1) IS NOT NULL")
            .bind(f)
            .fetch_one(pool)
            .await?;
        if has {
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SELECT {f}")))
                .execute(pool)
                .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_max_defaults_per_role() {
        assert_eq!(parse_pool_max(None, PoolRole::Api).ok(), Some(16));
        assert_eq!(parse_pool_max(None, PoolRole::Worker).ok(), Some(16));
        assert_eq!(parse_pool_max(None, PoolRole::Ingest).ok(), Some(8));
        assert_eq!(parse_pool_max(Some("  "), PoolRole::Api).ok(), Some(16));
    }

    #[test]
    fn pool_max_override_and_rejects() {
        assert_eq!(parse_pool_max(Some("24"), PoolRole::Api).ok(), Some(24));
        assert_eq!(parse_pool_max(Some(" 4 "), PoolRole::Ingest).ok(), Some(4));
        for bad in ["0", "-1", "lots", "1.5"] {
            assert!(
                matches!(
                    parse_pool_max(Some(bad), PoolRole::Api),
                    Err(sqlx::Error::Configuration(_))
                ),
                "{bad}"
            );
        }
    }
}

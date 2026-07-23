//! Company OS Postgres ledger bootstrap.

use crate::runtime_policy::is_production_app_env;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

/// Connect the Company OS ledger and run migrations when configured.
pub async fn connect_optional() -> anyhow::Result<Option<PgPool>> {
    let run_migrations = !matches!(
        std::env::var("HSM_COMPANY_OS_AUTO_MIGRATE")
            .unwrap_or_else(|_| "1".to_string())
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "false" | "no" | "off"
    );
    connect_optional_with_migrations(run_migrations).await
}

/// Connect to Company OS Postgres and explicitly choose whether this process
/// applies ledger migrations.
pub async fn connect_optional_with_migrations(
    run_migrations: bool,
) -> anyhow::Result<Option<PgPool>> {
    connect_optional_with_options(run_migrations, None).await
}

/// Connect with the two connections SQLx migration locking/execution requires.
pub async fn connect_optional_for_migration() -> anyhow::Result<Option<PgPool>> {
    connect_optional_with_options(true, Some(2)).await
}

async fn connect_optional_with_options(
    run_migrations: bool,
    max_connections_override: Option<u32>,
) -> anyhow::Result<Option<PgPool>> {
    let Ok(url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") else {
        return Ok(None);
    };
    let url = url.trim();
    if url.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "HSM_COMPANY_OS_DATABASE_URL must be a PostgreSQL URL (got: {}…). \
         For local dev use: postgres://postgres:postgres@localhost:5432/hsm",
        &url[..url.len().min(30)]
    );
    if is_production_app_env() && url.contains("sslmode=disable") {
        anyhow::bail!(
            "refusing to start: APP_ENV/RUST_ENV/HSM_ENV is production but \
             HSM_COMPANY_OS_DATABASE_URL contains sslmode=disable"
        );
    }
    let max_conns = max_connections_override.unwrap_or_else(|| {
        std::env::var("HSM_COMPANY_OS_DB_MAX_CONNECTIONS")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(20)
    });
    let pool = PgPoolOptions::new()
        .max_connections(max_conns)
        .connect(url)
        .await?;
    if run_migrations {
        sqlx::migrate!("../../migrations").run(&pool).await?;
    }
    Ok(Some(pool))
}

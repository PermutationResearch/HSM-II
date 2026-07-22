//! Apply the repository's forward-only Company OS PostgreSQL migrations.
//!
//! This is intentionally a one-shot operator binary. It never prints the
//! database URL and exits non-zero if any migration cannot be applied.

use anyhow::{anyhow, Context};
use sqlx::postgres::PgPoolOptions;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let database_url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .map_err(|_| anyhow!("HSM_COMPANY_OS_DATABASE_URL is required"))?;
    if database_url.trim().is_empty() {
        return Err(anyhow!("HSM_COMPANY_OS_DATABASE_URL is required"));
    }

    let pool = PgPoolOptions::new()
        .min_connections(1)
        .max_connections(1)
        .connect(&database_url)
        .await
        .context("Company OS migration database connection failed")?;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .context("Company OS migrations failed")?;
    pool.close().await;
    println!("Company OS migrations applied successfully");
    Ok(())
}

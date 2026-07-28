//! Apply the repository's forward-only Company OS PostgreSQL migrations.
//!
//! This is intentionally a one-shot operator binary. It never prints the
//! database URL and exits non-zero if any migration cannot be applied.

use anyhow::anyhow;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let Some(pool) = company_os_core::database::connect_optional_for_migration().await? else {
        return Err(anyhow!(
            "HSM_COMPANY_OS_MIGRATION_DATABASE_URL is required (development may explicitly use HSM_COMPANY_OS_DATABASE_URL)"
        ));
    };
    pool.close().await;
    println!("Company OS migrations applied successfully");
    Ok(())
}

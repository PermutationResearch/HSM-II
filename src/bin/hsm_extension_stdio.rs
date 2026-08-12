//! Credential-free stdio lifecycle adapter for a single Company OS tenant.
//!
//! The process never mints extension authority. Every invocation and
//! cancellation envelope must carry a server-minted capability token, which is
//! revalidated by the canonical Company OS host dispatch boundary.

use std::sync::Arc;

use hyper_stigmergy::company_os::extension_transport::{
    run_stdio_transport_io, CompanyOsLifecycleHost,
};
use hyper_stigmergy::tools::{register_all_tools, ToolRegistry};
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let database_url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .map_err(|_| "HSM_COMPANY_OS_DATABASE_URL is required")?;
    let company_id = std::env::var("HSM_EXTENSION_COMPANY_ID")
        .map_err(|_| "HSM_EXTENSION_COMPANY_ID is required")?
        .parse::<Uuid>()?;
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&database_url)
        .await?;
    sqlx::query_scalar::<_, Uuid>("SELECT id FROM companies WHERE id=$1")
        .bind(company_id)
        .fetch_optional(&pool)
        .await?
        .ok_or("HSM_EXTENSION_COMPANY_ID is not registered")?;

    let mut registry = ToolRegistry::new();
    register_all_tools(&mut registry);
    let host = CompanyOsLifecycleHost::new(
        pool,
        company_id,
        Arc::new(tokio::sync::Mutex::new(registry)),
    );
    run_stdio_transport_io(tokio::io::stdin(), tokio::io::stdout(), host)
        .await
        .map_err(Into::into)
}

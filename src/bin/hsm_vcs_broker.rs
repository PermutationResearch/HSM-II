//! Dedicated-identity Company OS VCS broker daemon.
//!
//! The launch service supplies one broker-owned configuration path and the
//! Company OS database URL. Client requests never supply filesystem paths.

use anyhow::{anyhow, Context};
use hyper_stigmergy::company_os::vcs_broker::{
    attest_broker_database_login, VcsBrokerDaemonConfig,
};
use sqlx::postgres::PgPoolOptions;
use std::path::PathBuf;

fn config_path() -> anyhow::Result<PathBuf> {
    let mut arguments = std::env::args_os();
    let _program = arguments.next();
    let path = arguments
        .next()
        .ok_or_else(|| anyhow!("usage: hsm_vcs_broker <absolute-broker-config.json>"))?;
    if arguments.next().is_some() {
        return Err(anyhow!(
            "usage: hsm_vcs_broker <absolute-broker-config.json>"
        ));
    }
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(anyhow!("VCS broker config path must be absolute"));
    }
    Ok(path)
}

/// Install both handlers before startup and retain them until the broker stops.
/// A registration error must propagate through main, not end a successful serve.
fn shutdown_signal() -> anyhow::Result<impl std::future::Future<Output = ()>> {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .context("VCS broker cannot install SIGTERM handling")?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
        .context("VCS broker cannot install SIGINT handling")?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => (),
            _ = interrupt.recv() => (),
        }
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--attest-database")) {
        if std::env::args_os().count() != 2 {
            return Err(anyhow!("usage: hsm_vcs_broker --attest-database"));
        }
        let database_url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
            .map_err(|_| anyhow!("HSM_COMPANY_OS_DATABASE_URL is required"))?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .connect(&database_url)
            .await
            .context("VCS broker database connection failed")?;
        drop(database_url);
        attest_broker_database_login(&pool)
            .await
            .map_err(|error| anyhow!(error))?;
        pool.close().await;
        return Ok(());
    }
    let path = config_path()?;
    let shutdown = shutdown_signal()?;
    let broker_uid = unsafe { libc::geteuid() };
    let broker_gid = unsafe { libc::getegid() };
    let database_url = std::env::var("HSM_COMPANY_OS_DATABASE_URL")
        .map_err(|_| anyhow!("HSM_COMPANY_OS_DATABASE_URL is required"))?;
    if database_url.trim().is_empty() {
        return Err(anyhow!("HSM_COMPANY_OS_DATABASE_URL is required"));
    }
    let pool = PgPoolOptions::new()
        .min_connections(1)
        .max_connections(4)
        .connect(&database_url)
        .await
        .context("VCS broker database connection failed")?;
    attest_broker_database_login(&pool)
        .await
        .map_err(|error| anyhow!(error))?;
    let runtime = VcsBrokerDaemonConfig::load(&path, broker_uid, broker_gid)
        .map_err(|error| anyhow!(error))?
        .build_runtime()
        .map_err(|error| anyhow!(error))?;

    let report = runtime
        .serve_until(&pool, shutdown)
        .await
        .map_err(|error| anyhow!(error))?;
    eprintln!(
        "VCS broker stopped: accepted={}, completed={}, failed={}",
        report.accepted_connections(),
        report.completed_connections(),
        report.failed_connections()
    );
    pool.close().await;
    Ok(())
}

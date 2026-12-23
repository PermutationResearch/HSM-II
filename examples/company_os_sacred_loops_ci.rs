//! Prepare the disposable CI service before the sacred-loop production-data guard.
use sqlx::{postgres::PgConnectOptions, Connection, PgConnection};
use std::{env, error::Error, path::Path, process::Command};
use uuid::Uuid;

const DB: &str = "_sqlx_test_sacred_loops";

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let port: u16 = env::var("PGPORT")?.parse()?;
    let admin = PgConnectOptions::new()
        .host("127.0.0.1")
        .port(port)
        .username("hsm")
        .password(&env::var("PGPASSWORD")?)
        .database("postgres");
    // Fail on reuse before touching any schema or role. Never migrate the
    // application's configured database, even when a runtime URL is present.
    let mut cluster = PgConnection::connect_with(&admin).await?;
    sqlx::query(&format!("CREATE DATABASE {DB}"))
        .execute(&mut cluster)
        .await?;
    cluster.close().await?;
    let mut fixture = PgConnection::connect_with(&admin.database(DB)).await?;
    sqlx::migrate::Migrator::new(Path::new("migrations"))
        .await?
        .run(&mut fixture)
        .await?;

    let mut suite = Command::new("bash");
    suite
        .arg("scripts/company-os-sacred-loops.sh")
        .env_remove("PGPASSWORD")
        .env_remove("DATABASE_URL")
        .env_remove("HSM_COMPANY_OS_MIGRATION_DATABASE_URL")
        .env("HSM_COMPANY_OS_AUTO_MIGRATE", "0")
        .env("HSM_COMPANY_OS_IGNORE_ENV_FILES", "1");
    for (lane, role) in [
        ("", "runtime"),
        ("EXECUTOR_", "executor"),
        ("RECONCILIATION_", "reconciler"),
        ("READ_ONLY_", "readonly"),
    ] {
        let login = format!("sacred_{role}");
        let password = Uuid::new_v4().simple().to_string();
        sqlx::query(&format!(
            "CREATE ROLE {login} LOGIN NOINHERIT PASSWORD '{password}'"
        ))
        .execute(&mut fixture)
        .await?;
        sqlx::query(&format!(
            "GRANT hsm_company_{role} TO {login} WITH INHERIT FALSE, SET TRUE"
        ))
        .execute(&mut fixture)
        .await?;
        suite.env(
            format!("HSM_COMPANY_OS_{lane}DATABASE_URL"),
            format!("postgres://{login}:{password}@127.0.0.1:{port}/{DB}"),
        );
    }
    fixture.close().await?;
    if !suite.status()?.success() {
        return Err("sacred loops failed".into());
    }
    Ok(())
}

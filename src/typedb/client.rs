use std::sync::Arc;

use anyhow::Context;
use typedb_driver::{Credentials, DriverOptions, TypeDBDriver};

use crate::typedb::schema::apply_schema;

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:1729";
pub const DEFAULT_DATABASE: &str = "hsm-knowledge";

/// Shared TypeDB client.  `Arc`-wrapped so it can be cloned cheaply across
/// async tasks.  The inner `TypeDBDriver` manages its own connection pool.
#[derive(Clone)]
pub struct TypeDbClient {
    pub driver: Arc<TypeDBDriver>,
    pub db_name: String,
}

impl TypeDbClient {
    /// Connect to TypeDB, create the database if it does not exist, and apply
    /// the HSM schema idempotently.
    pub async fn connect(
        address: &str,
        username: &str,
        password: &str,
        db_name: &str,
    ) -> anyhow::Result<Self> {
        let driver = TypeDBDriver::new(
            address,
            Credentials::new(username, password),
            DriverOptions::new(false, None)
                .map_err(|e| anyhow::anyhow!("TypeDB driver options: {e}"))?,
        )
        .await
        .with_context(|| format!("connecting to TypeDB at {address}"))?;

        // Create DB if missing (ignore "already exists" error)
        if !driver.databases().contains(db_name).await.unwrap_or(false) {
            driver
                .databases()
                .create(db_name)
                .await
                .with_context(|| format!("creating TypeDB database '{db_name}'"))?;
            tracing::info!(db = db_name, "TypeDB: created database");
        }

        apply_schema(&driver, db_name).await?;
        tracing::info!(db = db_name, addr = address, "TypeDB: schema applied");

        Ok(Self {
            driver: Arc::new(driver),
            db_name: db_name.to_string(),
        })
    }

    /// Connect using environment variables with sensible defaults.
    ///
    /// Env vars:
    ///   TYPEDB_ADDRESS   (default: 127.0.0.1:1729)
    ///   TYPEDB_USERNAME  (default: admin)
    ///   TYPEDB_PASSWORD  (default: password)
    ///   TYPEDB_DATABASE  (default: hsm-knowledge)
    pub async fn from_env() -> anyhow::Result<Self> {
        let address =
            std::env::var("TYPEDB_ADDRESS").unwrap_or_else(|_| DEFAULT_ADDRESS.to_string());
        let username = std::env::var("TYPEDB_USERNAME").unwrap_or_else(|_| "admin".to_string());
        let password = std::env::var("TYPEDB_PASSWORD").unwrap_or_else(|_| "password".to_string());
        let db_name =
            std::env::var("TYPEDB_DATABASE").unwrap_or_else(|_| DEFAULT_DATABASE.to_string());

        Self::connect(&address, &username, &password, &db_name).await
    }

    /// Open a write transaction, run `f`, commit.  The closure receives a
    /// reference to the transaction and should issue all queries before
    /// returning.  On error the transaction is dropped (auto-rolled-back).
    pub async fn write<F, Fut>(&self, f: F) -> anyhow::Result<()>
    where
        F: FnOnce(typedb_driver::Transaction) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<typedb_driver::Transaction>>,
    {
        let tx = self
            .driver
            .transaction(&self.db_name, typedb_driver::TransactionType::Write)
            .await
            .map_err(|e| anyhow::anyhow!("TypeDB write tx open: {e}"))?;

        let tx = f(tx).await?;

        tx.commit()
            .await
            .map_err(|e| anyhow::anyhow!("TypeDB write tx commit: {e}"))?;

        Ok(())
    }

    /// Open a read transaction and run `f`.  The transaction is dropped after
    /// `f` returns (TypeDB read transactions are not committed).
    pub async fn read<F, Fut, T>(&self, f: F) -> anyhow::Result<T>
    where
        F: FnOnce(typedb_driver::Transaction) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<T>>,
    {
        let tx = self
            .driver
            .transaction(&self.db_name, typedb_driver::TransactionType::Read)
            .await
            .map_err(|e| anyhow::anyhow!("TypeDB read tx open: {e}"))?;

        f(tx).await
    }
}

/// Escape a string value for safe embedding in TypeQL queries.
/// TypeQL strings use double-quotes; backslashes and double-quotes are escaped.
pub fn tql_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Format an `Option<chrono::DateTime<Utc>>` as a TypeQL datetime literal
/// (`2024-01-15T12:00:00`) or the string `"null"` for None (caller should skip
/// the `has` clause entirely when None).
pub fn tql_datetime(dt: Option<chrono::DateTime<chrono::Utc>>) -> Option<String> {
    dt.map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string())
}

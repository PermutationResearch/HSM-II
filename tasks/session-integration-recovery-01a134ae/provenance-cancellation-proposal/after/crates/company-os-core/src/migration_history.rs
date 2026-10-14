//! Exact checksum preflight and locked execution of immutable migration profiles.

use crate::migration_profile::ResolvedMigrationProfile;
use anyhow::{ensure, Context, Result};
use sqlx::migrate::{Migrate, Migrator};
use sqlx::{Connection, PgConnection, PgPool};
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LedgerMigration {
    pub version: i64,
    pub checksum: Vec<u8>,
    pub success: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MigrationIntent {
    Upgrade,
    Serve,
}

impl ResolvedMigrationProfile {
    /// Validate all rows, including failures; filtering `WHERE success` is unsafe.
    pub fn validate_ledger(&self, rows: &[LedgerMigration], intent: MigrationIntent) -> Result<()> {
        let expected: BTreeMap<_, _> = self
            .migrations()
            .map(|m| (m.version, m.checksum.as_ref()))
            .collect();
        let mut applied = BTreeMap::new();
        for row in rows {
            ensure!(row.success, "dirty or failed migration {}", row.version);
            ensure!(
                applied
                    .insert(row.version, row.checksum.as_slice())
                    .is_none(),
                "duplicate applied migration {}",
                row.version
            );
            let checksum = expected
                .get(&row.version)
                .context("unknown applied migration version")?;
            ensure!(
                *checksum == row.checksum.as_slice(),
                "migration checksum mismatch at {}",
                row.version
            );
        }
        for (version, checksum) in &self.baseline {
            ensure!(
                applied.get(version).copied() == Some(checksum.as_slice()),
                "legacy applied baseline is missing or changed at {}",
                version
            );
        }
        let pending_order: Vec<_> = self
            .migrations()
            .filter(|m| {
                !self.baseline.contains_key(&m.version)
                    && !(self.approved_start_additions.contains_key(&m.version)
                        && applied.contains_key(&m.version))
            })
            .collect();
        let mut missing = false;
        for migration in pending_order {
            if applied.contains_key(&migration.version) {
                ensure!(
                    !missing,
                    "unapproved migration execution-prefix hole at {}",
                    migration.version
                );
            } else {
                missing = true;
            }
        }
        if intent == MigrationIntent::Serve {
            ensure!(
                applied.len() == expected.len(),
                "profile {} is incomplete: {} applied of {}; refusing to serve",
                self.name(),
                applied.len(),
                expected.len()
            );
        }
        Ok(())
    }

    /// Read-only public completion seam. This does not authorize subsequent DDL.
    pub async fn preflight_database(&self, pool: &PgPool, intent: MigrationIntent) -> Result<()> {
        let mut connection = pool.acquire().await?;
        self.validate_ledger(&read_ledger(&mut connection).await?, intent)
    }

    // Caller owns SQLx's session lock. Shared with the legacy ownership cutover
    // so even that existing bootstrap DDL follows the exact history preflight.
    pub(crate) async fn preflight_published_connection(
        &self,
        connection: &mut PgConnection,
        intent: MigrationIntent,
    ) -> Result<()> {
        self.validate_ledger(&read_ledger(connection).await?, intent)?;
        crate::migration_provenance::verify_selected_profile(self).await
    }

    /// Serve using a validated runtime role without exposing owner credentials
    /// or direct ledger SELECT. This read-only seam never executes a migrator.
    /// Older databases without the owner-installed function fail closed.
    pub async fn verify_serving_runtime(&self, pool: &PgPool) -> Result<()> {
        let mut connection = pool.acquire().await?.detach();
        let result: Result<()> = async {
            connection.lock().await?;
            let rows: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
                "SELECT version, checksum, success FROM public.company_migration_history_attestation()",
            )
            .fetch_all(&mut connection)
            .await
            .context("owner-installed migration history attestation is required to serve without migration credentials")?;
            let ledger: Vec<_> = rows.into_iter().map(|(version, checksum, success)| LedgerMigration { version, checksum, success }).collect();
            self.validate_ledger(&ledger, MigrationIntent::Serve)?;
            crate::migration_provenance::verify_selected_profile(self).await?;
            connection.unlock().await?;
            Ok(())
        }.await;
        let closed = connection.close().await;
        result?;
        closed?;
        Ok(())
    }

    /// Preflight and SQLx execution share SQLx's own session advisory lock.
    /// A detached connection closes on cancellation; a held advisory lock cannot
    /// be returned accidentally to the pool for another request.
    pub async fn verify_or_apply(&self, pool: &PgPool, intent: MigrationIntent) -> Result<()> {
        let mut connection = pool.acquire().await?.detach();
        let result: Result<()> = async {
            connection.lock().await?;
            // PostgreSQL searches pg_catalog implicitly; public is the creation
            // namespace so SQLx never attempts to create its ledger in pg_catalog.
            sqlx::query("SET search_path = public")
                .execute(&mut connection)
                .await?;
            self.preflight_published_connection(&mut connection, intent)
                .await?;
            if intent == MigrationIntent::Upgrade {
                let migrator = Migrator {
                    migrations: Cow::Owned(self.migrations().cloned().collect()),
                    // The same connection already owns the outer SQLx lock.
                    locking: false,
                    ..Migrator::DEFAULT
                };
                migrator.run_direct(&mut connection).await?;
                self.validate_ledger(&read_ledger(&mut connection).await?, MigrationIntent::Serve)?;
            }
            connection.unlock().await?;
            Ok(())
        }
        .await;
        // Close even on preflight/provenance/DDL failure. Session close releases
        // the lock; cancellation drops this owned connection, not a pool lease.
        let closed = connection.close().await;
        result?;
        closed?;
        Ok(())
    }
}

async fn read_ledger(connection: &mut PgConnection) -> Result<Vec<LedgerMigration>> {
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await?;
    if !exists {
        return Ok(Vec::new());
    }
    let rows: Vec<(i64, Vec<u8>, bool)> = sqlx::query_as(
        "SELECT version, checksum, success FROM public._sqlx_migrations ORDER BY version",
    )
    .fetch_all(&mut *connection)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(version, checksum, success)| LedgerMigration {
            version,
            checksum,
            success,
        })
        .collect())
}

#[cfg(test)]
mod tests;

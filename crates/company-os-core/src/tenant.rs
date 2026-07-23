//! RLS Phase 2 — set `app.current_company_id` on every tenant-scoped transaction.
//!
//! See `docs/security/multi-tenancy-rls.md`. Policies use `app_current_company_id()`.
//! Call [`tenant_tx`] at handler entry before queries on RLS-protected tables.

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Begin a transaction with `SET LOCAL app.current_company_id` for RLS policies.
pub async fn tenant_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
) -> Result<Transaction<'a, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    set_tenant_guc(&mut tx, company_id).await?;
    Ok(tx)
}

/// Set tenant GUC on an existing transaction (e.g. after `pool.begin()` elsewhere).
pub async fn set_tenant_guc(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company_id.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

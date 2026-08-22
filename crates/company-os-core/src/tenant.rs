//! RLS Phase 2 — set the signed tenant context on every tenant-scoped transaction.
//!
//! See `docs/security/multi-tenancy-rls.md`. Policies use `app_current_company_id()`.
//! Call [`tenant_tx`] at handler entry before queries on RLS-protected tables.

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Begin a transaction with the signed tenant context required by RLS policies.
pub async fn tenant_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
) -> Result<Transaction<'a, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Install the signed tenant context on an existing transaction (e.g. after
/// `pool.begin()` elsewhere).
pub async fn set_tenant_guc(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Install a complete immutable-event command envelope on the current
/// transaction. All three settings are transaction-local so pooled
/// connections cannot carry request provenance across transaction boundaries.
/// The event-ledger triggers copy these values into new rows; callers that do
/// not have a truthful envelope should leave them unset for nullable legacy
/// provenance.
pub async fn set_event_provenance_guc(
    tx: &mut Transaction<'_, Postgres>,
    causation_id: Uuid,
    correlation_id: Uuid,
    idempotency_key: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT set_config('hsm.event_causation_id',$1,true), \
                set_config('hsm.event_correlation_id',$2,true), \
                set_config('hsm.event_idempotency_key',$3,true)",
    )
    .bind(causation_id.to_string())
    .bind(correlation_id.to_string())
    .bind(idempotency_key)
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

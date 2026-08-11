//! The shared Rust tenant transaction helper must install the signed context
//! consumed by the database RLS policies, not only the legacy plain GUC.

use company_os_core::tenant::{set_event_provenance_guc, set_tenant_guc, tenant_tx};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn tenant_tx_installs_signed_context(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("tenant-helper-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");

    let mut tx = tenant_tx(&pool, company_id)
        .await
        .expect("tenant transaction");
    let bound_company: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
        .fetch_one(&mut *tx)
        .await
        .expect("read signed tenant context");
    assert_eq!(bound_company, Some(company_id));
    tx.rollback().await.expect("tenant rollback");

    let mut existing_tx = pool.begin().await.expect("existing transaction");
    set_tenant_guc(&mut existing_tx, company_id)
        .await
        .expect("signed context on existing transaction");
    let rebound_company: Option<Uuid> = sqlx::query_scalar("SELECT app_current_company_id()")
        .fetch_one(&mut *existing_tx)
        .await
        .expect("read rebound signed tenant context");
    assert_eq!(rebound_company, Some(company_id));
    existing_tx.rollback().await.expect("existing rollback");

    let causation_id = Uuid::new_v4();
    let correlation_id = Uuid::new_v4();
    let mut provenance_tx = pool.begin().await.expect("provenance transaction");
    set_event_provenance_guc(
        &mut provenance_tx,
        causation_id,
        correlation_id,
        "tenant-helper-command",
    )
    .await
    .expect("event provenance settings");
    let settings: (String, String, String) = sqlx::query_as(
        "SELECT current_setting('hsm.event_causation_id', true),\
                current_setting('hsm.event_correlation_id', true),\
                current_setting('hsm.event_idempotency_key', true)",
    )
    .fetch_one(&mut *provenance_tx)
    .await
    .expect("read event provenance settings");
    assert_eq!(settings.0, causation_id.to_string());
    assert_eq!(settings.1, correlation_id.to_string());
    assert_eq!(settings.2, "tenant-helper-command");
    provenance_tx.rollback().await.expect("provenance rollback");
}

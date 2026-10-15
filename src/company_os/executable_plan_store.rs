//! Immutable, digest-indexed storage for canonical executable plans.
//!
//! A child-plan node carries only a canonical digest.  This registry is the
//! production resolution seam for that reference: the database stores the
//! validated JSON envelope under `(company_id, plan_digest)`, never a mutable
//! source path or an in-memory frontend map.  Registration writes one
//! governance event in the same transaction as the immutable registry row.

use hsm_api_contract::{canonical_input_digest, ExecutablePlanV1};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool};
use uuid::Uuid;

pub const EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1: &str = "hsm.company_os.executable_plan_registry.v1";

/// A durable registration receipt.  The plan itself remains the
/// content-addressed object; this identifies its immutable registry row and
/// the governance event that recorded the registration actor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutablePlanRegistrationV1 {
    pub schema: String,
    pub registry_id: Uuid,
    pub registration_event_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub plan_digest: String,
    pub input_digest: String,
    pub plan_content_digest: String,
}

#[derive(FromRow)]
struct ExecutablePlanRegistryRow {
    id: Uuid,
    registration_event_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    plan_digest: String,
    input_digest: String,
    registry_schema: String,
    plan_content_digest: String,
    plan: SqlxJson<Value>,
}

/// Register one sealed plan exactly once.  A second registration with the
/// same content-addressed envelope returns the original receipt; a digest
/// collision or a divergent stored payload is a hard integrity error.
pub async fn register_executable_plan(
    pool: &PgPool,
    plan: &ExecutablePlanV1,
    actor_principal: &str,
) -> Result<ExecutablePlanRegistrationV1, String> {
    validate_actor_principal(actor_principal)?;
    let (plan_value, plan_content_digest) = sealed_plan_value(plan)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("executable plan registry transaction: {error}"))?;
    // `FOR UPDATE` cannot protect a first insert, so serialize the empty-set
    // race on the immutable content address as well.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 101))")
        .bind(format!("{}:{}", plan.company_id, plan.plan_digest))
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("executable plan registry lock: {error}"))?;

    if let Some(existing) = load_row_tx(&mut tx, plan.company_id, &plan.plan_digest).await? {
        let stored = decode_stored_plan(&existing)?;
        if stored != *plan || existing.plan_content_digest != plan_content_digest {
            return Err(
                "executable plan digest is already registered with different immutable content"
                    .into(),
            );
        }
        let registration = registration_from_row(&existing);
        tx.commit()
            .await
            .map_err(|error| format!("executable plan registry commit: {error}"))?;
        return Ok(registration);
    }

    let registry_id = Uuid::new_v4();
    let event_payload = json!({
        "schema": EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1,
        "registryId": registry_id,
        "planDigest": plan.plan_digest,
        "inputDigest": plan.input_digest,
        "planContentDigest": plan_content_digest,
        "taskId": plan.task_id,
    });
    let registration_event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events \
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin) \
         VALUES ($1, $2, 'executable_plan_registered', 'executable_plan', $3, $4, 'info', 'system') \
         RETURNING id",
    )
    .bind(plan.company_id)
    .bind(actor_principal)
    .bind(&plan.plan_digest)
    .bind(SqlxJson(event_payload))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("executable plan registration event append: {error}"))?;
    sqlx::query(
        "INSERT INTO company_executable_plans \
             (id, company_id, plan_digest, input_digest, task_id, registry_schema, \
              plan_content_digest, plan, registration_event_id, registered_by) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
    )
    .bind(registry_id)
    .bind(plan.company_id)
    .bind(&plan.plan_digest)
    .bind(&plan.input_digest)
    .bind(plan.task_id)
    .bind(EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1)
    .bind(&plan_content_digest)
    .bind(SqlxJson(plan_value))
    .bind(registration_event_id)
    .bind(actor_principal)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("executable plan registry insert: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("executable plan registry commit: {error}"))?;
    Ok(ExecutablePlanRegistrationV1 {
        schema: EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1.into(),
        registry_id,
        registration_event_id,
        company_id: plan.company_id,
        task_id: plan.task_id,
        plan_digest: plan.plan_digest.clone(),
        input_digest: plan.input_digest.clone(),
        plan_content_digest,
    })
}

/// Resolve a sealed plan in one tenant.  The caller never receives a plan
/// merely because another company happened to use the same digest-shaped
/// string.  Every row is revalidated before use so a corrupted projection
/// cannot become runtime authority.
pub async fn load_executable_plan(
    pool: &PgPool,
    company_id: Uuid,
    plan_digest: &str,
) -> Result<ExecutablePlanV1, String> {
    validate_digest("plan_digest", plan_digest)?;
    let row = sqlx::query_as::<_, ExecutablePlanRegistryRow>(
        "SELECT id, registration_event_id, company_id, task_id, plan_digest, input_digest, \
                registry_schema, plan_content_digest, plan \
         FROM company_executable_plans WHERE company_id=$1 AND plan_digest=$2",
    )
    .bind(company_id)
    .bind(plan_digest)
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("executable plan registry lookup: {error}"))?
    .ok_or_else(|| "executable child plan is not registered in this company".to_owned())?;
    decode_stored_plan(&row)
}

async fn load_row_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    plan_digest: &str,
) -> Result<Option<ExecutablePlanRegistryRow>, String> {
    sqlx::query_as::<_, ExecutablePlanRegistryRow>(
        "SELECT id, registration_event_id, company_id, task_id, plan_digest, input_digest, \
                registry_schema, plan_content_digest, plan \
         FROM company_executable_plans \
         WHERE company_id=$1 AND plan_digest=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(plan_digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("executable plan registry existing lookup: {error}"))
}

fn registration_from_row(row: &ExecutablePlanRegistryRow) -> ExecutablePlanRegistrationV1 {
    ExecutablePlanRegistrationV1 {
        schema: EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1.into(),
        registry_id: row.id,
        registration_event_id: row.registration_event_id,
        company_id: row.company_id,
        task_id: row.task_id,
        plan_digest: row.plan_digest.clone(),
        input_digest: row.input_digest.clone(),
        plan_content_digest: row.plan_content_digest.clone(),
    }
}

fn decode_stored_plan(row: &ExecutablePlanRegistryRow) -> Result<ExecutablePlanV1, String> {
    if row.registry_schema != EXECUTABLE_PLAN_REGISTRY_SCHEMA_V1 {
        return Err("stored executable plan registry schema is unsupported".into());
    }
    let plan: ExecutablePlanV1 = serde_json::from_value(row.plan.0.clone())
        .map_err(|error| format!("stored executable plan payload is invalid: {error}"))?;
    plan.validate()
        .map_err(|error| format!("stored executable plan validation failed: {error}"))?;
    let (_, plan_content_digest) = sealed_plan_value(&plan)?;
    if plan.company_id != row.company_id
        || plan.task_id != row.task_id
        || plan.plan_digest != row.plan_digest
        || plan.input_digest != row.input_digest
        || plan_content_digest != row.plan_content_digest
    {
        return Err("stored executable plan identity does not match its registry row".into());
    }
    Ok(plan)
}

fn sealed_plan_value(plan: &ExecutablePlanV1) -> Result<(Value, String), String> {
    plan.validate()
        .map_err(|error| format!("executable plan validation failed: {error}"))?;
    let value = serde_json::to_value(plan)
        .map_err(|error| format!("executable plan serialization failed: {error}"))?;
    Ok((value.clone(), canonical_input_digest(&value)))
}

fn validate_actor_principal(value: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err("executable plan registry actor must be a bounded principal".into());
    }
    Ok(())
}

fn validate_digest(field: &str, value: &str) -> Result<(), String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(format!("{field} must be a sha256 digest"));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{field} must be a 64-character sha256 digest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_api_contract::{ExecutablePlanNode, PlanExpression, WorkspacePublishSemantics};

    fn plan(company_id: Uuid, task_id: Option<Uuid>) -> ExecutablePlanV1 {
        ExecutablePlanV1::new(
            Uuid::new_v4(),
            company_id,
            task_id,
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "output".into(),
                binding: "answer".into(),
                value: PlanExpression::Literal { value: json!(true) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .expect("sealed plan")
    }

    #[test]
    fn plan_content_digest_is_stable_for_a_sealed_envelope() {
        let plan = plan(Uuid::new_v4(), Some(Uuid::new_v4()));
        let (_, first) = sealed_plan_value(&plan).expect("first digest");
        let (_, second) = sealed_plan_value(&plan).expect("second digest");
        assert_eq!(first, second);
        assert!(first.starts_with("sha256:"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn registry_is_idempotent_and_tenant_scoped(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("executable-plan-store-{}", Uuid::new_v4()))
        .bind("Executable plan store test")
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let stored_plan = plan(company_id, None);

        let first = register_executable_plan(&pool, &stored_plan, "agent:compiler")
            .await
            .expect("first registration");
        let second = register_executable_plan(&pool, &stored_plan, "agent:compiler")
            .await
            .expect("idempotent registration");
        assert_eq!(first, second);
        let loaded = load_executable_plan(&pool, company_id, &stored_plan.plan_digest)
            .await
            .expect("load registered plan");
        assert_eq!(loaded, stored_plan);

        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("executable-plan-other-{}", Uuid::new_v4()))
        .bind("Other executable plan store test")
        .fetch_one(&pool)
        .await
        .expect("seed other company");
        assert!(
            load_executable_plan(&pool, other_company_id, &stored_plan.plan_digest)
                .await
                .is_err()
        );
        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events \
             WHERE company_id=$1 AND action='executable_plan_registered' \
               AND subject_id=$2",
        )
        .bind(company_id)
        .bind(&stored_plan.plan_digest)
        .fetch_one(&pool)
        .await
        .expect("registration event count");
        assert_eq!(event_count, 1);
    }
}

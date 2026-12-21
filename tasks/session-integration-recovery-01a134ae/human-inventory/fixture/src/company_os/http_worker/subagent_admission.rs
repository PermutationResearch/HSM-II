//! Admission-time authority for native-worker subagent runs.
//!
//! This module narrows a sealed parent grant into the exact child run, model,
//! budget, and broker-provisioned workspace. HTTP orchestration should only
//! consume the resulting signed grant; it does not own grant derivation.

use axum::{http::StatusCode, Json};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, PgPool};
use std::path::Path;
use uuid::Uuid;

use crate::company_os::host_model_binding::HostModelBinding;
use crate::company_os::run_capability_grant::{
    issue_child_run_capability_grant_from_environment, ChildRunCapabilityGrantRequest,
    RunCapabilityClaims, SignedRunCapabilityGrant,
};
use crate::company_os::subagent_delegation::SubagentExecutionDispatch;
use crate::company_os::workspace_lease::WorkspaceLease;

use super::{settle_native_worker_run, NativeWorkerDispatchIdentity, NativeWorkerTerminal};

type HttpError = (StatusCode, Json<Value>);

pub(super) struct WorkerAdmissionContext<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) task_id: Uuid,
    pub(super) company_id: Uuid,
    pub(super) dispatch_identity: NativeWorkerDispatchIdentity,
    pub(super) actor: &'a str,
    pub(super) execution_backend: &'a str,
    pub(super) binding: &'a HostModelBinding,
    pub(super) budget_monthly_cents: Option<i32>,
}

pub(super) struct AdmittedSubagent {
    pub(super) workspace_lease: WorkspaceLease,
    pub(super) grant: SignedRunCapabilityGrant,
}

fn resolve_child_budget(
    parent_budget_monthly_cents: Option<i32>,
    agent_budget_monthly_cents: Option<i32>,
) -> Result<i32, &'static str> {
    let parent = parent_budget_monthly_cents
        .filter(|value| *value > 0)
        .ok_or("signed parent grant has no positive child budget ceiling")?;
    Ok(agent_budget_monthly_cents
        .filter(|value| *value > 0)
        .map_or(parent, |agent| agent.min(parent)))
}

pub(super) async fn issue_child_run_grant(
    pool: &PgPool,
    dispatch: &SubagentExecutionDispatch,
    binding: &HostModelBinding,
    workspace_root: &Path,
    agent_budget_monthly_cents: Option<i32>,
) -> Result<SignedRunCapabilityGrant, HttpError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, dispatch.company_id)
        .await
        .map_err(|error| crate::company_os::db_err("subagent child grant transaction", error))?;
    let parent_status: Option<String> =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2 FOR SHARE")
            .bind(dispatch.company_id)
            .bind(dispatch.parent_run_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| {
                crate::company_os::db_err("subagent parent grant run lookup", error)
            })?;
    if parent_status.as_deref() != Some("running") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"subagent_parent_run_inactive"})),
        ));
    }
    let receipt: Option<(SqlxJson<Value>, Option<String>)> = sqlx::query_as(
        r#"SELECT event.payload,
                  (SELECT contract.digest
                     FROM agent_run_guardrail_contracts contract
                    WHERE contract.company_id=$1 AND contract.run_id=$2)
             FROM governance_events event
            WHERE event.company_id=$1 AND event.action='run_capability_grant_issued'
              AND event.subject_type='agent_run' AND event.subject_id=$2::text
            ORDER BY event.created_at DESC,event.id DESC LIMIT 1"#,
    )
    .bind(dispatch.company_id)
    .bind(dispatch.parent_run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| crate::company_os::db_err("subagent parent grant receipt lookup", error))?;
    let Some((receipt, sealed_guardrail_digest)) = receipt else {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"subagent_parent_grant_missing"})),
        ));
    };
    let Some(sealed_guardrail_digest) = sealed_guardrail_digest else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"subagent_parent_guardrail_contract_missing"})),
        ));
    };
    let mut parent_claims = receipt.0;
    parent_claims["schema"] = json!("hsm.company_os.run_capability_grant.v1");
    let parent_claims: RunCapabilityClaims =
        serde_json::from_value(parent_claims).map_err(|error| {
            (
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"subagent_parent_grant_receipt_invalid",
                    "message":error.to_string(),
                })),
            )
        })?;
    if parent_claims.guardrail_contract_digest.as_deref() != Some(sealed_guardrail_digest.as_str())
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"subagent_parent_guardrail_contract_mismatch",
                "message":"the parent grant receipt does not match its sealed effective guardrail contract",
            })),
        ));
    }
    let issued_at_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"run capability clock is unavailable"})),
            )
        })?
        .as_secs() as i64;
    let expires_at_unix = (issued_at_unix + 15 * 60).min(parent_claims.expires_at_unix);
    let budget_monthly_cents = resolve_child_budget(
        parent_claims.budget_monthly_cents,
        agent_budget_monthly_cents,
    )
    .map_err(|message| {
        (
            StatusCode::CONFLICT,
            Json(json!({"error":"subagent_child_budget_missing","message":message})),
        )
    })?;
    let grant = issue_child_run_capability_grant_from_environment(
        &parent_claims,
        ChildRunCapabilityGrantRequest {
            run_id: dispatch.run_id,
            task_id: dispatch.child_task_id,
            spawn_id: dispatch.spawn_id,
            root_run_id: dispatch.root_run_id,
            subagent_role: dispatch.role.as_str().to_owned(),
            provider: binding.provider.clone(),
            model: binding.effective_model.clone(),
            workspace_root: workspace_root.to_string_lossy().into_owned(),
            budget_monthly_cents,
            issued_at_unix,
            expires_at_unix,
        },
    )
    .map_err(|message| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"subagent_child_grant_refused","message":message})),
        )
    })?;
    let claims = &grant.claims;
    let signature_sha256 = format!("sha256:{:x}", Sha256::digest(grant.signature.as_bytes()));
    let issuance = json!({
        "schema":"hsm.company_os.run_capability_grant_issued.v1",
        "grant_id":claims.grant_id,
        "company_id":claims.company_id,
        "run_id":claims.run_id,
        "task_id":claims.task_id,
        "parent_run_id":claims.parent_run_id,
        "root_run_id":claims.root_run_id,
        "spawn_id":claims.spawn_id,
        "subagent_role":claims.subagent_role,
        "principal":claims.principal,
        "role":claims.role,
        "provider":claims.provider,
        "model":claims.model,
        "scopes":claims.scopes,
        "policy_version":claims.policy_version,
        "guardrail_contract_digest":claims.guardrail_contract_digest,
        "mcp_tools":claims.mcp_tools,
        "workspace_roots":claims.workspace_roots,
        "command_prefixes":claims.command_prefixes,
        "egress_domains":claims.egress_domains,
        "native_tools":claims.native_tools,
        "allow_subagents":claims.allow_subagents,
        "signed_budget_monthly_cents":claims.budget_monthly_cents,
        "risk_ceiling":claims.risk_ceiling,
        "issued_at_unix":claims.issued_at_unix,
        "expires_at_unix":claims.expires_at_unix,
        "delegable":claims.delegable,
        "signature_sha256":signature_sha256,
        "budget_monthly_cents":budget_monthly_cents,
        "settlement":"pending",
    });
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'run_capability_grant_issued','agent_run',$3,$4,'info','system')"#,
    )
    .bind(dispatch.company_id)
    .bind(&dispatch.actor)
    .bind(dispatch.run_id.to_string())
    .bind(SqlxJson(issuance.clone()))
    .execute(&mut *tx)
    .await
    .map_err(|error| crate::company_os::db_err("subagent child grant receipt", error))?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'subagent_child_grant_issued','subagent_spawn',$3,$4,'info','system')"#,
    )
    .bind(dispatch.company_id)
    .bind(&dispatch.actor)
    .bind(dispatch.spawn_id.to_string())
    .bind(SqlxJson(issuance))
    .execute(&mut *tx)
    .await
    .map_err(|error| crate::company_os::db_err("subagent child lineage receipt", error))?;
    tx.commit()
        .await
        .map_err(|error| crate::company_os::db_err("subagent child grant commit", error))?;
    Ok(grant)
}

/// Provision the broker workspace and mint its workspace-bound child grant as
/// one admission slice. Any partial failure settles the already-admitted run,
/// fences the spawn, and reconciles an unused clone before returning.
pub(super) async fn admit(
    context: WorkerAdmissionContext<'_>,
    dispatch: &SubagentExecutionDispatch,
) -> Result<AdmittedSubagent, HttpError> {
    let workspace_lease = match crate::company_os::workspace_lease::ensure_subagent_workspace(
        context.pool,
        dispatch,
        context.dispatch_identity.run_id,
        context.dispatch_identity.dispatch_generation,
    )
    .await
    {
        Ok(lease) => lease,
        Err(error) => {
            tracing::error!(
                target: "hsm_worker_receipts",
                task_id = %context.task_id,
                company_id = %context.company_id,
                run_id = %context.dispatch_identity.run_id,
                dispatch_generation = %context.dispatch_identity.dispatch_generation,
                spawn_id = %dispatch.spawn_id,
                %error,
                "governed subagent workspace provisioning refused after canonical admission"
            );
            if let Err(settlement_error) = settle_native_worker_run(
                context.pool,
                context.task_id,
                context.company_id,
                context.dispatch_identity,
                context.actor,
                NativeWorkerTerminal::error(
                    context.execution_backend,
                    Some("governed subagent workspace provisioning failed"),
                ),
            )
            .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    task_id = %context.task_id,
                    run_id = %context.dispatch_identity.run_id,
                    %settlement_error,
                    "subagent workspace failure settlement failed"
                );
            } else if let Err(settlement_error) =
                crate::company_os::subagent_delegation::settle_subagent_spawn(
                    context.pool,
                    context.company_id,
                    dispatch.spawn_id,
                    context.actor,
                )
                .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    spawn_id = %dispatch.spawn_id,
                    %settlement_error,
                    "subagent workspace failure spawn settlement failed"
                );
            }
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "subagent_workspace_provisioning_failed",
                    "message": "the child workspace could not be isolated through the governed VCS path",
                })),
            ));
        }
    };

    let grant = match issue_child_run_grant(
        context.pool,
        dispatch,
        context.binding,
        &workspace_lease.canonical_root,
        context.budget_monthly_cents,
    )
    .await
    {
        Ok(grant) => grant,
        Err(error) => {
            if let Err(settlement_error) = settle_native_worker_run(
                context.pool,
                context.task_id,
                context.company_id,
                context.dispatch_identity,
                context.actor,
                NativeWorkerTerminal::error(
                    context.execution_backend,
                    Some("separate signed child grant issuance failed"),
                ),
            )
            .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    task_id = %context.task_id,
                    run_id = %context.dispatch_identity.run_id,
                    %settlement_error,
                    "child grant failure settlement failed"
                );
            } else if let Err(settlement_error) =
                crate::company_os::subagent_delegation::settle_subagent_spawn(
                    context.pool,
                    context.company_id,
                    dispatch.spawn_id,
                    context.actor,
                )
                .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    spawn_id = %dispatch.spawn_id,
                    %settlement_error,
                    "child grant failure spawn settlement failed"
                );
            }
            if let Err(cleanup_error) =
                crate::company_os::workspace_lease::finalize_subagent_workspace(
                    context.pool,
                    context.company_id,
                    dispatch.spawn_id,
                    context.actor,
                    dispatch.role,
                    &workspace_lease,
                )
                .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    spawn_id = %dispatch.spawn_id,
                    %cleanup_error,
                    "unused subagent workspace cleanup failed after grant refusal"
                );
            }
            return Err(error);
        }
    };

    Ok(AdmittedSubagent {
        workspace_lease,
        grant,
    })
}

#[cfg(test)]
mod tests {
    use super::resolve_child_budget;

    #[test]
    fn missing_agent_budget_inherits_signed_parent_ceiling() {
        assert_eq!(
            resolve_child_budget(Some(2_500), None).expect("parent grant is bounded"),
            2_500
        );
    }

    #[test]
    fn agent_budget_can_only_narrow_signed_parent_ceiling() {
        assert_eq!(
            resolve_child_budget(Some(2_500), Some(1_000))
                .expect("agent budget narrows the parent"),
            1_000
        );
        assert_eq!(
            resolve_child_budget(Some(2_500), Some(5_000))
                .expect("larger agent budget cannot widen the parent"),
            2_500
        );
    }
}

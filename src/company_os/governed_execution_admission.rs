//! Atomic cross-domain admission receipt for canonical worker execution.
//!
//! The worker path already enforces each authority at its owning seam. This
//! module does not duplicate those decisions. It verifies their shared
//! identities under the worker-admission transaction and records one immutable
//! receipt so a run story can reconstruct how the domains composed.

use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) const SCHEMA: &str = "hsm.company_os.governed_execution_admission.v1";

pub(crate) struct NativeWorkerAdmission<'a> {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub actor: &'a str,
    pub company_agent_id: Uuid,
    pub company_agent_name: &'a str,
    pub company_agent_role: &'a str,
    pub monthly_budget_cents: Option<i32>,
    pub execution_envelope_digest: &'a str,
    pub execution_intent: Option<&'a Value>,
    pub context_digest: &'a str,
    pub memory_evidence: Option<&'a super::memory_arbitrator::WorkerMemoryInjectionEvidence>,
    pub capability_refs: &'a Value,
}

pub(crate) async fn record_native_worker_tx(
    tx: &mut Transaction<'_, Postgres>,
    input: NativeWorkerAdmission<'_>,
) -> Result<Uuid, sqlx::Error> {
    let task_projection: Option<(String, String, i64, bool, String, bool)> = sqlx::query_as(
        r#"SELECT task.state,replay.state,replay.aggregate_version,
                  task.state IS DISTINCT FROM replay.state AS has_drift,
                  CASE WHEN task.state IS DISTINCT FROM replay.state
                       THEN 'state_mismatch' ELSE 'in_sync' END AS drift_kind,
                  task.requires_human
             FROM tasks task
             CROSS JOIN LATERAL company_replay_task_state($1,$2) replay
            WHERE task.company_id=$1 AND task.id=$2 AND NOT replay.deleted"#,
    )
    .bind(input.company_id)
    .bind(input.task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((
        projected_state,
        replayed_state,
        task_event_version,
        has_drift,
        drift_kind,
        requires_human,
    )) = task_projection
    else {
        return Err(sqlx::Error::Protocol(
            "governed execution requires replayable task-state evidence".into(),
        ));
    };
    if has_drift || projected_state != replayed_state {
        return Err(sqlx::Error::Protocol(format!(
            "governed execution refused task-state projection drift: {drift_kind}"
        )));
    }
    if requires_human {
        return Err(sqlx::Error::Protocol(
            "governed execution refused an uncleared human gate".into(),
        ));
    }

    let accountable_agent = if input.company_agent_id.is_nil() {
        #[cfg(not(test))]
        return Err(sqlx::Error::Protocol(
            "governed execution requires a resolved accountable company agent".into(),
        ));
        #[cfg(test)]
        {
            json!({
                "company_agent_id": null,
                "name": input.company_agent_name,
                "role": input.company_agent_role,
                "source": "test_fixture",
            })
        }
    } else {
        let current: Option<(String, String)> = sqlx::query_as(
            "SELECT name,role FROM company_agents \
             WHERE company_id=$1 AND id=$2 AND status='active'",
        )
        .bind(input.company_id)
        .bind(input.company_agent_id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((name, role)) = current else {
            return Err(sqlx::Error::Protocol(
                "governed execution accountable agent is not active in this company".into(),
            ));
        };
        if name != input.company_agent_name || role != input.company_agent_role {
            return Err(sqlx::Error::Protocol(
                "governed execution accountable agent snapshot changed before admission".into(),
            ));
        }
        json!({
            "company_agent_id": input.company_agent_id,
            "name": name,
            "role": role,
            "source": "runtime_budget_identity",
        })
    };

    let tree_ceiling_micros = company_os_core::guardrail_contract::run_tree_ceiling_tx(
        tx,
        input.company_id,
        input.run_id,
    )
    .await?;

    let memory = match input.memory_evidence {
        Some(evidence) if evidence.is_valid() => json!({
            "status": evidence.status,
            "context_digest": input.context_digest,
            "injection_evidence": evidence,
        }),
        Some(_) => {
            return Err(sqlx::Error::Protocol(
                "governed execution refused invalid memory-injection evidence".into(),
            ));
        }
        None => json!({
            "status": "explicitly_omitted",
            "context_digest": input.context_digest,
            "injection_evidence": {
                "schema": super::memory_arbitrator::WORKER_MEMORY_INJECTION_SCHEMA,
                "status": "explicitly_omitted",
                "memory_ids": [],
                "rendered_digest": null,
                "omission_reason": "legacy_envelope",
            },
        }),
    };

    let enterprise_refs = input
        .capability_refs
        .as_array()
        .into_iter()
        .flatten()
        .filter(|reference| {
            matches!(
                reference.get("kind").and_then(Value::as_str),
                Some("enterprise_context" | "enterprise-context")
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    let enterprise_context = if enterprise_refs.is_empty() {
        json!({
            "status": "explicitly_omitted",
            "reason": "not_requested_by_task_capabilities",
        })
    } else {
        let (snapshot_count, policy_head_count): (i64, i64) = sqlx::query_as(
            r#"SELECT
                 (SELECT count(*) FROM company_business_source_snapshots WHERE company_id=$1),
                 (SELECT count(*) FROM company_business_data_policy_heads WHERE company_id=$1)"#,
        )
        .bind(input.company_id)
        .fetch_one(&mut **tx)
        .await?;
        json!({
            "status": "bound",
            "capability_refs": enterprise_refs,
            "source_snapshot_count": snapshot_count,
            "policy_head_count": policy_head_count,
            "read_policy": "revalidated_at_enterprise_data_access",
        })
    };

    let provenance = match input.execution_intent {
        Some(intent) => json!({
            "status": "recorded",
            "source": "normalized_execution_intent",
            "intent_id": intent.get("intent_id"),
            "request_fingerprint": intent.get("request_fingerprint"),
            "execution_envelope_digest": input.execution_envelope_digest,
        }),
        None => json!({
            "status": "recorded",
            "source": "server_admitted_execution_start",
            "actor": input.actor,
            "execution_envelope_digest": input.execution_envelope_digest,
        }),
    };

    let evidence = json!({
        "schema": SCHEMA,
        "tenant": {
            "status": "bound",
            "company_id": input.company_id,
            "task_id": input.task_id,
            "run_id": input.run_id,
        },
        "work_state": {
            "status": "replayed",
            "state": projected_state,
            "aggregate_version": task_event_version,
            "projection": "in_sync",
        },
        "accountability": accountable_agent,
        "human_gate": {
            "status": "cleared",
            "requires_human": false,
            "evidence": "task_authority_locked_at_admission",
        },
        "budget": {
            "status": "enforced",
            "company_agent_id": if input.company_agent_id.is_nil() {
                Value::Null
            } else {
                json!(input.company_agent_id)
            },
            "monthly_ceiling_cents": input.monthly_budget_cents,
            "tree_ceiling_micros": tree_ceiling_micros,
            "provider_boundary_check": "required_before_each_model_attempt",
        },
        "provenance": provenance,
        "memory": memory,
        "enterprise_context": enterprise_context,
        "economics": {
            "status": "stream_bound",
            "task_id": input.task_id,
            "run_id": input.run_id,
            "target_ledger": "company_workflow_economics_run_events",
            "evidence_policy": "unknown_until_terminal_and_spend_receipts_exist",
        },
    });

    sqlx::query_scalar(
        r#"INSERT INTO company_governed_execution_admissions(
               company_id,run_id,task_id,task_event_version,
               execution_envelope_digest,evidence
           ) VALUES($1,$2,$3,$4,$5,$6)
           RETURNING admission_id"#,
    )
    .bind(input.company_id)
    .bind(input.run_id)
    .bind(input.task_id)
    .bind(task_event_version)
    .bind(input.execution_envelope_digest)
    .bind(sqlx::types::Json(evidence))
    .fetch_one(&mut **tx)
    .await
}

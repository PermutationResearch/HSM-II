//! Scheduler-family event append boundaries reject forged embedded identity.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[derive(Clone, Copy)]
struct IdentityCase {
    table: &'static str,
    aggregate_column: &'static str,
    baseline_event: &'static str,
    changed_event: &'static str,
    aggregate_id: Uuid,
    snapshot_kind: SnapshotKind,
}

#[derive(Clone, Copy)]
enum SnapshotKind {
    AutomationJob,
    RuntimeDaemon,
    TriggerSubscription,
    ReviewAnnotation,
    DriAssignment,
    AgentSquad,
    AgentSquadMember,
}

fn valid_snapshot(kind: SnapshotKind, company_id: Uuid, aggregate_id: Uuid) -> Value {
    let identity = json!({
        "id": aggregate_id.to_string(),
        "company_id": company_id.to_string(),
    });
    match kind {
        SnapshotKind::AutomationJob => json!({
            "id": identity["id"],
            "company_id": identity["company_id"],
            "kind": "fixture",
            "status": "active",
            "payload": {},
            "attempts": 0,
            "max_attempts": 1,
            "next_run_at": null,
            "last_error": null,
            "idempotency_key": null,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }),
        SnapshotKind::RuntimeDaemon => json!({
            "id": identity["id"],
            "company_id": identity["company_id"],
            "device_id": null,
            "agent_ref": null,
            "host": null,
            "platform": null,
            "detected_clis": {},
            "poll_interval_secs": 30,
            "status": "active",
            "daemon_version": null,
            "metadata": {},
            "execution_backend": null,
            "execution_endpoint": null,
            "registered_at": null,
            "last_heartbeat_at": null
        }),
        SnapshotKind::TriggerSubscription => json!({
            "id": identity["id"],
            "company_id": identity["company_id"],
            "connector_key": null,
            "provider_key": null,
            "account_ref": null,
            "event_type": "fixture",
            "trigger_kind": "fixture",
            "filter_spec": {},
            "action_type": "fixture",
            "action_payload": {},
            "target_session_key": null,
            "status": "active",
            "last_delivered_at": null,
            "last_error": null,
            "created_by": "fixture",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "last_fired_at": null
        }),
        SnapshotKind::ReviewAnnotation => {
            let mut snapshot = identity;
            for key in [
                "task_id",
                "run_id",
                "attempt_id",
                "agent_id",
                "bead_id",
                "workspace_generation",
                "backend",
                "vcs_commit_id",
                "vcs_change_id",
                "path",
                "file_digest",
                "start_line",
                "start_anchor",
                "end_line",
                "end_anchor",
                "body",
                "created_at",
                "idempotency_key",
                "lifecycle_state",
                "submission_idempotency_key",
                "submitted_at",
                "principal",
                "delivery_channel_id",
                "delivery_message_id",
                "delivery_recipient",
                "delivery_idempotency_key",
                "delivered_at",
                "file_lease_generation",
                "file_lease_fence_digest",
                "review_artifact_id",
            ] {
                snapshot[key] = Value::Null;
            }
            snapshot
        }
        SnapshotKind::DriAssignment => json!({
            "id": identity["id"], "company_id": identity["company_id"],
            "dri_key": "fixture", "display_name": "Fixture DRI", "agent_ref": "agent:fixture",
            "domains": [], "authority": {}, "tenure_kind": "permanent",
            "valid_from": null, "valid_until": null, "paperclip_dri_id": null,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }),
        SnapshotKind::AgentSquad => json!({
            "id": identity["id"], "company_id": identity["company_id"],
            "slug": "fixture", "name": "Fixture Squad", "description": "fixture",
            "leader_agent_id": null, "routing_policy": {}, "status": "active",
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }),
        SnapshotKind::AgentSquadMember => json!({
            "id": identity["id"], "company_id": identity["company_id"],
            "squad_id": Uuid::new_v4().to_string(), "member_agent_id": null,
            "member_ref": "agent:fixture", "role": "member", "routing_weight": 1,
            "status": "active", "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }),
    }
}

async fn assert_rejected(
    pool: &PgPool,
    case: IdentityCase,
    company_id: Uuid,
    from_snapshot: Value,
    snapshot: Value,
) {
    let query = format!(
        "INSERT INTO {table}(
             company_id,{aggregate_column},aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,$2,2,'{changed_event}',1,$3,$4,'identity-fixture')",
        table = case.table,
        aggregate_column = case.aggregate_column,
        changed_event = case.changed_event,
    );
    let rejected = sqlx::query(&query)
        .bind(company_id)
        .bind(case.aggregate_id)
        .bind(SqlxJson(from_snapshot))
        .bind(SqlxJson(snapshot))
        .execute(pool)
        .await
        .expect_err("forged scheduler-family identity must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn scheduler_family_snapshots_bind_tenant_and_aggregate_identity(pool: PgPool) {
    let company_id = Uuid::new_v4();
    let foreign_company_id = Uuid::new_v4();
    sqlx::query("INSERT INTO companies(id,slug,display_name) VALUES($1,$2,$2),($3,$4,$4)")
        .bind(company_id)
        .bind(format!("scheduler-identity-{}", Uuid::new_v4()))
        .bind(foreign_company_id)
        .bind(format!("scheduler-identity-foreign-{}", Uuid::new_v4()))
        .execute(&pool)
        .await
        .expect("companies");

    let cases = [
        IdentityCase {
            table: "company_automation_job_events",
            aggregate_column: "job_id",
            baseline_event: "automation_job_baseline.v1",
            changed_event: "automation_job_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::AutomationJob,
        },
        IdentityCase {
            table: "company_runtime_daemon_events",
            aggregate_column: "daemon_id",
            baseline_event: "runtime_daemon_baseline.v1",
            changed_event: "runtime_daemon_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::RuntimeDaemon,
        },
        IdentityCase {
            table: "company_trigger_subscription_events",
            aggregate_column: "subscription_id",
            baseline_event: "trigger_subscription_baseline.v1",
            changed_event: "trigger_subscription_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::TriggerSubscription,
        },
        IdentityCase {
            table: "company_review_annotation_events",
            aggregate_column: "annotation_id",
            baseline_event: "review_annotation_baseline.v1",
            changed_event: "review_annotation_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::ReviewAnnotation,
        },
        IdentityCase {
            table: "company_dri_assignment_events",
            aggregate_column: "dri_assignment_id",
            baseline_event: "dri_assignment_baseline.v1",
            changed_event: "dri_assignment_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::DriAssignment,
        },
        IdentityCase {
            table: "company_agent_squad_events",
            aggregate_column: "squad_id",
            baseline_event: "agent_squad_baseline.v1",
            changed_event: "agent_squad_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::AgentSquad,
        },
        IdentityCase {
            table: "company_agent_squad_member_events",
            aggregate_column: "squad_member_id",
            baseline_event: "agent_squad_member_baseline.v1",
            changed_event: "agent_squad_member_changed.v1",
            aggregate_id: Uuid::new_v4(),
            snapshot_kind: SnapshotKind::AgentSquadMember,
        },
    ];

    for case in cases {
        let baseline = valid_snapshot(case.snapshot_kind, company_id, case.aggregate_id);
        let insert = format!(
            "INSERT INTO {table}(
                 company_id,{aggregate_column},aggregate_version,event_type,schema_version,
                 snapshot,actor
             ) VALUES($1,$2,1,'{baseline_event}',1,$3,'identity-fixture')",
            table = case.table,
            aggregate_column = case.aggregate_column,
            baseline_event = case.baseline_event,
        );
        sqlx::query(&insert)
            .bind(company_id)
            .bind(case.aggregate_id)
            .bind(SqlxJson(baseline.clone()))
            .execute(&pool)
            .await
            .expect("valid scheduler-family baseline");

        let mut forged_snapshot = baseline.clone();
        forged_snapshot["company_id"] = Value::String(foreign_company_id.to_string());
        forged_snapshot["id"] = Value::String(Uuid::new_v4().to_string());
        assert_rejected(
            &pool,
            case,
            company_id,
            baseline.clone(),
            forged_snapshot.clone(),
        )
        .await;

        let mut forged_from = baseline.clone();
        forged_from["company_id"] = Value::String(foreign_company_id.to_string());
        forged_from["id"] = Value::String(Uuid::new_v4().to_string());
        assert_rejected(&pool, case, company_id, forged_from, baseline).await;
    }
}

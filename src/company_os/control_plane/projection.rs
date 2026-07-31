use chrono::{DateTime, Utc};
use company_os_api::control_plane::{
    AuthorityVersion, AuthorityVersionVector, ExternalTransitionState, FieldAuthorityRole,
    ProjectionFreshness, ProvenanceSource, WorkLifecycleState,
};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(Clone, Debug, FromRow)]
pub(super) struct LockedWork {
    pub title: String,
    pub specification: Option<String>,
    pub state: String,
    pub requires_human: bool,
    pub terminal_run_id: Option<Uuid>,
    pub terminal_generation: i64,
    task_snapshot: SqlxJson<Value>,
}

#[derive(Clone, Debug, FromRow, Serialize)]
struct ExternalLinkSnapshot {
    bead_id: String,
    claim_id: Option<Uuid>,
    claim_sequence: Option<i64>,
    claim_status: Option<String>,
    claim_observation: Option<SqlxJson<Value>>,
    claim_resolution_hash: Option<String>,
    close_id: Option<Uuid>,
    close_sequence: Option<i64>,
    close_status: Option<String>,
    close_observation: Option<SqlxJson<Value>>,
    close_resolution_hash: Option<String>,
    evidence_id: Option<Uuid>,
    evidence_digest: Option<String>,
    evidence_captured_at: Option<DateTime<Utc>>,
    evidence_expires_at: Option<DateTime<Utc>>,
    evidence_gates: Option<SqlxJson<Value>>,
    evidence_source_revision: Option<String>,
}

#[derive(Clone, Debug, FromRow, Serialize)]
struct ContextSnapshot {
    task_id: Uuid,
    run_id: Option<Uuid>,
    dispatch_generation: Option<Uuid>,
    run_status: String,
    tool_calls: i32,
    log_tail: String,
    finished_at: Option<DateTime<Utc>>,
    updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug)]
pub(super) struct Projection {
    pub versions: AuthorityVersionVector,
    pub freshness: Vec<ProjectionFreshness>,
    pub linked_beads: Vec<String>,
    pub run_id: Option<Uuid>,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
}

async fn active_runs_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<(Value, Vec<Uuid>), sqlx::Error> {
    let rows: Vec<(
        Uuid,
        String,
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        SqlxJson<Value>,
    )> = sqlx::query_as(
        r#"SELECT id,status,started_at,finished_at,meta
               FROM agent_runs
               WHERE company_id=$1 AND task_id=$2
                 -- 'deferred' is a run parked on a sensor predicate: live work
                 -- with no live worker slot. Omitting it would make a parked
                 -- run invisible here and the task would project as having no
                 -- active run at all.
                 AND status IN ('running','waiting','deferred','settlement_pending')
                 AND external_system IN ('hsm','hsm_auto','external_adapter')
                 AND COALESCE(meta->>'task_lifecycle_authority','canonical') <> 'none'
               ORDER BY started_at,id"#,
    )
    .bind(company_id)
    .bind(work_id)
    .fetch_all(&mut **tx)
    .await?;
    let ids = rows.iter().map(|row| row.0).collect();
    let snapshot = Value::Array(
        rows.into_iter()
            .map(|(id, status, started_at, finished_at, meta)| {
                json!({
                    "id":id,
                    "status":status,
                    "started_at":started_at,
                    "finished_at":finished_at,
                    "task_lifecycle_authority":meta.0.get("task_lifecycle_authority"),
                })
            })
            .collect(),
    );
    Ok((snapshot, ids))
}

async fn context_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<Option<ContextSnapshot>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT task_id,run_id,dispatch_generation,run_status,tool_calls,
                  log_tail,finished_at,updated_at
           FROM task_run_snapshots
           WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(work_id)
    .fetch_optional(&mut **tx)
    .await
}

pub(super) async fn lock_work_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<Option<LockedWork>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT title,specification,state,requires_human,terminal_run_id,
                  terminal_generation,
                  jsonb_build_object(
                      'id',id,
                      'title',title,
                      'specification',specification,
                      'state',state,
                      'requires_human',requires_human,
                      'owner_persona',owner_persona,
                      'assignee_agent_id',assignee_agent_id,
                      'checked_out_by',checked_out_by,
                      'checked_out_until',checked_out_until,
                      'capability_refs',capability_refs,
                      'blocked_by_task_id',blocked_by_task_id,
                      'terminal_run_id',terminal_run_id,
                      'terminal_generation',terminal_generation,
                      'updated_at',updated_at
                  ) AS task_snapshot
           FROM tasks
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(work_id)
    .fetch_optional(&mut **tx)
    .await
}

fn digest(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).expect("authority snapshots are JSON values");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

async fn predecessor_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let snapshot: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT COALESCE(
               jsonb_agg(
                   jsonb_build_object('id',predecessor.id,'state',predecessor.state,
                                      'updated_at',predecessor.updated_at)
                   ORDER BY predecessor.id
               ),
               '[]'::jsonb
           )
           FROM (
               SELECT direct.id,direct.state,direct.updated_at
               FROM tasks current_task
               JOIN tasks direct
                 ON direct.company_id=current_task.company_id
                AND direct.id=current_task.blocked_by_task_id
               WHERE current_task.company_id=$1 AND current_task.id=$2
               UNION
               SELECT dependency_task.id,dependency_task.state,dependency_task.updated_at
               FROM task_dependencies dependency
               JOIN tasks dependency_task
                 ON dependency_task.company_id=dependency.company_id
                AND dependency_task.id=dependency.depends_on_task_id
               WHERE dependency.company_id=$1 AND dependency.task_id=$2
           ) predecessor"#,
    )
    .bind(company_id)
    .bind(work_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(snapshot.0)
}

async fn override_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let query = format!(
        r#"SELECT COALESCE((
               SELECT jsonb_build_object(
                   'id',effective.id,'action',effective.action,
                   'ledger_sequence',effective.ledger_sequence,
                   'receipt_id',effective.receipt_id
               )
               FROM ({}) effective
               WHERE effective.task_id=$2
           ),'null'::jsonb)"#,
        company_os_core::task_admission::EFFECTIVE_OPERATOR_OVERRIDE_SQL
    );
    let snapshot: SqlxJson<Value> = sqlx::query_scalar(&query)
        .bind(company_id)
        .bind(work_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok(snapshot.0)
}

async fn external_links_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
) -> Result<Vec<ExternalLinkSnapshot>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT link.bead_id,
                  claim.id AS claim_id,claim.ledger_sequence AS claim_sequence,
                  claim.status AS claim_status,claim.external_observation AS claim_observation,
                  claim.resolution_hash AS claim_resolution_hash,
                  close.id AS close_id,close.ledger_sequence AS close_sequence,
                  close.status AS close_status,close.external_observation AS close_observation,
                  close.resolution_hash AS close_resolution_hash,
                  evidence.id AS evidence_id,evidence.snapshot_digest AS evidence_digest,
                  evidence.captured_at AS evidence_captured_at,
                  evidence.expires_at AS evidence_expires_at,
                  evidence.gate_summary AS evidence_gates,
                  evidence.source_revision AS evidence_source_revision
           FROM bead_task_correlations link
           LEFT JOIN LATERAL (
               SELECT operation.id,operation.ledger_sequence,operation.status,
                      operation.external_observation,operation.resolution_hash
               FROM company_bead_outbox_operations operation
               WHERE operation.company_id=link.company_id
                 AND operation.task_id=link.task_id
                 AND operation.bead_id=link.bead_id
                 AND operation.operation='claim'
               ORDER BY operation.ledger_sequence DESC
               LIMIT 1
           ) claim ON true
           LEFT JOIN LATERAL (
               SELECT operation.id,operation.ledger_sequence,operation.status,
                      operation.external_observation,operation.resolution_hash
               FROM company_bead_outbox_operations operation
               WHERE operation.company_id=link.company_id
                 AND operation.task_id=link.task_id
                 AND operation.bead_id=link.bead_id
                 AND operation.operation='close'
               ORDER BY operation.ledger_sequence DESC
               LIMIT 1
           ) close ON true
           LEFT JOIN LATERAL (
               SELECT current.id,current.snapshot_digest,current.captured_at,current.expires_at,
                      current.gate_summary,current.source_revision
               FROM company_flywheel_bead_evidence current
               WHERE current.company_id=link.company_id
                 AND current.task_id=link.task_id
                 AND current.bead_id=link.bead_id
               ORDER BY current.captured_at DESC,current.id DESC
               LIMIT 1
           ) evidence ON true
           WHERE link.company_id=$1 AND link.task_id=$2 AND link.phase='linked'
           ORDER BY link.bead_id"#,
    )
    .bind(company_id)
    .bind(work_id)
    .fetch_all(&mut **tx)
    .await
}

async fn policy_snapshot_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
    principal_token_id: Uuid,
    principal_id: Uuid,
) -> Result<Value, sqlx::Error> {
    let snapshot: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT jsonb_build_object(
               'principal',(
                   SELECT jsonb_build_object(
                       'token_id',token.id,'token_status',token.status,
                       'token_expires_at',token.expires_at,
                       'principal_id',agent.id,'name',agent.name,
                       'agent_status',agent.status,'capabilities',agent.capabilities,
                       'adapter_config',agent.adapter_config,
                       'budget_monthly_cents',agent.budget_monthly_cents,
                       'agent_updated_at',agent.updated_at
                   )
                   FROM company_principal_tokens token
                   JOIN company_agents agent
                     ON agent.company_id=token.company_id AND agent.id=token.principal_id
                   WHERE token.company_id=$1 AND token.id=$3 AND agent.id=$4
               ),
               'autonomy_policy',(
                   SELECT jsonb_build_object(
                       'autonomy_enabled',policy.autonomy_enabled,
                       'kill_switch',policy.kill_switch,
                       'max_concurrent_runs',policy.max_concurrent_runs,
                       'daily_budget_usd',policy.daily_budget_usd,
                       'updated_at',policy.updated_at
                   )
                   FROM company_autonomy_policies policy WHERE policy.company_id=$1
               ),
               'occupied_other_tasks',(
                   SELECT count(DISTINCT occupied.task_id)::bigint
                   FROM (
                       SELECT run.task_id
                       FROM agent_runs run
                       WHERE run.company_id=$1 AND run.status='running'
                         AND run.task_id IS NOT NULL AND run.task_id<>$2
                         AND run.external_system IN ('hsm','hsm_auto','external_adapter')
                         AND COALESCE(run.meta->>'task_lifecycle_authority','canonical') <> 'none'
                       UNION
                       SELECT operation.task_id
                       FROM company_bead_outbox_operations operation
                       JOIN tasks task
                         ON task.company_id=operation.company_id AND task.id=operation.task_id
                       WHERE operation.company_id=$1 AND operation.operation='claim'
                         AND operation.task_id<>$2 AND task.state='open'
                         AND operation.status IN (
                             'prepared','executing','applied','reconciliation_required'
                         )
                   ) occupied
               ),
               'target_running_execution',EXISTS(
                   SELECT 1 FROM agent_runs run
                   WHERE run.company_id=$1 AND run.task_id=$2 AND run.status='running'
               ),
               'daily_spend_cents',(
                   SELECT COALESCE(round(sum(amount)*100),0)::bigint
                   FROM spend_events
                   WHERE company_id=$1 AND created_at>=date_trunc('day',now())
               ),
               'agent_spend_cents',(
                   SELECT COALESCE(round(sum(amount)*100),0)::bigint
                   FROM spend_events
                   WHERE company_id=$1 AND company_agent_id=$4
                     AND created_at>=date_trunc('month',now())
               ),
               'unresolved_agent_spend_events',(
                   SELECT count(*)::bigint
                   FROM spend_events
                   WHERE company_id=$1 AND company_agent_id IS NULL
                     AND agent_ref IS NOT NULL AND btrim(agent_ref)<>''
                     AND created_at>=date_trunc('month',now())
               )
           )"#,
    )
    .bind(company_id)
    .bind(work_id)
    .bind(principal_token_id)
    .bind(principal_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(snapshot.0)
}

fn claim_applied(link: &ExternalLinkSnapshot) -> bool {
    link.claim_status.as_deref() == Some("applied")
        && link
            .claim_observation
            .as_ref()
            .and_then(|value| value.0.get("classification"))
            .and_then(Value::as_str)
            .is_some_and(|value| matches!(value, "applied" | "lost_success"))
        && link
            .claim_observation
            .as_ref()
            .and_then(|value| value.0.get("external_status"))
            .and_then(Value::as_str)
            == Some("in_progress")
}

fn close_applied(link: &ExternalLinkSnapshot) -> bool {
    link.close_status.as_deref() == Some("applied")
        && link
            .close_observation
            .as_ref()
            .and_then(|value| value.0.get("classification"))
            .and_then(Value::as_str)
            .is_some_and(|value| matches!(value, "applied" | "lost_success"))
}

fn states(
    work: &LockedWork,
    links: &[ExternalLinkSnapshot],
) -> (WorkLifecycleState, ExternalTransitionState) {
    if links.is_empty() {
        let lifecycle = match work.state.as_str() {
            "in_progress" => WorkLifecycleState::Active,
            "blocked" => WorkLifecycleState::Blocked,
            "done" | "closed" => WorkLifecycleState::Completed,
            "cancelled" => WorkLifecycleState::Cancelled,
            _ if work.requires_human => WorkLifecycleState::NeedsHuman,
            _ => WorkLifecycleState::Available,
        };
        return (lifecycle, ExternalTransitionState::NotLinked);
    }
    if links.iter().any(|link| {
        link.claim_status.as_deref() == Some("reconciliation_required")
            || link.close_status.as_deref() == Some("reconciliation_required")
    }) {
        return (
            WorkLifecycleState::ReconciliationRequired,
            ExternalTransitionState::ReconciliationRequired,
        );
    }
    let all_claimed = links.iter().all(claim_applied);
    let all_closed = links.iter().all(close_applied);
    let any_claim_pending = links
        .iter()
        .any(|link| matches!(link.claim_status.as_deref(), Some("prepared" | "executing")));
    let any_close_pending = links
        .iter()
        .any(|link| matches!(link.close_status.as_deref(), Some("prepared" | "executing")));
    match work.state.as_str() {
        "done" | "closed" if all_closed => (
            WorkLifecycleState::Completed,
            ExternalTransitionState::Settled,
        ),
        "close_pending" if any_close_pending || !all_closed => (
            WorkLifecycleState::ClosePending,
            ExternalTransitionState::ClosePending,
        ),
        "close_pending" => (
            WorkLifecycleState::ReconciliationRequired,
            ExternalTransitionState::ReconciliationRequired,
        ),
        "in_progress" if all_claimed => (
            WorkLifecycleState::Active,
            ExternalTransitionState::ClaimSettled,
        ),
        "in_progress" | "done" | "closed" => (
            WorkLifecycleState::ReconciliationRequired,
            ExternalTransitionState::ReconciliationRequired,
        ),
        _ if any_claim_pending => (
            WorkLifecycleState::ClaimPending,
            ExternalTransitionState::ClaimPending,
        ),
        "blocked" => (
            WorkLifecycleState::Blocked,
            if all_claimed {
                ExternalTransitionState::ClaimSettled
            } else {
                ExternalTransitionState::LinkedAvailable
            },
        ),
        "cancelled" => (
            WorkLifecycleState::Cancelled,
            if all_closed {
                ExternalTransitionState::Settled
            } else {
                ExternalTransitionState::ReconciliationRequired
            },
        ),
        _ if work.requires_human => (
            WorkLifecycleState::NeedsHuman,
            if all_claimed {
                ExternalTransitionState::ClaimSettled
            } else {
                ExternalTransitionState::LinkedAvailable
            },
        ),
        _ => (
            WorkLifecycleState::Available,
            if all_claimed {
                ExternalTransitionState::ClaimSettled
            } else {
                ExternalTransitionState::LinkedAvailable
            },
        ),
    }
}

pub(super) async fn project_locked_work_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    work_id: Uuid,
    work: &LockedWork,
    principal_token_id: Uuid,
    principal_id: Uuid,
    _actor: &str,
    evaluated_at: DateTime<Utc>,
) -> Result<Projection, sqlx::Error> {
    let predecessors = predecessor_snapshot_tx(tx, company_id, work_id).await?;
    let operator_override = override_snapshot_tx(tx, company_id, work_id).await?;
    let (active_runs, active_run_ids) = active_runs_snapshot_tx(tx, company_id, work_id).await?;
    let context_snapshot = context_snapshot_tx(tx, company_id, work_id).await?;
    let links = external_links_tx(tx, company_id, work_id).await?;
    let policy =
        policy_snapshot_tx(tx, company_id, work_id, principal_token_id, principal_id).await?;
    let company = json!({
        "task":work.task_snapshot.0,
        "predecessors":predecessors,
        "operator_override":operator_override,
        "active_runs":active_runs,
    });
    let external = serde_json::to_value(&links).expect("external snapshots are serializable");
    let context_run_id = context_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.run_id);
    let context = json!({
        "task_id":work_id,
        "title":work.title,
        "specification":work.specification,
        "run_snapshot":context_snapshot,
    });
    let versions = AuthorityVersionVector {
        authorities: vec![
            AuthorityVersion {
                role: FieldAuthorityRole::CompanyLedger,
                version: digest(&company),
            },
            AuthorityVersion {
                role: FieldAuthorityRole::ExternalWorkLedger,
                version: digest(&external),
            },
            AuthorityVersion {
                role: FieldAuthorityRole::PolicyAuthority,
                version: digest(&policy),
            },
            AuthorityVersion {
                role: FieldAuthorityRole::ContextStore,
                version: digest(&context),
            },
        ],
        evaluated_at,
    };
    let freshness = vec![
        ProjectionFreshness {
            source: ProvenanceSource::CompanyLedger,
            observed_at: evaluated_at,
            stale: false,
        },
        ProjectionFreshness {
            source: ProvenanceSource::ExternalWorkLedger,
            observed_at: evaluated_at,
            stale: false,
        },
        ProjectionFreshness {
            source: ProvenanceSource::PolicyAuthority,
            observed_at: evaluated_at,
            stale: false,
        },
        ProjectionFreshness {
            source: ProvenanceSource::ContextStore,
            observed_at: evaluated_at,
            stale: false,
        },
    ];
    let linked_beads = links.iter().map(|link| link.bead_id.clone()).collect();
    let (mut lifecycle, external_transition) = states(work, &links);
    let canonical_run_id = work
        .terminal_run_id
        .or_else(|| match active_run_ids.as_slice() {
            [run_id] => Some(*run_id),
            _ => None,
        });
    let run_snapshot_consistent = match canonical_run_id {
        Some(run_id) => context_run_id == Some(run_id),
        None => context_run_id.is_none(),
    };
    if active_run_ids.len() > 1 || !run_snapshot_consistent {
        lifecycle = WorkLifecycleState::ReconciliationRequired;
    }
    let run_id = run_snapshot_consistent
        .then_some(canonical_run_id)
        .flatten();
    Ok(Projection {
        versions,
        freshness,
        linked_beads,
        run_id,
        lifecycle,
        external_transition,
    })
}

pub(super) fn version_roles_equal(
    expected: &AuthorityVersionVector,
    current: &AuthorityVersionVector,
) -> bool {
    expected.authorities.len() == current.authorities.len()
        && expected.authorities.iter().all(|left| {
            current
                .authorities
                .iter()
                .any(|right| left.role == right.role && left.version == right.version)
        })
}

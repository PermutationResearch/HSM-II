use super::*;
use company_os_core::step_policy::{derive_outcome, PredecessorOutcome};

pub(super) async fn progress_frame_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    frame_id: Uuid,
    node: &PlannedWorkflowNode,
    actor: &str,
    deadline_seconds: Option<i64>,
    workflow_max_spend_micros: Option<u64>,
) -> Result<Value, ApiError> {
    let frame = frame_checkpoint(tx, company_id, run_id, frame_id).await?;
    if matches!(
        node.directive,
        SequentialNodeDirective::Parallel { .. } | SequentialNodeDirective::Loop { .. }
    ) {
        return super::composition::progress_composition_tx(
            tx,
            company_id,
            run_id,
            root_task_id,
            &frame,
            node,
            actor,
            workflow_max_spend_micros,
        )
        .await;
    }
    match frame.status.as_str() {
        "queued" => {
            lower_queued_frame(
                tx,
                company_id,
                run_id,
                root_task_id,
                &frame,
                node,
                actor,
                deadline_seconds,
            )
            .await
        }
        "waiting" | "running" => reconcile_active_frame(tx, company_id, run_id, &frame, node).await,
        status => Ok(json!({"state": "settled", "status": status})),
    }
}

pub(super) async fn frame_checkpoint(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    frame_id: Uuid,
) -> Result<FrameCheckpoint, ApiError> {
    sqlx::query_as::<_, FrameCheckpoint>(
        r#"SELECT id,status,node_task_id,wait_condition_id,approval_request_id
           FROM company_workflow_frames
           WHERE company_id=$1 AND workflow_run_id=$2 AND id=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(frame_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .ok_or_else(|| not_found("workflow frame not found"))
}

#[allow(clippy::too_many_arguments)]
async fn lower_queued_frame(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    frame: &FrameCheckpoint,
    node: &PlannedWorkflowNode,
    actor: &str,
    deadline_seconds: Option<i64>,
) -> Result<Value, ApiError> {
    let deadline = wait_deadline(deadline_seconds)?;
    match &node.directive {
        SequentialNodeDirective::Task { execution_policy }
        | SequentialNodeDirective::Review {
            execution_policy, ..
        } => {
            let reviewer = if matches!(&node.directive, SequentialNodeDirective::Review { .. }) {
                sqlx::query_scalar::<_, String>(
                    "SELECT reviewer_actor FROM company_workflow_frames WHERE company_id=$1 AND id=$2",
                )
                .bind(company_id)
                .bind(frame.id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(internal)?
            } else {
                None
            };
            let child_task_id = materialize_child_task(
                tx,
                company_id,
                root_task_id,
                frame.id,
                node,
                execution_policy,
                reviewer.as_deref(),
                None,
            )
            .await?;
            let condition_id = Uuid::new_v4();
            transition_tx(
                tx,
                company_id,
                frame.id,
                "queued",
                "waiting",
                json!({
                    "lowering": "canonical_child_task",
                    "node_task_id": child_task_id,
                    "actor": actor,
                }),
                TransitionEvidence {
                    node_task_id: Some(child_task_id),
                    wait_condition_id: Some(condition_id),
                    executor_evidence: Some(super::workflow_node_selector_evidence(
                        node,
                        execution_policy,
                    )?),
                    ..Default::default()
                },
            )
            .await?;
            park_with_identity(
                tx,
                company_id,
                run_id,
                root_task_id,
                condition_id,
                WaitPredicateKind::TaskReachesState,
                json!({"task_id": child_task_id, "states": ["done", "closed"]}),
                deadline,
            )
            .await?;
            Ok(json!({
                "state": "waiting",
                "wait_kind": "canonical_child_task",
                "node_task_id": child_task_id,
                "wait_condition_id": condition_id,
                "worker_capacity_released": true,
            }))
        }
        SequentialNodeDirective::Approval { authority, when } => {
            let approval_id = Uuid::new_v4();
            let decision_kind = format!("workflow:{}", node.node_id);
            let decision_envelope = super::build_workflow_decision_envelope(
                root_task_id,
                frame.id,
                &node.node_id,
                authority,
                when.as_deref().unwrap_or("before execution"),
                Some(deadline),
            );
            sqlx::query(
                r#"INSERT INTO company_approval_requests(
                       id,company_id,risk_domain,risk_level,action_type,
                       subject_type,subject_id,request_payload,policy_reason,
                       status,requested_by,expires_at
                   ) VALUES($1,$2,'workflow','high',$3,'task',$4,$5,$6,
                            'pending',$7,$8)"#,
            )
            .bind(approval_id)
            .bind(company_id)
            .bind(&decision_kind)
            .bind(root_task_id.to_string())
            .bind(SqlxJson(json!({
                "workflow_frame_id": frame.id,
                "workflow_node_id": node.node_id,
                "authority": authority,
                "when": when,
                "decision_envelope": decision_envelope,
            })))
            .bind(format!("workflow approval node {}", node.node_id))
            .bind(actor)
            .bind(deadline)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
            let condition_id = Uuid::new_v4();
            transition_tx(
                tx,
                company_id,
                frame.id,
                "queued",
                "waiting",
                json!({
                    "lowering": "company_approval_request",
                    "approval_request_id": approval_id,
                    "authority": authority,
                    "actor": actor,
                }),
                TransitionEvidence {
                    wait_condition_id: Some(condition_id),
                    approval_request_id: Some(approval_id),
                    ..Default::default()
                },
            )
            .await?;
            park_with_identity(
                tx,
                company_id,
                run_id,
                root_task_id,
                condition_id,
                WaitPredicateKind::HumanApproval,
                json!({
                    "task_id": root_task_id,
                    "decision_kind": decision_kind,
                    "approval_request_id": approval_id,
                }),
                deadline,
            )
            .await?;
            Ok(json!({
                "state": "waiting",
                "wait_kind": "human_approval",
                "approval_request_id": approval_id,
                "wait_condition_id": condition_id,
                "worker_capacity_released": true,
            }))
        }
        SequentialNodeDirective::Wait { predicate } => {
            let (kind, args) = parse_authored_wait(predicate, root_task_id)?;
            company_os_core::wait_condition::PredicateArgs::parse(kind, &args).map_err(
                |error| {
                    conflict(json!({
                        "error": format!("workflow wait predicate is invalid: {error}"),
                        "code": "workflow_wait_invalid",
                    }))
                },
            )?;
            let condition_id = Uuid::new_v4();
            transition_tx(
                tx,
                company_id,
                frame.id,
                "queued",
                "waiting",
                json!({
                    "lowering": "deferred_wait",
                    "predicate": predicate,
                    "actor": actor,
                }),
                TransitionEvidence {
                    wait_condition_id: Some(condition_id),
                    ..Default::default()
                },
            )
            .await?;
            park_with_identity(
                tx,
                company_id,
                run_id,
                root_task_id,
                condition_id,
                kind,
                args,
                deadline,
            )
            .await?;
            Ok(json!({
                "state": "waiting",
                "wait_kind": kind.as_str(),
                "wait_condition_id": condition_id,
                "worker_capacity_released": true,
            }))
        }
        SequentialNodeDirective::Sequence => Err(internal_message(
            "sequence containers are not actionable frames".into(),
        )),
        SequentialNodeDirective::Parallel { .. } | SequentialNodeDirective::Loop { .. } => {
            unreachable!("composition frames are lowered by the composition module")
        }
    }
}

pub(super) async fn materialize_child_task(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    root_task_id: Uuid,
    frame_id: Uuid,
    node: &PlannedWorkflowNode,
    execution_policy: &company_os_core::workflow_definition::NodeExecutionPolicy,
    owner_persona: Option<&str>,
    isolation_key: Option<&str>,
) -> Result<Uuid, ApiError> {
    let display_number = crate::company_os::http_tasks::next_task_display_number_tx(tx, company_id)
        .await
        .map_err(internal)?;
    let mut capability_refs = execution_policy
        .capabilities()
        .iter()
        .map(|capability| json!({"kind": "skill", "ref": capability}))
        .collect::<Vec<_>>();
    if let Some(isolation_key) = isolation_key {
        capability_refs.push(json!({
            "kind": "workflow_isolation",
            "isolation_key": isolation_key,
            "workflow_frame_id": frame_id,
        }));
    }
    let step_policy = serde_json::to_value(execution_policy)
        .map_err(|error| internal_message(error.to_string()))?;
    let task_id = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,specification,state,display_number,parent_task_id,
               capability_refs,owner_persona,step_policy
           ) VALUES($1,$2,$3,'open',$4,$5,$6,$7,$8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(node.label.as_deref().unwrap_or(&node.node_id))
    .bind(format!(
        "Workflow node {} (frame {}) under canonical task {}.",
        node.node_id, frame_id, root_task_id
    ))
    .bind(display_number)
    .bind(root_task_id)
    .bind(SqlxJson(capability_refs))
    .bind(owner_persona)
    .bind(SqlxJson(step_policy))
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    super::super::human_preferences::inherit_task_subject_tx(tx, company_id, task_id, root_task_id)
        .await
        .map_err(internal)?;
    Ok(task_id)
}

async fn reconcile_active_frame(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    frame: &FrameCheckpoint,
    node: &PlannedWorkflowNode,
) -> Result<Value, ApiError> {
    let root_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
    if root_status == "deferred" {
        return Ok(json!({
            "state": "waiting",
            "worker_capacity_released": true,
            "wait_condition_id": frame.wait_condition_id,
        }));
    }
    if root_status != "running" {
        return Err(conflict(json!({
            "error": "workflow root run is not active for frame reconciliation",
            "run_status": root_status,
        })));
    }

    if let Some(node_task_id) = frame.node_task_id {
        let settled: Option<(Uuid, String, String)> = sqlx::query_as(
            r#"SELECT run.id,run.status,task.state
               FROM tasks task
               JOIN LATERAL (
                   SELECT id,status,finished_at FROM agent_runs
                   WHERE company_id=task.company_id AND task_id=task.id
                   ORDER BY finished_at DESC NULLS FIRST,started_at DESC
                   LIMIT 1
               ) run ON TRUE
               WHERE task.company_id=$1 AND task.id=$2"#,
        )
        .bind(company_id)
        .bind(node_task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
        let Some((node_run_id, run_status, task_state)) = settled else {
            return Ok(json!({"state": "waiting", "reason": "child_run_not_started"}));
        };
        // Mirror composition.rs's reconcile_composition_children: classify the
        // canonical child's outcome via the shared step_policy helper instead of
        // only recognizing the success shape. Previously an errored child run
        // (agent_runs.status='error') fell through to the same "waiting" result
        // as a not-yet-settled child, so this node never transitioned to
        // "failed" and relied on the (up to 7-day) wait-deadline path instead.
        let outcome = derive_outcome(&task_state, Some(run_status.as_str()));
        let (expected, terminal, state_label) = match outcome {
            PredecessorOutcome::Succeeded => ("running", "succeeded", "succeeded"),
            PredecessorOutcome::Failed => ("running", "failed", "failed"),
            PredecessorOutcome::Cancelled => (frame.status.as_str(), "cancelled", "cancelled"),
            PredecessorOutcome::Skipped | PredecessorOutcome::Pending => {
                return Ok(json!({
                    "state": "waiting",
                    "reason": "canonical_child_not_settled",
                    "node_run_status": run_status,
                    "node_task_state": task_state,
                }));
            }
        };
        if frame.status == "waiting" && outcome != PredecessorOutcome::Cancelled {
            transition_tx(
                tx,
                company_id,
                frame.id,
                "waiting",
                "running",
                json!({"reconciled_from": "canonical_child_settlement"}),
                TransitionEvidence {
                    node_task_id: Some(node_task_id),
                    node_run_id: Some(node_run_id),
                    ..Default::default()
                },
            )
            .await?;
        }
        let spend_by_unit = child_run_spend(tx, company_id, node_run_id).await?;
        transition_tx(
            tx,
            company_id,
            frame.id,
            expected,
            terminal,
            json!({"reconciled_from": "canonical_child_settlement"}),
            TransitionEvidence {
                node_task_id: Some(node_task_id),
                node_run_id: Some(node_run_id),
                executor_evidence: Some(json!({
                    "canonical_node_run_id": node_run_id,
                    "canonical_node_task_id": node_task_id,
                    "terminal_status": run_status,
                    "task_state": task_state,
                    "spend_by_unit": spend_by_unit,
                })),
                ..Default::default()
            },
        )
        .await?;
        return Ok(json!({
            "state": state_label,
            "node_task_id": node_task_id,
            "node_run_id": node_run_id,
            "spend_by_unit": spend_by_unit,
        }));
    }

    if let Some(approval_id) = frame.approval_request_id {
        let status: String = sqlx::query_scalar(
            "SELECT status FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(approval_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal)?;
        if status != "approved" {
            return Ok(json!({"state": "waiting", "approval_status": status}));
        }
    } else if let Some(condition_id) = frame.wait_condition_id {
        let condition_exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM run_wait_conditions WHERE company_id=$1 AND id=$2)",
        )
        .bind(company_id)
        .bind(condition_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal)?;
        if condition_exists {
            return Ok(json!({"state": "waiting"}));
        }
    }

    if frame.status == "waiting" {
        transition_tx(
            tx,
            company_id,
            frame.id,
            "waiting",
            "running",
            json!({"reconciled_from": "deferred_condition"}),
            TransitionEvidence::default(),
        )
        .await?;
    }
    transition_tx(
        tx,
        company_id,
        frame.id,
        "running",
        "succeeded",
        json!({"reconciled_from": "deferred_condition"}),
        TransitionEvidence::default(),
    )
    .await?;
    Ok(json!({"state": "succeeded", "node_id": node.node_id}))
}

#[derive(Default)]
pub(super) struct TransitionEvidence {
    pub(super) node_task_id: Option<Uuid>,
    pub(super) node_run_id: Option<Uuid>,
    pub(super) wait_condition_id: Option<Uuid>,
    pub(super) approval_request_id: Option<Uuid>,
    pub(super) executor_evidence: Option<Value>,
}

pub(super) async fn transition_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    frame_id: Uuid,
    expected_status: &str,
    new_status: &str,
    payload: Value,
    evidence: TransitionEvidence,
) -> Result<Value, ApiError> {
    let executor_evidence = if let Some(next) = evidence.executor_evidence {
        let prior: Option<SqlxJson<Value>> = sqlx::query_scalar(
            "SELECT executor_evidence FROM company_workflow_frames WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(frame_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
        let mut merged = prior
            .and_then(|value| value.0.as_object().cloned())
            .unwrap_or_default();
        if let Some(next_object) = next.as_object() {
            for (key, value) in next_object {
                merged.insert(key.clone(), value.clone());
            }
            Some(Value::Object(merged))
        } else {
            Some(next)
        }
    } else {
        None
    };
    let transitioned: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_workflow_frame_transition(
               $1,$2,$3,$4,$5,NULL,NULL,$6,$7,$8,$9,$10
           )"#,
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(expected_status)
    .bind(new_status)
    .bind(SqlxJson(payload))
    .bind(evidence.node_task_id)
    .bind(evidence.node_run_id)
    .bind(evidence.wait_condition_id)
    .bind(evidence.approval_request_id)
    .bind(executor_evidence.map(SqlxJson))
    .fetch_one(&mut **tx)
    .await
    .map_err(frame_database_error)?;
    Ok(transitioned.0)
}

#[allow(clippy::too_many_arguments)]
async fn park_with_identity(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Uuid,
    condition_id: Uuid,
    predicate: WaitPredicateKind,
    args: Value,
    deadline: chrono::DateTime<chrono::Utc>,
) -> Result<(), ApiError> {
    crate::company_os::wait_poller::park_run_with_id_tx(
        tx,
        company_id,
        run_id,
        condition_id,
        Some(task_id),
        predicate,
        args,
        WaitSchedule::default(),
        deadline,
    )
    .await
    .map_err(|error| match error {
        crate::company_os::wait_poller::ParkError::RunNotRunning => {
            conflict(json!({"error": "workflow root run is not running"}))
        }
        crate::company_os::wait_poller::ParkError::NotOwned => {
            not_found("workflow root run not found")
        }
        crate::company_os::wait_poller::ParkError::Db(error) => internal(error),
    })?;
    Ok(())
}

fn wait_deadline(seconds: Option<i64>) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    let seconds = seconds.unwrap_or(24 * 60 * 60);
    if !(1..=7 * 24 * 60 * 60).contains(&seconds) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "deadline_seconds must be between 1 and 604800"})),
        ));
    }
    Ok(chrono::Utc::now() + chrono::Duration::seconds(seconds))
}

fn parse_authored_wait(
    predicate: &str,
    root_task_id: Uuid,
) -> Result<(WaitPredicateKind, Value), ApiError> {
    if let Some(path) = predicate.strip_prefix("workspace_artifact:") {
        return Ok((WaitPredicateKind::WorkspaceArtifact, json!({"path": path})));
    }
    if let Some(rest) = predicate.strip_prefix("task_reaches_state:") {
        let Some((task_id, states)) = rest.split_once(':') else {
            return Err(conflict(
                json!({"error": "task wait requires task uuid and states"}),
            ));
        };
        let task_id = Uuid::parse_str(task_id)
            .map_err(|_| conflict(json!({"error": "task wait contains an invalid uuid"})))?;
        let states = states
            .split(',')
            .map(str::trim)
            .filter(|state| !state.is_empty())
            .collect::<Vec<_>>();
        return Ok((
            WaitPredicateKind::TaskReachesState,
            json!({"task_id": task_id, "states": states}),
        ));
    }
    if let Some(decision_kind) = predicate.strip_prefix("human_approval:") {
        return Ok((
            WaitPredicateKind::HumanApproval,
            json!({"task_id": root_task_id, "decision_kind": decision_kind}),
        ));
    }
    Err(conflict(json!({
        "error": "wait predicate is not supported by the sequential baseline",
        "code": "workflow_wait_not_supported",
        "predicate": predicate,
        "supported": [
            "workspace_artifact:<relative-path>",
            "task_reaches_state:<uuid>:<state,...>",
            "human_approval:<decision-kind>"
        ],
    })))
}

pub(super) async fn child_run_spend(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Value, ApiError> {
    let spend: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_object_agg(unit,total), '{}'::jsonb)
           FROM (
               SELECT unit,SUM(amount)::text AS total
               FROM spend_events
               WHERE company_id=$1 AND run_id=$2
               GROUP BY unit
           ) totals"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(spend.0)
}

#[cfg(test)]
mod tests;

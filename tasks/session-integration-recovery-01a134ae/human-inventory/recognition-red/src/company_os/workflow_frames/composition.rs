use super::*;

use company_os_core::step_policy::{derive_outcome, PredecessorOutcome};

#[derive(sqlx::FromRow)]
struct CompositionChildFrame {
    id: Uuid,
    node_id: String,
    status: String,
    isolation_key: Option<String>,
    node_task_id: Option<Uuid>,
    node_run_id: Option<Uuid>,
}

pub(super) async fn progress_composition_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    frame: &FrameCheckpoint,
    node: &PlannedWorkflowNode,
    actor: &str,
    workflow_max_spend_micros: Option<u64>,
) -> Result<Value, ApiError> {
    if frame.status == "queued" {
        lowering::transition_tx(
            tx,
            company_id,
            frame.id,
            "queued",
            "running",
            json!({
                "composition_event": "container_started",
                "node_id": node.node_id,
            }),
            lowering::TransitionEvidence::default(),
        )
        .await?;
    }

    let hard_stop = composition_hard_stop(
        tx,
        company_id,
        run_id,
        root_task_id,
        workflow_max_spend_micros,
    )
    .await?;
    if let Some(stop) = hard_stop {
        cancel_open_children(tx, company_id, frame.id, hard_stop_name(stop)).await?;
        let (terminal_status, event_type) = match stop {
            CompositionHardStop::Cancelled => ("cancelled", "workflow_composition_cancelled"),
            CompositionHardStop::BudgetExhausted => {
                ("failed", "workflow_composition_budget_exhausted")
            }
        };
        append_composition_event_tx(
            tx,
            company_id,
            run_id,
            frame.id,
            event_type,
            json!({"hard_stop": hard_stop_name(stop), "new_admission_refused": true}),
        )
        .await?;
        lowering::transition_tx(
            tx,
            company_id,
            frame.id,
            "running",
            terminal_status,
            json!({
                "composition_event": "hard_stop",
                "hard_stop": hard_stop_name(stop),
                "new_admission_refused": true,
            }),
            lowering::TransitionEvidence::default(),
        )
        .await?;
        return Ok(json!({
            "state": terminal_status,
            "hard_stop": hard_stop_name(stop),
            "new_admission_refused": true,
        }));
    }

    match &node.directive {
        SequentialNodeDirective::Parallel {
            max_concurrency,
            children,
        } => {
            progress_parallel_tx(
                tx,
                company_id,
                run_id,
                root_task_id,
                frame.id,
                children,
                *max_concurrency,
                actor,
            )
            .await
        }
        SequentialNodeDirective::Loop {
            max_iterations,
            until,
            children,
        } => {
            progress_loop_tx(
                tx,
                company_id,
                run_id,
                root_task_id,
                frame.id,
                children,
                *max_iterations,
                until,
                actor,
            )
            .await
        }
        _ => unreachable!("composition progress requires a composition directive"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn progress_parallel_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    parent_frame_id: Uuid,
    children: &[PlannedWorkflowNode],
    max_concurrency: u32,
    actor: &str,
) -> Result<Value, ApiError> {
    reconcile_composition_children(tx, company_id, run_id, parent_frame_id, None).await?;
    let child_frames = load_composition_children(tx, company_id, parent_frame_id, None).await?;
    let statuses = statuses_by_node(&child_frames)?;
    match next_parallel_decision(children, &statuses, max_concurrency, None) {
        ParallelDecision::Admit(nodes) => {
            let mut admitted = Vec::with_capacity(nodes.len());
            for child in nodes {
                let child_index = children
                    .iter()
                    .filter(|candidate| candidate.is_actionable())
                    .position(|candidate| candidate.node_id == child.node_id)
                    .ok_or_else(|| internal_message("parallel child index is missing".into()))?;
                admitted.push(
                    admit_composition_child_tx(
                        tx,
                        company_id,
                        run_id,
                        root_task_id,
                        parent_frame_id,
                        child,
                        child_index,
                        None,
                        true,
                        actor,
                        false,
                    )
                    .await?,
                );
            }
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_parallel_children_admitted",
                json!({
                    "admitted": admitted,
                    "max_concurrency": max_concurrency,
                    "capacity_held": admitted.len(),
                }),
            )
            .await?;
            Ok(json!({
                "state": "running",
                "composition": "parallel",
                "admitted": admitted,
                "max_concurrency": max_concurrency,
                "active_children": active_count(tx, company_id, parent_frame_id).await?,
                "worker_capacity_released": true,
            }))
        }
        ParallelDecision::Hold => Ok(json!({
            "state": "running",
            "composition": "parallel",
            "decision": "capacity_held",
            "max_concurrency": max_concurrency,
            "active_children": active_count(tx, company_id, parent_frame_id).await?,
            "worker_capacity_released": true,
        })),
        ParallelDecision::JoinSucceeded => {
            let spend = composition_spend_by_unit(tx, company_id, root_task_id).await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_parallel_joined",
                json!({"join_rule": "all_success", "spend_by_unit": spend}),
            )
            .await?;
            lowering::transition_tx(
                tx,
                company_id,
                parent_frame_id,
                "running",
                "succeeded",
                json!({"composition_event": "parallel_joined", "join_rule": "all_success"}),
                lowering::TransitionEvidence {
                    executor_evidence: Some(json!({
                        "composition": "parallel",
                        "join_rule": "all_success",
                        "spend_by_unit": spend,
                    })),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({"state": "succeeded", "join_rule": "all_success", "spend_by_unit": spend}))
        }
        ParallelDecision::JoinFailed => {
            cancel_open_children(tx, company_id, parent_frame_id, "parallel_join_failed").await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_parallel_join_failed",
                json!({"join_rule": "all_success"}),
            )
            .await?;
            lowering::transition_tx(
                tx,
                company_id,
                parent_frame_id,
                "running",
                "failed",
                json!({"composition_event": "parallel_join_failed", "join_rule": "all_success"}),
                lowering::TransitionEvidence::default(),
            )
            .await?;
            Ok(json!({"state": "failed", "join_rule": "all_success"}))
        }
        ParallelDecision::HardStop(_) => unreachable!("hard stops are handled before dispatch"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn progress_loop_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    parent_frame_id: Uuid,
    children: &[PlannedWorkflowNode],
    max_iterations: u32,
    until: &company_os_core::workflow_frame::LoopStopCondition,
    actor: &str,
) -> Result<Value, ApiError> {
    let iteration = current_loop_iteration(tx, company_id, parent_frame_id).await?;
    reconcile_composition_children(tx, company_id, run_id, parent_frame_id, Some(iteration))
        .await?;
    let child_frames =
        load_composition_children(tx, company_id, parent_frame_id, Some(iteration)).await?;
    let statuses = statuses_by_node(&child_frames)?;
    let task_states = task_states_by_node(tx, company_id, &child_frames).await?;
    match next_loop_decision(
        children,
        &statuses,
        &task_states,
        iteration,
        max_iterations,
        until,
        None,
    ) {
        LoopDecision::Admit(child) | LoopDecision::Skip(child) => {
            let skip = matches!(
                next_loop_decision(
                    children,
                    &statuses,
                    &task_states,
                    iteration,
                    max_iterations,
                    until,
                    None,
                ),
                LoopDecision::Skip(_)
            );
            let child_index = children
                .iter()
                .filter(|candidate| candidate.is_actionable())
                .position(|candidate| candidate.node_id == child.node_id)
                .ok_or_else(|| internal_message("loop child index is missing".into()))?;
            let admitted = admit_composition_child_tx(
                tx,
                company_id,
                run_id,
                root_task_id,
                parent_frame_id,
                child,
                child_index,
                Some(iteration),
                false,
                actor,
                skip,
            )
            .await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                if skip {
                    "workflow_loop_child_skipped"
                } else {
                    "workflow_loop_iteration_child_admitted"
                },
                json!({
                    "iteration": iteration,
                    "child": admitted,
                    "skipped": skip,
                }),
            )
            .await?;
            Ok(json!({
                "state": "running",
                "composition": "loop",
                "iteration": iteration,
                "admitted": admitted,
                "skipped": skip,
                "worker_capacity_released": true,
            }))
        }
        LoopDecision::Hold => Ok(json!({
            "state": "running",
            "composition": "loop",
            "iteration": iteration,
            "decision": "child_pending",
            "worker_capacity_released": true,
        })),
        LoopDecision::StopSatisfied => {
            let spend = composition_spend_by_unit(tx, company_id, root_task_id).await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_loop_stop_satisfied",
                json!({"iteration": iteration, "until": until, "spend_by_unit": spend}),
            )
            .await?;
            lowering::transition_tx(
                tx,
                company_id,
                parent_frame_id,
                "running",
                "succeeded",
                json!({"composition_event": "loop_stop_satisfied", "iteration": iteration}),
                lowering::TransitionEvidence {
                    executor_evidence: Some(json!({
                        "composition": "loop",
                        "iterations": iteration,
                        "stop_condition": until,
                        "spend_by_unit": spend,
                    })),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "state": "succeeded",
                "stop_condition_satisfied": true,
                "iteration": iteration,
                "spend_by_unit": spend,
            }))
        }
        LoopDecision::StartNextIteration => {
            let next_iteration = iteration + 1;
            let first_child = children
                .iter()
                .find(|candidate| candidate.is_actionable())
                .ok_or_else(|| internal_message("loop has no actionable child".into()))?;
            let admitted = admit_composition_child_tx(
                tx,
                company_id,
                run_id,
                root_task_id,
                parent_frame_id,
                first_child,
                0,
                Some(next_iteration),
                false,
                actor,
                false,
            )
            .await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_loop_iteration_settled",
                json!({
                    "iteration": iteration,
                    "stop_condition_satisfied": false,
                    "next_iteration": next_iteration,
                    "admitted": admitted,
                }),
            )
            .await?;
            Ok(json!({
                "state": "running",
                "composition": "loop",
                "iteration": iteration,
                "next_iteration": next_iteration,
                "admitted": admitted,
                "stop_condition_satisfied": false,
                "worker_capacity_released": true,
            }))
        }
        LoopDecision::MaxIterationsExhausted => {
            let spend = composition_spend_by_unit(tx, company_id, root_task_id).await?;
            append_composition_event_tx(
                tx,
                company_id,
                run_id,
                parent_frame_id,
                "workflow_loop_max_iterations_exhausted",
                json!({
                    "iteration": iteration,
                    "max_iterations": max_iterations,
                    "next_legal_action": "human_gate_required",
                    "spend_by_unit": spend,
                }),
            )
            .await?;
            lowering::transition_tx(
                tx,
                company_id,
                parent_frame_id,
                "running",
                "failed",
                json!({
                    "composition_event": "loop_max_iterations_exhausted",
                    "iteration": iteration,
                    "max_iterations": max_iterations,
                    "next_legal_action": "human_gate_required",
                }),
                lowering::TransitionEvidence {
                    executor_evidence: Some(json!({
                        "composition": "loop",
                        "iterations": iteration,
                        "max_iterations": max_iterations,
                        "stop_condition": until,
                        "outcome": "human_gate_required",
                        "spend_by_unit": spend,
                    })),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "state": "failed",
                "reason": "max_iterations_exhausted",
                "iteration": iteration,
                "next_legal_action": "human_gate_required",
                "spend_by_unit": spend,
            }))
        }
        LoopDecision::HardStop(_) => unreachable!("hard stops are handled before dispatch"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn admit_composition_child_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    parent_frame_id: Uuid,
    child: &PlannedWorkflowNode,
    child_index: usize,
    iteration: Option<u32>,
    require_isolated_sandbox: bool,
    actor: &str,
    skip: bool,
) -> Result<Value, ApiError> {
    let execution_policy = match &child.directive {
        SequentialNodeDirective::Task { execution_policy }
        | SequentialNodeDirective::Review {
            execution_policy, ..
        } => execution_policy,
        _ => {
            return Err(conflict(json!({
                "error": "bounded composition currently lowers only canonical Task and Review children",
                "code": "workflow_composition_child_not_supported",
                "node_id": child.node_id,
                "node_kind": node_kind_name(child.node_kind),
            })));
        }
    };
    if require_isolated_sandbox && execution_policy.sandbox() != Some("isolated") {
        return Err(conflict(json!({
            "error": "parallel writable child requires sandbox=isolated",
            "code": "workflow_parallel_isolation_required",
            "node_id": child.node_id,
            "sandbox": execution_policy.sandbox(),
        })));
    }
    let isolation_key = format!(
        "workflow:{parent_frame_id}:{}:{child_index}",
        iteration
            .map(|value| value.to_string())
            .unwrap_or_else(|| "parallel".into())
    );
    let (producer_actor, reviewer_actor) = composition_child_actors(
        tx,
        company_id,
        parent_frame_id,
        iteration,
        child_index,
        child,
        actor,
    )
    .await?;
    let admitted: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_workflow_frame_admit(
               $1,$2,
               (SELECT workflow_definition_version_id FROM company_workflow_frames
                WHERE company_id=$1 AND id=$7),
               $3,$4,$5,$7,NULL,$8,$9,$10,$6,$11
           )"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(&child.node_id)
    .bind(node_kind_name(child.node_kind))
    .bind(i32::try_from(child.node_order).map_err(|_| {
        conflict(json!({"error": "workflow child node order exceeds persistence range"}))
    })?)
    .bind(i32::try_from(child_index).map_err(|_| {
        conflict(json!({"error": "workflow child index exceeds persistence range"}))
    })?)
    .bind(parent_frame_id)
    .bind(producer_actor.as_deref())
    .bind(reviewer_actor.as_deref())
    .bind(iteration.map(|value| i32::try_from(value).unwrap_or(i32::MAX)))
    .bind(&isolation_key)
    .fetch_one(&mut **tx)
    .await
    .map_err(frame_database_error)?;
    let child_frame_id = admitted
        .0
        .get("frame")
        .and_then(|frame| frame.get("id"))
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| internal_message("composition admission returned no frame id".into()))?;
    if skip {
        lowering::transition_tx(
            tx,
            company_id,
            child_frame_id,
            "queued",
            "skipped",
            json!({
                "composition_event": "child_skipped",
                "parent_frame_id": parent_frame_id,
                "iteration": iteration,
            }),
            lowering::TransitionEvidence {
                executor_evidence: Some(json!({
                    "isolation_key": isolation_key,
                    "skip_reason": "typed_when_condition_false",
                })),
                ..Default::default()
            },
        )
        .await?;
        return Ok(json!({
            "frame_id": child_frame_id,
            "node_id": child.node_id,
            "status": "skipped",
            "iteration": iteration,
            "isolation_key": isolation_key,
        }));
    }
    let selector_evidence = super::workflow_node_selector_evidence(child, execution_policy)?;
    let selector_resolution = selector_evidence
        .get("workflow_node_selector")
        .cloned()
        .ok_or_else(|| {
            internal_message("workflow selector returned no resolution evidence".into())
        })?;
    let task_id = lowering::materialize_child_task(
        tx,
        company_id,
        root_task_id,
        child_frame_id,
        child,
        execution_policy,
        reviewer_actor.as_deref(),
        Some(&isolation_key),
    )
    .await?;
    lowering::transition_tx(
        tx,
        company_id,
        child_frame_id,
        "queued",
        "waiting",
        json!({
            "lowering": "canonical_composition_child_task",
            "parent_frame_id": parent_frame_id,
            "iteration": iteration,
            "isolation_key": isolation_key,
            "worker_capacity_released": true,
        }),
        lowering::TransitionEvidence {
            node_task_id: Some(task_id),
            executor_evidence: Some(json!({
                "isolation_key": isolation_key,
                "sandbox": execution_policy.sandbox(),
                "canonical_child_task_id": task_id,
                "workflow_node_selector": selector_resolution,
            })),
            ..Default::default()
        },
    )
    .await?;
    Ok(json!({
        "frame_id": child_frame_id,
        "node_id": child.node_id,
        "node_task_id": task_id,
        "iteration": iteration,
        "isolation_key": isolation_key,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn composition_child_actors(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_frame_id: Uuid,
    iteration: Option<u32>,
    child_index: usize,
    child: &PlannedWorkflowNode,
    actor: &str,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let SequentialNodeDirective::Review {
        execution_policy, ..
    } = &child.directive
    else {
        return Ok((Some(actor.to_owned()), None));
    };
    let producer: Option<String> = sqlx::query_scalar(
        r#"SELECT COALESCE(agent.name,task.checked_out_by,task.owner_persona)
           FROM company_workflow_frames frame
           JOIN agent_runs run
             ON run.company_id=frame.company_id AND run.id=frame.node_run_id
           JOIN tasks task
             ON task.company_id=run.company_id AND task.id=run.task_id
           LEFT JOIN company_agents agent
             ON agent.company_id=run.company_id AND agent.id=run.company_agent_id
           WHERE frame.company_id=$1 AND frame.parent_frame_id=$2
             AND frame.iteration_index IS NOT DISTINCT FROM $3
             AND frame.composition_child_index < $4
             AND frame.status='succeeded'
           ORDER BY frame.composition_child_index DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(parent_frame_id)
    .bind(iteration.map(|value| i32::try_from(value).unwrap_or(i32::MAX)))
    .bind(i32::try_from(child_index).unwrap_or(i32::MAX))
    .fetch_optional(&mut **tx)
    .await
    .map_err(internal)?
    .flatten();
    let Some(producer) = producer else {
        return Err(conflict(json!({
            "error": "composition review requires a settled producer child",
            "code": "workflow_review_missing_producer",
            "node_id": child.node_id,
        })));
    };
    let reviewer = execution_policy
        .profile()
        .map(str::trim)
        .filter(|profile| !profile.is_empty() && *profile != "auto")
        .unwrap_or(actor);
    let reviewer_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active')",
    )
    .bind(company_id)
    .bind(reviewer)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if !reviewer_exists {
        return Err(conflict(json!({
            "error": "workflow review profile does not resolve to an active company agent",
            "code": "workflow_reviewer_not_active",
            "reviewer": reviewer,
        })));
    }
    super::super::separate_verifier::require_distinct_verifier(
        reviewer,
        &producer,
        "workflow independent review",
    )?;
    Ok((Some(producer), Some(reviewer.to_owned())))
}

async fn reconcile_composition_children(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    parent_frame_id: Uuid,
    iteration: Option<u32>,
) -> Result<(), ApiError> {
    let frames = load_composition_children(tx, company_id, parent_frame_id, iteration).await?;
    for frame in frames.into_iter().filter(|frame| {
        matches!(frame.status.as_str(), "waiting" | "running") && frame.node_task_id.is_some()
    }) {
        let task_id = frame.node_task_id.expect("filtered composition child task");
        let settlement: Option<(String, Option<Uuid>, Option<String>)> = sqlx::query_as(
            r#"SELECT task.state,run.id,run.status
               FROM tasks task
               LEFT JOIN LATERAL (
                   SELECT id,status FROM agent_runs
                   WHERE company_id=task.company_id AND task_id=task.id
                   ORDER BY started_at DESC,id DESC LIMIT 1
               ) run ON TRUE
               WHERE task.company_id=$1 AND task.id=$2"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
        let Some((task_state, node_run_id, run_status)) = settlement else {
            continue;
        };
        let mut outcome = derive_outcome(&task_state, run_status.as_deref());
        if outcome == PredecessorOutcome::Succeeded && node_run_id.is_none() {
            outcome = PredecessorOutcome::Failed;
        }
        if outcome == PredecessorOutcome::Pending {
            continue;
        }
        if frame.status == "waiting" && outcome != PredecessorOutcome::Cancelled {
            lowering::transition_tx(
                tx,
                company_id,
                frame.id,
                "waiting",
                "running",
                json!({"composition_event": "child_settlement_observed"}),
                lowering::TransitionEvidence {
                    node_task_id: Some(task_id),
                    node_run_id,
                    ..Default::default()
                },
            )
            .await?;
        }
        let (expected, terminal) = match outcome {
            PredecessorOutcome::Succeeded => ("running", "succeeded"),
            PredecessorOutcome::Failed => ("running", "failed"),
            PredecessorOutcome::Cancelled => (frame.status.as_str(), "cancelled"),
            PredecessorOutcome::Skipped | PredecessorOutcome::Pending => continue,
        };
        let spend = if let Some(node_run_id) = node_run_id {
            lowering::child_run_spend(tx, company_id, node_run_id).await?
        } else {
            json!({})
        };
        lowering::transition_tx(
            tx,
            company_id,
            frame.id,
            expected,
            terminal,
            json!({
                "composition_event": "child_settled",
                "parent_frame_id": parent_frame_id,
                "iteration": iteration,
                "outcome": terminal,
            }),
            lowering::TransitionEvidence {
                node_task_id: Some(task_id),
                node_run_id,
                executor_evidence: Some(json!({
                    "canonical_node_task_id": task_id,
                    "canonical_node_run_id": node_run_id,
                    "terminal_run_status": run_status,
                    "task_state": task_state,
                    "spend_by_unit": spend,
                    "isolation_key": frame.isolation_key,
                })),
                ..Default::default()
            },
        )
        .await?;
        append_composition_event_tx(
            tx,
            company_id,
            run_id,
            parent_frame_id,
            if iteration.is_some() {
                "workflow_loop_child_settled"
            } else {
                "workflow_parallel_child_settled"
            },
            json!({
                "child_frame_id": frame.id,
                "node_id": frame.node_id,
                "iteration": iteration,
                "outcome": terminal,
                "spend_by_unit": spend,
            }),
        )
        .await?;
    }
    Ok(())
}

async fn load_composition_children(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_frame_id: Uuid,
    iteration: Option<u32>,
) -> Result<Vec<CompositionChildFrame>, ApiError> {
    sqlx::query_as::<_, CompositionChildFrame>(
        r#"SELECT id,node_id,status,isolation_key,node_task_id,node_run_id
           FROM company_workflow_frames
           WHERE company_id=$1 AND parent_frame_id=$2
             AND iteration_index IS NOT DISTINCT FROM $3
           ORDER BY composition_child_index,attempt DESC"#,
    )
    .bind(company_id)
    .bind(parent_frame_id)
    .bind(iteration.map(|value| i32::try_from(value).unwrap_or(i32::MAX)))
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)
}

fn statuses_by_node(
    frames: &[CompositionChildFrame],
) -> Result<BTreeMap<String, WorkflowFrameStatus>, ApiError> {
    let mut statuses = BTreeMap::new();
    for frame in frames {
        statuses.entry(frame.node_id.clone()).or_insert(
            WorkflowFrameStatus::parse(&frame.status).ok_or_else(|| {
                internal_message(format!(
                    "workflow frame carries unknown status {}",
                    frame.status
                ))
            })?,
        );
    }
    Ok(statuses)
}

async fn task_states_by_node(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    frames: &[CompositionChildFrame],
) -> Result<BTreeMap<String, String>, ApiError> {
    let mut states = BTreeMap::new();
    for frame in frames {
        if let Some(task_id) = frame.node_task_id {
            if let Some(state) = sqlx::query_scalar::<_, String>(
                "SELECT state FROM tasks WHERE company_id=$1 AND id=$2",
            )
            .bind(company_id)
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(internal)?
            {
                states.insert(frame.node_id.clone(), state);
            }
        }
    }
    Ok(states)
}

async fn current_loop_iteration(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_frame_id: Uuid,
) -> Result<u32, ApiError> {
    let value: i32 = sqlx::query_scalar(
        r#"SELECT COALESCE(MAX(iteration_index),1)
           FROM company_workflow_frames
           WHERE company_id=$1 AND parent_frame_id=$2"#,
    )
    .bind(company_id)
    .bind(parent_frame_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    u32::try_from(value).map_err(|_| internal_message("loop iteration is invalid".into()))
}

async fn active_count(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_frame_id: Uuid,
) -> Result<i64, ApiError> {
    sqlx::query_scalar(
        r#"SELECT count(*) FROM company_workflow_frames
           WHERE company_id=$1 AND parent_frame_id=$2
             AND status IN ('queued','running','waiting','settlement_pending')"#,
    )
    .bind(company_id)
    .bind(parent_frame_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)
}

async fn composition_hard_stop(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    root_task_id: Uuid,
    max_spend_micros: Option<u64>,
) -> Result<Option<CompositionHardStop>, ApiError> {
    let run_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(internal)?;
    if run_status == "cancelled" {
        return Ok(Some(CompositionHardStop::Cancelled));
    }
    if !matches!(run_status.as_str(), "running" | "waiting" | "deferred") {
        return Err(conflict(json!({
            "error": "workflow root run is not active for composition",
            "run_status": run_status,
        })));
    }
    let Some(max_spend_micros) = max_spend_micros else {
        return Ok(None);
    };
    let spent_micros: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(ROUND(SUM(spend.amount) * 1000000),0)::bigint
           FROM spend_events spend
           JOIN tasks task ON task.company_id=spend.company_id AND task.id=spend.task_id
           WHERE spend.company_id=$1 AND spend.unit='usd'
             AND (task.id=$2 OR task.parent_task_id=$2)"#,
    )
    .bind(company_id)
    .bind(root_task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    if spent_micros >= i64::try_from(max_spend_micros).unwrap_or(i64::MAX) {
        Ok(Some(CompositionHardStop::BudgetExhausted))
    } else {
        Ok(None)
    }
}

async fn cancel_open_children(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    parent_frame_id: Uuid,
    reason: &str,
) -> Result<(), ApiError> {
    let frames = sqlx::query_as::<_, CompositionChildFrame>(
        r#"SELECT id,node_id,status,isolation_key,node_task_id,node_run_id
           FROM company_workflow_frames
           WHERE company_id=$1 AND parent_frame_id=$2
             AND status IN ('queued','running','waiting')
           ORDER BY iteration_index NULLS FIRST,composition_child_index"#,
    )
    .bind(company_id)
    .bind(parent_frame_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(internal)?;
    for frame in frames {
        let cancelled_run_ids: Vec<Uuid> = if let Some(task_id) = frame.node_task_id {
            sqlx::query_scalar(
                r#"UPDATE agent_runs
                   SET status='cancelled',finished_at=clock_timestamp(),
                       meta=jsonb_set(
                           meta,'{workflow_composition_cancelled}',
                           jsonb_build_object(
                               'parent_frame_id',$3::text,
                               'cancellation_reason',$4::text
                           ),true
                       )
                   WHERE company_id=$1 AND task_id=$2 AND status='running'
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(task_id)
            .bind(parent_frame_id)
            .bind(reason)
            .fetch_all(&mut **tx)
            .await
            .map_err(internal)?
        } else {
            Vec::new()
        };
        if let Some(task_id) = frame.node_task_id {
            sqlx::query(
                r#"UPDATE tasks SET state='cancelled',updated_at=clock_timestamp()
                   WHERE company_id=$1 AND id=$2
                     AND state NOT IN ('done','closed','cancelled')"#,
            )
            .bind(company_id)
            .bind(task_id)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
        }
        lowering::transition_tx(
            tx,
            company_id,
            frame.id,
            &frame.status,
            "cancelled",
            json!({
                "composition_event": "child_cancelled",
                "cancellation_reason": reason,
                "new_admission_refused": true,
            }),
            lowering::TransitionEvidence {
                node_task_id: frame.node_task_id,
                node_run_id: frame
                    .node_run_id
                    .or_else(|| cancelled_run_ids.first().copied()),
                executor_evidence: Some(json!({
                    "isolation_key": frame.isolation_key,
                    "cancellation_reason": reason,
                    "cancelled_node_run_ids": cancelled_run_ids,
                })),
                ..Default::default()
            },
        )
        .await?;
    }
    Ok(())
}

fn hard_stop_name(stop: CompositionHardStop) -> &'static str {
    match stop {
        CompositionHardStop::Cancelled => "cancelled",
        CompositionHardStop::BudgetExhausted => "budget_exhausted",
    }
}

async fn composition_spend_by_unit(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    root_task_id: Uuid,
) -> Result<Value, ApiError> {
    let spend: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT COALESCE(jsonb_object_agg(unit,total), '{}'::jsonb)
           FROM (
               SELECT spend.unit,SUM(spend.amount)::text AS total
               FROM spend_events spend
               JOIN tasks task
                 ON task.company_id=spend.company_id AND task.id=spend.task_id
               WHERE spend.company_id=$1
                 AND (task.id=$2 OR task.parent_task_id=$2)
               GROUP BY spend.unit
           ) totals"#,
    )
    .bind(company_id)
    .bind(root_task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(spend.0)
}

async fn append_composition_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    parent_frame_id: Uuid,
    event_type: &str,
    payload: Value,
) -> Result<(), ApiError> {
    let next_event_seq: i64 = sqlx::query_scalar(
        r#"UPDATE agent_runs SET next_event_seq=next_event_seq+1
           WHERE company_id=$1 AND id=$2 RETURNING next_event_seq"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(internal)?;
    sqlx::query(
        r#"INSERT INTO run_execution_events(
               run_id,company_id,task_id,event_seq,event_type,phase,payload,
               workflow_frame_id,workflow_definition_version_id,
               workflow_node_id,workflow_attempt
           )
           SELECT frame.workflow_run_id,frame.company_id,frame.workflow_task_id,$4,$5,
                  'workflow',$6,frame.id,frame.workflow_definition_version_id,
                  frame.node_id,frame.attempt
           FROM company_workflow_frames frame
           WHERE frame.company_id=$1 AND frame.workflow_run_id=$2 AND frame.id=$3"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(parent_frame_id)
    .bind(next_event_seq)
    .bind(event_type)
    .bind(SqlxJson(payload))
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(())
}

//! Beads projection apply: the one mutation the enrolled worker makes outside
//! its own queue (hsm-ym6r).
//!
//! The projection sync reports facts about Beads. This module decides what they
//! mean for the linked Company OS tasks. The caller can choose neither a task
//! state nor an owner, a checkout, a human hold or a task id, and it can reach
//! only tasks linked by the projection itself. That is why the worker needs no
//! task delegation: a stolen token still cannot create or move ordinary work.
//!
//! Each Bead settles in its own transaction under the company authority lock,
//! so one refused Bead does not stop the others and two callers cannot create
//! two tasks for one Bead. Repeating a request is safe.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{api_error, authenticate_executor_tx, holds_outbox_authority_tx, valid_bead_id};
use crate::company_os::bead_correlation::{link_bead_to_task_tx, CorrelationError};
use crate::company_os::http_tasks::{create_task_for_host_owner_tx, CreateTaskBody};
use crate::company_os::task_state::{transition_tx, TaskState, TransitionError};
use crate::company_os::work_package_governance::{AuthenticatedCompanyAgent, SCOPE_TASKS};
use crate::company_os::{no_db, task_admission};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

/// Provenance of the links this projection owns.
const PROVENANCE: &str = "canonical_br_bv_opener";
/// Links owned by the world repair publication route, which creates its tasks.
const WORLD_REPAIR_PROVENANCE: &str = "world_repair";
/// The agent every projected task belongs to. An owner creates it once.
const PROJECTION_OWNER: &str = "codex";
const MAX_BEADS: usize = 50;
const MAX_TITLE_BYTES: usize = 1024;
const MAX_SPECIFICATION_BYTES: usize = 256 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyBody {
    reconciliation_id: Uuid,
    source_revision: String,
    beads: Vec<BeadFacts>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeadFacts {
    bead_id: String,
    status: BeadStatus,
    ready: bool,
    updated_at: DateTime<Utc>,
    title: String,
    specification: String,
    priority: i32,
    capability_refs: Vec<CapabilityRef>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum BeadStatus {
    Open,
    InProgress,
    Blocked,
    Deferred,
    Closed,
    Tombstone,
}

impl BeadStatus {
    const fn is_over(self) -> bool {
        matches!(self, Self::Closed | Self::Tombstone)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CapabilityRef {
    kind: CapabilityKind,
    #[serde(rename = "ref")]
    reference: String,
}

/// The kinds the projection sends. Tool, pack and agent grants are not among
/// them: a Bead must not be able to hand its task new abilities.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CapabilityKind {
    Skill,
    Ticket,
    Mode,
    Label,
}

#[derive(Serialize)]
struct Outcome {
    bead_id: String,
    outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<Uuid>,
    /// The state the task was moved out of.
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<TaskState>,
    /// The state the task is in now.
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<TaskState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
struct LinkedTask {
    id: Uuid,
    state: String,
    requires_human: bool,
    checked_out: bool,
    running: bool,
    /// When its Bead last changed, as of the projection move that produced the
    /// current state; otherwise when the task itself last changed.
    settled_as_of: DateTime<Utc>,
}

/// What the Bead means for one linked task.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    InStep(Option<&'static str>),
    /// Execution owns the task right now; the next run will settle it.
    Deferred(&'static str),
    /// The Bead is over but a person still holds the task.
    Held(&'static str),
    Move(TaskState),
}

struct TaskFacts {
    state: TaskState,
    requires_human: bool,
    checked_out: bool,
    running: bool,
    /// Whether this is the Bead's only task that has not ended.
    only_live_task: bool,
}

fn decide(status: BeadStatus, ready: bool, task: &TaskFacts) -> Decision {
    if task.state.is_terminal() {
        return Decision::InStep(None);
    }
    // Only the governed close may settle finished work.
    if task.state == TaskState::ClosePending {
        return Decision::Deferred("close_pending");
    }
    // Nothing here may release a human hold. While the Bead is live, a task
    // waiting for a person is where it should be.
    if task.requires_human || task.state == TaskState::WaitingAdmin {
        return if status.is_over() {
            Decision::Held("waiting_for_person")
        } else {
            Decision::InStep(Some("waiting_for_person"))
        };
    }
    let wanted = if status.is_over() {
        // An advisory projection never marks work done; it only retires it.
        TaskState::Cancelled
    } else if status == BeadStatus::InProgress && task.only_live_task {
        // A claimed Bead leaves the ready list. Keep its task runnable instead
        // of racing the claim by blocking it.
        match task.state {
            TaskState::InProgress => TaskState::InProgress,
            _ => TaskState::Open,
        }
    } else if ready {
        TaskState::Open
    } else {
        TaskState::Blocked
    };
    if wanted == task.state {
        Decision::InStep(None)
    } else if task.running {
        Decision::Deferred("active_run")
    } else if task.checked_out {
        Decision::Deferred("live_checkout")
    } else {
        Decision::Move(wanted)
    }
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    tracing::warn!(%error, "beads projection apply database failure");
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "beads projection apply failed",
    )
}

fn refuse(code: &'static str, message: &str) -> ApiError {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": message, "code": code })),
    )
}

/// Host credential, live token, and a role the projection may use. Taken inside
/// every Bead's transaction, so a revoked worker stops at the next Bead.
async fn admit_beads_projection_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<AuthenticatedCompanyAgent, ApiError> {
    crate::company_os::event_provenance::install_from_headers_tx(tx, headers).await?;
    crate::company_os::http_api::lock_mutation_authority_tx(tx, company_id, SCOPE_TASKS).await?;
    let executor = authenticate_executor_tx(tx, company_id, headers).await?;
    if !holds_outbox_authority_tx(tx, company_id, &executor.actor, true)
        .await
        .map_err(internal)?
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "the enrolled Beads worker or an owner/admin principal is required",
                "code": "projection_executor_required",
            })),
        ));
    }
    Ok(executor)
}

async fn linked_tasks_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
) -> Result<Vec<LinkedTask>, sqlx::Error> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT task_id FROM bead_task_correlations
           WHERE company_id=$1 AND bead_id=$2 AND phase='linked' AND provenance=$3"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(PROVENANCE)
    .fetch_all(&mut **tx)
    .await?;
    // Checkout takes these row locks too, so no run can start between the read
    // below and the move that relies on it.
    task_admission::lock_task_admission_scopes_tx(tx, company_id, &ids).await?;
    sqlx::query_as(
        r#"SELECT task.id, task.state, task.requires_human,
                  (task.checked_out_by IS NOT NULL
                   AND COALESCE(task.checked_out_until > now(), false)) AS checked_out,
                  EXISTS(SELECT 1 FROM agent_runs run
                          WHERE run.company_id=task.company_id AND run.task_id=task.id
                            AND run.status='running'
                            AND run.external_system IN ('hsm','hsm_auto')) AS running,
                  (SELECT COALESCE(
                              substring(event.source_revision
                                        FROM ';bead:([0-9T:.-]+[+]00:00)$')::timestamptz,
                              event.created_at)
                     FROM company_task_state_events event
                    WHERE event.company_id=task.company_id AND event.task_id=task.id
                    ORDER BY event.aggregate_version DESC LIMIT 1) AS settled_as_of
             FROM tasks task
            WHERE task.company_id=$1 AND task.id=ANY($2)
            ORDER BY task.created_at, task.id"#,
    )
    .bind(company_id)
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await
}

struct Projection<'a> {
    company_id: Uuid,
    executor: &'a AuthenticatedCompanyAgent,
    reconciliation_id: Uuid,
    source_revision: &'a str,
}

impl Projection<'_> {
    async fn apply_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        bead: &BeadFacts,
    ) -> Result<Vec<Outcome>, ApiError> {
        let revision = format!(
            "{};bead:{}",
            self.source_revision,
            bead.updated_at.to_rfc3339()
        );
        sqlx::query("SELECT set_config('hsm.task_event_source_revision',$1,true)")
            .bind(&revision)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
        let linked = linked_tasks_tx(tx, self.company_id, &bead.bead_id)
            .await
            .map_err(internal)?;
        let mut tasks = Vec::with_capacity(linked.len());
        for task in linked {
            let state = TaskState::parse(&task.state)
                .ok_or_else(|| internal(format!("unknown task state {}", task.state)))?;
            tasks.push((task, state));
        }
        let live = tasks
            .iter()
            .filter(|(_, state)| !state.is_terminal())
            .count();
        if live == 0 && !bead.status.is_over() {
            // A Bead that changed after its last task ended was reopened. An
            // older timestamp is a snapshot taken before the task ended.
            let last_end = tasks.iter().map(|(task, _)| task.settled_as_of).max();
            return match last_end {
                Some(ended) if bead.updated_at <= ended => Ok(vec![self.outcome(
                    bead,
                    "unchanged",
                    tasks.last().map(|(task, state)| (task.id, *state)),
                    Some("task_ended_after_bead_changed"),
                )]),
                _ => Ok(vec![self.create_tx(tx, bead, &revision).await?]),
            };
        }
        if tasks.is_empty() {
            return Ok(vec![self.outcome(
                bead,
                "unchanged",
                None,
                Some("bead_is_over"),
            )]);
        }
        let mut outcomes = Vec::with_capacity(tasks.len());
        for (task, state) in tasks {
            let facts = TaskFacts {
                state,
                requires_human: task.requires_human,
                checked_out: task.checked_out,
                running: task.running,
                only_live_task: live == 1,
            };
            outcomes.push(match decide(bead.status, bead.ready, &facts) {
                Decision::InStep(reason) => {
                    self.outcome(bead, "unchanged", Some((task.id, state)), reason)
                }
                Decision::Deferred(reason) => {
                    self.outcome(bead, "deferred", Some((task.id, state)), Some(reason))
                }
                Decision::Held(reason) => {
                    self.outcome(bead, "held", Some((task.id, state)), Some(reason))
                }
                Decision::Move(to) => {
                    self.move_tx(tx, bead, task.id, state, to, &revision)
                        .await?
                }
            });
        }
        Ok(outcomes)
    }

    fn outcome(
        &self,
        bead: &BeadFacts,
        outcome: &'static str,
        task: Option<(Uuid, TaskState)>,
        reason: Option<&str>,
    ) -> Outcome {
        Outcome {
            bead_id: bead.bead_id.clone(),
            outcome,
            task_id: task.map(|(id, _)| id),
            from: None,
            state: task.map(|(_, state)| state),
            reason: reason.map(str::to_owned),
        }
    }

    async fn create_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        bead: &BeadFacts,
        revision: &str,
    ) -> Result<Outcome, ApiError> {
        let world_repair: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM bead_task_correlations
                WHERE company_id=$1 AND bead_id=$2 AND phase='linked' AND provenance=$3)"#,
        )
        .bind(self.company_id)
        .bind(&bead.bead_id)
        .bind(WORLD_REPAIR_PROVENANCE)
        .fetch_one(&mut **tx)
        .await
        .map_err(internal)?;
        if world_repair {
            return Ok(self.outcome(bead, "unchanged", None, Some("world_repair_owns_bead")));
        }
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT name FROM company_agents WHERE company_id=$1 AND lower(name)=$2 AND status='active' LIMIT 1",
        )
        .bind(self.company_id)
        .bind(PROJECTION_OWNER)
        .fetch_optional(&mut **tx)
        .await
        .map_err(internal)?;
        let owner = owner.ok_or_else(|| {
            refuse(
                "projection_owner_missing",
                "an owner must create the active agent `codex` before Beads can be projected",
            )
        })?;
        let governance = json!({
            "auth_mode": "principal_token",
            "authenticated_principal": self.executor.actor,
            "principal_token_id": self.executor.principal_token_id,
            "origin": "beads_projection",
        });
        let body = CreateTaskBody {
            title: bead.title.clone(),
            specification: Some(bead.specification.clone()),
            capability_refs: Some(
                bead.capability_refs
                    .iter()
                    .map(|item| json!(item))
                    .collect(),
            ),
            source: Some("beads".into()),
            source_ref: Some(bead.bead_id.clone()),
            dedupe_keys: Some(vec![format!("bead:{}", bead.bead_id)]),
            owner_persona: Some(owner),
            priority: Some(bead.priority),
            ..Default::default()
        };
        let created = create_task_for_host_owner_tx(
            tx,
            self.company_id,
            &self.executor.actor,
            &governance,
            body,
        )
        .await?;
        let task_id = created.task.id;
        link_bead_to_task_tx(
            tx,
            self.company_id,
            &bead.bead_id,
            task_id,
            PROVENANCE,
            &self.executor.actor,
        )
        .await
        .map_err(|error| match error {
            CorrelationError::Db(error) => internal(error),
            refusal => refuse("bead_link_refused", &refusal.to_string()),
        })?;
        // Linking needs an open task, so a Bead that is not ready is blocked
        // afterwards, before the task is ever visible to a scheduler.
        let facts = TaskFacts {
            state: TaskState::Open,
            requires_human: false,
            checked_out: false,
            running: false,
            only_live_task: true,
        };
        let state = match decide(bead.status, bead.ready, &facts) {
            Decision::Move(to) => {
                self.transition_tx(tx, task_id, TaskState::Open, to, revision)
                    .await?;
                to
            }
            _ => TaskState::Open,
        };
        self.receipt_tx(tx, bead, task_id, None, state, revision)
            .await?;
        Ok(self.outcome(bead, "created", Some((task_id, state)), None))
    }

    async fn move_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        bead: &BeadFacts,
        task_id: Uuid,
        from: TaskState,
        to: TaskState,
        revision: &str,
    ) -> Result<Outcome, ApiError> {
        self.transition_tx(tx, task_id, from, to, revision).await?;
        self.receipt_tx(tx, bead, task_id, Some(from), to, revision)
            .await?;
        Ok(Outcome {
            from: Some(from),
            ..self.outcome(bead, "moved", Some((task_id, to)), None)
        })
    }

    async fn transition_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        task_id: Uuid,
        from: TaskState,
        to: TaskState,
        revision: &str,
    ) -> Result<(), ApiError> {
        transition_tx(
            tx,
            task_id,
            self.company_id,
            Some(from),
            to,
            &self.executor.actor,
            &format!("beads projection at {revision}"),
        )
        .await
        .map(|_| ())
        .map_err(|error| match error {
            TransitionError::Refused(refusal) => {
                refuse("task_transition_refused", &refusal.to_string())
            }
            TransitionError::Database(error) => internal(error),
        })
    }

    async fn receipt_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        bead: &BeadFacts,
        task_id: Uuid,
        from: Option<TaskState>,
        to: TaskState,
        revision: &str,
    ) -> Result<(), ApiError> {
        sqlx::query(
            r#"INSERT INTO governance_events(
                   company_id,actor,action,subject_type,subject_id,payload,severity,origin
               ) VALUES($1,$2,'beads_projection_applied','task',$3,$4,'info','system')"#,
        )
        .bind(self.company_id)
        .bind(&self.executor.actor)
        .bind(task_id.to_string())
        .bind(sqlx::types::Json(json!({
            "schema": "company_os.beads_projection_applied.v1",
            "bead_id": bead.bead_id,
            "from": from,
            "to": to,
            "reconciliation_id": self.reconciliation_id,
            "source_revision": revision,
            "principal_token_id": self.executor.principal_token_id,
        })))
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(internal)
    }
}

fn bounded(bead: &BeadFacts) -> Result<(), ApiError> {
    let refusal = if !valid_bead_id(&bead.bead_id) {
        "bead_id must be an exact Beads id"
    } else if bead.title.trim().is_empty() || bead.title.len() > MAX_TITLE_BYTES {
        "title must be 1-1024 bytes"
    } else if bead.specification.len() > MAX_SPECIFICATION_BYTES {
        "specification is larger than 256 KiB"
    } else if bead.capability_refs.iter().any(|item| {
        matches!(item.kind, CapabilityKind::Mode) && item.reference != "unattended"
            || matches!(item.kind, CapabilityKind::Ticket) && item.reference != bead.bead_id
    }) {
        "a mode must be `unattended` and a ticket must name the Bead itself"
    } else {
        return Ok(());
    };
    Err(refuse("bead_facts_invalid", refusal))
}

async fn post_apply(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ApplyBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    if body.beads.is_empty()
        || body.beads.len() > MAX_BEADS
        || !crate::company_os::flywheel_selector::valid_beads_source_revision(&body.source_revision)
    {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "an exact Beads source revision and 1-50 Beads are required",
        ));
    }
    let mut outcomes = Vec::with_capacity(body.beads.len());
    for bead in &body.beads {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .map_err(internal)?;
        let executor = admit_beads_projection_tx(&mut tx, company_id, &headers).await?;
        let projection = Projection {
            company_id,
            executor: &executor,
            reconciliation_id: body.reconciliation_id,
            source_revision: &body.source_revision,
        };
        let applied = match bounded(bead) {
            Ok(()) => projection.apply_tx(&mut tx, bead).await,
            Err(refusal) => Err(refusal),
        };
        match applied {
            Ok(applied) => {
                tx.commit().await.map_err(internal)?;
                outcomes.extend(applied);
            }
            Err((status, Json(refusal))) if status.is_client_error() => {
                tx.rollback().await.map_err(internal)?;
                let reason = refusal["code"]
                    .as_str()
                    .or_else(|| refusal["error"].as_str())
                    .unwrap_or("refused");
                outcomes.push(projection.outcome(bead, "refused", None, Some(reason)));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Json(json!({
        "schema": "company_os.beads_projection_apply.v1",
        "company_id": company_id,
        "reconciliation_id": body.reconciliation_id,
        "outcomes": outcomes,
    })))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/beads/projection/apply",
        post(post_apply),
    )
}

#[cfg(test)]
#[path = "tests/projection_tests.rs"]
mod http_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use BeadStatus::*;
    use Decision::{Deferred as Wait, Held, InStep, Move};

    fn task(state: TaskState) -> TaskFacts {
        TaskFacts {
            state,
            requires_human: false,
            checked_out: false,
            running: false,
            only_live_task: true,
        }
    }

    #[test]
    fn a_closed_bead_retires_its_task_and_never_marks_it_done() {
        for status in [Closed, Tombstone] {
            for state in [TaskState::Open, TaskState::Blocked, TaskState::InProgress] {
                assert_eq!(
                    decide(status, false, &task(state)),
                    Move(TaskState::Cancelled)
                );
            }
            for state in [TaskState::Done, TaskState::Closed, TaskState::Cancelled] {
                assert_eq!(decide(status, false, &task(state)), InStep(None));
            }
        }
    }

    #[test]
    fn a_live_bead_opens_or_blocks_its_task_by_readiness() {
        for status in [Open, Blocked, Deferred] {
            for state in [TaskState::Open, TaskState::Blocked, TaskState::InProgress] {
                for (ready, wanted) in [(true, TaskState::Open), (false, TaskState::Blocked)] {
                    let expected = if state == wanted {
                        InStep(None)
                    } else {
                        Move(wanted)
                    };
                    assert_eq!(decide(status, ready, &task(state)), expected);
                }
            }
        }
    }

    #[test]
    fn a_claimed_bead_keeps_its_only_task_runnable() {
        assert_eq!(
            decide(InProgress, false, &task(TaskState::Blocked)),
            Move(TaskState::Open)
        );
        for state in [TaskState::Open, TaskState::InProgress] {
            assert_eq!(decide(InProgress, false, &task(state)), InStep(None));
        }
        let one_of_two = TaskFacts {
            only_live_task: false,
            ..task(TaskState::Open)
        };
        assert_eq!(
            decide(InProgress, false, &one_of_two),
            Move(TaskState::Blocked)
        );
    }

    #[test]
    fn live_execution_defers_only_a_real_change() {
        for (facts, reason) in [
            (
                TaskFacts {
                    running: true,
                    ..task(TaskState::InProgress)
                },
                "active_run",
            ),
            (
                TaskFacts {
                    checked_out: true,
                    ..task(TaskState::InProgress)
                },
                "live_checkout",
            ),
        ] {
            assert_eq!(decide(Closed, false, &facts), Wait(reason));
            assert_eq!(decide(InProgress, false, &facts), InStep(None));
        }
        assert_eq!(
            decide(Closed, false, &task(TaskState::ClosePending)),
            Wait("close_pending")
        );
    }

    #[test]
    fn a_task_held_for_a_person_never_moves() {
        let held = [
            task(TaskState::WaitingAdmin),
            TaskFacts {
                requires_human: true,
                ..task(TaskState::Blocked)
            },
        ];
        for facts in &held {
            assert_eq!(decide(Closed, false, facts), Held("waiting_for_person"));
            for (status, ready) in [(Open, true), (Open, false), (InProgress, false)] {
                assert_eq!(
                    decide(status, ready, facts),
                    InStep(Some("waiting_for_person"))
                );
            }
        }
    }

    #[test]
    fn every_move_is_legal_in_the_task_state_table() {
        for status in [Open, InProgress, Blocked, Deferred, Closed, Tombstone] {
            for ready in [true, false] {
                for state in TaskState::ALL {
                    if let Move(to) = decide(status, ready, &task(state)) {
                        assert!(
                            state.can_transition_to(to),
                            "{status:?} moves {state} to {to}"
                        );
                    }
                }
            }
        }
    }
}

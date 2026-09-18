//! HTTP surface for governed model escalation (bead
//! `hsm-runtime-parity-sagent-5pxt.7`).
//!
//! `POST /api/company/companies/:company_id/agent-runs/:run_id/escalate-model`
//! records an escalation request after the swap-parity gate;
//! `POST …/escalate-model/fork` promotes the pending request into a
//! two-branch successor fork at the run's latest terminal frame. Both routes
//! are handler-owned: they take the task-scope mutation lock and revalidate
//! transport admission inside the transaction that writes the verdict.

use axum::{
    Json, Router,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::http_api::VerifiedMutationAdmission;
use super::model_escalation::{
    EscalationCandidate, EscalationError, ForkBlocker, ForkOutcome, fork_pending_escalation,
    request_escalation_tx,
};
use crate::console::ConsoleState;

#[derive(Debug, Deserialize)]
pub struct EscalateModelBody {
    pub model: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

fn api_error(
    status: StatusCode,
    error: &str,
    message: impl Into<String>,
) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({ "error": error, "message": message.into() })),
    )
}

fn map_error(error: EscalationError) -> (StatusCode, Json<Value>) {
    match error {
        EscalationError::Invalid(message) => {
            api_error(StatusCode::BAD_REQUEST, "model_escalation_invalid", message)
        }
        EscalationError::RunNotFound(_) => api_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "run does not belong to the company",
        ),
        EscalationError::BindingMissing => api_error(
            StatusCode::CONFLICT,
            "model_escalation_binding_missing",
            "run has no immutable host model binding to escalate from",
        ),
        EscalationError::Database(error) => super::db_err("model escalation", error),
    }
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/escalate-model",
            post(post_escalate_model),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/escalate-model/fork",
            post(post_escalate_model_fork),
        )
}

pub(crate) async fn post_escalate_model(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<EscalateModelBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let candidate = EscalationCandidate {
        provider: body.provider,
        model: body.model,
        effort: body.effort,
    };
    candidate
        .validate()
        .map_err(|message| api_error(StatusCode::BAD_REQUEST, "model_escalation_invalid", message))?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(super::no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("model escalation transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let outcome = request_escalation_tx(
        &mut tx,
        company_id,
        run_id,
        &candidate,
        &actor,
        body.reason.as_deref(),
    )
    .await
    .map_err(map_error)?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("model escalation commit", error))?;
    Ok(Json(json!({
        "schema": super::model_escalation::ESCALATION_SCHEMA,
        "fresh": outcome.fresh,
        "escalation": outcome.escalation,
        "live_binding_unchanged": true,
        "next_action": match outcome.escalation.state.as_str() {
            "pending" => "POST …/escalate-model/fork once the run reaches a terminal workflow frame",
            "refused" => "candidate failed swap parity; run an eval pack for it or pick another",
            other => other,
        },
    })))
}

pub(crate) async fn post_escalate_model_fork(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(super::no_db());
    };
    // Admission is revalidated in its own short transaction; the fork itself
    // runs through the successor machinery, which owns its transactions.
    let actor = {
        let mut tx = pool
            .begin()
            .await
            .map_err(|error| super::db_err("model escalation fork admission", error))?;
        super::http_api::lock_mutation_authority_tx(
            &mut tx,
            company_id,
            super::work_package_governance::SCOPE_TASKS,
        )
        .await?;
        let (actor, _governance) = super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &admission,
            super::work_package_governance::SCOPE_TASKS,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| super::db_err("model escalation fork admission commit", error))?;
        actor
    };
    match fork_pending_escalation(pool, company_id, run_id, &actor)
        .await
        .map_err(map_error)?
    {
        ForkOutcome::Forked {
            escalation,
            fork_id,
            incumbent_branch_id,
            escalated_branch_id,
            superseded,
        } => Ok(Json(json!({
            "schema": super::model_escalation::ESCALATION_SCHEMA,
            "forked": true,
            "escalation": escalation,
            "fork_id": fork_id,
            "incumbent_branch_id": incumbent_branch_id,
            "escalated_branch_id": escalated_branch_id,
            "superseded_pending": superseded,
            "next_actions": {
                "execute": "POST /api/company/companies/{company_id}/run-fork-branches/{branch_id}/execute",
                "select_winner": "company_os_select_run_fork_winner",
            },
        }))),
        ForkOutcome::Blocked(blocker) => Err(api_error(
            StatusCode::CONFLICT,
            match blocker {
                ForkBlocker::NoFrameBoundary => "escalation_requires_a_frame_boundary",
                ForkBlocker::NothingPending => "escalation_nothing_pending",
            },
            match blocker {
                ForkBlocker::NoFrameBoundary => {
                    "the run has no terminal workflow frame with a bound checkpoint yet; the escalation stays pending"
                }
                ForkBlocker::NothingPending => "no pending escalation exists for this run",
            },
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn escalate_model_routes_are_handler_owned() {
        for path in [
            "/api/company/companies/x/agent-runs/y/escalate-model",
            "/api/company/companies/x/agent-runs/y/escalate-model/fork",
        ] {
            assert!(
                super::super::http_ops::handler_owns_admission("POST", path),
                "{path} self-resolves its principal and must be registered as handler-owned"
            );
        }
    }
}

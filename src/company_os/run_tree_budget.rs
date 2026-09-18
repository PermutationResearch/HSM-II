//! Operator control for the run-tree spend ceiling (bead
//! `hsm-runtime-parity-sagent-5pxt.6`).
//!
//! `POST /api/company/companies/:company_id/agent-runs/:run_id/tree-budget`
//! sets the USD ceiling shared by the run's tree (the run's root and every
//! subagent under it). The route is handler-owned: it takes the task-scope
//! mutation lock, revalidates transport admission inside its own
//! transaction, upserts the ceiling, and records one governed receipt before
//! commit. The runtime enforces the ceiling at every provider call
//! (`model_gateway::acquire_active_provider_capacity`), and subagent spawn
//! preparation reads the same row, so operator intent and runtime behavior
//! cannot drift.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::http_api::VerifiedMutationAdmission;
use crate::console::ConsoleState;

/// Ceiling bounds: one cent to one million dollars, in USD micros.
pub const MIN_CEILING_MICROS: i64 = 10_000;
pub const MAX_CEILING_MICROS: i64 = 1_000_000_000_000;

#[derive(Debug, Deserialize)]
pub struct TreeBudgetBody {
    /// Ceiling in USD micros (1 USD = 1_000_000).
    pub ceiling_micros: i64,
    /// Short operator reason, recorded on the receipt.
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

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/tree-budget",
        post(post_run_tree_budget),
    )
}

pub(crate) async fn post_run_tree_budget(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<TreeBudgetBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(company_id)?;
    if !(MIN_CEILING_MICROS..=MAX_CEILING_MICROS).contains(&body.ceiling_micros) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "run_tree_budget_invalid",
            format!(
                "ceiling_micros must be between {MIN_CEILING_MICROS} and {MAX_CEILING_MICROS} USD micros"
            ),
        ));
    }
    let reason = body
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(|reason| reason.chars().take(1024).collect::<String>());
    let Some(pool) = st.company_db.as_ref() else {
        return Err(super::no_db());
    };

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("run tree budget transaction", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;

    // The run must be the company's; the ceiling binds its whole tree.
    let run_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE id=$1 AND company_id=$2)")
            .bind(run_id)
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| super::db_err("run tree budget run lookup", error))?;
    if !run_exists {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "run_not_found",
            "run does not belong to the company",
        ));
    }
    let root_run_id =
        company_os_core::guardrail_contract::root_run_id_for_tx(&mut tx, company_id, run_id)
            .await
            .map_err(|error| super::db_err("run tree root lookup", error))?;
    let previous = company_os_core::guardrail_contract::set_run_tree_ceiling_tx(
        &mut tx,
        company_id,
        root_run_id,
        body.ceiling_micros,
        &actor,
    )
    .await
    .map_err(|error| super::db_err("run tree budget upsert", error))?;
    let spent_micros =
        company_os_core::guardrail_contract::tree_spend_micros_tx(&mut tx, company_id, root_run_id)
            .await
            .map_err(|error| super::db_err("run tree spend lookup", error))?;

    let receipt = json!({
        "schema": "hsm.company_os.run_tree_budget.v1",
        "run_id": run_id,
        "root_run_id": root_run_id,
        "ceiling_micros": body.ceiling_micros,
        "previous_ceiling_micros": previous,
        "spent_micros": spent_micros,
        "already_exhausted": spent_micros >= body.ceiling_micros,
        "reason": reason,
        "enforced_at": "provider_capacity_acquisition",
    });
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "agent_run.tree_budget_set",
        "agent_run",
        &root_run_id.to_string(),
        receipt.clone(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("run tree budget commit", error))?;
    Ok(Json(json!({
        "ok": true,
        "tree_budget": receipt,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    async fn post_ceiling(ceiling_micros: i64) -> axum::response::Response {
        let company_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        router()
            .layer(Extension(VerifiedMutationAdmission {
                company_id,
                actor: "operator:test".into(),
                platform_authority: false,
            }))
            .with_state(ConsoleState::new(std::env::temp_dir(), None))
            .oneshot(
                Request::post(format!(
                    "/api/company/companies/{company_id}/agent-runs/{run_id}/tree-budget"
                ))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"ceiling_micros": ceiling_micros}).to_string(),
                ))
                .expect("request"),
            )
            .await
            .expect("tree-budget response")
    }

    #[tokio::test]
    async fn endpoint_rejects_a_ceiling_below_the_minimum() {
        let response = post_ceiling(MIN_CEILING_MICROS - 1).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("response body");
        let body: Value = serde_json::from_slice(&body).expect("JSON response");
        assert_eq!(body["error"], "run_tree_budget_invalid");
    }

    #[tokio::test]
    async fn endpoint_rejects_a_ceiling_above_the_maximum() {
        let response = post_ceiling(MAX_CEILING_MICROS + 1).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("response body");
        let body: Value = serde_json::from_slice(&body).expect("JSON response");
        assert_eq!(body["error"], "run_tree_budget_invalid");
    }
}

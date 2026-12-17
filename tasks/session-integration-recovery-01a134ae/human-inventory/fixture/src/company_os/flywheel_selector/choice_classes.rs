//! Separate, default-off exploration contracts for non-task choice classes.
//!
//! This is deliberately a registry and promotion boundary, not a universal
//! chooser. Each class has a distinct action, context, reward, censoring,
//! safety, identity, and promotion version. An approval makes only that exact
//! tenant/class/policy artifact eligible for a future class-specific consumer;
//! it grants no execution, budget, capability, tool, skill, or task authority.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Extension, Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;
use crate::company_os::{no_db, verify_company};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ChoiceClass {
    MemoryRetrieval,
    SkillInjection,
    AgentAssignment,
    ModelChoice,
    ToolChoice,
    Decomposition,
}

impl ChoiceClass {
    const ALL: [Self; 6] = [
        Self::MemoryRetrieval,
        Self::SkillInjection,
        Self::AgentAssignment,
        Self::ModelChoice,
        Self::ToolChoice,
        Self::Decomposition,
    ];

    fn slug(self) -> &'static str {
        match self {
            Self::MemoryRetrieval => "memory_retrieval",
            Self::SkillInjection => "skill_injection",
            Self::AgentAssignment => "agent_assignment",
            Self::ModelChoice => "model_choice",
            Self::ToolChoice => "tool_choice",
            Self::Decomposition => "decomposition",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChoiceClassContract {
    choice_class: String,
    contract_version: String,
    action_version: String,
    context_version: String,
    reward_version: String,
    censoring_version: String,
    safety_version: String,
    identity_version: String,
    promotion_version: String,
    authority_boundary: String,
    budget_boundary: String,
    requires_run_fork: bool,
    pooling_scope: String,
}

fn contract(class: ChoiceClass) -> ChoiceClassContract {
    let slug = class.slug();
    let (action, context, reward, censoring, safety, identity, authority, budget, fork) =
        match class {
            ChoiceClass::MemoryRetrieval => (
                "memory-entry-version",
                "query-provenance-altitude",
                "verified-downstream-use",
                "missing-use-explicit",
                "provenance-scope-altitude",
                "memory-entry-version",
                "advisory-memory-read-only",
                "context-token-budget",
                false,
            ),
            ChoiceClass::SkillInjection => (
                "skill-version",
                "task-skill-evidence",
                "verified-task-outcome",
                "missing-skill-exposure-explicit",
                "promoted-skill-capability-preserving",
                "skill-content-hash-version",
                "promoted-skills-only-no-self-promotion",
                "context-token-budget",
                false,
            ),
            ChoiceClass::AgentAssignment => (
                "company-agent-id",
                "eligible-agent-capacity-evidence",
                "definitive-settlement-quality-cost",
                "unsettled-run-explicit",
                "admission-capability-hold-preserving",
                "company-agent-id-and-policy-version",
                "advisory-assignment-no-claim",
                "company-and-agent-spend-budgets",
                false,
            ),
            ChoiceClass::ModelChoice => (
                "provider-model-version",
                "data-classification-task-policy",
                "verified-quality-latency-cost",
                "missing-provider-receipt-explicit",
                "provider-allowlist-and-quality-floor",
                "provider-model-policy-version",
                "advisory-model-routing-only",
                "run-and-company-model-budget",
                false,
            ),
            ChoiceClass::ToolChoice => (
                "tool-descriptor-version",
                "capability-sandbox-effect-context",
                "verified-tool-result-cost-latency",
                "ambiguous-side-effect-explicit",
                "tool-registry-capability-sandbox",
                "tool-schema-and-policy-version",
                "advisory-tool-ranking-only",
                "tool-and-run-budget",
                false,
            ),
            ChoiceClass::Decomposition => (
                "run-fork-branch-id",
                "parent-run-fork-evidence",
                "gate-selected-branch-outcome",
                "unsettled-branch-explicit",
                "isolated-workspace-budget-gate",
                "fork-branch-runtime-version",
                "run-fork-gate-only",
                "isolated-branch-budget-scopes",
                true,
            ),
        };
    ChoiceClassContract {
        choice_class: slug.into(),
        contract_version: format!("hsm.flywheel.{slug}.contract.v1"),
        action_version: format!("hsm.flywheel.{slug}.action.{action}.v1"),
        context_version: format!("hsm.flywheel.{slug}.context.{context}.v1"),
        reward_version: format!("hsm.flywheel.{slug}.reward.{reward}.v1"),
        censoring_version: format!("hsm.flywheel.{slug}.censoring.{censoring}.v1"),
        safety_version: format!("hsm.flywheel.{slug}.safety.{safety}.v1"),
        identity_version: format!("hsm.flywheel.{slug}.identity.{identity}.v1"),
        promotion_version: format!("hsm.flywheel.{slug}.promotion.v1"),
        authority_boundary: authority.into(),
        budget_boundary: budget.into(),
        requires_run_fork: fork,
        pooling_scope: "company_choice_class_only".into(),
    }
}

fn contracts_json() -> Value {
    json!(ChoiceClass::ALL.map(contract))
}

fn principal_token(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get(PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"authenticated owner or admin token required"})),
            )
        })
}

fn db_error(error: sqlx::Error) -> ApiError {
    // Every failure here collapses to one opaque string, so an unmapped
    // SQLSTATE surfaces as a bare 500 with the real cause discarded -- which
    // makes a schema defect indistinguishable from a policy refusal. Keep the
    // response shape, but record what actually failed.
    if let Some(db) = error.as_database_error() {
        let code = db.code().map(|c| c.to_string()).unwrap_or_default();
        if !matches!(
            code.as_str(),
            "22023" | "42501" | "23503" | "23505" | "23514"
        ) {
            tracing::warn!(
                target: "hsm.company_os.choice_classes",
                sqlstate = %code,
                message = %db.message(),
                "unmapped database error surfaced as choice-class refusal"
            );
        }
    }
    let status = error
        .as_database_error()
        .and_then(|error| error.code())
        .as_deref()
        .map(|code| match code {
            "22023" => StatusCode::BAD_REQUEST,
            "42501" => StatusCode::FORBIDDEN,
            "23503" | "23505" => StatusCode::CONFLICT,
            "23514" => StatusCode::BAD_REQUEST,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        })
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    // An unmapped SQLSTATE means a defect, not a policy decision. Carry the
    // code (a classifier, never row data) on that path so the two are
    // distinguishable from outside; mapped refusals keep their exact shape.
    if status == StatusCode::INTERNAL_SERVER_ERROR {
        if let Some(code) = error.as_database_error().and_then(|e| e.code()) {
            return (
                status,
                Json(json!({
                    "error": "choice-class policy request refused",
                    "sqlstate": code.to_string(),
                })),
            );
        }
    }
    // Mapped refusals are business decisions and their message is the whole
    // point ("consequential choice policy requires selected run_fork evidence"
    // and friends). Carry it as an additive `detail` so callers asserting on
    // `error` are unaffected while the reason stops being invisible.
    if let Some(db) = error.as_database_error() {
        return (
            status,
            Json(json!({
                "error": "choice-class policy request refused",
                "detail": db.message(),
            })),
        );
    }
    (
        status,
        Json(json!({"error":"choice-class policy request refused"})),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordPolicyBody {
    choice_class: String,
    policy_version: String,
    policy: Value,
    evidence: Value,
    #[serde(default)]
    consequential: bool,
    #[serde(default)]
    run_fork_id: Option<Uuid>,
}

async fn list_contracts() -> Json<Value> {
    Json(json!({
        "schema":"hsm.flywheel.choice-class-contract-catalog.v1",
        "contracts":contracts_json(),
        "universalBandit":false,
        "crossTenantPooling":false,
    }))
}

async fn record_policy(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RecordPolicyBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let token = principal_token(&headers)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error)?;
    admission.require_company(company_id)?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(result) FROM public.company_record_flywheel_choice_class_policy(
               $1,$2,$3,$4,$5,$6,$7,$8
           ) result"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(body.choice_class.trim())
    .bind(body.policy_version.trim())
    .bind(body.policy)
    .bind(body.evidence)
    .bind(body.consequential)
    .bind(body.run_fork_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ControlBody {
    action: String,
    choice_class: String,
    policy_id: Uuid,
    reason: String,
    #[serde(default)]
    approval_expires_at: Option<DateTime<Utc>>,
}

async fn mutate_control(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<crate::company_os::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ControlBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let token = principal_token(&headers)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error)?;
    admission.require_company(company_id)?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    crate::company_os::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        crate::company_os::work_package_governance::SCOPE_VALIDATION,
    )
    .await?;
    let row: Value = sqlx::query_scalar(
        r#"SELECT to_jsonb(result) FROM public.company_apply_flywheel_choice_class_control(
               $1,$2,$3,$4,$5,$6,$7
           ) result"#,
    )
    .bind(company_id)
    .bind(token)
    .bind(body.action.trim())
    .bind(body.choice_class.trim())
    .bind(body.policy_id)
    .bind(body.reason.trim())
    .bind(body.approval_expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn status(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error)?;
    let row = sqlx::query_scalar(
        "SELECT public.company_flywheel_choice_class_status($1,clock_timestamp())",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    Ok(Json(row))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/flywheel/choice-class-contracts",
            get(list_contracts),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/choice-class-policies",
            get(status).post(record_policy),
        )
        .route(
            "/api/company/companies/:company_id/flywheel/choice-class-controls",
            get(status).post(mutate_control),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::run_fork::{
        bind_branch_run, fork_run, select_winner, select_winner_authenticated, ForkBranchSpec,
        ForkOutcome,
    };
    use crate::company_os::work_package_governance::hash_principal_token;
    use axum::extract::{Path, State};
    use axum::http::HeaderValue;
    use chrono::Duration;
    use sqlx::PgPool;
    use std::collections::BTreeSet;

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    /// Build the admission axum would have inserted, deriving the actor from the principal token
    /// in `headers` so a test can never assert against a mismatched identity.
    async fn admission_for(
        pool: &PgPool,
        company_id: Uuid,
        headers: &HeaderMap,
    ) -> Extension<crate::company_os::http_api::VerifiedMutationAdmission> {
        let token = headers
            .get(PRINCIPAL_TOKEN_HEADER)
            .and_then(|value| value.to_str().ok())
            .expect("principal token header");
        let actor: String = sqlx::query_scalar(
            "SELECT principal FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
        )
        .bind(company_id)
        .bind(hash_principal_token(token))
        .fetch_one(pool)
        .await
        .expect("principal for token");
        Extension(crate::company_os::http_api::VerifiedMutationAdmission {
            company_id,
            actor,
            platform_authority: false,
        })
    }

    async fn admin(pool: &PgPool, company_id: Uuid, name: &str) -> (Uuid, String, HeaderMap) {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = format!("hsmp_choice_{name}");
        let token_hash = hash_principal_token(&token);
        let token_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .bind(&token_hash)
        .bind(principal_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_flywheel_canary_admin_authorities(company_id,principal_token_id,principal_id,principal_name,principal_role,token_hash) VALUES($1,$2,$3,$4,'owner',$5)",
        )
        .bind(company_id)
        .bind(token_id)
        .bind(principal_id)
        .bind(name)
        .bind(token_hash)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: governed routes demand a scoped
        // delegation, so the admin fixture carries one for the validation
        // scope its policy/control mutations resolve.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,'company_os:validation',
                       now()+interval '1 hour','company_agent',$3,'company_agent',$4)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            HeaderValue::from_str(&token).unwrap(),
        );
        (principal_id, token, headers)
    }

    fn policy(algorithm: &str) -> Value {
        json!({"algorithm":algorithm,"parameters":{"explorationRateBps":100}})
    }

    fn evidence(label: &str) -> Value {
        json!({
            "heldOutEvaluationRef":format!("heldout:{label}"),
            "identityResetRef":format!("identity:{label}"),
            "budgetBoundaryRef":format!("budget:{label}"),
            "safetyRef":format!("safety:{label}"),
            "rollbackRef":format!("rollback:{label}"),
        })
    }

    fn state(pool: &PgPool, label: &str) -> ConsoleState {
        ConsoleState::new(
            std::path::PathBuf::from(format!("/tmp/hsm-choice-class-{label}")),
            Some(pool.clone()),
        )
    }

    fn policy_id(value: &Value) -> Uuid {
        Uuid::parse_str(value["id"].as_str().expect("policy id")).unwrap()
    }

    async fn proven_fork(
        pool: &PgPool,
        company_id: Uuid,
        gate_token: &str,
        winner: usize,
        mixed_parent: bool,
    ) -> Result<ForkOutcome, String> {
        let parent_task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number)
             SELECT $1,'choice parent',COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id=$1
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let parent_run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,finished_at) VALUES($1,$2,'choice-parent','success',now()) RETURNING id",
        )
        .bind(company_id)
        .bind(parent_task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let repository_inode: i64 = sqlx::query_scalar(
            "SELECT 100+count(*) FROM company_vcs_repositories WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let parent_workspace = format!("workspace-{}", Uuid::new_v4().simple());
        let parent_digest = "1".repeat(64);
        let parent_capability = parent_run_id.simple().to_string().repeat(2);
        let publication_id = Uuid::new_v4();
        let workspaces = [
            format!("workspace-{}", Uuid::new_v4().simple()),
            format!("workspace-{}", Uuid::new_v4().simple()),
        ];
        let mut admin_tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin_tx)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,$4,7,$5)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind(repository_inode)
            .bind("0".repeat(64))
            .execute(&mut *admin_tx)
            .await
            .unwrap();
        sqlx::query(
            "SELECT company_vcs_workspace_admin_issue_capability($1,$2,$3,7,$4,$5,'parent-agent',1,'git',$6,now()+interval '1 hour')",
        )
        .bind(&parent_capability)
        .bind(company_id)
        .bind(repository_id)
        .bind(parent_task_id)
        .bind(parent_run_id)
        .bind(&parent_workspace)
        .execute(&mut *admin_tx)
        .await
        .unwrap();
        admin_tx.commit().await.unwrap();

        let mut parent_broker_tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *parent_broker_tx)
            .await
            .unwrap();
        sqlx::query(
            "SELECT company_vcs_broker_prepare_publication($1,$2,$3,$4,7,$5,$6,'parent-agent',1,'git',$7,$8,$9,NULL,42,101,NULL,NULL)",
        )
        .bind(&parent_capability)
        .bind(company_id)
        .bind(publication_id)
        .bind(repository_id)
        .bind(parent_task_id)
        .bind(parent_run_id)
        .bind(&parent_workspace)
        .bind(&parent_digest)
        .bind("d".repeat(40))
        .execute(&mut *parent_broker_tx)
        .await
        .unwrap();
        for statement in [
            "SELECT company_vcs_broker_record_publication_published($1,$2,$3,$4,7,$5,$6,'parent-agent',1,'git',$7)",
            "SELECT company_vcs_broker_complete_publication($1,$2,$3,$4,7,$5,$6,'parent-agent',1,'git',$7)",
        ] {
            sqlx::query(statement)
                .bind(&parent_capability)
                .bind(company_id)
                .bind(publication_id)
                .bind(repository_id)
                .bind(parent_task_id)
                .bind(parent_run_id)
                .bind(&parent_workspace)
                .execute(&mut *parent_broker_tx)
                .await
                .unwrap();
        }
        parent_broker_tx.commit().await.unwrap();

        let fork = fork_run(
            pool,
            company_id,
            parent_run_id,
            0,
            "fork-proposer",
            &[
                ForkBranchSpec {
                    label: "control".into(),
                    workspace_slug: workspaces[0].clone(),
                    budget_scope: "choice/control".into(),
                },
                ForkBranchSpec {
                    label: "candidate".into(),
                    workspace_slug: workspaces[1].clone(),
                    budget_scope: "choice/candidate".into(),
                },
            ],
        )
        .await
        .unwrap();

        for (index, branch_id) in fork.branch_ids.iter().copied().enumerate() {
            let task_id: Uuid = sqlx::query_scalar(
                "INSERT INTO tasks(company_id,title,display_number)
                 SELECT $1,$2,COALESCE(MAX(display_number),0)+1 FROM tasks WHERE company_id=$1
                 RETURNING id",
            )
            .bind(company_id)
            .bind(format!("choice branch {index}"))
            .fetch_one(pool)
            .await
            .unwrap();
            let run_id: Uuid = sqlx::query_scalar(
                "INSERT INTO agent_runs(company_id,task_id,external_system,status) VALUES($1,$2,'choice-branch','settlement_pending') RETURNING id",
            )
            .bind(company_id)
            .bind(task_id)
            .fetch_one(pool)
            .await
            .unwrap();
            bind_branch_run(pool, company_id, branch_id, run_id, "choice-runtime")
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO spend_events(company_id,task_id,run_id,run_fork_branch_id,budget_scope,kind,amount,unit,meta) SELECT $1,$2,$3,$4,branch.budget_scope,'llm_output_tokens',0.0100::numeric,'usd',$5 FROM company_os_run_fork_branches branch WHERE branch.company_id=$1 AND branch.id=$4",
            )
            .bind(company_id).bind(task_id).bind(run_id).bind(branch_id)
            .bind(sqlx::types::Json(json!({
                "model":"choice-fixture", "completion_tokens":100,
                "price_per_1k_output_tokens_usd":0.1,
                "pricing_source":"explicit_test_fixture",
                "run_identity_source":"gateway_scope",
                "branch_identity_source":"gateway_scope",
                "budget_scope_source":"gateway_scope"
            })))
            .execute(pool).await.unwrap();
            sqlx::query("UPDATE tasks SET terminal_run_id=$2,state='close_pending' WHERE id=$1")
                .bind(task_id)
                .bind(run_id)
                .execute(pool)
                .await
                .unwrap();
            sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
                .bind(task_id)
                .execute(pool)
                .await
                .unwrap();
            // The fork gate needs *run* settlement evidence, not just task
            // settlement: it refuses a branch whose run is not `success` with a
            // non-null `finished_at`. This must come *after* the task closes --
            // `close_pending requires an exact settlement-pending run`, so
            // settling the run first trips that guard instead.
            sqlx::query("UPDATE agent_runs SET status='success',finished_at=now() WHERE id=$1")
                .bind(run_id)
                .execute(pool)
                .await
                .unwrap();

            let capability_hash = branch_id.simple().to_string().repeat(2);
            let mut capability_tx = pool.begin().await.unwrap();
            sqlx::query("SET LOCAL ROLE hsm_admin")
                .execute(&mut *capability_tx)
                .await
                .unwrap();
            sqlx::query(
                "SELECT company_vcs_workspace_admin_issue_capability($1,$2,$3,7,$4,$5,$6,1,'git',$7,now()+interval '1 hour')",
            )
            .bind(&capability_hash)
            .bind(company_id)
            .bind(repository_id)
            .bind(task_id)
            .bind(run_id)
            .bind(format!("branch-agent-{index}"))
            .bind(&workspaces[index])
            .execute(&mut *capability_tx)
            .await
            .unwrap();
            capability_tx.commit().await.unwrap();

            let clone_parent = if mixed_parent && index == 1 {
                format!("workspace-{}", Uuid::new_v4().simple())
            } else {
                parent_workspace.clone()
            };
            let mut broker_tx = pool.begin().await.unwrap();
            sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
                .execute(&mut *broker_tx)
                .await
                .unwrap();
            sqlx::query(
                "SELECT company_vcs_broker_register_workspace_clone($1,$2,$3,7,$4,$5,$6,1,'git',$7,$8,'recursive_copy',$9,42,98,42,$10)",
            )
            .bind(&capability_hash)
            .bind(company_id)
            .bind(repository_id)
            .bind(task_id)
            .bind(run_id)
            .bind(format!("branch-agent-{index}"))
            .bind(clone_parent)
            .bind(&workspaces[index])
            .bind(&parent_digest)
            .bind(200 + index as i64)
            .execute(&mut *broker_tx)
            .await
            .unwrap();
            broker_tx.commit().await.unwrap();
            sqlx::query(
                r#"INSERT INTO governance_events(
                       company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,'system','run_fork_branch_workspace_provisioned',
                          'run_fork_branch',$2,$3,'info','system')"#,
            )
            .bind(company_id)
            .bind(branch_id.to_string())
            .bind(sqlx::types::Json(json!({
                "schema":"company_os.run_fork_branch_workspace.v1",
                "branch_id":branch_id,
                "clone_workspace_slug":workspaces[index],
                "clone_backend":"recursive_copy",
                "content_digest":parent_digest,
            })))
            .execute(pool)
            .await
            .unwrap();
        }
        select_winner_authenticated(
            pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[winner],
            gate_token,
            "authenticated common evaluation Gate selected the winner",
        )
        .await?;
        Ok(fork)
    }

    #[test]
    fn every_choice_class_has_a_separate_complete_contract() {
        let contracts = ChoiceClass::ALL.map(contract);
        let classes = contracts
            .iter()
            .map(|contract| contract.choice_class.as_str())
            .collect::<BTreeSet<_>>();
        assert_eq!(classes.len(), 6);
        for contract in &contracts {
            assert!(contract.action_version.contains(&contract.choice_class));
            assert!(contract.context_version.contains(&contract.choice_class));
            assert!(contract.reward_version.contains(&contract.choice_class));
            assert!(contract.censoring_version.contains(&contract.choice_class));
            assert!(contract.safety_version.contains(&contract.choice_class));
            assert!(contract.identity_version.contains(&contract.choice_class));
            assert!(contract.promotion_version.contains(&contract.choice_class));
            assert_eq!(contract.pooling_scope, "company_choice_class_only");
        }
        assert!(contract(ChoiceClass::Decomposition).requires_run_fork);
        assert!(contracts
            .iter()
            .filter(|contract| contract.choice_class != "decomposition")
            .all(|contract| !contract.requires_run_fork));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn database_contract_catalog_matches_the_rust_boundary(pool: PgPool) {
        for class in ChoiceClass::ALL {
            let stored: Value =
                sqlx::query_scalar("SELECT public.company_flywheel_choice_class_contract($1)")
                    .bind(class.slug())
                    .fetch_one(&pool)
                    .await
                    .expect("choice-class contract catalog");
            assert_eq!(stored, json!(contract(class)));
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approvals_are_separate_per_class_identity_bound_and_authority_free(pool: PgPool) {
        let company_id = company(&pool, "choice-class-controls").await;
        let (proposer_id, _, proposer_headers) = admin(&pool, company_id, "choice-proposer").await;
        let (_, _, approver_headers) = admin(&pool, company_id, "choice-approver").await;
        let app = state(&pool, "controls");
        let authority_before: (i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                (SELECT count(*) FROM tasks WHERE company_id=$1),
                (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
                (SELECT count(*) FROM spend_events WHERE company_id=$1),
                (SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1)"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let memory = record_policy(
            State(app.clone()),
            Path(company_id),
            proposer_headers.clone(),
            admission_for(&pool, company_id, &proposer_headers).await,
            Json(RecordPolicyBody {
                choice_class: "memory_retrieval".into(),
                policy_version: "memory-policy-v1".into(),
                policy: policy("bounded_thompson_memory_v1"),
                evidence: evidence("memory"),
                consequential: false,
                run_fork_id: None,
            }),
        )
        .await
        .expect("memory policy")
        .1
         .0;
        let memory_id = policy_id(&memory);
        let self_approval = mutate_control(
            State(app.clone()),
            Path(company_id),
            proposer_headers.clone(),
            admission_for(&pool, company_id, &proposer_headers).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "memory_retrieval".into(),
                policy_id: memory_id,
                reason: "self review must fail".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .expect_err("the proposer cannot approve its policy");
        assert_eq!(self_approval.0, StatusCode::FORBIDDEN);

        let _ = mutate_control(
            State(app.clone()),
            Path(company_id),
            approver_headers.clone(),
            admission_for(&pool, company_id, &approver_headers).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "memory_retrieval".into(),
                policy_id: memory_id,
                reason: "bounded tenant-local memory policy".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .expect("separate memory approval");

        let model = record_policy(
            State(app.clone()),
            Path(company_id),
            approver_headers.clone(),
            admission_for(&pool, company_id, &approver_headers).await,
            Json(RecordPolicyBody {
                choice_class: "model_choice".into(),
                policy_version: "model-policy-v1".into(),
                policy: policy("bounded_model_router_v1"),
                evidence: evidence("model"),
                consequential: false,
                run_fork_id: None,
            }),
        )
        .await
        .expect("model policy")
        .1
         .0;
        let model_id = policy_id(&model);
        let memory_approver_headers = admin(&pool, company_id, "model-approver").await.2;
        let _ = mutate_control(
            State(app.clone()),
            Path(company_id),
            memory_approver_headers.clone(),
            admission_for(&pool, company_id, &memory_approver_headers).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "model_choice".into(),
                policy_id: model_id,
                reason: "separate model gate".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .expect("independent model approval");

        let current = status(State(app), Path(company_id)).await.unwrap().0;
        assert_eq!(current["universalBandit"], false);
        assert_eq!(current["crossTenantPooling"], false);
        let active = current["classes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|class| !class["activePolicy"].is_null())
            .map(|class| class["choiceClass"].as_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(active, BTreeSet::from(["memory_retrieval", "model_choice"]));
        let stored_proposer: Uuid = sqlx::query_scalar(
            "SELECT proposed_by_principal_id FROM company_flywheel_choice_class_policies WHERE id=$1",
        )
        .bind(memory_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored_proposer, proposer_id);
        let authority_after: (i64, i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                (SELECT count(*) FROM tasks WHERE company_id=$1),
                (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
                (SELECT count(*) FROM spend_events WHERE company_id=$1),
                (SELECT count(*) FROM company_flywheel_selection_decisions WHERE company_id=$1)"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(authority_before, authority_after);

        let rewrite = sqlx::query(
            "UPDATE company_flywheel_choice_class_policies SET policy_version='forged' WHERE id=$1",
        )
        .bind(memory_id)
        .execute(&pool)
        .await;
        assert!(rewrite.is_err(), "policy evidence must be append-only");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn consequential_and_decomposition_policies_require_a_settled_isolated_fork(
        pool: PgPool,
    ) {
        let company_id = company(&pool, "choice-class-fork").await;
        let (_, _, proposer_headers) = admin(&pool, company_id, "fork-proposer").await;
        let (_, _, approver_headers) = admin(&pool, company_id, "fork-approver").await;
        let (_, gate_token, _) = admin(&pool, company_id, "fork-gate").await;
        let app = state(&pool, "fork");

        let missing = record_policy(
            State(app.clone()),
            Path(company_id),
            proposer_headers.clone(),
            admission_for(&pool, company_id, &proposer_headers).await,
            Json(RecordPolicyBody {
                choice_class: "decomposition".into(),
                policy_version: "decomposition-v1".into(),
                policy: policy("paired_fork_tournament_v1"),
                evidence: evidence("missing-fork"),
                consequential: true,
                run_fork_id: None,
            }),
        )
        .await
        .expect_err("decomposition cannot use unisolated evidence");
        assert_eq!(missing.0, StatusCode::BAD_REQUEST);

        let parent_run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_system) VALUES($1,'choice-class-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let fork = fork_run(
            &pool,
            company_id,
            parent_run_id,
            0,
            "fork-proposer",
            &[
                ForkBranchSpec {
                    label: "control".into(),
                    workspace_slug: "choice-control".into(),
                    budget_scope: "choice/control".into(),
                },
                ForkBranchSpec {
                    label: "candidate".into(),
                    workspace_slug: "choice-candidate".into(),
                    budget_scope: "choice/candidate".into(),
                },
            ],
        )
        .await
        .unwrap();
        select_winner(
            &pool,
            company_id,
            fork.fork_id,
            fork.branch_ids[1],
            "fork-gate",
            "candidate passed the common gate",
        )
        .await
        .unwrap();

        let fabricated = record_policy(
            State(app.clone()),
            Path(company_id),
            proposer_headers.clone(),
            admission_for(&pool, company_id, &proposer_headers).await,
            Json(RecordPolicyBody {
                choice_class: "decomposition".into(),
                policy_version: "decomposition-v1".into(),
                policy: policy("paired_fork_tournament_v1"),
                evidence: evidence("empty-fork"),
                consequential: true,
                run_fork_id: Some(fork.fork_id),
            }),
        )
        .await
        .expect_err("two empty rows and a free-text winner are not Gate evidence");
        assert_eq!(fabricated.0, StatusCode::BAD_REQUEST);

        let unsettled = fork_run(
            &pool,
            company_id,
            parent_run_id,
            0,
            "fork-proposer",
            &[
                ForkBranchSpec {
                    label: "unsettled-control".into(),
                    workspace_slug: "unsettled-control".into(),
                    budget_scope: "unsettled/control".into(),
                },
                ForkBranchSpec {
                    label: "unsettled-candidate".into(),
                    workspace_slug: "unsettled-candidate".into(),
                    budget_scope: "unsettled/candidate".into(),
                },
            ],
        )
        .await
        .unwrap();
        for branch_id in &unsettled.branch_ids {
            let child_run: Uuid = sqlx::query_scalar(
                "INSERT INTO agent_runs(company_id,external_system,status) VALUES($1,'choice-unsettled','running') RETURNING id",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
            bind_branch_run(&pool, company_id, *branch_id, child_run, "choice-runtime")
                .await
                .unwrap();
        }
        let unsettled_error = select_winner_authenticated(
            &pool,
            company_id,
            unsettled.fork_id,
            unsettled.branch_ids[0],
            &gate_token,
            "must not select unsettled runs",
        )
        .await
        .expect_err("unsettled child runs must fail closed");
        // The fork gate now refuses unsettled branches earlier and more
        // specifically, in `company_run_fork_*`: a branch whose run is not
        // `success` with a non-null `finished_at` is rejected before the spend
        // attribution and workspace-isolation guards are reached. That is the
        // same fail-closed outcome this test exists to pin, just reported by the
        // guard that now fires first, so accept its wording too.
        assert!(
            unsettled_error.contains("settled run spend attribution evidence")
                || unsettled_error.contains("settlement or isolated workspace evidence")
                || unsettled_error.contains("lacks immutable successful settlement evidence"),
            "{unsettled_error}"
        );

        let foreign_company = company(&pool, "choice-class-foreign-fork").await;
        let foreign_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,external_system,status) VALUES($1,'choice-foreign','running') RETURNING id",
        )
        .bind(foreign_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        let cross_tenant_binding =
            sqlx::query("UPDATE company_os_run_fork_branches SET branch_run_id=$2 WHERE id=$1")
                .bind(unsettled.branch_ids[0])
                .bind(foreign_run)
                .execute(&pool)
                .await;
        assert!(
            cross_tenant_binding.is_err(),
            "cross-tenant branch bindings must fail at the identity boundary"
        );
        let foreign_error = select_winner_authenticated(
            &pool,
            company_id,
            unsettled.fork_id,
            unsettled.branch_ids[0],
            &gate_token,
            "must not select cross-tenant runs",
        )
        .await
        .expect_err("cross-tenant child-run binding must fail closed");
        // Same as the unsettled case above: the branch-run settlement guard now
        // fires before the spend-attribution and workspace-isolation guards, so
        // accept its wording for this fail-closed assertion too.
        assert!(
            foreign_error.contains("settled run spend attribution evidence")
                || foreign_error.contains("settlement or isolated workspace evidence")
                || foreign_error.contains("lacks immutable successful settlement evidence"),
            "{foreign_error}"
        );

        let foreign_parent = fork_run(
            &pool,
            company_id,
            foreign_run,
            0,
            "fork-proposer",
            &[
                ForkBranchSpec {
                    label: "foreign-parent-a".into(),
                    workspace_slug: "foreign-parent-a".into(),
                    budget_scope: "foreign-parent/a".into(),
                },
                ForkBranchSpec {
                    label: "foreign-parent-b".into(),
                    workspace_slug: "foreign-parent-b".into(),
                    budget_scope: "foreign-parent/b".into(),
                },
            ],
        )
        .await
        .expect_err("a cross-tenant parent run must not create a fork");
        assert!(foreign_parent.contains("different company"));

        let mixed_parent = proven_fork(&pool, company_id, &gate_token, 1, true)
            .await
            .expect_err("branches cloned from different parents are not paired evidence");
        assert!(
            mixed_parent.contains("fork branches lack definitive workspace and terminal evidence"),
            "{mixed_parent}"
        );

        let proven = proven_fork(&pool, company_id, &gate_token, 1, false)
            .await
            .unwrap();
        let spend_evidence: Value =
            sqlx::query_scalar("SELECT company_flywheel_choice_run_fork_spend_evidence($1,$2)")
                .bind(company_id)
                .bind(proven.fork_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(spend_evidence.as_array().map(Vec::len), Some(2));
        for branch_id in &proven.branch_ids {
            let branch = spend_evidence
                .as_array()
                .unwrap()
                .iter()
                .find(|branch| branch["branchId"] == json!(branch_id))
                .expect("finalized snapshot contains the exact branch");
            assert_eq!(branch["spendEventCount"], json!(1));
            assert_eq!(branch["spendTotalAmount"].as_f64(), Some(0.01));
            assert_eq!(branch["spendDigest"].as_str().map(str::len), Some(64));
        }

        let duplicate = select_winner_authenticated(
            &pool,
            company_id,
            proven.fork_id,
            proven.branch_ids[0],
            &gate_token,
            "a second Gate decision must be refused",
        )
        .await
        .expect_err("authenticated Gate selection is at-most-once");
        assert!(duplicate.contains("already selected"), "{duplicate}");

        let wrong_principal = select_winner_authenticated(
            &pool,
            company_id,
            proven.fork_id,
            proven.branch_ids[0],
            "not-a-live-principal-token",
            "a mismatched principal must not select a settled fork",
        )
        .await
        .expect_err("Gate selection must revalidate the principal");
        assert!(
            wrong_principal.contains("authenticated owner or admin"),
            "{wrong_principal}"
        );
        let decomposition = record_policy(
            State(app.clone()),
            Path(company_id),
            proposer_headers.clone(),
            admission_for(&pool, company_id, &proposer_headers).await,
            Json(RecordPolicyBody {
                choice_class: "decomposition".into(),
                policy_version: "decomposition-v1".into(),
                policy: policy("paired_fork_tournament_v1"),
                evidence: evidence("settled-fork"),
                consequential: true,
                run_fork_id: Some(proven.fork_id),
            }),
        )
        .await
        .expect("settled isolated fork is accepted")
        .1
         .0;
        let decomposition_id = policy_id(&decomposition);
        let _ = mutate_control(
            State(app),
            Path(company_id),
            approver_headers.clone(),
            admission_for(&pool, company_id, &approver_headers).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "decomposition".into(),
                policy_id: decomposition_id,
                reason: "isolated paired evaluation passed".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .expect("decomposition approval");
        let stored: (bool, Uuid, Value) = sqlx::query_as(
            "SELECT consequential,run_fork_id,evidence FROM company_flywheel_choice_class_policies WHERE id=$1",
        )
        .bind(decomposition_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(stored.0);
        assert_eq!(stored.1, proven.fork_id);
        assert_eq!(stored.2["runForkId"], json!(proven.fork_id));
        assert!(stored.2["runForkGateReceiptId"].is_string());
        assert!(stored.2["runForkEvidenceDigest"].is_string());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn policy_identity_and_controls_are_tenant_scoped_and_revocable(pool: PgPool) {
        let company_a = company(&pool, "choice-tenant-a").await;
        let company_b = company(&pool, "choice-tenant-b").await;
        let (_, _, proposer_a) = admin(&pool, company_a, "tenant-a-proposer").await;
        let (_, _, approver_a) = admin(&pool, company_a, "tenant-a-approver").await;
        let (_, _, approver_b) = admin(&pool, company_b, "tenant-b-approver").await;
        let app = state(&pool, "tenant");
        let proposed = record_policy(
            State(app.clone()),
            Path(company_a),
            proposer_a.clone(),
            admission_for(&pool, company_a, &proposer_a).await,
            Json(RecordPolicyBody {
                choice_class: "tool_choice".into(),
                policy_version: "tool-v1".into(),
                policy: policy("bounded_tool_ranker_v1"),
                evidence: evidence("tool"),
                consequential: false,
                run_fork_id: None,
            }),
        )
        .await
        .unwrap()
        .1
         .0;
        let policy_id = policy_id(&proposed);
        let foreign = mutate_control(
            State(app.clone()),
            Path(company_b),
            approver_b.clone(),
            admission_for(&pool, company_b, &approver_b).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "tool_choice".into(),
                policy_id,
                reason: "foreign approval".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .expect_err("foreign policy approval must fail");
        assert_eq!(foreign.0, StatusCode::CONFLICT);

        let _ = mutate_control(
            State(app.clone()),
            Path(company_a),
            approver_a.clone(),
            admission_for(&pool, company_a, &approver_a).await,
            Json(ControlBody {
                action: "approve".into(),
                choice_class: "tool_choice".into(),
                policy_id,
                reason: "tenant-local approval".into(),
                approval_expires_at: Some(Utc::now() + Duration::hours(1)),
            }),
        )
        .await
        .unwrap();
        let _ = mutate_control(
            State(app.clone()),
            Path(company_a),
            approver_a.clone(),
            admission_for(&pool, company_a, &approver_a).await,
            Json(ControlBody {
                action: "revoke".into(),
                choice_class: "tool_choice".into(),
                policy_id,
                reason: "synchronous class rollback".into(),
                approval_expires_at: None,
            }),
        )
        .await
        .unwrap();
        let current = status(State(app), Path(company_a)).await.unwrap().0;
        let tool = current["classes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|class| class["choiceClass"] == "tool_choice")
            .unwrap();
        assert!(tool["activePolicy"].is_null());
        let controls: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM company_flywheel_choice_class_controls WHERE company_id=$1 AND choice_class='tool_choice' ORDER BY created_at,id",
        )
        .bind(company_a)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(controls, vec!["approve", "revoke"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn all_six_classes_have_independent_promotions_and_readonly_tenant_visibility(
        pool: PgPool,
    ) {
        let company_id = company(&pool, "choice-all-six").await;
        let other_company_id = company(&pool, "choice-all-six-other").await;
        let (_, _, proposer) = admin(&pool, company_id, "all-six-proposer").await;
        let (_, _, approver) = admin(&pool, company_id, "all-six-approver").await;
        let (_, gate_token, _) = admin(&pool, company_id, "all-six-gate").await;
        let (_, _, other_proposer) = admin(&pool, other_company_id, "other-six-proposer").await;
        let app = state(&pool, "all-six");
        let fork = proven_fork(&pool, company_id, &gate_token, 0, false)
            .await
            .unwrap();

        for class in ChoiceClass::ALL {
            let consequential = class == ChoiceClass::Decomposition;
            let row = record_policy(
                State(app.clone()),
                Path(company_id),
                proposer.clone(),
                admission_for(&pool, company_id, &proposer).await,
                Json(RecordPolicyBody {
                    choice_class: class.slug().into(),
                    policy_version: format!("{}-policy-v1", class.slug()),
                    policy: policy(&format!("{}_bounded_policy_v1", class.slug())),
                    evidence: evidence(class.slug()),
                    consequential,
                    run_fork_id: consequential.then_some(fork.fork_id),
                }),
            )
            .await
            .unwrap()
            .1
             .0;
            let _ = mutate_control(
                State(app.clone()),
                Path(company_id),
                approver.clone(),
                admission_for(&pool, company_id, &approver).await,
                Json(ControlBody {
                    action: "approve".into(),
                    choice_class: class.slug().into(),
                    policy_id: policy_id(&row),
                    reason: format!("separate {} approval", class.slug()),
                    approval_expires_at: Some(Utc::now() + Duration::hours(1)),
                }),
            )
            .await
            .unwrap();
        }
        let other = record_policy(
            State(app.clone()),
            Path(other_company_id),
            other_proposer.clone(),
            admission_for(&pool, other_company_id, &other_proposer).await,
            Json(RecordPolicyBody {
                choice_class: "memory_retrieval".into(),
                policy_version: "other-memory-v1".into(),
                policy: policy("other_memory_policy_v1"),
                evidence: evidence("other-memory"),
                consequential: false,
                run_fork_id: None,
            }),
        )
        .await
        .unwrap()
        .1
         .0;
        assert!(!policy_id(&other).is_nil());

        let current = status(State(app), Path(company_id)).await.unwrap().0;
        assert_eq!(
            current["classes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|class| !class["activePolicy"].is_null())
                .count(),
            6
        );
        let distinct_controls: i64 = sqlx::query_scalar(
            "SELECT count(DISTINCT choice_class) FROM company_flywheel_choice_class_controls WHERE company_id=$1 AND action='approve'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(distinct_controls, 6);

        let mut readonly = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_company_readonly")
            .execute(&mut *readonly)
            .await
            .unwrap();
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *readonly)
            .await
            .unwrap();
        let visible: Vec<Uuid> = sqlx::query_scalar(
            "SELECT DISTINCT company_id FROM company_flywheel_choice_class_policies ORDER BY company_id",
        )
        .fetch_all(&mut *readonly)
        .await
        .unwrap();
        assert_eq!(visible, vec![company_id]);
        let privileges: (bool, bool, bool, bool) = sqlx::query_as(
            r#"SELECT
                has_table_privilege(current_user,'company_flywheel_choice_class_policies','SELECT'),
                has_table_privilege(current_user,'company_flywheel_choice_class_policies','INSERT'),
                has_table_privilege(current_user,'company_flywheel_choice_class_policies','UPDATE'),
                has_table_privilege(current_user,'company_flywheel_choice_class_policies','DELETE')"#,
        )
        .fetch_one(&mut *readonly)
        .await
        .unwrap();
        assert_eq!(privileges, (true, false, false, false));
        readonly.rollback().await.unwrap();
    }
}

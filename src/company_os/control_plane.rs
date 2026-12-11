//! Live HTTP adapter for the dependency-light `company_os.control.v2` contract.
//!
//! The adapter exposes only operations backed by canonical Company OS domain
//! services. Opaque offers are server-owned, stored only as hashes, and
//! re-attested against the primary ledgers in the command transaction.

mod command_storage;
mod offers;
mod projection;
mod reconcile;
mod settlement;
mod settlement_offers;
mod status;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{Duration, Utc};
use company_os_api::{
    control_plane::{
        ActionInputContract, ActionOffer, AuthorityVersionVector, CommandEnvelope, CommandResult,
        CommandStatus, ContentTrust, ContextProvenance, ContextSummary, ControlCommand,
        ControlOperation, ControlQuery, ControlQueryResult, DenialReasonClass, EffectState,
        FieldAuthority, FieldAuthorityRole, InstructionAuthority, OfferBinding, OmissionReason,
        OperatingContext, OperationStatus, OutcomeReason, ProvenanceSource, QueryEnvelope,
        QueryResultEnvelope, ResultOmission, RetryGuidance, SettlementRequest,
        CONTROL_PROTOCOL_SCHEMA,
    },
    http::{COMPANY_CONTROL_V2_COMMAND_PATH, COMPANY_CONTROL_V2_QUERY_PATH},
};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, Postgres, Transaction};
use status::post_operation_status_query;
use uuid::Uuid;

use self::command_storage::{load_offer_tx, replay_tx, store_command_tx, StoredOffer};
use self::projection::{
    lock_work_tx, project_locked_work_tx, version_roles_equal, LockedWork, Projection,
};
use super::{
    claim_preparation::{
        evaluate_claim_eligibility_tx, ClaimEligibilityRequest, ClaimPreparationError,
        ClaimPreparationOutcome, ClaimPreparationRequest,
    },
    no_db,
    work_package_governance::{
        precheck_company_agent_principal_tx, require_company_agent_principal_tx,
        AuthenticatedCompanyAgent,
    },
};
use crate::console::ConsoleState;

const OFFER_TTL_SECONDS: i64 = 300;
const MAX_L0_CHARS: usize = 512;
const MAX_L1_CHARS: usize = 4_096;

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, FromRow)]
struct StoredOperationStatus {
    id: Uuid,
    task_id: Uuid,
    run_id: Option<Uuid>,
    bead_id: String,
    operation: String,
    status: String,
    receipt_id: Uuid,
    updated_at: chrono::DateTime<Utc>,
}

fn api_error(status: StatusCode, message: impl Into<String>) -> ApiError {
    (status, Json(json!({"error":message.into()})))
}

fn internal(error: impl ToString) -> ApiError {
    api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

async fn begin_control_tx(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Transaction<'_, Postgres>, ApiError> {
    company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)
}

async fn lock_command_identity_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &CommandEnvelope,
) -> Result<(), ApiError> {
    // Every command lane takes these after its task row and in this fixed
    // order. This turns cross-work unique-index races into deterministic exact
    // replay conflicts rather than database errors without introducing a
    // command/key lock cycle.
    for (namespace, identity) in [
        (
            "company_control_command_id".to_string(),
            envelope.command_id.to_string(),
        ),
        (
            envelope.company_id.to_string(),
            format!("control_idempotency_key:{}", envelope.idempotency_key),
        ),
        (
            envelope.company_id.to_string(),
            format!("bead_outbox:{}", envelope.idempotency_key),
        ),
    ] {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
            .bind(namespace)
            .bind(identity)
            .execute(&mut **tx)
            .await
            .map_err(internal)?;
    }
    Ok(())
}

fn mint_offer_token() -> String {
    let mut bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "hsmco_{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.trim().as_bytes()))
}

fn bounded(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn request_hash(envelope: &CommandEnvelope) -> Result<String, ApiError> {
    let value = json!({
        "schema":envelope.schema,
        "command_id":envelope.command_id,
        "company_id":envelope.company_id,
        "work_id":envelope.work_id,
        "run_id":envelope.run_id,
        "idempotency_key":envelope.idempotency_key,
        "offer_token_hash":token_hash(&envelope.offer_token),
        "command":envelope.command,
    });
    let bytes = serde_json::to_vec(&value).map_err(internal)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn authority_map() -> Vec<FieldAuthority> {
    vec![
        FieldAuthority {
            field: "objective_and_lifecycle".into(),
            role: FieldAuthorityRole::CompanyLedger,
        },
        FieldAuthority {
            field: "external_transition".into(),
            role: FieldAuthorityRole::ExternalWorkLedger,
        },
        FieldAuthority {
            field: "legal_actions".into(),
            role: FieldAuthorityRole::PolicyAuthority,
        },
        FieldAuthority {
            field: "context_manifest".into(),
            role: FieldAuthorityRole::ContextStore,
        },
    ]
}

fn context_manifest(
    work_id: Uuid,
    work: &LockedWork,
    observed_at: chrono::DateTime<Utc>,
) -> ContextSummary {
    ContextSummary {
        id: format!("work:{work_id}:manifest"),
        kind: "work_manifest".into(),
        l0: bounded(&work.title, MAX_L0_CHARS),
        l1: work
            .specification
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(|value| bounded(value, MAX_L1_CHARS)),
        provenance: ContextProvenance {
            source: ProvenanceSource::CompanyLedger,
            source_ref: format!("task:{work_id}"),
            observed_at,
            trust: ContentTrust::ServerAttested,
            instruction_authority: InstructionAuthority::None,
        },
        expansions: Vec::new(),
    }
}

async fn issue_claim_offer_tx(
    tx: &mut Transaction<'_, Postgres>,
    envelope: &QueryEnvelope,
    work: &LockedWork,
    projection: &Projection,
    principal: &AuthenticatedCompanyAgent,
    bead_id: &str,
) -> Result<ActionOffer, ApiError> {
    let offer_token = mint_offer_token();
    let expires_at = Utc::now() + Duration::seconds(OFFER_TTL_SECONDS);
    let binding = OfferBinding {
        company_id: envelope.company_id,
        work_id: match envelope.query {
            ControlQuery::GetOperatingContext { work_id } => work_id,
            _ => unreachable!("claim offers are issued only for operating context"),
        },
        run_id: projection.run_id,
        operation_id: None,
        operation: ControlOperation::ClaimWork,
    };
    let input = ActionInputContract::NoInput;
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,run_id,operation,bead_id,terminal_generation,
               expected_versions,input_contract,issued_at,expires_at
           ) VALUES($1,$2,$3,$4,$5,$6,$7,'claim_work',$8,$9,$10,$11,$12,$13)"#,
    )
    .bind(envelope.company_id)
    .bind(token_hash(&offer_token))
    .bind(principal.principal_token_id)
    .bind(principal.principal_id)
    .bind(&principal.actor)
    .bind(binding.work_id)
    .bind(binding.run_id)
    .bind(bead_id)
    .bind(work.terminal_generation)
    .bind(SqlxJson(
        serde_json::to_value(&projection.versions).map_err(internal)?,
    ))
    .bind(SqlxJson(serde_json::to_value(&input).map_err(internal)?))
    .bind(projection.versions.evaluated_at)
    .bind(expires_at)
    .execute(&mut **tx)
    .await
    .map_err(internal)?;
    Ok(ActionOffer {
        offer_token,
        binding,
        expected: projection.versions.clone(),
        expires_at,
        input,
    })
}

fn eligibility_internal(
    error: ClaimPreparationError,
) -> Result<Option<(OmissionReason, String)>, ApiError> {
    match error {
        ClaimPreparationError::Internal(message) => Err(internal(message)),
        // Forbidden is a genuine authority denial; BadRequest/NotFound/Conflict mean the
        // work simply isn't claimable right now (bad input, missing dependency, state
        // mismatch), which is the same Unavailable reason used just above in this
        // function for "work changed while claim legality was evaluated".
        ClaimPreparationError::Forbidden(message) => {
            Ok(Some((OmissionReason::NotAuthorized, message.into())))
        }
        ClaimPreparationError::BadRequest(message) | ClaimPreparationError::NotFound(message) => {
            Ok(Some((OmissionReason::Unavailable, message.into())))
        }
        ClaimPreparationError::Conflict { message, reason } => Ok(Some((
            OmissionReason::Unavailable,
            reason.unwrap_or_else(|| message.into()),
        ))),
    }
}

async fn post_query(
    State(state): State<ConsoleState>,
    headers: HeaderMap,
    Json(envelope): Json<QueryEnvelope>,
) -> Result<Json<QueryResultEnvelope>, ApiError> {
    envelope.validate().map_err(|error| {
        api_error(
            StatusCode::BAD_REQUEST,
            format!("invalid control query: {error:?}"),
        )
    })?;
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = begin_control_tx(pool, envelope.company_id).await?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        envelope.company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if let ControlQuery::GetOperationStatus { operation_id } = &envelope.query {
        let result =
            post_operation_status_query(&mut tx, &headers, &envelope, *operation_id).await?;
        tx.commit().await.map_err(internal)?;
        return Ok(result);
    }
    let work_id = match envelope.query {
        ControlQuery::GetOperatingContext { work_id } => work_id,
        _ => {
            return Err(api_error(
                StatusCode::NOT_IMPLEMENTED,
                "control query is not live yet",
            ));
        }
    };
    precheck_company_agent_principal_tx(&mut tx, envelope.company_id, &headers).await?;
    let work = lock_work_tx(&mut tx, envelope.company_id, work_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "work not found"))?;
    let principal =
        require_company_agent_principal_tx(&mut tx, envelope.company_id, &headers).await?;
    let evaluated_at = Utc::now();
    let candidate = project_locked_work_tx(
        &mut tx,
        envelope.company_id,
        work_id,
        &work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        evaluated_at,
    )
    .await
    .map_err(internal)?;

    let candidate_bead = (candidate.linked_beads.len() == 1
        && candidate.lifecycle == company_os_api::control_plane::WorkLifecycleState::Available
        && candidate.external_transition
            == company_os_api::control_plane::ExternalTransitionState::LinkedAvailable)
        .then(|| candidate.linked_beads[0].clone());
    let eligibility = if let Some(bead_id) = candidate_bead.as_deref() {
        Some(
            evaluate_claim_eligibility_tx(
                &mut tx,
                ClaimEligibilityRequest {
                    company_id: envelope.company_id,
                    task_id: work_id,
                    bead_id,
                    actor: &principal.actor,
                    principal_token_id: principal.principal_token_id,
                    principal_id: principal.principal_id,
                    selection_decision_id: None,
                },
            )
            .await,
        )
    } else {
        None
    };
    // Eligibility acquires the canonical task/dependency/policy/evidence
    // locks. Project once more under those locks so the returned version is
    // the exact snapshot that authorized the offer.
    let projection = project_locked_work_tx(
        &mut tx,
        envelope.company_id,
        work_id,
        &work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        evaluated_at,
    )
    .await
    .map_err(internal)?;

    let mut omissions = Vec::new();
    let mut offers = Vec::new();
    if let (Some(bead_id), Some(eligibility)) = (candidate_bead.as_deref(), eligibility) {
        match eligibility {
            Ok(())
                if projection.linked_beads.as_slice() == [bead_id]
                    && projection.lifecycle
                        == company_os_api::control_plane::WorkLifecycleState::Available
                    && projection.external_transition
                        == company_os_api::control_plane::ExternalTransitionState::LinkedAvailable =>
            {
                offers.push(
                    issue_claim_offer_tx(
                        &mut tx,
                        &envelope,
                        &work,
                        &projection,
                        &principal,
                        bead_id,
                    )
                    .await?,
                );
            }
            Ok(()) => omissions.push(ResultOmission {
                section: "allowed_action_offers.claim_work".into(),
                reason: OmissionReason::Unavailable,
                detail: Some("work changed while claim legality was evaluated".into()),
            }),
            Err(error) => {
                if let Some((reason, detail)) = eligibility_internal(error)? {
                    omissions.push(ResultOmission {
                        section: "allowed_action_offers.claim_work".into(),
                        reason,
                        detail: Some(detail),
                    });
                }
            }
        }
    } else {
        omissions.push(ResultOmission {
            section: "allowed_action_offers.claim_work".into(),
            reason: OmissionReason::Unavailable,
            detail: Some(if projection.linked_beads.is_empty() {
                "work has no linked external Bead".into()
            } else if projection.linked_beads.len() > 1 {
                "claim offer requires exactly one linked external Bead".into()
            } else {
                "work is not currently in a claimable lifecycle state".into()
            }),
        });
    }
    if projection.lifecycle == company_os_api::control_plane::WorkLifecycleState::ClosePending
        && projection.external_transition
            == company_os_api::control_plane::ExternalTransitionState::ClosePending
    {
        if let ([bead_id], Some(run_id)) = (projection.linked_beads.as_slice(), projection.run_id) {
            if settlement::exact_complete_is_ready_tx(
                &mut tx,
                envelope.company_id,
                work_id,
                bead_id,
                run_id,
            )
            .await?
            {
                offers.push(
                    settlement_offers::issue_complete_tx(
                        &mut tx,
                        &envelope,
                        &work,
                        &projection,
                        &principal,
                        bead_id,
                        run_id,
                    )
                    .await?,
                );
            } else {
                omissions.push(ResultOmission {
                    section: "allowed_action_offers.settle_work".into(),
                    reason: OmissionReason::Unavailable,
                    detail: Some("the exact successful run receipt is not close-ready".into()),
                });
            }
        }
    }

    let result = QueryResultEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: envelope.request_id,
        company_id: envelope.company_id,
        versions: projection.versions.clone(),
        freshness: projection.freshness.clone(),
        omissions,
        window: None,
        allowed_action_offers: offers,
        result: ControlQueryResult::OperatingContext(OperatingContext {
            work_id,
            run_id: projection.run_id,
            objective: bounded(&work.title, MAX_L1_CHARS),
            lifecycle: projection.lifecycle,
            external_transition: projection.external_transition,
            authority_map: authority_map(),
            context: vec![context_manifest(work_id, &work, evaluated_at)],
        }),
    };
    result.validate().map_err(|error| {
        internal(format!(
            "server produced invalid control query result: {error:?}"
        ))
    })?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(result))
}

fn denial(
    envelope: &CommandEnvelope,
    projection: &Projection,
    code: &str,
    class: DenialReasonClass,
    message: impl Into<String>,
) -> CommandResult {
    CommandResult {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: envelope.command_id,
        company_id: envelope.company_id,
        work_id: envelope.work_id,
        run_id: envelope.run_id,
        status: CommandStatus::Denied,
        effect: EffectState::NoEffect,
        lifecycle: projection.lifecycle,
        external_transition: projection.external_transition,
        receipt_id: None,
        operation_id: None,
        versions: projection.versions.clone(),
        allowed_next_actions: Vec::new(),
        reason: Some(OutcomeReason::Denial {
            code: code.into(),
            class,
            message: message.into(),
            retry: RetryGuidance {
                retryable: matches!(
                    class,
                    DenialReasonClass::Conflict
                        | DenialReasonClass::StaleVersion
                        | DenialReasonClass::ExpiredOffer
                        | DenialReasonClass::RateLimited
                ),
                retry_after_seconds: None,
            },
        }),
    }
}

fn command_http_status(result: &CommandResult) -> StatusCode {
    match result.status {
        CommandStatus::Pending => StatusCode::ACCEPTED,
        CommandStatus::Denied => match result.reason.as_ref() {
            Some(OutcomeReason::Denial {
                class: DenialReasonClass::ExpiredOffer,
                ..
            }) => StatusCode::GONE,
            _ => StatusCode::CONFLICT,
        },
        CommandStatus::Failed => StatusCode::INTERNAL_SERVER_ERROR,
        CommandStatus::Applied | CommandStatus::ReconciliationRequired => StatusCode::OK,
    }
}

fn refused_operation_reason() -> OutcomeReason {
    OutcomeReason::Denial {
        code: "external_operation_refused".into(),
        class: DenialReasonClass::AdmissionPolicy,
        message: "the exact external operation was definitively refused".into(),
        retry: RetryGuidance {
            retryable: false,
            retry_after_seconds: None,
        },
    }
}

fn preparation_denial(
    envelope: &CommandEnvelope,
    projection: &Projection,
    error: ClaimPreparationError,
) -> Result<CommandResult, ApiError> {
    let (code, class, message): (String, DenialReasonClass, String) = match error {
        ClaimPreparationError::BadRequest(message) => (
            "invalid_claim".into(),
            DenialReasonClass::InvalidInput,
            message.into(),
        ),
        ClaimPreparationError::NotFound(message) => (
            "claim_target_not_found".into(),
            DenialReasonClass::NotFound,
            message.into(),
        ),
        ClaimPreparationError::Forbidden(message) => (
            "claim_not_authorized".into(),
            DenialReasonClass::NotAuthorized,
            message.into(),
        ),
        ClaimPreparationError::Conflict { message, reason } => {
            let detail = reason.unwrap_or_else(|| message.into());
            let class = if detail == "claim_offer_expired" {
                DenialReasonClass::ExpiredOffer
            } else {
                DenialReasonClass::AdmissionPolicy
            };
            (detail.clone(), class, detail)
        }
        ClaimPreparationError::Internal(message) => return Err(internal(message)),
    };
    Ok(denial(envelope, projection, &code, class, message))
}

fn claim_result(
    envelope: &CommandEnvelope,
    projection: &Projection,
    outcome: &ClaimPreparationOutcome,
) -> Result<CommandResult, ApiError> {
    let (status, effect, reason) = match outcome.operation.status.as_str() {
        "applied" => (CommandStatus::Applied, EffectState::Applied, None),
        "reconciliation_required" => (
            CommandStatus::ReconciliationRequired,
            EffectState::ReconciliationRequired,
            None,
        ),
        "prepared" | "executing" => (CommandStatus::Pending, EffectState::Pending, None),
        "refused" => (
            CommandStatus::Denied,
            EffectState::NoEffect,
            Some(OutcomeReason::Denial {
                code: "external_claim_refused".into(),
                class: DenialReasonClass::AdmissionPolicy,
                message: "the exact external claim was definitively refused".into(),
                retry: RetryGuidance {
                    retryable: false,
                    retry_after_seconds: None,
                },
            }),
        ),
        other => {
            return Err(internal(format!(
                "unsupported claim outbox status in control projection: {other}"
            )));
        }
    };
    Ok(CommandResult {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: envelope.command_id,
        company_id: envelope.company_id,
        work_id: envelope.work_id,
        run_id: envelope.run_id,
        status,
        effect,
        lifecycle: projection.lifecycle,
        external_transition: projection.external_transition,
        receipt_id: Some(outcome.operation.receipt_id),
        operation_id: Some(outcome.operation.id),
        versions: projection.versions.clone(),
        allowed_next_actions: Vec::new(),
        reason,
    })
}

async fn post_command(
    State(state): State<ConsoleState>,
    headers: HeaderMap,
    Json(envelope): Json<CommandEnvelope>,
) -> Result<(StatusCode, Json<CommandResult>), ApiError> {
    envelope.validate().map_err(|error| {
        api_error(
            StatusCode::BAD_REQUEST,
            format!("invalid control command: {error:?}"),
        )
    })?;
    if !matches!(
        &envelope.command,
        ControlCommand::ClaimWork { .. }
            | ControlCommand::RecoverOrReconcile { .. }
            | ControlCommand::SettleWork {
                requested: SettlementRequest::Complete,
                ..
            }
    ) {
        return Err(api_error(
            StatusCode::NOT_IMPLEMENTED,
            "control command is not live yet",
        ));
    }
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = begin_control_tx(pool, envelope.company_id).await?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        envelope.company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    precheck_company_agent_principal_tx(&mut tx, envelope.company_id, &headers).await?;
    let work = lock_work_tx(&mut tx, envelope.company_id, envelope.work_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "work not found"))?;
    lock_command_identity_tx(&mut tx, &envelope).await?;
    let principal =
        require_company_agent_principal_tx(&mut tx, envelope.company_id, &headers).await?;
    let request_hash = request_hash(&envelope)?;
    if let Some(result) = replay_tx(&mut tx, &envelope, &principal, &request_hash).await? {
        let status = command_http_status(&result);
        tx.commit().await.map_err(internal)?;
        return Ok((status, Json(result)));
    }

    let offer = load_offer_tx(&mut tx, &envelope).await?;
    let (expected_operation, expected_operation_id, selection_decision_id) = match &envelope.command
    {
        ControlCommand::ClaimWork {
            selection_decision_id,
        } => ("claim_work", None, *selection_decision_id),
        ControlCommand::RecoverOrReconcile { operation_id } => {
            ("recover_or_reconcile", Some(*operation_id), None)
        }
        ControlCommand::SettleWork {
            requested: SettlementRequest::Complete,
            ..
        } => ("settle_work", None, None),
        _ => unreachable!("unsupported commands returned above"),
    };
    if offer.company_id != envelope.company_id
        || offer.work_id != envelope.work_id
        || offer.run_id != envelope.run_id
        || offer.operation != expected_operation
        || offer.operation_id != expected_operation_id
        || offer.token_hash != token_hash(&envelope.offer_token)
        || offer.principal_token_id != principal.principal_token_id
        || offer.principal_id != principal.principal_id
    {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "action offer scope mismatch",
        ));
    }
    let consumed: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_control_commands WHERE offer_id=$1)",
    )
    .bind(offer.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    if consumed {
        return Err(api_error(
            StatusCode::CONFLICT,
            "action offer was already consumed by another command",
        ));
    }
    if let ControlCommand::RecoverOrReconcile { operation_id } = &envelope.command {
        let result = reconcile::request_reconciliation_tx(
            &mut tx,
            &envelope,
            &offer,
            &work,
            &principal,
            *operation_id,
        )
        .await?;
        let result = store_command_tx(&mut tx, &envelope, &offer, &request_hash, &result).await?;
        let status = command_http_status(&result);
        tx.commit().await.map_err(internal)?;
        return Ok((status, Json(result)));
    }
    let bead_id = offer
        .bead_id
        .as_deref()
        .ok_or_else(|| internal("control offer is missing its sealed Bead"))?;
    if matches!(&envelope.command, ControlCommand::ClaimWork { .. }) {
        let result = evaluate_claim_eligibility_tx(
            &mut tx,
            ClaimEligibilityRequest {
                company_id: envelope.company_id,
                task_id: envelope.work_id,
                bead_id,
                actor: &principal.actor,
                principal_token_id: principal.principal_token_id,
                principal_id: principal.principal_id,
                selection_decision_id,
            },
        )
        .await;
        if let Err(ClaimPreparationError::Internal(message)) = &result {
            return Err(internal(message));
        }
    }
    // Claim eligibility retains the policy/principal/evidence locks; close
    // settlement already holds the canonical task lock and rechecks exact
    // completion evidence inside prepare_close_tx. Project only after those
    // authority rows are stable.
    let current = project_locked_work_tx(
        &mut tx,
        envelope.company_id,
        envelope.work_id,
        &work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        offer.expected_versions.0.evaluated_at,
    )
    .await
    .map_err(internal)?;
    if Utc::now() >= offer.expires_at {
        let result = denial(
            &envelope,
            &current,
            "offer_expired",
            DenialReasonClass::ExpiredOffer,
            "action offer expired; query for a fresh legal action",
        );
        result.validate().map_err(|error| {
            internal(format!("server produced invalid expiry denial: {error:?}"))
        })?;
        let result = store_command_tx(&mut tx, &envelope, &offer, &request_hash, &result).await?;
        tx.commit().await.map_err(internal)?;
        return Ok((command_http_status(&result), Json(result)));
    }
    if offer.terminal_generation != work.terminal_generation
        || !version_roles_equal(&offer.expected_versions.0, &current.versions)
    {
        let result = denial(
            &envelope,
            &current,
            "stale_authority_version",
            DenialReasonClass::StaleVersion,
            "authority changed after this action was offered",
        );
        let result = store_command_tx(&mut tx, &envelope, &offer, &request_hash, &result).await?;
        tx.commit().await.map_err(internal)?;
        return Ok((command_http_status(&result), Json(result)));
    }

    if matches!(
        &envelope.command,
        ControlCommand::SettleWork {
            requested: SettlementRequest::Complete,
            ..
        }
    ) {
        let prepared =
            settlement::prepare_complete_tx(&mut tx, &envelope, &offer, &principal, &current)
                .await?;
        let result = store_command_tx(&mut tx, &envelope, &offer, &request_hash, &prepared).await?;
        let status = command_http_status(&result);
        tx.commit().await.map_err(internal)?;
        return Ok((status, Json(result)));
    }

    let prepared = super::claim_preparation::prepare_claim_tx(
        &mut tx,
        ClaimPreparationRequest {
            company_id: envelope.company_id,
            task_id: envelope.work_id,
            bead_id,
            idempotency_key: &envelope.idempotency_key,
            actor: &principal.actor,
            principal_token_id: principal.principal_token_id,
            principal_id: principal.principal_id,
            principal_token: Some(&principal.principal_token),
            selection_decision_id,
            not_after: Some(offer.expires_at),
        },
    )
    .await;
    let post_projection = project_locked_work_tx(
        &mut tx,
        envelope.company_id,
        envelope.work_id,
        &work,
        principal.principal_token_id,
        principal.principal_id,
        &principal.actor,
        Utc::now(),
    )
    .await
    .map_err(internal)?;
    let result = match prepared {
        Ok(outcome) => claim_result(&envelope, &post_projection, &outcome)?,
        Err(error) => preparation_denial(&envelope, &post_projection, error)?,
    };
    let result = store_command_tx(&mut tx, &envelope, &offer, &request_hash, &result).await?;
    let status = command_http_status(&result);
    tx.commit().await.map_err(internal)?;
    Ok((status, Json(result)))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(COMPANY_CONTROL_V2_QUERY_PATH, post(post_query))
        .route(COMPANY_CONTROL_V2_COMMAND_PATH, post(post_command))
}

#[cfg(test)]
#[path = "control_plane/tests.rs"]
mod tests;

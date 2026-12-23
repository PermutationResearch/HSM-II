//! Provider chat transcripts recorded in Company OS.
//!
//! The desktop runs Claude Code, Codex, OMP, and PI chats through the provider
//! broker over ACP. The broker's recorder (`scripts/company-os-acp-recorder.py`)
//! posts each user prompt and final reply here, keyed by the session id the
//! desktop sees, so the conversation lives in Company OS rather than only in
//! the provider's own transcript, and a new provider session can be rebuilt
//! from it when that transcript is gone.
//!
//! Authority is the run capability grant: the transport layer accepts it for
//! this exact route (`run_capability_actions::capability_path_identity`) and
//! the handler revalidates it as live for this company and run. Threads belong
//! to the grant's principal, so one user's grant never reads another's chat.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use super::chat_history::{self, ChatHistoryError, ThreadCompanion};
use super::run_capability_actions::{RUN_CAPABILITY_GRANT_HEADER, RUN_CAPABILITY_SIGNATURE_HEADER};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);
pub(crate) const CONVERSATION_SCHEMA: &str = "hsm.company_os.provider_conversation.v1";
const MAX_SESSION_ID_BYTES: usize = 200;

#[derive(Deserialize)]
pub(crate) struct ConversationBody {
    schema: String,
    operation: String,
    session_id: String,
    #[serde(default)]
    turn_id: Option<Uuid>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    idempotency_key: Option<String>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/capability-actions/conversation",
        post(post_conversation),
    )
}

fn refusal(status: StatusCode, code: &str) -> ApiError {
    (status, Json(json!({ "error": code })))
}

fn internal(error: impl std::fmt::Display) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "provider_conversation_failed", "detail": error.to_string() })),
    )
}

fn history_error(error: ChatHistoryError) -> ApiError {
    match error {
        ChatHistoryError::NotFound => refusal(StatusCode::NOT_FOUND, "conversation_not_found"),
        ChatHistoryError::Invalid(message) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "conversation_invalid", "detail": message })),
        ),
        ChatHistoryError::Conflict(message) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "conversation_conflict", "detail": message })),
        ),
        ChatHistoryError::Database(error) => internal(error),
    }
}

fn valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= MAX_SESSION_ID_BYTES
        && !session_id.chars().any(char::is_control)
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Result<&'a str, ApiError> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| refusal(StatusCode::UNAUTHORIZED, "run_grant_required"))
}

pub(crate) async fn post_conversation(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ConversationBody>,
) -> Result<Json<Value>, ApiError> {
    if body.schema != CONVERSATION_SCHEMA {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "conversation_schema_invalid",
        ));
    }
    let session_id = body.session_id.trim();
    if !valid_session_id(session_id) {
        return Err(refusal(StatusCode::BAD_REQUEST, "session_id_invalid"));
    }
    let grant_payload = header(&headers, RUN_CAPABILITY_GRANT_HEADER)?;
    let grant_signature = header(&headers, RUN_CAPABILITY_SIGNATURE_HEADER)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        grant_payload,
        grant_signature,
        true,
    )
    .await?;

    // The same identity resolution the companion-history route uses: the
    // thread owner is the grant's principal, never a caller-chosen user.
    let (identity_provider, provider_user_id) = super::identity::parse_actor(&claims.principal);
    let (canonical_identity_id, companion_user_id): (Uuid, Uuid) = sqlx::query_as(
        r#"INSERT INTO user_identities (company_id, provider, provider_user_id)
           VALUES ($1,$2,$3)
           ON CONFLICT (company_id, provider, provider_user_id) DO UPDATE
             SET updated_at=now()
           RETURNING id, internal_user_id"#,
    )
    .bind(company_id)
    .bind(identity_provider)
    .bind(provider_user_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let companion = ThreadCompanion::ProviderSession {
        session_id,
        label: &claims.provider,
    };

    let response = match body.operation.as_str() {
        "append" => {
            let (Some(turn_id), Some(role), Some(text), Some(idempotency_key)) = (
                body.turn_id,
                body.role.as_deref(),
                body.text.as_deref(),
                body.idempotency_key.as_deref(),
            ) else {
                return Err(refusal(
                    StatusCode::BAD_REQUEST,
                    "append_requires_turn_id_role_text_and_idempotency_key",
                ));
            };
            let thread_id = chat_history::open_provider_session_thread_tx(
                &mut tx,
                company_id,
                canonical_identity_id,
                companion_user_id,
                &claims.principal,
                session_id,
            )
            .await
            .map_err(history_error)?;
            let appended = chat_history::append_companion_message_tx(
                &mut tx,
                company_id,
                companion_user_id,
                companion,
                thread_id,
                turn_id,
                role,
                text,
                idempotency_key,
            )
            .await
            .map_err(history_error)?;
            if !appended.duplicate {
                sqlx::query(
                    r#"INSERT INTO governance_events
                         (company_id, actor, action, subject_type, subject_id, payload, severity)
                       VALUES ($1, $2, 'provider_conversation_message', 'chat_thread', $3, $4, 'info')"#,
                )
                .bind(company_id)
                .bind(&claims.principal)
                .bind(thread_id.to_string())
                .bind(SqlxJson(json!({
                    "run_id": run_id,
                    "grant_id": claims.grant_id,
                    "provider": claims.provider,
                    "message_id": appended.message_id,
                    "turn_seq": appended.turn_seq,
                    "role": appended.role,
                })))
                .execute(&mut *tx)
                .await
                .map_err(internal)?;
            }
            json!({
                "ok": true,
                "thread_id": thread_id,
                "turn_seq": appended.turn_seq,
                "duplicate": appended.duplicate,
            })
        }
        "load" => {
            match chat_history::find_provider_session_thread_tx(
                &mut tx,
                company_id,
                companion_user_id,
                session_id,
            )
            .await
            .map_err(history_error)?
            {
                None => json!({ "ok": true, "found": false }),
                Some(thread_id) => {
                    let context = chat_history::load_companion_context_tx(
                        &mut tx,
                        company_id,
                        companion_user_id,
                        companion,
                        thread_id,
                        "",
                        0,
                    )
                    .await
                    .map_err(history_error)?;
                    let messages = context
                        .messages
                        .iter()
                        .map(|message| {
                            json!({
                                "role": message.role,
                                "text": message.text,
                                "turn_seq": message.turn_seq,
                            })
                        })
                        .collect::<Vec<_>>();
                    json!({
                        "ok": true,
                        "found": true,
                        "thread_id": thread_id,
                        "summary_context": context.summary_context,
                        "messages": messages,
                    })
                }
            }
        }
        _ => {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "conversation_operation_invalid",
            ))
        }
    };
    tx.commit().await.map_err(internal)?;
    Ok(Json(response))
}

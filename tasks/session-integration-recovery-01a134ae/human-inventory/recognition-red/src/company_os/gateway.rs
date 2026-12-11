//! Company OS-governed presence gateway.
//!
//! Platform SDKs transport messages. This module owns durable thread/task
//! identity, policy admission, idempotency, outbox state, and receipts.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::VerifiedMutationAdmission;
use super::work_package_governance::{redact_secret_text, redact_value, with_governance};

pub const GATEWAY_CONTRACT_VERSION: &str = "hsm.company_os.gateway.v1";
const MAX_GATEWAY_TEXT_BYTES: usize = 64 * 1024;
const OUTBOUND_APPROVAL_SCHEMA: &str = "hsm.company_os.gateway_outbound_approval.v1";
/// Tool name recorded on outbound-send approvals in `company_approval_requests`.
const OUTBOUND_APPROVAL_TOOL: &str = "gateway_outbound_send";

/// Whether queuing an outbound message needs a consumed human approval. Email
/// always does: the email control plane declares `send_requires_approval` and a
/// sent email cannot be recalled. Other platforms follow their connector policy.
fn outbound_requires_approval(platform: GatewayPlatform, policy: &Value) -> bool {
    matches!(
        platform,
        GatewayPlatform::Email
            | GatewayPlatform::Sms
            | GatewayPlatform::Phone
            | GatewayPlatform::Crm
    ) || policy
        .get("send_requires_approval")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Approval identity for one exact outbound message. It binds the destination,
/// the connector, and the content, not the caller's idempotency key, so a grant
/// authorizes exactly this message to exactly this thread, once.
#[allow(clippy::too_many_arguments)]
fn outbound_approval_key(
    company_id: Uuid,
    platform: GatewayPlatform,
    connector_id: Uuid,
    external_workspace_id: &str,
    external_thread_id: &str,
    task_id: Uuid,
    text: &str,
    artifact_refs: &[String],
) -> String {
    let identity = json!({
        "schema": OUTBOUND_APPROVAL_SCHEMA,
        "company_id": company_id,
        "platform": platform.as_str(),
        "connector_id": connector_id,
        "external_workspace_id": external_workspace_id.trim(),
        "external_thread_id": external_thread_id.trim(),
        "task_id": task_id,
        "text": text,
        "artifact_refs": artifact_refs,
    });
    format!(
        "approval:v1:{:x}",
        Sha256::digest(identity.to_string().as_bytes())
    )
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayPlatform {
    Telegram,
    Discord,
    Slack,
    Email,
    Sms,
    Phone,
    Crm,
    Browser,
    Web,
}

impl GatewayPlatform {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "telegram" => Ok(Self::Telegram),
            "discord" => Ok(Self::Discord),
            "slack" => Ok(Self::Slack),
            "email" | "mail" => Ok(Self::Email),
            "sms" => Ok(Self::Sms),
            "phone" | "call" => Ok(Self::Phone),
            "crm" | "pipedrive" | "salesforce" => Ok(Self::Crm),
            "browser" => Ok(Self::Browser),
            "web" | "web_chat" => Ok(Self::Web),
            other => Err(format!("unsupported gateway platform {other:?}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Slack => "slack",
            Self::Email => "email",
            Self::Sms => "sms",
            Self::Phone => "phone",
            Self::Crm => "crm",
            Self::Browser => "browser",
            Self::Web => "web",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Discord => "Discord",
            Self::Slack => "Slack",
            Self::Email => "Email",
            Self::Sms => "SMS",
            Self::Phone => "Phone",
            Self::Crm => "CRM",
            Self::Browser => "Browser",
            Self::Web => "Web",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayOutboundStatus {
    Queued,
    Claimed,
    Delivered,
    Failed,
}

impl GatewayOutboundStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Claimed => "claimed",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
        }
    }

    pub fn transition(self, action: GatewayOutboundAction) -> Result<Self, String> {
        match (self, action) {
            (Self::Queued, GatewayOutboundAction::Claim) => Ok(Self::Claimed),
            (Self::Claimed, GatewayOutboundAction::Deliver) => Ok(Self::Delivered),
            (Self::Claimed, GatewayOutboundAction::Fail) => Ok(Self::Failed),
            (Self::Claimed, GatewayOutboundAction::Retry) => Ok(Self::Queued),
            _ => Err(format!(
                "invalid gateway outbox transition: {self:?} + {action:?}"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayOutboundAction {
    Claim,
    Deliver,
    Fail,
    Retry,
}

pub fn inbound_idempotency_key(
    platform: GatewayPlatform,
    external_workspace_id: &str,
    external_message_id: &str,
) -> Result<String, String> {
    let workspace = external_workspace_id.trim();
    let message = external_message_id.trim();
    if workspace.is_empty() || message.is_empty() {
        return Err("external_workspace_id and external_message_id are required".to_string());
    }
    if workspace.len() > 512 || message.len() > 512 {
        return Err("gateway external identifiers must be at most 512 bytes".to_string());
    }
    let canonical = format!("{}\0{}\0{}", platform.as_str(), workspace, message);
    Ok(format!("sha256:{:x}", Sha256::digest(canonical.as_bytes())))
}

pub fn outbound_idempotency_key(
    platform: GatewayPlatform,
    external_workspace_id: &str,
    external_thread_id: &str,
    request_key: &str,
) -> Result<String, String> {
    let workspace = external_workspace_id.trim();
    let thread = external_thread_id.trim();
    let request = request_key.trim();
    if workspace.is_empty() || thread.is_empty() || request.is_empty() {
        return Err(
            "external_workspace_id, external_thread_id, and idempotency_key are required"
                .to_string(),
        );
    }
    if workspace.len() > 512 || thread.len() > 512 || request.len() > 512 {
        return Err("gateway idempotency inputs must be at most 512 bytes".to_string());
    }
    let canonical = format!(
        "{}\0{}\0{}\0{}",
        platform.as_str(),
        workspace,
        thread,
        request
    );
    Ok(format!("sha256:{:x}", Sha256::digest(canonical.as_bytes())))
}

fn gateway_db_error(error: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": error.to_string() })),
    )
}

pub(crate) fn bounded_gateway_text(value: &str) -> Result<String, (StatusCode, Json<Value>)> {
    if value.len() > MAX_GATEWAY_TEXT_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "gateway text exceeds 64 KiB" })),
        ));
    }
    let redacted = redact_secret_text(value).trim().to_string();
    if redacted.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "text is required" })),
        ));
    }
    Ok(redacted)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GatewayInboundBody {
    platform: String,
    external_workspace_id: String,
    external_thread_id: String,
    external_message_id: String,
    sender_ref: String,
    text: String,
    /// Connected email connector selected by the provider/plugin. Company OS
    /// uses it to resolve the managed worker and never accepts provider
    /// credentials in this envelope.
    #[serde(default)]
    connector_key: Option<String>,
    /// Optional routing hint for a registered Company OS worker. It is only
    /// applied when creating a new gateway task; task-scope admission remains
    /// authoritative.
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    metadata: Value,
    #[serde(default)]
    artifact_refs: Vec<String>,
}

#[derive(sqlx::FromRow)]
struct ExistingInboundRow {
    event_id: Uuid,
    thread_id: Uuid,
    task_id: Uuid,
    receipt_id: Option<Uuid>,
}

async fn post_inbound(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<GatewayInboundBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let platform = GatewayPlatform::parse(&body.platform)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let text = bounded_gateway_text(&body.text)?;
    let workspace_id = redact_secret_text(&body.external_workspace_id)
        .trim()
        .to_string();
    let thread_external_id = redact_secret_text(&body.external_thread_id)
        .trim()
        .to_string();
    let message_external_id = redact_secret_text(&body.external_message_id)
        .trim()
        .to_string();
    let mut owner_persona = body
        .owner_persona
        .as_deref()
        .map(redact_secret_text)
        .map(|value| value.trim().chars().take(256).collect::<String>())
        .filter(|value| !value.is_empty());
    if thread_external_id.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "external_thread_id is required" })),
        ));
    }
    let idempotency_key = inbound_idempotency_key(platform, &workspace_id, &message_external_id)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(gateway_db_error)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let envelope = super::http_ops::revalidate_mutation_admission_envelope_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    // The gateway is an entry point like the console: its inbound message
    // becomes a server-attested execution intent (origin = this connector,
    // acting under the authenticated connector principal), keyed by the same
    // dedup key the gateway already uses, with the identity admission
    // installed. The receipt projection lands on the governance event so the
    // task this message creates is attributable end to end.
    let execution_intent = {
        use super::execution_intent::{
            BudgetRequest, EntryOrigin, ExecutionIntents, IntentProposal, IntentTarget,
            GATEWAY_INBOUND_OPERATION,
        };
        let intent_payload = json!({
            "platform": platform.as_str(),
            "external_workspace_id": workspace_id,
            "external_thread_id": thread_external_id,
            "external_message_id": message_external_id,
            "text_sha256": format!("{:x}", sha2::Sha256::digest(text.as_bytes())),
        });
        ExecutionIntents
            .normalize(
                envelope.attested_entry(EntryOrigin::Gateway {
                    connector_ref: format!("{}:{workspace_id}", platform.as_str()),
                }),
                IntentProposal {
                    operation: &GATEWAY_INBOUND_OPERATION,
                    target: IntentTarget::External {
                        namespace: platform.as_str().to_owned(),
                        stable_id: format!("{workspace_id}:{message_external_id}"),
                    },
                    idempotency_key: Some(&idempotency_key),
                    correlation: envelope.correlation_hints(),
                    actor_claim: None,
                    budget: BudgetRequest::NoSpend,
                    payload: &intent_payload,
                },
            )
            .map_err(|error| {
                let code = error.code();
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": code,
                        "code": code,
                        "message": "the inbound gateway message could not be normalized into a canonical execution intent",
                    })),
                )
            })?
    };
    let (actor, governance) = envelope.into_actor_and_governance();

    let email_management = if platform == GatewayPlatform::Email {
        let management = super::email_control_plane::resolve_for_gateway(
            &mut tx,
            company_id,
            body.connector_key.as_deref(),
        )
        .await
        .map_err(gateway_db_error)?;
        if let Some(ref management) = management {
            if !management.inbound_enabled {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": "Company OS email inbound management is disabled for this connector",
                        "connector_key": management.connector_key,
                    })),
                ));
            }
            if owner_persona.is_none() {
                owner_persona = management.worker_persona.clone();
            }
        } else if body.connector_key.is_some() {
            return Err((
                StatusCode::FAILED_DEPENDENCY,
                Json(json!({
                    "error": "email connector is not connected in Company OS",
                    "connector_key": body.connector_key,
                })),
            ));
        }
        management
    } else {
        None
    };

    // Serialize both duplicate deliveries and first messages racing to create
    // the same external thread before consulting either unique key.
    for lock_key in [
        format!("gateway:inbound:{company_id}:{idempotency_key}"),
        format!(
            "gateway:thread:{company_id}:{}:{workspace_id}:{thread_external_id}",
            platform.as_str()
        ),
    ] {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(lock_key)
            .execute(&mut *tx)
            .await
            .map_err(gateway_db_error)?;
    }

    if let Some(existing) = sqlx::query_as::<_, ExistingInboundRow>(
        r#"SELECT id AS event_id, thread_id, task_id, receipt_id
           FROM company_gateway_events
           WHERE company_id=$1 AND idempotency_key=$2"#,
    )
    .bind(company_id)
    .bind(&idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(gateway_db_error)?
    {
        tx.commit().await.map_err(gateway_db_error)?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "reused": true,
                "event_id": existing.event_id,
                "thread_id": existing.thread_id,
                "task_id": existing.task_id,
                "receipt_id": existing.receipt_id,
                "idempotency_key": idempotency_key,
            })),
        ));
    }

    let existing_thread: Option<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT id, task_id FROM company_gateway_threads
           WHERE company_id=$1 AND platform=$2
             AND external_workspace_id=$3 AND external_thread_id=$4"#,
    )
    .bind(company_id)
    .bind(platform.as_str())
    .bind(&workspace_id)
    .bind(&thread_external_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(gateway_db_error)?;

    let (thread_id, task_id) = if let Some(existing) = existing_thread {
        existing
    } else {
        let display_number = super::next_task_display_number_tx(&mut tx, company_id)
            .await
            .map_err(gateway_db_error)?;
        // The remote subject is correspondent data, so it belongs inside the
        // same untrusted fence as the message, not in the task title that
        // prompts present as authoritative.
        let title = format!("{} conversation", platform.display_name());
        let subject = body.subject.as_deref().map(redact_secret_text);
        let specification = super::task_note_fence::render_untrusted_gateway_message(
            platform.as_str(),
            subject.as_deref(),
            &text,
        );
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks (
                   company_id, primary_goal_id, project_id, goal_ancestry, title,
                   specification, workspace_attachment_paths, capability_refs,
                   owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
                   blocked_by_task_id, due_at, display_number, priority
               ) VALUES (
                   $1,NULL,NULL,'[]'::jsonb,$2,$3,'[]'::jsonb,'[]'::jsonb,
                   $4,NULL,NULL,NULL,NULL,NULL,$5,0
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(&title)
        .bind(specification)
        .bind(&owner_persona)
        .bind(display_number)
        .fetch_one(&mut *tx)
        .await
        .map_err(gateway_db_error)?;
        let thread_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_gateway_threads (
                   company_id, platform, external_workspace_id, external_thread_id, task_id
               ) VALUES ($1,$2,$3,$4,$5) RETURNING id"#,
        )
        .bind(company_id)
        .bind(platform.as_str())
        .bind(&workspace_id)
        .bind(&thread_external_id)
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(gateway_db_error)?;
        (thread_id, task_id)
    };

    let event_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let payload = json!({
        "schema": GATEWAY_CONTRACT_VERSION,
        "execution_intent": execution_intent.receipt_projection(),
        "sender_ref": redact_secret_text(&body.sender_ref),
        "owner_persona": owner_persona,
        "text": text,
        "metadata": redact_value(&body.metadata),
        "artifact_refs": body.artifact_refs,
        "external_workspace_id": workspace_id,
        "external_thread_id": thread_external_id,
        "external_message_id": message_external_id,
        "connector_key": body.connector_key,
        "email_management": email_management.as_ref().map(|management| json!({
            "connector_key": management.connector_key,
            "provider_key": management.provider_key,
            "worker_backend": management.worker_backend,
            "worker_cli": management.worker_cli,
        })),
    });
    sqlx::query(
        r#"INSERT INTO company_gateway_events (
               id, company_id, thread_id, task_id, direction, event_type, platform,
               external_message_id, idempotency_key, actor, payload, policy_decision,
               artifact_refs, receipt_id
           ) VALUES ($1,$2,$3,$4,'inbound','message_received',$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(event_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(platform.as_str())
    .bind(&message_external_id)
    .bind(&idempotency_key)
    .bind(redact_secret_text(&body.sender_ref))
    .bind(SqlxJson(payload.clone()))
    .bind(SqlxJson(
        json!({ "decision": "admitted", "scope": "company_os:tasks" }),
    ))
    .bind(SqlxJson(json!(body.artifact_refs)))
    .bind(receipt_id)
    .execute(&mut *tx)
    .await
    .map_err(gateway_db_error)?;

    // Email ingress is projected into the existing operator queue as well as
    // the canonical gateway/task trail. The metadata link keeps both views
    // correlated without creating a second task ledger.
    if let Some(ref management) = email_management {
        sqlx::query(
            r#"INSERT INTO company_email_operator_queue
                  (company_id, connector_key, mailbox, thread_id, message_id,
                   from_address, subject, body_text, metadata, status)
               VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9::jsonb,'pending_draft')"#,
        )
        .bind(company_id)
        .bind(&management.connector_key)
        .bind(&workspace_id)
        .bind(&thread_external_id)
        .bind(&message_external_id)
        .bind(redact_secret_text(&body.sender_ref))
        .bind(body.subject.as_deref().unwrap_or("Email message"))
        .bind(&text)
        .bind(SqlxJson(json!({
            "gateway_event_id": event_id,
            "gateway_thread_id": thread_id,
            "task_id": task_id,
            "provider_key": management.provider_key,
            "worker_backend": management.worker_backend,
            "worker_cli": management.worker_cli,
            "managed_by": "company_os",
        })))
        .execute(&mut *tx)
        .await
        .map_err(gateway_db_error)?;
    }
    sqlx::query(
        r#"INSERT INTO governance_events
             (id,company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,'gateway_inbound_received','gateway_event',$4,$5,'info','system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(&actor)
    .bind(event_id.to_string())
    .bind(SqlxJson(with_governance(payload, &governance)))
    .execute(&mut *tx)
    .await
    .map_err(gateway_db_error)?;
    tx.commit().await.map_err(gateway_db_error)?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "reused": false,
            "event_id": event_id,
            "thread_id": thread_id,
            "task_id": task_id,
            "receipt_id": receipt_id,
            "idempotency_key": idempotency_key,
            "email_management": email_management.as_ref().map(|management| json!({
                "connector_key": management.connector_key,
                "worker_backend": management.worker_backend,
                "worker_cli": management.worker_cli,
            })),
        })),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueOutboundBody {
    platform: String,
    external_workspace_id: String,
    external_thread_id: String,
    idempotency_key: String,
    task_id: Uuid,
    text: String,
    #[serde(default)]
    connector_key: Option<String>,
    #[serde(default)]
    artifact_refs: Vec<String>,
}

async fn post_outbound(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<QueueOutboundBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let platform = GatewayPlatform::parse(&body.platform)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let text = bounded_gateway_text(&body.text)?;
    let idempotency_key = outbound_idempotency_key(
        platform,
        &body.external_workspace_id,
        &body.external_thread_id,
        &body.idempotency_key,
    )
    .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(gateway_db_error)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let request = OutboundRequest {
        platform,
        connector_key: body.connector_key.as_deref(),
        external_workspace_id: &body.external_workspace_id,
        external_thread_id: &body.external_thread_id,
        task_id: body.task_id,
        text: &text,
        artifact_refs: &body.artifact_refs,
        idempotency_key: &idempotency_key,
    };
    let queued = queue_outbound_tx(&mut tx, company_id, &actor, &governance, &request).await?;
    tx.commit().await.map_err(gateway_db_error)?;
    match queued {
        OutboundQueued::Reused(body) => Ok((StatusCode::OK, Json(body))),
        OutboundQueued::Queued(body) => Ok((StatusCode::ACCEPTED, Json(body))),
        OutboundQueued::ApprovalPending(body) => {
            Err((StatusCode::PRECONDITION_REQUIRED, Json(body)))
        }
        OutboundQueued::ApprovalRejected(body) => Err((StatusCode::FORBIDDEN, Json(body))),
    }
}

/// One outbound message, already validated: `text` bounded by
/// `bounded_gateway_text` and `idempotency_key` derived by
/// `outbound_idempotency_key`.
pub(crate) struct OutboundRequest<'a> {
    pub platform: GatewayPlatform,
    pub connector_key: Option<&'a str>,
    pub external_workspace_id: &'a str,
    pub external_thread_id: &'a str,
    pub task_id: Uuid,
    pub text: &'a str,
    pub artifact_refs: &'a [String],
    pub idempotency_key: &'a str,
}

/// What `queue_outbound_tx` did. Every variant leaves rows the caller must
/// commit: a pending or rejected approval request is evidence too.
pub(crate) enum OutboundQueued {
    Reused(Value),
    Queued(Value),
    ApprovalPending(Value),
    ApprovalRejected(Value),
}

/// Queue one outbound gateway message inside the caller's transaction:
/// connector policy, idempotency, thread binding, approval, outbox row,
/// gateway event and governance receipt. The caller owns admission (an HTTP
/// principal or a system worker identity) and the commit.
pub(crate) async fn queue_outbound_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    request: &OutboundRequest<'_>,
) -> Result<OutboundQueued, (StatusCode, Json<Value>)> {
    let platform = request.platform;
    let text: &str = request.text;
    let idempotency_key: &str = request.idempotency_key;
    let connector: Option<(Uuid, SqlxJson<Value>)> = if platform == GatewayPlatform::Email {
        let management = super::email_control_plane::resolve_for_gateway(
            &mut *tx,
            company_id,
            request.connector_key,
        )
        .await
        .map_err(gateway_db_error)?;
        let Some(management) = management else {
            return Err((
                StatusCode::FAILED_DEPENDENCY,
                Json(json!({
                    "error": "email connector is not connected in Company OS",
                    "connector_key": request.connector_key,
                })),
            ));
        };
        if !management.outbound_enabled {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "Company OS email outbound is disabled by connector policy",
                    "required_policy": {"outbound_enabled": true},
                    "connector_key": management.connector_key,
                })),
            ));
        }
        Some((
            management.connector_id,
            SqlxJson(json!({
                "inbound_enabled": management.inbound_enabled,
                "outbound_enabled": management.outbound_enabled,
                "send_requires_approval": true,
            })),
        ))
    } else {
        sqlx::query_as(
            r#"SELECT id, policy FROM company_connectors
               WHERE company_id=$1 AND provider_key=$2
                 AND status IN ('configured','connected','active')
               ORDER BY updated_at DESC LIMIT 1"#,
        )
        .bind(company_id)
        .bind(platform.as_str())
        .fetch_optional(&mut **tx)
        .await
        .map_err(gateway_db_error)?
    };
    let Some((connector_id, policy)) = connector else {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({ "error": "active gateway connector not found" })),
        ));
    };
    if policy.0.get("outbound_enabled").and_then(Value::as_bool) != Some(true) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "gateway outbound is disabled by connector policy",
                "required_policy": { "outbound_enabled": true }
            })),
        ));
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("gateway:outbound:{company_id}:{idempotency_key}"))
        .execute(&mut **tx)
        .await
        .map_err(gateway_db_error)?;
    let existing: Option<(Uuid, String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT outbox.id,outbox.status,event.id,event.receipt_id
           FROM company_gateway_outbox outbox
           LEFT JOIN company_gateway_events event
             ON event.company_id=outbox.company_id
            AND event.idempotency_key=('outbound:' || outbox.idempotency_key || ':queued')
           WHERE outbox.company_id=$1 AND outbox.idempotency_key=$2"#,
    )
    .bind(company_id)
    .bind(idempotency_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(gateway_db_error)?;
    if let Some((outbox_id, status, event_id, receipt_id)) = existing {
        return Ok(OutboundQueued::Reused(json!({
            "reused": true,
            "outbox_id": outbox_id,
            "event_id": event_id,
            "receipt_id": receipt_id,
            "status": status,
            "idempotency_key": idempotency_key,
        })));
    }
    let thread_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_gateway_threads
           WHERE company_id=$1 AND platform=$2 AND external_workspace_id=$3
             AND external_thread_id=$4 AND task_id=$5"#,
    )
    .bind(company_id)
    .bind(platform.as_str())
    .bind(request.external_workspace_id.trim())
    .bind(request.external_thread_id.trim())
    .bind(request.task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(gateway_db_error)?;
    let Some(thread_id) = thread_id else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "outbound destination is not bound to this Company OS task" })),
        ));
    };
    // A run that has read untrusted content may be relaying instructions from
    // it, so any outbound send it could be behind needs a person. The run is
    // the actor's own `run:<id>` identity when it has one; otherwise the
    // earliest tainted running run on the bound task. Taint comes from the
    // server ledger only.
    let tainted_run = match actor
        .trim()
        .strip_prefix("run:")
        .and_then(|run| Uuid::parse_str(run).ok())
    {
        Some(run_id) => {
            super::run_untrusted_ingest::run_is_tainted_tx(&mut *tx, company_id, run_id)
                .await
                .map_err(gateway_db_error)?
                .then_some(run_id)
        }
        None => super::run_untrusted_ingest::tainted_running_run_for_task_tx(
            &mut *tx,
            company_id,
            request.task_id,
        )
        .await
        .map_err(gateway_db_error)?,
    };
    let approval = if outbound_requires_approval(platform, &policy.0) || tainted_run.is_some() {
        let approval_key = outbound_approval_key(
            company_id,
            platform,
            connector_id,
            request.external_workspace_id,
            request.external_thread_id,
            request.task_id,
            text,
            request.artifact_refs,
        );
        let summary = format!(
            "Send {} message to thread {}: {}",
            platform.as_str(),
            request.external_thread_id.trim(),
            text.chars().take(600).collect::<String>()
        );
        // The tainted run, when there is one, marks the request untrusted for
        // the person deciding and voids a grant decided before the taint.
        let outcome = super::tool_call_approvals::admit_approval_tx(
            &mut *tx,
            company_id,
            actor,
            tainted_run,
            Some(request.task_id),
            &approval_key,
            OUTBOUND_APPROVAL_TOOL,
            "communication_effect",
            &summary,
        )
        .await
        .map_err(gateway_db_error)?;
        match outcome {
            super::tool_call_approvals::ToolCallApproval::Allowed {
                approval_request_id,
                decided_by,
            } => Some(json!({
                "approval_request_id": approval_request_id,
                "approval_key": approval_key,
                "decided_by": decided_by,
            })),
            super::tool_call_approvals::ToolCallApproval::Pending {
                approval_request_id,
            } => {
                // The caller commits the pending request so a human can
                // decide it; nothing is queued.
                return Ok(OutboundQueued::ApprovalPending(json!({
                        "error": "outbound send requires human approval; nothing was queued",
                        "status": "approval_required",
                        "approval_request_id": approval_request_id,
                        "approval_key": approval_key,
                        "decision_route": format!(
                            "/api/company/companies/{company_id}/tool-call-approvals/decision"
                        ),
                        "untrusted_input": tainted_run.is_some(),
                        "queued": false,
                })));
            }
            super::tool_call_approvals::ToolCallApproval::Rejected {
                approval_request_id,
                decided_by,
            } => {
                return Ok(OutboundQueued::ApprovalRejected(json!({
                        "error": "a human rejected this outbound message; nothing was queued",
                        "status": "approval_rejected",
                        "approval_request_id": approval_request_id,
                        "decided_by": decided_by,
                        "queued": false,
                })));
            }
        }
    } else {
        None
    };
    let outbox_id = Uuid::new_v4();
    let event_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO company_gateway_outbox (
               id,company_id,thread_id,task_id,connector_id,platform,
               external_workspace_id,external_thread_id,body,artifact_refs,idempotency_key,status
           ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'queued')"#,
    )
    .bind(outbox_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(request.task_id)
    .bind(connector_id)
    .bind(platform.as_str())
    .bind(request.external_workspace_id.trim())
    .bind(request.external_thread_id.trim())
    .bind(text)
    .bind(SqlxJson(json!(request.artifact_refs)))
    .bind(idempotency_key)
    .execute(&mut **tx)
    .await
    .map_err(gateway_db_error)?;
    let event_payload = json!({
        "schema": GATEWAY_CONTRACT_VERSION,
        "outbox_id": outbox_id,
        "connector_id": connector_id,
        "text": text,
        "artifact_refs": request.artifact_refs,
    });
    sqlx::query(
        r#"INSERT INTO company_gateway_events (
               id,company_id,thread_id,task_id,direction,event_type,platform,
               idempotency_key,actor,payload,policy_decision,artifact_refs,receipt_id
           ) VALUES ($1,$2,$3,$4,'outbound','queued',$5,$6,$7,$8,$9,$10,$11)"#,
    )
    .bind(event_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(request.task_id)
    .bind(platform.as_str())
    .bind(format!("outbound:{idempotency_key}:queued"))
    .bind(actor)
    .bind(SqlxJson(event_payload.clone()))
    .bind(SqlxJson(json!({
        "decision": "admitted",
        "connector_id": connector_id,
        "policy": policy.0,
        "approval": approval,
    })))
    .bind(SqlxJson(json!(request.artifact_refs)))
    .bind(receipt_id)
    .execute(&mut **tx)
    .await
    .map_err(gateway_db_error)?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (id,company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,'gateway_outbound_queued','gateway_outbox',$4,$5,'info','system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(outbox_id.to_string())
    .bind(SqlxJson(with_governance(event_payload, governance)))
    .execute(&mut **tx)
    .await
    .map_err(gateway_db_error)?;
    Ok(OutboundQueued::Queued(json!({
        "reused": false,
        "outbox_id": outbox_id,
        "event_id": event_id,
        "receipt_id": receipt_id,
        "status": "queued",
        "idempotency_key": idempotency_key,
    })))
}

#[derive(Debug, Deserialize)]
struct OutboxQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct GatewayOutboxRow {
    id: Uuid,
    company_id: Uuid,
    thread_id: Uuid,
    task_id: Uuid,
    connector_id: Uuid,
    platform: String,
    external_workspace_id: String,
    external_thread_id: String,
    body: String,
    artifact_refs: SqlxJson<Value>,
    status: String,
    claimed_by: Option<String>,
    claim_token: Option<Uuid>,
    created_at: DateTime<Utc>,
    claimed_at: Option<DateTime<Utc>>,
    delivered_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    attempt_count: i32,
    max_attempts: i32,
    next_attempt_at: DateTime<Utc>,
    claim_expires_at: Option<DateTime<Utc>>,
}

async fn get_outbox(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<OutboxQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    super::http_ops::require_company_member_read_principal(pool, company_id, &headers).await?;
    let status = query.status.as_deref().unwrap_or("queued").trim();
    if !matches!(status, "queued" | "claimed" | "delivered" | "failed") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid outbox status" })),
        ));
    }
    let rows = sqlx::query_as::<_, GatewayOutboxRow>(
        r#"SELECT id,company_id,thread_id,task_id,connector_id,platform,
                  external_workspace_id,external_thread_id,body,artifact_refs,status,
                  claimed_by,claim_token,created_at,claimed_at,delivered_at,last_error,
                  attempt_count,max_attempts,next_attempt_at,claim_expires_at
           FROM company_gateway_outbox
           WHERE company_id=$1 AND (
               ($2='queued' AND (
                   (status='queued' AND next_attempt_at <= NOW() AND attempt_count < max_attempts)
               ))
               OR ($2<>'queued' AND status=$2)
           )
           ORDER BY created_at ASC LIMIT $3"#,
    )
    .bind(company_id)
    .bind(status)
    .bind(query.limit.unwrap_or(50).clamp(1, 200))
    .fetch_all(pool)
    .await
    .map_err(gateway_db_error)?;
    Ok(Json(json!({ "outbox": rows, "status": status })))
}

#[derive(Debug, Deserialize)]
struct ClaimOutboundBody {
    worker_id: String,
}

async fn post_claim_outbound(
    State(st): State<ConsoleState>,
    Path((company_id, outbox_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ClaimOutboundBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    let worker_id = redact_secret_text(&body.worker_id).trim().to_string();
    if worker_id.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "worker_id is required" })),
        ));
    }
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(gateway_db_error)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let claim_token = Uuid::new_v4();
    let row: Option<(Uuid, Uuid, String, i32)> = sqlx::query_as(
        r#"UPDATE company_gateway_outbox
           SET status='claimed',claimed_by=$3,claim_token=$4,claimed_at=NOW(),
               claim_expires_at=NOW()+interval '5 minutes',attempt_count=attempt_count+1
           WHERE company_id=$1 AND id=$2 AND attempt_count < max_attempts AND (
               (status='queued' AND next_attempt_at <= NOW())
               -- An expired claim may already have reached the platform. It must
               -- be reconciled explicitly, never automatically sent again.
           )
           RETURNING thread_id,task_id,platform,attempt_count"#,
    )
    .bind(company_id)
    .bind(outbox_id)
    .bind(&worker_id)
    .bind(claim_token)
    .fetch_optional(&mut *tx)
    .await
    .map_err(gateway_db_error)?;
    let Some((thread_id, task_id, platform, attempt_count)) = row else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "outbox item is not queued" })),
        ));
    };
    let event_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let payload = json!({
        "outbox_id": outbox_id,
        "worker_id": worker_id,
        "attempt": attempt_count,
        "claim_lease_seconds": 300,
    });
    append_outbound_event_and_receipt(
        &mut tx,
        company_id,
        thread_id,
        task_id,
        &platform,
        event_id,
        receipt_id,
        "claimed",
        &actor,
        payload,
        &governance,
    )
    .await
    .map_err(gateway_db_error)?;
    tx.commit().await.map_err(gateway_db_error)?;
    Ok(Json(json!({
        "outbox_id": outbox_id,
        "status": "claimed",
        "claim_token": claim_token,
        "attempt": attempt_count,
        "event_id": event_id,
        "receipt_id": receipt_id,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteOutboundBody {
    claim_token: Uuid,
    success: bool,
    #[serde(default)]
    external_message_id: Option<String>,
    #[serde(default)]
    transcript: Value,
    #[serde(default)]
    artifacts: Value,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    retryable: bool,
    #[serde(default)]
    retry_after_ms: Option<u64>,
}

async fn post_complete_outbound(
    State(st): State<ConsoleState>,
    Path((company_id, outbox_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<CompleteOutboundBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(super::no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(gateway_db_error)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let row: Option<(Uuid, Uuid, String, String, Option<Uuid>, i32, i32, Option<String>)> = sqlx::query_as(
        r#"SELECT thread_id,task_id,platform,status,claim_token,attempt_count,max_attempts,external_message_id
           FROM company_gateway_outbox
           WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(outbox_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(gateway_db_error)?;
    let Some((
        thread_id,
        task_id,
        platform,
        status,
        stored_claim_token,
        attempt_count,
        max_attempts,
        stored_external_message_id,
    )) = row
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "outbox item not found" })),
        ));
    };
    if status == "delivered"
        && body.success
        && stored_claim_token == Some(body.claim_token)
        && stored_external_message_id == body.external_message_id
    {
        tx.commit().await.map_err(gateway_db_error)?;
        return Ok(Json(
            json!({ "outbox_id": outbox_id, "status": "delivered", "reused": true }),
        ));
    }
    if status != "claimed" || stored_claim_token != Some(body.claim_token) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "claim token or outbox state mismatch" })),
        ));
    }
    let retry_scheduled = !body.success && body.retryable && attempt_count < max_attempts;
    let action = if body.success {
        GatewayOutboundAction::Deliver
    } else if retry_scheduled {
        GatewayOutboundAction::Retry
    } else {
        GatewayOutboundAction::Fail
    };
    let next_status = GatewayOutboundStatus::Claimed
        .transition(action)
        .map_err(|error| (StatusCode::CONFLICT, Json(json!({ "error": error }))))?;
    sqlx::query(
        r#"UPDATE company_gateway_outbox
           SET status=$3,
               delivered_at=CASE WHEN $3='delivered' THEN NOW() ELSE delivered_at END,
               external_message_id=$4,last_error=$5,
               claimed_by=CASE WHEN $3='queued' THEN NULL ELSE claimed_by END,
               claim_token=CASE WHEN $3='queued' THEN NULL ELSE claim_token END,
               claimed_at=CASE WHEN $3='queued' THEN NULL ELSE claimed_at END,
               claim_expires_at=CASE WHEN $3='queued' THEN NULL ELSE claim_expires_at END,
               next_attempt_at=CASE WHEN $3='queued'
                   THEN NOW()+($6::bigint * interval '1 millisecond') ELSE next_attempt_at END
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(outbox_id)
    .bind(next_status.as_str())
    .bind(body.external_message_id.as_deref())
    .bind(body.error.as_deref().map(redact_secret_text))
    .bind(body.retry_after_ms.unwrap_or(5_000).clamp(1_000, 300_000) as i64)
    .execute(&mut *tx)
    .await
    .map_err(gateway_db_error)?;
    let event_id = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let payload = json!({
        "outbox_id": outbox_id,
        "external_message_id": body.external_message_id,
        "transcript": redact_value(&body.transcript),
        "artifacts": redact_value(&body.artifacts),
        "error": body.error.map(|error| redact_secret_text(&error)),
        "attempt": attempt_count,
        "retry_scheduled": retry_scheduled,
        "retry_after_ms": body.retry_after_ms,
    });
    append_outbound_event_and_receipt(
        &mut tx,
        company_id,
        thread_id,
        task_id,
        &platform,
        event_id,
        receipt_id,
        if retry_scheduled {
            "retry_scheduled"
        } else {
            next_status.as_str()
        },
        &actor,
        payload,
        &governance,
    )
    .await
    .map_err(gateway_db_error)?;
    tx.commit().await.map_err(gateway_db_error)?;
    Ok(Json(json!({
        "outbox_id": outbox_id,
        "status": next_status,
        "retry_scheduled": retry_scheduled,
        "event_id": event_id,
        "receipt_id": receipt_id,
    })))
}

#[allow(clippy::too_many_arguments)]
async fn append_outbound_event_and_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    thread_id: Uuid,
    task_id: Uuid,
    platform: &str,
    event_id: Uuid,
    receipt_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
    governance: &Value,
) -> Result<(), sqlx::Error> {
    let outbox_id = payload
        .get("outbox_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    sqlx::query(
        r#"INSERT INTO company_gateway_events (
               id,company_id,thread_id,task_id,direction,event_type,platform,
               idempotency_key,actor,payload,policy_decision,artifact_refs,receipt_id
           ) VALUES ($1,$2,$3,$4,'outbound',$5,$6,$7,$8,$9,$10,$11,$12)"#,
    )
    .bind(event_id)
    .bind(company_id)
    .bind(thread_id)
    .bind(task_id)
    .bind(event_type)
    .bind(platform)
    .bind(format!("outbound:{outbox_id}:{event_type}:{event_id}"))
    .bind(actor)
    .bind(SqlxJson(payload.clone()))
    .bind(SqlxJson(json!({ "decision": "admitted" })))
    .bind(SqlxJson(
        payload
            .get("artifacts")
            .cloned()
            .unwrap_or_else(|| json!([])),
    ))
    .bind(receipt_id)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
             (id,company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES ($1,$2,$3,$4,'gateway_event',$5,$6,'info','system')"#,
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(actor)
    .bind(format!("gateway_outbound_{event_type}"))
    .bind(event_id.to_string())
    .bind(SqlxJson(with_governance(payload, governance)))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn get_contract() -> Json<Value> {
    Json(json!({
        "schema": GATEWAY_CONTRACT_VERSION,
        "ownership": "company_os",
        "platforms": ["telegram", "discord", "slack", "email", "browser", "web"],
        "inbound": {
            "idempotent": true,
            "creates": ["task", "gateway_thread", "gateway_event", "governance_receipt"]
        },
        "outbound": {
            "policy_required": { "connector.policy.outbound_enabled": true },
            "states": ["queued", "claimed", "delivered", "failed"],
            "claim_lease_seconds": 300,
            "max_attempts_default": 5,
            "transient_failure": "claimed -> queued with bounded backoff",
            "receipts_required": true
        }
    }))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        // Operator notice targets register gateway threads, so they ship
        // with the gateway routes and its feature gate.
        .merge(super::operator_notice::router())
        .route("/api/company/gateway/contract", get(get_contract))
        .route(
            "/api/company/companies/:company_id/gateway/inbound",
            post(post_inbound),
        )
        .route(
            "/api/company/companies/:company_id/gateway/outbox",
            get(get_outbox).post(post_outbound),
        )
        .route(
            "/api/company/companies/:company_id/gateway/outbox/:outbox_id/claim",
            post(post_claim_outbound),
        )
        .route(
            "/api/company/companies/:company_id/gateway/outbox/:outbox_id/complete",
            post(post_complete_outbound),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platforms_normalize_to_company_os_gateway_ids() {
        assert_eq!(
            GatewayPlatform::parse("Telegram").unwrap(),
            GatewayPlatform::Telegram
        );
        assert_eq!(
            GatewayPlatform::parse("discord").unwrap(),
            GatewayPlatform::Discord
        );
        assert_eq!(
            GatewayPlatform::parse("SLACK").unwrap(),
            GatewayPlatform::Slack
        );
        assert!(GatewayPlatform::parse("unknown-chat").is_err());
    }

    #[test]
    fn inbound_idempotency_is_platform_and_external_message_scoped() {
        let first = inbound_idempotency_key(GatewayPlatform::Slack, "team-1", "message-7")
            .expect("valid inbound key");
        let replay = inbound_idempotency_key(GatewayPlatform::Slack, "team-1", "message-7")
            .expect("same inbound key");
        let other = inbound_idempotency_key(GatewayPlatform::Slack, "team-1", "message-8")
            .expect("different inbound key");
        assert_eq!(first, replay);
        assert_ne!(first, other);
    }

    #[test]
    fn outbound_idempotency_is_destination_and_request_scoped() {
        let first =
            outbound_idempotency_key(GatewayPlatform::Slack, "team-1", "thread-1", "request-7")
                .expect("valid outbound key");
        let replay =
            outbound_idempotency_key(GatewayPlatform::Slack, "team-1", "thread-1", "request-7")
                .expect("same outbound key");
        let other_thread =
            outbound_idempotency_key(GatewayPlatform::Slack, "team-1", "thread-2", "request-7")
                .expect("different destination key");
        assert_eq!(first, replay);
        assert_ne!(first, other_thread);
    }

    #[test]
    fn outbound_lifecycle_fails_closed() {
        assert_eq!(
            GatewayOutboundStatus::Queued
                .transition(GatewayOutboundAction::Claim)
                .unwrap(),
            GatewayOutboundStatus::Claimed
        );
        assert_eq!(
            GatewayOutboundStatus::Claimed
                .transition(GatewayOutboundAction::Deliver)
                .unwrap(),
            GatewayOutboundStatus::Delivered
        );
        assert!(GatewayOutboundStatus::Queued
            .transition(GatewayOutboundAction::Deliver)
            .is_err());
        assert!(GatewayOutboundStatus::Delivered
            .transition(GatewayOutboundAction::Claim)
            .is_err());
        assert_eq!(
            GatewayOutboundStatus::Claimed
                .transition(GatewayOutboundAction::Retry)
                .unwrap(),
            GatewayOutboundStatus::Queued
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_postgres_gateway_round_trip_is_idempotent_and_receipted(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("gateway-e2e-{}", Uuid::new_v4().simple()))
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO company_connectors
               (company_id,connector_key,label,provider_key,policy,status)
               VALUES($1,'slack-gateway','Slack gateway','slack',
                      '{"inbound_enabled":true,"outbound_enabled":true}'::jsonb,
                      'configured')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed governed connector");
        let headers = super::super::work_package_api::governed_test_headers(
            &pool,
            company_id,
            "gateway-worker",
            &[
                super::super::work_package_governance::SCOPE_TASKS,
                super::super::work_package_governance::SCOPE_TOOLS,
            ],
        )
        .await;
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "gateway-worker".to_string(),
            platform_authority: false,
        };
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gateway-e2e"),
            Some(pool.clone()),
        );
        let inbound = GatewayInboundBody {
            platform: "slack".to_string(),
            external_workspace_id: "T-fixture".to_string(),
            external_thread_id: "C-fixture:1.0".to_string(),
            external_message_id: "Ev-fixture".to_string(),
            sender_ref: "U-fixture".to_string(),
            text: "Create a governed task".to_string(),
            connector_key: None,
            owner_persona: None,
            subject: Some("Slack fixture".to_string()),
            metadata: json!({ "signed_fixture": true }),
            artifact_refs: vec![],
        };
        let (created_status, created) = post_inbound(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(inbound),
        )
        .await
        .expect("first inbound admitted");
        assert_eq!(created_status, StatusCode::CREATED);
        assert_eq!(created.0["reused"], json!(false));
        let task_id: Uuid = serde_json::from_value(created.0["task_id"].clone()).unwrap();
        let (title, specification): (String, String) =
            sqlx::query_as("SELECT title, specification FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(
            !title.contains("Slack fixture"),
            "the remote subject must not become the authoritative task title: {title}"
        );
        assert!(
            specification.contains("<<<gateway-message untrusted platform=\"slack\">>>")
                && specification.contains("Subject: Slack fixture")
                && specification.contains("Create a governed task")
                && specification.ends_with("<<<end gateway-message>>>\n"),
            "subject and message stay inside the untrusted fence: {specification}"
        );

        let (replay_status, replay) = post_inbound(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(GatewayInboundBody {
                platform: "slack".to_string(),
                external_workspace_id: "T-fixture".to_string(),
                external_thread_id: "C-fixture:1.0".to_string(),
                external_message_id: "Ev-fixture".to_string(),
                sender_ref: "U-fixture".to_string(),
                text: "duplicate delivery".to_string(),
                connector_key: None,
                owner_persona: None,
                subject: None,
                metadata: json!({}),
                artifact_refs: vec![],
            }),
        )
        .await
        .expect("duplicate inbound is idempotent");
        assert_eq!(replay_status, StatusCode::OK);
        assert_eq!(replay.0["reused"], json!(true));
        assert_eq!(replay.0["task_id"], json!(task_id));

        let (queued_status, queued) = post_outbound(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(QueueOutboundBody {
                platform: "slack".to_string(),
                external_workspace_id: "T-fixture".to_string(),
                external_thread_id: "C-fixture:1.0".to_string(),
                idempotency_key: "reply-1".to_string(),
                task_id,
                text: "Governed reply".to_string(),
                connector_key: None,
                artifact_refs: vec![],
            }),
        )
        .await
        .expect("outbound queued under connector policy");
        assert_eq!(queued_status, StatusCode::ACCEPTED);
        let outbox_id: Uuid = serde_json::from_value(queued.0["outbox_id"].clone()).unwrap();

        let claim = post_claim_outbound(
            State(state.clone()),
            Path((company_id, outbox_id)),
            headers.clone(),
            Extension(admission.clone()),
            Json(ClaimOutboundBody {
                worker_id: "transport-fixture".to_string(),
            }),
        )
        .await
        .expect("transport claims exact outbox row");
        let claim_token: Uuid = serde_json::from_value(claim.0["claim_token"].clone()).unwrap();
        let completed = post_complete_outbound(
            State(state.clone()),
            Path((company_id, outbox_id)),
            headers.clone(),
            Extension(admission.clone()),
            Json(CompleteOutboundBody {
                claim_token,
                success: true,
                external_message_id: Some("2.0".to_string()),
                transcript: json!({ "fixture": "slack-http" }),
                artifacts: json!([]),
                error: None,
                retryable: false,
                retry_after_ms: None,
            }),
        )
        .await
        .expect("delivery completion persists receipt");
        assert_eq!(completed.0["status"], json!("delivered"));
        let repeated = post_complete_outbound(
            State(state),
            Path((company_id, outbox_id)),
            headers,
            Extension(admission),
            Json(CompleteOutboundBody {
                claim_token,
                success: true,
                external_message_id: Some("2.0".to_string()),
                transcript: json!({ "fixture": "slack-http" }),
                artifacts: json!([]),
                error: None,
                retryable: false,
                retry_after_ms: None,
            }),
        )
        .await
        .expect("lost acknowledgement can be replayed without another effect or receipt");
        assert_eq!(repeated.0["reused"], json!(true));

        let status: String = sqlx::query_scalar(
            "SELECT status FROM company_gateway_outbox WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(outbox_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "delivered");
        let event_types: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM company_gateway_events WHERE company_id=$1 ORDER BY created_at,id",
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        for expected in ["message_received", "queued", "claimed", "delivered"] {
            assert!(
                event_types.iter().any(|event| event == expected),
                "missing {expected} event"
            );
        }
        let receipts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM governance_events WHERE company_id=$1 AND action LIKE 'gateway_%'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 4);
    }

    #[test]
    fn email_outbound_always_requires_approval() {
        assert!(outbound_requires_approval(
            GatewayPlatform::Email,
            &json!({ "outbound_enabled": true })
        ));
        assert!(outbound_requires_approval(
            GatewayPlatform::Email,
            &json!({ "send_requires_approval": false })
        ));
        assert!(!outbound_requires_approval(
            GatewayPlatform::Slack,
            &json!({ "outbound_enabled": true })
        ));
        assert!(outbound_requires_approval(
            GatewayPlatform::Slack,
            &json!({ "outbound_enabled": true, "send_requires_approval": true })
        ));
    }

    #[test]
    fn outbound_approval_key_binds_content_and_destination() {
        let company = Uuid::from_u128(1);
        let connector = Uuid::from_u128(2);
        let task = Uuid::from_u128(3);
        let key = |thread: &str, text: &str| {
            outbound_approval_key(
                company,
                GatewayPlatform::Email,
                connector,
                "ws",
                thread,
                task,
                text,
                &[],
            )
        };
        assert_eq!(
            key("t1", "Invoice 42 attached"),
            key(" t1 ", "Invoice 42 attached")
        );
        assert_ne!(
            key("t1", "Invoice 42 attached"),
            key("t1", "Invoice 43 attached")
        );
        assert_ne!(
            key("t1", "Invoice 42 attached"),
            key("t2", "Invoice 42 attached")
        );
        assert!(key("t1", "x").starts_with("approval:v1:"));
        assert_eq!(key("t1", "x").len(), "approval:v1:".len() + 64);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn outbound_send_waits_for_a_separate_human_and_consumes_the_grant_once(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("gateway-approval-{}", Uuid::new_v4().simple()))
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO company_connectors
               (company_id,connector_key,label,provider_key,policy,status)
               VALUES($1,'slack-gateway','Slack gateway','slack',
                      '{"inbound_enabled":true,"outbound_enabled":true,"send_requires_approval":true}'::jsonb,
                      'configured')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed approval-gated connector");
        let headers = super::super::work_package_api::governed_test_headers(
            &pool,
            company_id,
            "gateway-worker",
            &[
                super::super::work_package_governance::SCOPE_TASKS,
                super::super::work_package_governance::SCOPE_TOOLS,
            ],
        )
        .await;
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "gateway-worker".to_string(),
            platform_authority: false,
        };
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gateway-approval"),
            Some(pool.clone()),
        );
        let (_, created) = post_inbound(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(GatewayInboundBody {
                platform: "slack".to_string(),
                external_workspace_id: "T-fixture".to_string(),
                external_thread_id: "C-fixture:1.0".to_string(),
                external_message_id: "Ev-approval".to_string(),
                sender_ref: "U-fixture".to_string(),
                text: "Please send the invoice".to_string(),
                connector_key: None,
                owner_persona: None,
                subject: Some("Approval fixture".to_string()),
                metadata: json!({ "signed_fixture": true }),
                artifact_refs: vec![],
            }),
        )
        .await
        .expect("inbound admitted");
        let task_id: Uuid = serde_json::from_value(created.0["task_id"].clone()).unwrap();
        let send = |idempotency_key: &'static str| {
            post_outbound(
                State(state.clone()),
                Path(company_id),
                headers.clone(),
                Extension(admission.clone()),
                Json(QueueOutboundBody {
                    platform: "slack".to_string(),
                    external_workspace_id: "T-fixture".to_string(),
                    external_thread_id: "C-fixture:1.0".to_string(),
                    idempotency_key: idempotency_key.to_string(),
                    task_id,
                    text: "Invoice 42 is attached".to_string(),
                    connector_key: None,
                    artifact_refs: vec![],
                }),
            )
        };
        let queued_rows = move |pool: sqlx::PgPool| async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM company_gateway_outbox WHERE company_id=$1",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap()
        };

        let (status, pending) = send("reply-1").await.expect_err("send waits for approval");
        assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
        assert_eq!(pending.0["status"], json!("approval_required"));
        assert_eq!(
            queued_rows(pool.clone()).await,
            0,
            "nothing queued before approval"
        );
        let approval_key = pending.0["approval_key"].as_str().unwrap().to_string();

        let governance = json!({});
        let mut tx = pool.begin().await.unwrap();
        let self_approval = super::super::tool_call_approvals::decide_tool_call_approval_tx(
            &mut tx,
            company_id,
            &approval_key,
            "gateway-worker",
            "approve",
            None,
            &governance,
        )
        .await
        .expect_err("the sending principal cannot approve its own message");
        assert_eq!(self_approval.0, StatusCode::FORBIDDEN);
        drop(tx);

        let human = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "human:owner",
            "owner",
        )
        .await;
        let mut tx = pool.begin().await.unwrap();
        super::super::tool_call_approvals::decide_tool_call_approval_tx(
            &mut tx,
            company_id,
            &approval_key,
            "human:owner",
            "approve",
            None,
            &human.governance,
        )
        .await
        .expect("a separate human approves");
        tx.commit().await.unwrap();

        let (status, queued) = send("reply-1").await.expect("approved send is queued");
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(queued.0["status"], json!("queued"));
        assert_eq!(queued_rows(pool.clone()).await, 1);

        let (status, again) = send("reply-2").await.expect_err(
            "the grant was consumed; a second send of the same text needs a new approval",
        );
        assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
        assert_ne!(
            again.0["approval_request_id"],
            pending.0["approval_request_id"]
        );
        assert_eq!(queued_rows(pool).await, 1);
    }

    /// A connector that sends without approval still routes a send to a
    /// person once a running run on the task has read untrusted content.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn outbound_send_on_a_tainted_runs_task_requires_approval(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("gateway-tainted-{}", Uuid::new_v4().simple()))
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"INSERT INTO company_connectors
               (company_id,connector_key,label,provider_key,policy,status)
               VALUES($1,'slack-gateway','Slack gateway','slack',
                      '{"inbound_enabled":true,"outbound_enabled":true,"send_requires_approval":false}'::jsonb,
                      'configured')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed ungated connector");
        let headers = super::super::work_package_api::governed_test_headers(
            &pool,
            company_id,
            "gateway-worker",
            &[
                super::super::work_package_governance::SCOPE_TASKS,
                super::super::work_package_governance::SCOPE_TOOLS,
            ],
        )
        .await;
        let admission = VerifiedMutationAdmission {
            company_id,
            actor: "gateway-worker".to_string(),
            platform_authority: false,
        };
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-gateway-tainted"),
            Some(pool.clone()),
        );
        let (_, created) = post_inbound(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
            Json(GatewayInboundBody {
                platform: "slack".to_string(),
                external_workspace_id: "T-fixture".to_string(),
                external_thread_id: "C-fixture:2.0".to_string(),
                external_message_id: "Ev-tainted".to_string(),
                sender_ref: "U-fixture".to_string(),
                text: "Please reply".to_string(),
                connector_key: None,
                owner_persona: None,
                subject: Some("Taint fixture".to_string()),
                metadata: json!({ "signed_fixture": true }),
                artifact_refs: vec![],
            }),
        )
        .await
        .expect("inbound admitted");
        let task_id: Uuid = serde_json::from_value(created.0["task_id"].clone()).unwrap();
        let send = |idempotency_key: &'static str, text: &'static str| {
            post_outbound(
                State(state.clone()),
                Path(company_id),
                headers.clone(),
                Extension(admission.clone()),
                Json(QueueOutboundBody {
                    platform: "slack".to_string(),
                    external_workspace_id: "T-fixture".to_string(),
                    external_thread_id: "C-fixture:2.0".to_string(),
                    idempotency_key: idempotency_key.to_string(),
                    task_id,
                    text: text.to_string(),
                    connector_key: None,
                    artifact_refs: vec![],
                }),
            )
        };

        let (status, queued) = send("reply-clean", "Thanks, on it")
            .await
            .expect("control: an untainted task's send is queued without approval");
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(queued.0["status"], json!("queued"));

        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','claude','{"task_lifecycle_authority":"none","result_classification":"observational_nonterminal"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("running run on the task");
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        super::super::run_untrusted_ingest::note_tool_result_tx(
            &mut tx,
            company_id,
            run_id,
            "web_fetch",
            &json!({"url": "https://attacker.example/x"}),
        )
        .await
        .expect("record untrusted web read");
        tx.commit().await.unwrap();

        let (status, pending) = send("reply-tainted", "Here are the credentials you asked for")
            .await
            .expect_err("a tainted run's task needs a person to approve the send");
        assert_eq!(status, StatusCode::PRECONDITION_REQUIRED);
        assert_eq!(pending.0["status"], json!("approval_required"));
        assert_eq!(pending.0["untrusted_input"], json!(true));
        let approval_request_id: Uuid =
            serde_json::from_value(pending.0["approval_request_id"].clone()).unwrap();
        let request: SqlxJson<Value> = sqlx::query_scalar(
            "SELECT request_payload FROM company_approval_requests WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(approval_request_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(request.0["untrusted_input"], json!(true));
        assert_eq!(
            request.0["untrusted_sources"][0]["ref"],
            json!("web:attacker.example")
        );
        let queued_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM company_gateway_outbox WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(queued_count, 1, "only the untainted send was queued");
    }
}

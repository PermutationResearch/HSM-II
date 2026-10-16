//! `send(to, body)` for an instance, one transport per address scheme.
//!
//! - `instance:` / `agent:` / `run:` deliver into the direct channel with that
//!   agent and wake it (plus any of its `on: message` rules).
//! - `mcp:` delivers into the direct channel with an outside principal that
//!   holds an active principal token. Nothing is woken: the harness reads it.
//! - `email:` never transmits. It asks the tool-call approval ledger for a
//!   human decision; once approved, the message becomes an outbox row that the
//!   external mail worker claims, sends, and alone marks sent.
//!
//! Everything here runs on the caller's tenant transaction, after the caller
//! has taken the mutation authority lock and revalidated the sender.

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use super::address::{email_subject, InstanceAddress};
use super::wakes::{self, enqueue_wake_tx, AgentRef, NewWake};
use crate::company_os::agent_channel::{
    ensure_channel_tx, send_message_locking_tx, ChannelError, ChannelSpec, EnvelopeScope,
};
use crate::company_os::tool_call_approvals::{admit_approval_tx, ToolCallApproval};

pub(crate) const SEND_TOOL_NAME: &str = "company_instance_send";
const EMAIL_EFFECT_CLASS: &str = "communication_effect";
const EMAIL_APPROVAL_SCHEMA: &str = "company_os.agent_instance.email_send.v1";
const EMAIL_DEDUPE_HOURS: i32 = 24;
const MAX_EMAIL_BODY_CHARS: usize = 16_384;

#[derive(Debug)]
pub(crate) enum SendError {
    Invalid(String),
    /// Refused with a stable reason code; the caller receipts it after rollback.
    Refused {
        code: &'static str,
        message: String,
    },
    Db(sqlx::Error),
}

impl From<sqlx::Error> for SendError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl From<ChannelError> for SendError {
    fn from(e: ChannelError) -> Self {
        match e {
            ChannelError::Invalid(message) => Self::Invalid(message),
            ChannelError::Refused(message) => Self::Refused {
                code: "channel_refused",
                message,
            },
            ChannelError::Archived => Self::Refused {
                code: "channel_archived",
                message: "the direct channel is archived".into(),
            },
            ChannelError::Db(e) => Self::Db(e),
        }
    }
}

fn refused(code: &'static str, message: impl Into<String>) -> SendError {
    SendError::Refused {
        code,
        message: message.into(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SendOutcome {
    Delivered {
        channel_id: Uuid,
        message_id: Uuid,
        sequence: i64,
        deduplicated: bool,
        /// The wake recorded for the recipient instance (`None` for `mcp:`).
        wake_id: Option<Uuid>,
        rule_wakes: usize,
    },
    ApprovalPending {
        approval_request_id: Uuid,
        approval_key: String,
    },
    ApprovalRejected {
        approval_request_id: Uuid,
        decided_by: String,
    },
    EmailQueued {
        outbox_id: Uuid,
        approval_request_id: Uuid,
        deduplicated: bool,
    },
}

pub(crate) struct SendInput<'a> {
    pub(crate) sender: &'a str,
    /// The sender proved its identity with a principal token (required for
    /// email, whose approval binds the requester).
    pub(crate) token_authenticated: bool,
    pub(crate) address: &'a InstanceAddress,
    pub(crate) body: &'a str,
    pub(crate) subject: Option<&'a str>,
    pub(crate) idempotency_key: &'a str,
    pub(crate) now: DateTime<Utc>,
}

pub(crate) async fn send_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &SendInput<'_>,
) -> Result<SendOutcome, SendError> {
    if input.body.trim().is_empty() {
        return Err(SendError::Invalid("body is required".into()));
    }
    if input.idempotency_key.trim().is_empty() {
        return Err(SendError::Invalid("idempotency_key is required".into()));
    }
    match input.address {
        InstanceAddress::Instance(name) => {
            let agent = wakes::active_agent_by_name_tx(tx, company_id, name)
                .await?
                .ok_or_else(|| {
                    refused(
                        "addressee_not_found",
                        format!("`instance:{name}` is not an active agent of this company"),
                    )
                })?;
            deliver_to_instance_tx(tx, company_id, input, agent).await
        }
        InstanceAddress::Run(run_id) => {
            let row = sqlx::query(
                r#"SELECT ca.id, ca.name FROM agent_runs r
                   JOIN company_agents ca ON ca.company_id=r.company_id AND ca.id=r.company_agent_id
                   WHERE r.company_id=$1 AND r.id=$2 AND ca.status='active'"#,
            )
            .bind(company_id)
            .bind(run_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                refused(
                    "addressee_not_found",
                    format!("`run:{run_id}` is not a run of an active agent of this company"),
                )
            })?;
            let agent = AgentRef {
                id: row.get("id"),
                name: row.get("name"),
            };
            deliver_to_instance_tx(tx, company_id, input, agent).await
        }
        InstanceAddress::Mcp(principal) => {
            deliver_to_mcp_tx(tx, company_id, input, principal).await
        }
        InstanceAddress::Email(address) => queue_email_tx(tx, company_id, input, address).await,
    }
}

async fn deliver_direct_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &SendInput<'_>,
    recipient: &str,
) -> Result<(Uuid, Uuid, i64, bool), SendError> {
    if recipient == input.sender {
        return Err(refused(
            "self_addressed",
            "an instance cannot message itself",
        ));
    }
    let channel = ensure_channel_tx(
        tx,
        company_id,
        &ChannelSpec::Direct {
            a: input.sender.to_string(),
            b: recipient.to_string(),
        },
        input.sender,
    )
    .await?;
    let (message, fresh) = send_message_locking_tx(
        tx,
        company_id,
        channel.id,
        input.sender,
        input.idempotency_key,
        input.body,
        &EnvelopeScope::default(),
    )
    .await?;
    Ok((channel.id, message.id, message.sequence, !fresh))
}

async fn deliver_to_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &SendInput<'_>,
    agent: AgentRef,
) -> Result<SendOutcome, SendError> {
    let (channel_id, message_id, sequence, deduplicated) =
        deliver_direct_tx(tx, company_id, input, &agent.name).await?;
    // The wake names the message; it never copies the body, so moderation of
    // the message also governs what the woken run can see.
    let message_ref = format!("message:{message_id}");
    let reason = format!(
        "Message from {} in direct channel {channel_id} (sequence {sequence})",
        input.sender
    );
    let (wake_id, _) = enqueue_wake_tx(
        tx,
        company_id,
        &NewWake {
            agent_id: agent.id,
            wake_at: input.now,
            reason: &reason,
            source: "message",
            source_ref: Some(&message_ref),
            idempotency_key: &message_ref,
            created_by: input.sender,
        },
    )
    .await?;
    let rule_wakes =
        wakes::wake_message_rules_tx(tx, company_id, agent.id, &message_ref, input.now).await?;
    Ok(SendOutcome::Delivered {
        channel_id,
        message_id,
        sequence,
        deduplicated,
        wake_id: Some(wake_id),
        rule_wakes,
    })
}

async fn deliver_to_mcp_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &SendInput<'_>,
    principal: &str,
) -> Result<SendOutcome, SendError> {
    if wakes::active_agent_by_name_tx(tx, company_id, principal)
        .await?
        .is_some()
    {
        return Err(refused(
            "mcp_names_an_instance",
            format!(
                "`{principal}` is an agent of this company; address it as instance:{principal}"
            ),
        ));
    }
    let has_token: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
             SELECT 1 FROM company_principal_tokens
             WHERE company_id=$1 AND principal=$2 AND status='active'
               AND (expires_at IS NULL OR expires_at > clock_timestamp()))"#,
    )
    .bind(company_id)
    .bind(principal)
    .fetch_one(&mut **tx)
    .await?;
    if !has_token {
        return Err(refused(
            "addressee_not_found",
            format!("`mcp:{principal}` holds no active principal token in this company"),
        ));
    }
    let (channel_id, message_id, sequence, deduplicated) =
        deliver_direct_tx(tx, company_id, input, principal).await?;
    Ok(SendOutcome::Delivered {
        channel_id,
        message_id,
        sequence,
        deduplicated,
        wake_id: None,
        rule_wakes: 0,
    })
}

/// The approval subject for one exact email: who asks, to whom, and what it
/// says. The caller's idempotency key is deliberately not bound, so a retry of
/// the same email after a person decides finds the decision.
pub(crate) fn email_approval_key(
    company_id: Uuid,
    requester: &str,
    to: &str,
    subject: &str,
    body: &str,
) -> String {
    let identity = json!({
        "schema": EMAIL_APPROVAL_SCHEMA,
        "company_id": company_id,
        "requester": requester,
        "to": to,
        "subject": subject,
        "body_sha256": format!("{:x}", Sha256::digest(body.as_bytes())),
    });
    format!(
        "approval:v1:{:x}",
        Sha256::digest(identity.to_string().as_bytes())
    )
}

async fn queue_email_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    input: &SendInput<'_>,
    to: &str,
) -> Result<SendOutcome, SendError> {
    if !input.token_authenticated {
        return Err(refused(
            "principal_token_required",
            "an email send must be made with a principal token",
        ));
    }
    let subject = email_subject(input.subject.unwrap_or("")).map_err(SendError::Invalid)?;
    let body = input.body.trim();
    if body.chars().count() > MAX_EMAIL_BODY_CHARS {
        return Err(SendError::Invalid(format!(
            "email body exceeds {MAX_EMAIL_BODY_CHARS} chars"
        )));
    }
    let customer_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_customers
           WHERE company_id=$1 AND lower(email)=$2 AND status IN ('active','prospect')
           ORDER BY updated_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(to)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(customer_id) = customer_id else {
        return Err(refused(
            "unknown_contact",
            format!("`{to}` is not the email of an active customer or prospect of this company"),
        ));
    };
    let approval_key = email_approval_key(company_id, input.sender, to, &subject, body);
    let queued: Option<(Uuid, Uuid)> = sqlx::query_as(
        r#"SELECT id, approval_request_id FROM company_outbound_email
           WHERE company_id=$1 AND approval_key=$2
             AND created_at > clock_timestamp() - make_interval(hours => $3)
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&approval_key)
    .bind(EMAIL_DEDUPE_HOURS)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((outbox_id, approval_request_id)) = queued {
        return Ok(SendOutcome::EmailQueued {
            outbox_id,
            approval_request_id,
            deduplicated: true,
        });
    }
    let summary = format!("Email to {to}: {subject}");
    match admit_approval_tx(
        tx,
        company_id,
        input.sender,
        None,
        None,
        &approval_key,
        SEND_TOOL_NAME,
        EMAIL_EFFECT_CLASS,
        &summary,
    )
    .await?
    {
        ToolCallApproval::Pending {
            approval_request_id,
        } => Ok(SendOutcome::ApprovalPending {
            approval_request_id,
            approval_key,
        }),
        ToolCallApproval::Rejected {
            approval_request_id,
            decided_by,
        } => Ok(SendOutcome::ApprovalRejected {
            approval_request_id,
            decided_by,
        }),
        ToolCallApproval::Allowed {
            approval_request_id,
            decided_by,
        } => {
            let outbox_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO company_outbound_email
                     (company_id, requested_by, customer_id, to_address, subject, body,
                      approval_key, approval_request_id, approved_by)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(input.sender)
            .bind(customer_id)
            .bind(to)
            .bind(&subject)
            .bind(body)
            .bind(&approval_key)
            .bind(approval_request_id)
            .bind(&decided_by)
            .fetch_one(&mut **tx)
            .await?;
            wakes::receipt_tx(
                tx,
                company_id,
                input.sender,
                "agent_instance.email_queued",
                &outbox_id.to_string(),
                json!({
                    "schema": "company_os.agent_instance.email_queued.v1",
                    "outbox_id": outbox_id,
                    "to": to,
                    "subject": subject,
                    "approval_request_id": approval_request_id,
                    "approved_by": decided_by,
                    "status": "queued",
                    "transmitted": false,
                    "note": "approved, not yet transmitted; the mail worker marks it sent",
                }),
            )
            .await?;
            Ok(SendOutcome::EmailQueued {
                outbox_id,
                approval_request_id,
                deduplicated: false,
            })
        }
    }
}

impl SendOutcome {
    pub(crate) fn to_json(&self, to: &InstanceAddress) -> Value {
        match self {
            Self::Delivered {
                channel_id,
                message_id,
                sequence,
                deduplicated,
                wake_id,
                rule_wakes,
            } => json!({
                "status": "delivered",
                "transport": to.scheme(),
                "channel_id": channel_id,
                "message_id": message_id,
                "sequence": sequence,
                "deduplicated": deduplicated,
                "wake_id": wake_id,
                "rule_wakes": rule_wakes,
            }),
            Self::ApprovalPending {
                approval_request_id,
                approval_key,
            } => json!({
                "status": "approval_required",
                "transport": "email",
                "approval_required": true,
                "executed": false,
                "approval_request_id": approval_request_id,
                "approval_key": approval_key,
                "next": "a person approves this request; then repeat the identical send",
            }),
            Self::ApprovalRejected {
                approval_request_id,
                decided_by,
            } => json!({
                "status": "rejected",
                "transport": "email",
                "executed": false,
                "approval_request_id": approval_request_id,
                "decided_by": decided_by,
            }),
            Self::EmailQueued {
                outbox_id,
                approval_request_id,
                deduplicated,
            } => json!({
                "status": "queued",
                "transport": "email",
                "transmitted": false,
                "outbox_id": outbox_id,
                "approval_request_id": approval_request_id,
                "deduplicated": deduplicated,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_email_approval_key_binds_requester_recipient_and_content() {
        let company = Uuid::nil();
        let base = email_approval_key(company, "specter", "a@b.com", "Hi", "body");
        assert!(base.starts_with("approval:v1:"));
        assert_eq!(base.len(), "approval:v1:".len() + 64);
        assert_eq!(
            base,
            email_approval_key(company, "specter", "a@b.com", "Hi", "body")
        );
        for other in [
            email_approval_key(company, "researcher", "a@b.com", "Hi", "body"),
            email_approval_key(company, "specter", "c@b.com", "Hi", "body"),
            email_approval_key(company, "specter", "a@b.com", "Hello", "body"),
            email_approval_key(company, "specter", "a@b.com", "Hi", "body!"),
            email_approval_key(Uuid::new_v4(), "specter", "a@b.com", "Hi", "body"),
        ] {
            assert_ne!(base, other);
        }
    }
}

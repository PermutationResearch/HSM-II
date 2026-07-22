//! Model-visible messaging tool over the durable agent channel (bead
//! `hsm-agent-channel-irc-tool-cc5`).
//!
//! The IRC-style surface agents actually call: send/read on direct (DM),
//! named, task-thread (bead-keyed reply thread), and broadcast channels, plus
//! a live roster — all delegating to `company_os::agent_channel`, which owns
//! durability, receipts, rate limits, moderation, and access checks.
//!
//! Authority boundaries, deliberately:
//! - The SENDER principal is attested at construction (per-agent tool
//!   instance), never taken from model arguments — a model cannot speak as
//!   another agent.
//! - The company scope comes from the worker's task-local tool scope
//!   (`inject_company_tool_defaults`), never from model arguments; without a
//!   scope the tool refuses.
//! - Broadcast requires the explicit `allow_broadcast` capability granted at
//!   construction; it is off by default.
//! - Presence is refreshed on every successful use (bounded TTL), which is
//!   what makes the roster "live" without a separate heartbeat loop.
//!
//! NOT registered as a default tool: registration into live agent surfaces
//! is a promotion decision made where per-agent principals are attested.

use async_trait::async_trait;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::agent_channel::{
    ensure_channel, heartbeat, live_presence, read_since_for_principal, send_message, ChannelSpec,
    EnvelopeScope,
};
use crate::tools::{Tool, ToolOutput};

/// Presence TTL refreshed on every successful tool use.
const PRESENCE_TTL_SECS: i64 = 300;
/// Read page bound.
const MAX_READ_LIMIT: i64 = 50;

pub struct AgentChannelTool {
    pool: PgPool,
    /// Attested sender principal. Construction-time authority, not model input.
    principal: String,
    /// Explicit broadcast capability (bead criterion: off by default).
    allow_broadcast: bool,
}

impl AgentChannelTool {
    pub fn new(pool: PgPool, principal: impl Into<String>) -> Self {
        Self {
            pool,
            principal: principal.into(),
            allow_broadcast: false,
        }
    }

    #[must_use]
    pub fn with_broadcast(mut self) -> Self {
        self.allow_broadcast = true;
        self
    }

    fn channel_spec(&self, params: &Value) -> Result<ChannelSpec, String> {
        let kind = params
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("named");
        let field = |key: &str| -> Result<String, String> {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("channel kind `{kind}` requires `{key}`"))
        };
        match kind {
            "direct" => Ok(ChannelSpec::Direct {
                a: self.principal.clone(),
                b: field("peer")?,
            }),
            "named" => Ok(ChannelSpec::Named(field("name")?)),
            "task_thread" => Ok(ChannelSpec::TaskThread {
                bead_id: field("bead_id")?,
            }),
            "broadcast" => {
                if !self.allow_broadcast {
                    return Err(
                        "broadcast requires the explicit broadcast capability, which this \
                         agent's channel tool was not granted"
                            .to_owned(),
                    );
                }
                Ok(ChannelSpec::Broadcast(field("name")?))
            }
            other => Err(format!(
                "unknown channel kind `{other}` (direct | named | task_thread | broadcast)"
            )),
        }
    }
}

fn scoped_company_id(params: &Value) -> Result<Uuid, String> {
    let company_id = params
        .get("company_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            "agent_channel requires a company tool scope; refusing outside one".to_owned()
        })?;
    Uuid::parse_str(company_id).map_err(|_| "company scope is not a valid UUID".to_owned())
}

fn scoped_envelope(params: &Value) -> EnvelopeScope {
    EnvelopeScope {
        task_id: params
            .get("task_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value.trim()).ok()),
        run_id: None,
        attempt: None,
        bead_id: params
            .get("bead_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
    }
}

#[async_trait]
impl Tool for AgentChannelTool {
    fn name(&self) -> &str {
        "agent_channel"
    }

    fn description(&self) -> &str {
        "Durable agent-to-agent messaging: send short prose to a direct (DM), named, \
         task_thread (bead-keyed reply thread), or broadcast channel; read new messages; \
         list the live roster. Messages are bounded, rate-limited, receipted, and scoped \
         to your company. Long content belongs in dialogue/artifacts, not here."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["send", "read", "roster"],
                    "description": "send a message, read new messages, or list live principals"
                },
                "kind": {
                    "type": "string",
                    "enum": ["direct", "named", "task_thread", "broadcast"],
                    "description": "channel kind (default named)"
                },
                "peer": { "type": "string", "description": "direct: the other principal" },
                "name": { "type": "string", "description": "named/broadcast: channel name" },
                "bead_id": { "type": "string", "description": "task_thread: bead id (reply thread key)" },
                "body": { "type": "string", "description": "send: message body (short prose)" },
                "idempotency_key": { "type": "string", "description": "send: optional dedupe key for safe retries" },
                "after_seq": { "type": "integer", "description": "read: return messages after this sequence; omit or -1 for all (messages are 0-indexed)" },
                "limit": { "type": "integer", "description": "read: max messages (default 20, max 50)" }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, mut params: Value) -> ToolOutput {
        crate::tools::company_os_tools::inject_company_tool_defaults(&mut params);
        let company_id = match scoped_company_id(&params) {
            Ok(company_id) => company_id,
            Err(error) => return ToolOutput::error(error),
        };
        let action = params.get("action").and_then(Value::as_str).unwrap_or("");
        let spec = match self.channel_spec(&params) {
            Ok(spec) => spec,
            Err(error) => return ToolOutput::error(error),
        };
        let channel = match ensure_channel(&self.pool, company_id, &spec, &self.principal).await {
            Ok(channel) => channel,
            Err(error) => return ToolOutput::error(format!("channel unavailable: {error}")),
        };
        let now = chrono::Utc::now();
        match action {
            "send" => {
                let Some(body) = params.get("body").and_then(Value::as_str) else {
                    return ToolOutput::error("send requires `body`");
                };
                let idempotency_key = params
                    .get("idempotency_key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                let scope = scoped_envelope(&params);
                match send_message(
                    &self.pool,
                    company_id,
                    channel.id,
                    &self.principal,
                    &idempotency_key,
                    body,
                    json!([]),
                    &scope,
                )
                .await
                {
                    Ok((message, fresh)) => {
                        let _ = heartbeat(
                            &self.pool,
                            company_id,
                            channel.id,
                            &self.principal,
                            PRESENCE_TTL_SECS,
                            now,
                        )
                        .await;
                        ToolOutput::success(
                            json!({
                                "sent": fresh,
                                "deduplicated": !fresh,
                                "channel_id": channel.id,
                                "sequence": message.sequence,
                                "message_id": message.id,
                            })
                            .to_string(),
                        )
                    }
                    Err(error) => ToolOutput::error(format!("send refused: {error}")),
                }
            }
            "read" => {
                // Messages are 0-indexed and `read_since` is exclusive
                // (`sequence > after_seq`), so "from the beginning" is -1, not
                // 0 — a 0 default would silently skip the first message.
                let after_seq = params
                    .get("after_seq")
                    .and_then(Value::as_i64)
                    .unwrap_or(-1)
                    .max(-1);
                let limit = params
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(20)
                    .clamp(1, MAX_READ_LIMIT);
                match read_since_for_principal(
                    &self.pool,
                    company_id,
                    channel.id,
                    &self.principal,
                    after_seq,
                    limit,
                )
                .await
                {
                    Ok(messages) => {
                        let _ = heartbeat(
                            &self.pool,
                            company_id,
                            channel.id,
                            &self.principal,
                            PRESENCE_TTL_SECS,
                            now,
                        )
                        .await;
                        let rendered: Vec<Value> = messages
                            .iter()
                            .map(|message| {
                                json!({
                                    "sequence": message.sequence,
                                    "sender": message.sender,
                                    "body": message.body,
                                    "bead_id": message.bead_id,
                                    "created_at": message.created_at.to_rfc3339(),
                                })
                            })
                            .collect();
                        ToolOutput::success(
                            json!({ "channel_id": channel.id, "messages": rendered }).to_string(),
                        )
                    }
                    Err(error) => ToolOutput::error(format!("read refused: {error}")),
                }
            }
            "roster" => match live_presence(&self.pool, company_id, channel.id, now).await {
                Ok(principals) => ToolOutput::success(
                    json!({ "channel_id": channel.id, "live": principals }).to_string(),
                ),
                Err(error) => ToolOutput::error(format!("roster unavailable: {error}")),
            },
            other => ToolOutput::error(format!("unknown action `{other}` (send | read | roster)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::company_os_tools::with_company_tool_scope;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Channel Tool Co', '/tmp/agent-channel-tool', '{}')
               RETURNING id"#,
        )
        .bind(format!("chantool-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    fn tool(pool: &PgPool, principal: &str) -> AgentChannelTool {
        AgentChannelTool::new(pool.clone(), principal)
    }

    async fn scoped(company_id: Uuid, tool: &AgentChannelTool, params: Value) -> ToolOutput {
        with_company_tool_scope(company_id.to_string(), "", tool.execute(params)).await
    }

    fn parse(output: &ToolOutput) -> Value {
        serde_json::from_str(&output.result).unwrap_or(Value::Null)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn named_channel_send_read_roster_round_trip(pool: PgPool) {
        let company_id = company(&pool).await;
        let alice = tool(&pool, "alice");
        let bob = tool(&pool, "bob");

        let sent = scoped(
            company_id,
            &alice,
            json!({ "action": "send", "kind": "named", "name": "build", "body": "starting on m0z" }),
        )
        .await;
        assert!(sent.success, "{:?}", sent.error);
        assert_eq!(parse(&sent)["sent"], true);

        let read = scoped(
            company_id,
            &bob,
            json!({ "action": "read", "kind": "named", "name": "build" }),
        )
        .await;
        assert!(read.success, "{:?}", read.error);
        let messages = parse(&read)["messages"].as_array().unwrap().clone();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["sender"], "alice");
        assert_eq!(messages[0]["body"], "starting on m0z");

        // Both participants show on the live roster (presence refreshed on use).
        let roster = scoped(
            company_id,
            &alice,
            json!({ "action": "roster", "kind": "named", "name": "build" }),
        )
        .await;
        assert!(roster.success);
        let live = parse(&roster)["live"].as_array().unwrap().clone();
        assert!(
            live.contains(&json!("alice")) && live.contains(&json!("bob")),
            "{live:?}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn direct_messages_are_private_to_the_two_principals(pool: PgPool) {
        let company_id = company(&pool).await;
        let alice = tool(&pool, "alice");
        let eve = tool(&pool, "eve");

        let sent = scoped(
            company_id,
            &alice,
            json!({ "action": "send", "kind": "direct", "peer": "bob", "body": "dm" }),
        )
        .await;
        assert!(sent.success, "{:?}", sent.error);

        // Eve opens her OWN direct channel with bob — distinct channel, empty.
        let eve_read = scoped(
            company_id,
            &eve,
            json!({ "action": "read", "kind": "direct", "peer": "bob" }),
        )
        .await;
        assert!(eve_read.success);
        assert!(parse(&eve_read)["messages"].as_array().unwrap().is_empty());

        // Bob reads the alice DM through his side of the same pair.
        let bob = tool(&pool, "bob");
        let bob_read = scoped(
            company_id,
            &bob,
            json!({ "action": "read", "kind": "direct", "peer": "alice" }),
        )
        .await;
        assert!(bob_read.success);
        let messages = parse(&bob_read)["messages"].as_array().unwrap().clone();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["body"], "dm");
    }

    /// Bead `hsm-agent-channel-irc-tool-cc5`: a pasted credential must be
    /// redacted BEFORE it is persisted, so it never lands in
    /// `agent_channel_messages` at all.
    ///
    /// `agent_channel::send_message` binds `redact_text(body)` on insert, but
    /// nothing asserted it from this tool, so a refactor that dropped the call
    /// would silently start persisting secrets. This pins the property at the
    /// surface a model actually drives, and pins the *per-run* shape too: the
    /// operator's surrounding prose must survive, or redaction would be
    /// destroying context instead of scrubbing a token.
    #[sqlx::test(migrations = "./migrations")]
    async fn a_pasted_credential_is_redacted_before_it_is_persisted(pool: PgPool) {
        let company_id = company(&pool).await;
        let alice = tool(&pool, "alice");
        let bob = tool(&pool, "bob");

        let secret = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let sent = scoped(
            company_id,
            &alice,
            json!({
                "action": "send",
                "kind": "named",
                "name": "build",
                "body": format!("deploy blocked, token is {secret} — rotate it"),
            }),
        )
        .await;
        assert!(sent.success, "{:?}", sent.error);

        let read = scoped(
            company_id,
            &bob,
            json!({ "action": "read", "kind": "named", "name": "build" }),
        )
        .await;
        let messages = parse(&read)["messages"].as_array().unwrap().clone();
        let body = messages[0]["body"].as_str().unwrap();
        assert!(
            !body.contains(secret),
            "the credential must not survive into the channel: {body}"
        );
        assert!(
            body.contains("[redacted]"),
            "expected a redaction marker: {body}"
        );
        // Per-run redaction: the operator's context around the token survives.
        assert!(
            body.contains("deploy blocked"),
            "prose was destroyed: {body}"
        );
        assert!(body.contains("rotate it"), "prose was destroyed: {body}");

        // And it is redacted in the STORE, not merely on the read path.
        let stored: String = sqlx::query_scalar(
            "SELECT body FROM agent_channel_messages WHERE company_id = $1 ORDER BY sequence LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            !stored.contains(secret),
            "the credential reached the database: {stored}"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn broadcast_requires_the_explicit_capability(pool: PgPool) {
        let company_id = company(&pool).await;
        let plain = tool(&pool, "worker-1");
        let refused = scoped(
            company_id,
            &plain,
            json!({ "action": "send", "kind": "broadcast", "name": "all", "body": "hi" }),
        )
        .await;
        assert!(!refused.success);
        assert!(refused.error.unwrap_or_default().contains("broadcast"));

        let granted = tool(&pool, "announcer").with_broadcast();
        let sent = scoped(
            company_id,
            &granted,
            json!({ "action": "send", "kind": "broadcast", "name": "all", "body": "release cut" }),
        )
        .await;
        assert!(sent.success, "{:?}", sent.error);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn refuses_outside_a_company_scope_and_isolates_companies(pool: PgPool) {
        let unscoped = tool(&pool, "alice")
            .execute(json!({ "action": "send", "kind": "named", "name": "x", "body": "hi" }))
            .await;
        assert!(!unscoped.success);
        assert!(unscoped
            .error
            .unwrap_or_default()
            .contains("company tool scope"));

        // Same channel name in two companies stays isolated.
        let company_a = company(&pool).await;
        let company_b = company(&pool).await;
        let alice = tool(&pool, "alice");
        let sent = scoped(
            company_a,
            &alice,
            json!({ "action": "send", "kind": "named", "name": "shared", "body": "a-only" }),
        )
        .await;
        assert!(sent.success);
        let other = scoped(
            company_b,
            &alice,
            json!({ "action": "read", "kind": "named", "name": "shared" }),
        )
        .await;
        assert!(other.success);
        assert!(parse(&other)["messages"].as_array().unwrap().is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_thread_carries_bead_scope_and_idempotent_resend(pool: PgPool) {
        let company_id = company(&pool).await;
        let alice = tool(&pool, "alice");
        let params = json!({
            "action": "send",
            "kind": "task_thread",
            "bead_id": "hsm-io9",
            "body": "anchors landed",
            "idempotency_key": "send-1",
        });
        let first = scoped(company_id, &alice, params.clone()).await;
        assert!(first.success, "{:?}", first.error);
        assert_eq!(parse(&first)["sent"], true);
        let second = scoped(company_id, &alice, params).await;
        assert!(second.success);
        assert_eq!(parse(&second)["deduplicated"], true);

        let read = scoped(
            company_id,
            &alice,
            json!({ "action": "read", "kind": "task_thread", "bead_id": "hsm-io9" }),
        )
        .await;
        let messages = parse(&read)["messages"].as_array().unwrap().clone();
        assert_eq!(messages.len(), 1, "idempotent resend must not duplicate");
        assert_eq!(messages[0]["bead_id"], "hsm-io9");
    }
}

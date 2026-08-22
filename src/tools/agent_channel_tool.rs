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
//! - Company/task/run envelope scope is immutable constructor-owned authority,
//!   never read from model arguments or process/task-local environment.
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
    ensure_channel, heartbeat, live_presence_for_principal, read_since_for_principal,
    send_message_with_reply, ChannelSpec, EnvelopeScope,
};
use crate::tools::{Tool, ToolOutput};

/// Presence TTL refreshed on every successful tool use.
const PRESENCE_TTL_SECS: i64 = 300;
/// Read page bound.
const MAX_READ_LIMIT: i64 = 50;

pub struct AgentChannelTool {
    pool: PgPool,
    /// Attested sender principal. Construction-time authority, not model input.
    principal: AttestedAgentPrincipal,
    /// Execution scope minted by the host after task admission.
    scope: AgentChannelScope,
    /// Explicit broadcast capability (bead criterion: off by default).
    allow_broadcast: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct AttestedAgentPrincipal {
    name: String,
    /// Optional HTTP-verified principal context. Assignment-created
    /// principals intentionally keep this absent and therefore retain the
    /// legacy compatibility behavior (no registry scope enforcement).
    context: Option<crate::harness::PrincipalRef>,
    enforce_scopes: bool,
}

impl AttestedAgentPrincipal {
    /// Mint only after the host has resolved an active canonical assignment.
    pub(crate) fn from_active_assignment(principal: String) -> Option<Self> {
        let principal = principal.trim();
        if principal.is_empty() {
            None
        } else {
            Some(Self {
                name: principal.to_owned(),
                context: None,
                enforce_scopes: false,
            })
        }
    }

    /// Carry a boundary-verified harness principal through external worker
    /// lanes without exposing a bearer credential.
    pub(crate) fn from_principal_ref(
        principal: crate::harness::PrincipalRef,
        enforce_scopes: bool,
    ) -> Option<Self> {
        let name = principal.principal.trim().to_string();
        if name.is_empty() {
            None
        } else {
            Some(Self {
                name,
                context: Some(principal),
                enforce_scopes,
            })
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.name
    }

    pub(crate) fn principal_ref(&self) -> crate::harness::PrincipalRef {
        self.context.clone().unwrap_or_else(|| {
            crate::harness::PrincipalRef::verified(
                self.name.clone(),
                None::<String>,
                std::iter::empty::<String>(),
                None::<String>,
            )
        })
    }

    pub(crate) fn enforces_scopes(&self) -> bool {
        self.enforce_scopes
    }
}

#[derive(Clone, Debug)]
pub(crate) struct AgentChannelScope {
    pub(crate) company_id: Uuid,
    pub(crate) task_id: Uuid,
    pub(crate) run_id: Option<Uuid>,
    pub(crate) attempt: Option<i32>,
}

impl AgentChannelTool {
    pub(crate) fn new_scoped(
        pool: PgPool,
        principal: AttestedAgentPrincipal,
        scope: AgentChannelScope,
    ) -> Self {
        Self {
            pool,
            principal,
            scope,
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
                a: self.principal.as_str().to_owned(),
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
                "reply_to_message_id": { "type": "string", "format": "uuid", "description": "send: optional existing message in this same company and channel to reply to" },
                "idempotency_key": { "type": "string", "description": "send: optional dedupe key for safe retries" },
                "after_seq": { "type": "integer", "description": "read: return messages after this sequence; omit or -1 for all (messages are 0-indexed)" },
                "limit": { "type": "integer", "description": "read: max messages (default 20, max 50)" }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = self.scope.company_id;
        let action = params.get("action").and_then(Value::as_str).unwrap_or("");
        let spec = match self.channel_spec(&params) {
            Ok(spec) => spec,
            Err(error) => return ToolOutput::error(error),
        };
        let channel =
            match ensure_channel(&self.pool, company_id, &spec, self.principal.as_str()).await {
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
                let scope = EnvelopeScope {
                    task_id: Some(self.scope.task_id),
                    run_id: self.scope.run_id,
                    attempt: self.scope.attempt,
                    // The bead key is routing metadata on the canonical channel,
                    // not execution authority supplied by model arguments.
                    bead_id: channel.bead_id.clone(),
                };
                let reply_to_message_id = match params.get("reply_to_message_id") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(raw)) => match Uuid::parse_str(raw.trim()) {
                        Ok(id) => Some(id),
                        Err(_) => {
                            return ToolOutput::error(
                                "send requires `reply_to_message_id` to be a UUID",
                            );
                        }
                    },
                    Some(_) => {
                        return ToolOutput::error(
                            "send requires `reply_to_message_id` to be a UUID string",
                        );
                    }
                };
                match send_message_with_reply(
                    &self.pool,
                    company_id,
                    channel.id,
                    self.principal.as_str(),
                    &idempotency_key,
                    body,
                    reply_to_message_id,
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
                            self.principal.as_str(),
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
                                "reply_to_message_id": message.reply_to_message_id,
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
                    self.principal.as_str(),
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
                            self.principal.as_str(),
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
                                    "message_id": message.id,
                                    "reply_to_message_id": message.reply_to_message_id,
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
            "roster" => match live_presence_for_principal(
                &self.pool,
                company_id,
                channel.id,
                self.principal.as_str(),
                now,
            )
            .await
            {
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
    use crate::company_os::agent_channel::add_named_channel_member;

    async fn company(pool: &PgPool) -> AgentChannelScope {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Channel Tool Co', '/tmp/agent-channel-tool', '{}')
               RETURNING id"#,
        )
        .bind(format!("chantool-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company");
        let task_id = sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, state, display_number)
               VALUES ($1, 'Channel tool task', 'in_progress', 1)
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        AgentChannelScope {
            company_id,
            task_id,
            run_id: Some(Uuid::new_v4()),
            attempt: Some(1),
        }
    }

    fn tool(pool: &PgPool, principal: &str, scope: &AgentChannelScope) -> AgentChannelTool {
        let principal = AttestedAgentPrincipal::from_active_assignment(principal.to_owned())
            .expect("test principal");
        AgentChannelTool::new_scoped(pool.clone(), principal, scope.clone())
    }

    fn parse(output: &ToolOutput) -> Value {
        serde_json::from_str(&output.result).unwrap_or(Value::Null)
    }

    #[test]
    fn registry_classifies_channel_as_a_governed_database_mutation() {
        let annotations = crate::tools::ToolAnnotations::for_tool("agent_channel", &json!({}));
        assert_eq!(annotations.effect.as_deref(), Some("database_mutation"));
        assert!(annotations
            .permissions
            .iter()
            .any(|p| p == "database:write"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn named_channel_send_read_roster_round_trip(pool: PgPool) {
        let scope = company(&pool).await;
        let alice = tool(&pool, "alice", &scope);
        let bob = tool(&pool, "bob", &scope);

        let sent = alice
            .execute(json!({ "action": "send", "kind": "named", "name": "build", "body": "starting on m0z" }))
            .await;
        assert!(sent.success, "{:?}", sent.error);
        assert_eq!(parse(&sent)["sent"], true);

        let channel_id = Uuid::parse_str(parse(&sent)["channel_id"].as_str().unwrap()).unwrap();
        add_named_channel_member(&pool, scope.company_id, channel_id, "bob", "alice")
            .await
            .expect("add bob");

        let read = bob
            .execute(json!({ "action": "read", "kind": "named", "name": "build" }))
            .await;
        assert!(read.success, "{:?}", read.error);
        let messages = parse(&read)["messages"].as_array().unwrap().clone();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["sender"], "alice");
        assert_eq!(messages[0]["body"], "starting on m0z");

        // Both participants show on the live roster (presence refreshed on use).
        let roster = alice
            .execute(json!({ "action": "roster", "kind": "named", "name": "build" }))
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
        let scope = company(&pool).await;
        let alice = tool(&pool, "alice", &scope);
        let eve = tool(&pool, "eve", &scope);

        let sent = alice
            .execute(json!({ "action": "send", "kind": "direct", "peer": "bob", "body": "dm" }))
            .await;
        assert!(sent.success, "{:?}", sent.error);

        // Eve opens her OWN direct channel with bob — distinct channel, empty.
        let eve_read = eve
            .execute(json!({ "action": "read", "kind": "direct", "peer": "bob" }))
            .await;
        assert!(eve_read.success);
        assert!(parse(&eve_read)["messages"].as_array().unwrap().is_empty());

        // Bob reads the alice DM through his side of the same pair.
        let bob = tool(&pool, "bob", &scope);
        let bob_read = bob
            .execute(json!({ "action": "read", "kind": "direct", "peer": "alice" }))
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
        let scope = company(&pool).await;
        let company_id = scope.company_id;
        let alice = tool(&pool, "alice", &scope);
        let bob = tool(&pool, "bob", &scope);

        let secret = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        let sent = alice
            .execute(json!({
                "action": "send",
                "kind": "named",
                "name": "build",
                "body": format!("deploy blocked, token is {secret} — rotate it"),
            }))
            .await;
        assert!(sent.success, "{:?}", sent.error);

        let channel_id = Uuid::parse_str(parse(&sent)["channel_id"].as_str().unwrap()).unwrap();
        add_named_channel_member(&pool, company_id, channel_id, "bob", "alice")
            .await
            .expect("add bob");

        let read = bob
            .execute(json!({ "action": "read", "kind": "named", "name": "build" }))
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
        let scope = company(&pool).await;
        let plain = tool(&pool, "worker-1", &scope);
        let refused = plain
            .execute(json!({ "action": "send", "kind": "broadcast", "name": "all", "body": "hi" }))
            .await;
        assert!(!refused.success);
        assert!(refused.error.unwrap_or_default().contains("broadcast"));

        let granted = tool(&pool, "announcer", &scope).with_broadcast();
        let sent = granted
            .execute(json!({ "action": "send", "kind": "broadcast", "name": "all", "body": "release cut" }))
            .await;
        assert!(sent.success, "{:?}", sent.error);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn knowing_a_named_channel_does_not_self_grant_membership(pool: PgPool) {
        let scope = company(&pool).await;
        let alice = tool(&pool, "alice", &scope);
        let bob = tool(&pool, "bob", &scope);
        let sent = alice
            .execute(
                json!({ "action": "send", "kind": "named", "name": "private", "body": "secret" }),
            )
            .await;
        assert!(sent.success, "{:?}", sent.error);
        let channel_id = Uuid::parse_str(parse(&sent)["channel_id"].as_str().unwrap()).unwrap();

        for attempt in [
            json!({ "action": "read", "kind": "named", "name": "private" }),
            json!({ "action": "send", "kind": "named", "name": "private", "body": "intrude" }),
            json!({ "action": "roster", "kind": "named", "name": "private" }),
        ] {
            let refused = bob.execute(attempt).await;
            assert!(
                !refused.success,
                "named-channel access unexpectedly succeeded"
            );
        }
        let membership: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_members WHERE company_id=$1 AND channel_id=$2 AND principal='bob'",
        )
        .bind(scope.company_id)
        .bind(channel_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(membership, 0, "lookup must not enroll the caller");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn model_scope_fields_cannot_override_constructor_scope(pool: PgPool) {
        let scope_a = company(&pool).await;
        let scope_b = company(&pool).await;
        let alice_a = tool(&pool, "alice", &scope_a);
        let sent = alice_a
            .execute(json!({
                "action": "send",
                "kind": "named",
                "name": "shared",
                "body": "a-only",
                "company_id": scope_b.company_id,
                "task_id": scope_b.task_id,
                "run_id": Uuid::new_v4(),
                "attempt": 99,
            }))
            .await;
        assert!(sent.success);
        let stored: (Uuid, Option<Uuid>, Option<Uuid>, Option<i32>) = sqlx::query_as(
            "SELECT company_id, task_id, run_id, attempt FROM agent_channel_messages WHERE company_id=$1",
        )
        .bind(scope_a.company_id)
        .fetch_one(&pool)
        .await
        .expect("stored scoped message");
        assert_eq!(stored.0, scope_a.company_id);
        assert_eq!(stored.1, Some(scope_a.task_id));
        assert_eq!(stored.2, scope_a.run_id);
        assert_eq!(stored.3, scope_a.attempt);

        // Same channel name in another company stays isolated.
        let alice_b = tool(&pool, "alice", &scope_b);
        let other = alice_b
            .execute(json!({ "action": "read", "kind": "named", "name": "shared" }))
            .await;
        assert!(other.success);
        assert!(parse(&other)["messages"].as_array().unwrap().is_empty());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn task_thread_carries_bead_scope_and_idempotent_resend(pool: PgPool) {
        let scope = company(&pool).await;
        let alice = tool(&pool, "alice", &scope);
        let params = json!({
            "action": "send",
            "kind": "task_thread",
            "bead_id": "hsm-io9",
            "body": "anchors landed",
            "idempotency_key": "send-1",
        });
        let first = alice.execute(params.clone()).await;
        assert!(first.success, "{:?}", first.error);
        assert_eq!(parse(&first)["sent"], true);
        let duplicate = alice.execute(params).await;
        assert!(duplicate.success);
        assert_eq!(parse(&duplicate)["deduplicated"], true);

        let parent_id = parse(&first)["message_id"].as_str().unwrap().to_string();
        let reply = alice
            .execute(json!({
                "action": "send",
                "kind": "task_thread",
                "bead_id": "hsm-io9",
                "body": "reply landed",
                "idempotency_key": "send-2",
                "reply_to_message_id": parent_id,
            }))
            .await;
        assert!(reply.success, "{:?}", reply.error);

        let read = alice
            .execute(json!({ "action": "read", "kind": "task_thread", "bead_id": "hsm-io9" }))
            .await;
        let messages = parse(&read)["messages"].as_array().unwrap().clone();
        assert_eq!(messages.len(), 2, "idempotent resend must not duplicate");
        assert_eq!(messages[0]["bead_id"], "hsm-io9");
        assert_eq!(
            messages[1]["reply_to_message_id"],
            messages[0]["message_id"]
        );
    }
}

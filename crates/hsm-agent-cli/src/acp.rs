//! Sans-IO Agent Client Protocol (ACP) agent-side core — bead
//! `hsm-acp-server-mode-4we`, first slice.
//!
//! Wire shapes follow the public ACP specification v1
//! (<https://agentclientprotocol.com/protocol/overview>, retrieved
//! 2026-07-23): `initialize` (integer `protocolVersion`, capability
//! exchange, MUST echo a supported requested version or reply with the
//! latest supported), `session/new` (`cwd` → `sessionId`),
//! `session/prompt` (content blocks → terminal `stopReason` in
//! `end_turn|max_tokens|max_turn_requests|refusal|cancelled`),
//! `session/update` notifications (`sessionUpdate` variants, here
//! `agent_message_chunk`), and the one-way `session/cancel` notification.
//!
//! Sans-IO by design, matching the MCP protocol core: this state machine
//! validates client JSON-RPC messages and produces response/notification
//! [`serde_json::Value`]s; the embedder owns the byte transport (stdio for
//! editors) and drives the actual turn through the shared runtime session
//! API, so ACP gets the SAME lifecycle, governance scope, and capability
//! checks as every other surface — no privileged side door. A
//! `session/prompt` is therefore split: [`AcpAgent::handle`] returns
//! [`AcpAction::StartPrompt`] for the embedder to run, and the embedder
//! finishes with [`AcpAgent::prompt_response`] (plus any
//! [`AcpAgent::agent_message_chunk`] updates along the way).
//!
//! Capabilities are advertised honestly: text-only prompts (no
//! image/audio/embedded-context), host-gated session loading, and explicit
//! company-principal authentication metadata. Each capability flips on only
//! when the corresponding runtime surface exists.

use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};

/// The one protocol version this agent supports.
pub const ACP_PROTOCOL_VERSION: u64 = 1;

/// Company OS capability scopes understood by the ACP adapter.
///
/// The host constructs [`AcpAuthorization`] only after it has authenticated a
/// company-bound principal through the normal Company OS admission path. The
/// protocol layer merely carries the resulting decision; it never treats a
/// client-supplied scope as authority.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum AcpScope {
    Tasks,
    Tools,
    WorkspaceFiles,
}

impl AcpScope {
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Tasks => "company_os:tasks",
            Self::Tools => "company_os:tools",
            Self::WorkspaceFiles => "company_os:workspace_files",
        }
    }
}

/// ACP method identity carried into Company OS refusal evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcpMethod {
    SessionNew,
    SessionLoad,
    SessionPrompt,
    SessionCancel,
}

impl AcpMethod {
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::SessionNew => "session/new",
            Self::SessionLoad => "session/load",
            Self::SessionPrompt => "session/prompt",
            Self::SessionCancel => "session/cancel",
        }
    }
}

/// Secret-free fact describing a governance refusal at the ACP boundary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcpRefusalFact {
    pub method: AcpMethod,
    pub action: &'static str,
    pub reason: &'static str,
    pub required_scope: Option<AcpScope>,
    pub session_id: Option<String>,
}

impl AcpRefusalFact {
    fn delegation_required(method: AcpMethod, params: &Value, scope: AcpScope) -> Self {
        Self {
            method,
            action: "delegation_refused",
            reason: "delegation_required",
            required_scope: Some(scope),
            session_id: bounded_session_id(params),
        }
    }

    #[must_use]
    pub fn dispatch_refused(
        method: AcpMethod,
        reason: &'static str,
        session_id: Option<String>,
    ) -> Self {
        Self {
            method,
            action: "acp_dispatch_refused",
            reason,
            required_scope: None,
            session_id,
        }
    }

    #[must_use]
    pub fn delegation_refused(
        method: AcpMethod,
        reason: &'static str,
        session_id: Option<String>,
    ) -> Self {
        Self {
            method,
            action: "delegation_refused",
            reason,
            required_scope: None,
            session_id,
        }
    }
}

/// Authority already verified by the embedding host.
///
/// This object deliberately has no token field. Secrets stay in the host's
/// authenticated transport and never enter ACP state, receipts, or process
/// arguments. An empty authorization is the default, so an accidentally
/// unconfigured adapter cannot open an agent session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcpAuthorization {
    company_id: String,
    principal: String,
    scopes: BTreeSet<AcpScope>,
}

impl AcpAuthorization {
    /// Creates an authorization result for a host that has already verified
    /// the principal and its company-scoped delegations.
    pub fn verified(
        company_id: impl Into<String>,
        principal: impl Into<String>,
        scopes: impl IntoIterator<Item = AcpScope>,
    ) -> Result<Self, String> {
        let company_id = company_id.into();
        let principal = principal.into();
        if company_id.trim().is_empty() || principal.trim().is_empty() {
            return Err("verified ACP authorization requires company and principal".into());
        }
        Ok(Self {
            company_id,
            principal,
            scopes: scopes.into_iter().collect(),
        })
    }

    /// A safe default for an adapter that has not completed host admission.
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            company_id: String::new(),
            principal: String::new(),
            scopes: BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn company_id(&self) -> &str {
        &self.company_id
    }

    #[must_use]
    pub fn principal(&self) -> &str {
        &self.principal
    }

    pub fn scopes(&self) -> impl Iterator<Item = AcpScope> + '_ {
        self.scopes.iter().copied()
    }

    #[must_use]
    pub fn allows(&self, scope: AcpScope) -> bool {
        self.scopes.contains(&scope)
    }
}

/// Terminal outcome of one prompt turn (spec `stopReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcpStopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

impl AcpStopReason {
    fn wire(self) -> &'static str {
        match self {
            Self::EndTurn => "end_turn",
            Self::MaxTokens => "max_tokens",
            Self::MaxTurnRequests => "max_turn_requests",
            Self::Refusal => "refusal",
            Self::Cancelled => "cancelled",
        }
    }
}

/// What the embedder must do after handling one client message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AcpAction {
    /// Send this JSON-RPC response back to the client.
    Respond(Value),
    /// Record this governance refusal at the host boundary, then preserve the
    /// exact ACP protocol behavior in `protocol`. Notifications such as
    /// unauthorized cancel remain frame-silent with `None`.
    Refused {
        protocol: Option<Value>,
        refusal: AcpRefusalFact,
    },
    /// Run a prompt turn through the shared runtime session API, then call
    /// [`AcpAgent::prompt_response`] with the request id and outcome.
    StartPrompt {
        request_id: Value,
        session_id: String,
        governance_scope: AcpScope,
        /// Concatenated text of the prompt's text blocks, in order.
        prompt_text: String,
        /// The session's working directory from `session/new`.
        cwd: String,
        /// Durable checkpoint identity for a host-loaded session.
        resume: Option<AcpResumeBinding>,
    },
    /// Ask the authenticated host to load and consume-once claim a durable
    /// checkpoint. The host calls [`AcpAgent::session_loaded`] only after the
    /// resume store validates the checkpoint and grants this consumer.
    LoadSession {
        request_id: Value,
        session_id: String,
        cwd: String,
        governance_scope: AcpScope,
        consumer_id: String,
    },
    /// Cancel the in-flight prompt for this session (a notification; no
    /// response is sent). The embedder finishes the turn with the
    /// `Cancelled` stop reason.
    CancelPrompt { session_id: String },
    /// A notification that requires no action (e.g. cancel for an idle
    /// session — the spec makes cancel fire-and-forget).
    None,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcpResumeBinding {
    pub generation: u64,
    pub checkpoint_digest: String,
}

struct SessionState {
    cwd: String,
    governance_scope: AcpScope,
    prompt_in_flight: bool,
    resume: Option<AcpResumeBinding>,
}

struct PendingLoad {
    request_id: Value,
    cwd: String,
}

/// Agent-side ACP state machine over one client connection.
pub struct AcpAgent {
    agent_name: String,
    agent_version: String,
    initialized: bool,
    authorization: AcpAuthorization,
    sessions: HashMap<String, SessionState>,
    pending_loads: HashMap<String, PendingLoad>,
    session_loading: bool,
}

impl AcpAgent {
    #[must_use]
    pub fn new(agent_name: impl Into<String>, agent_version: impl Into<String>) -> Self {
        Self::with_authorization(agent_name, agent_version, AcpAuthorization::deny_all())
    }

    /// Builds an ACP agent with host-verified, company-scoped authority.
    #[must_use]
    pub fn with_authorization(
        agent_name: impl Into<String>,
        agent_version: impl Into<String>,
        authorization: AcpAuthorization,
    ) -> Self {
        Self {
            agent_name: agent_name.into(),
            agent_version: agent_version.into(),
            initialized: false,
            authorization,
            sessions: HashMap::new(),
            pending_loads: HashMap::new(),
            session_loading: false,
        }
    }

    /// Advertises and accepts `session/load` only when the embedding host has
    /// a durable resume store and consume-once admission implementation.
    #[must_use]
    pub fn with_session_loading(mut self, enabled: bool) -> Self {
        self.session_loading = enabled;
        self
    }

    #[must_use]
    pub fn authorization(&self) -> &AcpAuthorization {
        &self.authorization
    }

    /// Handles one client JSON-RPC message. Every malformed or out-of-order
    /// message yields a well-formed JSON-RPC error response (never a panic,
    /// never silence for a request).
    ///
    /// `mint_session_id` supplies new session identities so this core stays
    /// deterministic and sans-IO.
    pub fn handle(
        &mut self,
        message: &Value,
        mint_session_id: impl FnOnce() -> String,
    ) -> AcpAction {
        let Some(object) = message.as_object() else {
            return AcpAction::Respond(error_response(
                Value::Null,
                -32600,
                "message is not a JSON-RPC object",
            ));
        };
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return AcpAction::Respond(error_response(
                object.get("id").cloned().unwrap_or(Value::Null),
                -32600,
                "message is not JSON-RPC 2.0",
            ));
        }
        let method = object.get("method").and_then(Value::as_str).unwrap_or("");
        let id = object.get("id").cloned();
        let params = object.get("params").cloned().unwrap_or(Value::Null);

        match (method, id) {
            ("initialize", Some(id)) => self.initialize(id, &params),
            ("session/new", Some(id)) => self.session_new(id, &params, mint_session_id),
            ("session/load", Some(id)) if self.session_loading => self.session_load(id, &params),
            ("session/prompt", Some(id)) => self.session_prompt(id, &params),
            ("session/cancel", None) => self.session_cancel(&params),
            (_, Some(id)) => AcpAction::Respond(error_response(
                id,
                -32601,
                &format!("method {method} is not supported"),
            )),
            // Unknown notifications are ignored per JSON-RPC.
            (_, None) => AcpAction::None,
        }
    }

    fn initialize(&mut self, id: Value, params: &Value) -> AcpAction {
        let Some(requested) = params.get("protocolVersion").and_then(Value::as_u64) else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "initialize requires an integer protocolVersion",
            ));
        };
        // Spec rule: echo the requested version when supported, otherwise
        // reply with the latest supported version (the client then decides
        // whether to continue).
        let negotiated = if requested == ACP_PROTOCOL_VERSION {
            requested
        } else {
            ACP_PROTOCOL_VERSION
        };
        self.initialized = true;
        AcpAction::Respond(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": negotiated,
                "agentCapabilities": {
                    "loadSession": self.session_loading,
                    "promptCapabilities": {
                        "image": false,
                        "audio": false,
                        "embeddedContext": false,
                    },
                },
                "agentInfo": {
                    "name": self.agent_name,
                    "version": self.agent_version,
                },
                "authMethods": ["company_principal_token"],
                "_hsm": {
                    "companyId": self.authorization.company_id,
                    "principal": self.authorization.principal,
                    "scopes": self.authorization.scopes().map(AcpScope::slug).collect::<Vec<_>>(),
                },
            },
        }))
    }

    fn session_new(
        &mut self,
        id: Value,
        params: &Value,
        mint_session_id: impl FnOnce() -> String,
    ) -> AcpAction {
        if !self.initialized {
            return AcpAction::Respond(error_response(id, -32002, "session/new before initialize"));
        }
        if !self.authorization.allows(AcpScope::Tasks) {
            return AcpAction::Refused {
                protocol: Some(authorization_error(id, AcpScope::Tasks)),
                refusal: AcpRefusalFact::delegation_required(
                    AcpMethod::SessionNew,
                    params,
                    AcpScope::Tasks,
                ),
            };
        }
        let Some(cwd) = params
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/new requires a non-empty cwd",
            ));
        };
        let session_id = mint_session_id();
        self.sessions.insert(
            session_id.clone(),
            SessionState {
                cwd: cwd.to_owned(),
                governance_scope: AcpScope::Tasks,
                prompt_in_flight: false,
                resume: None,
            },
        );
        AcpAction::Respond(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "sessionId": session_id },
        }))
    }

    fn session_load(&mut self, id: Value, params: &Value) -> AcpAction {
        if !self.initialized {
            return AcpAction::Respond(error_response(
                id,
                -32002,
                "session/load before initialize",
            ));
        }
        if !self.authorization.allows(AcpScope::Tasks) {
            return AcpAction::Refused {
                protocol: Some(authorization_error(id, AcpScope::Tasks)),
                refusal: AcpRefusalFact::delegation_required(
                    AcpMethod::SessionLoad,
                    params,
                    AcpScope::Tasks,
                ),
            };
        }
        let Some(session_id) = params
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 256)
        else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/load requires a bounded non-empty sessionId",
            ));
        };
        let Some(cwd) = params
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 4096)
        else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/load requires a bounded non-empty cwd",
            ));
        };
        if self.sessions.contains_key(session_id) || self.pending_loads.contains_key(session_id) {
            return AcpAction::Respond(error_response(
                id,
                -32002,
                "session is already loaded or loading",
            ));
        }
        self.pending_loads.insert(
            session_id.to_owned(),
            PendingLoad {
                request_id: id.clone(),
                cwd: cwd.to_owned(),
            },
        );
        AcpAction::LoadSession {
            request_id: id,
            session_id: session_id.to_owned(),
            cwd: cwd.to_owned(),
            governance_scope: AcpScope::Tasks,
            consumer_id: self.authorization.principal.clone(),
        }
    }

    /// Finishes a host-verified `session/load` action and binds the durable
    /// checkpoint generation to future prompt actions on this connection.
    pub fn session_loaded(
        &mut self,
        request_id: Value,
        session_id: &str,
        cwd: &str,
        generation: u64,
        checkpoint_digest: &str,
    ) -> Result<Value, String> {
        let valid_digest = checkpoint_digest
            .strip_prefix("sha256:")
            .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        if generation == 0 || !valid_digest {
            return Err("loaded ACP checkpoint has invalid generation or digest".into());
        }
        let Some(pending) = self.pending_loads.get(session_id) else {
            return Err("session_loaded has no matching pending load".into());
        };
        if pending.request_id != request_id || pending.cwd != cwd {
            return Err("session_loaded contradicts the pending load identity".into());
        }
        self.pending_loads.remove(session_id);
        self.sessions.insert(
            session_id.to_owned(),
            SessionState {
                cwd: cwd.to_owned(),
                governance_scope: AcpScope::Tasks,
                prompt_in_flight: false,
                resume: Some(AcpResumeBinding {
                    generation,
                    checkpoint_digest: checkpoint_digest.to_owned(),
                }),
            },
        );
        Ok(json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {
                "sessionId": session_id,
                "_hsm": {
                    "generation": generation,
                    "checkpointDigest": checkpoint_digest,
                },
            },
        }))
    }

    /// Clears a matching pending load after the host rejects checkpoint
    /// admission, allowing the client to correct the request and retry.
    pub fn session_load_failed(
        &mut self,
        request_id: Value,
        session_id: &str,
        message: &str,
    ) -> Value {
        if self
            .pending_loads
            .get(session_id)
            .is_some_and(|pending| pending.request_id == request_id)
        {
            self.pending_loads.remove(session_id);
        }
        error_response(request_id, -32005, message)
    }

    /// Advances the in-memory ACP binding only after the durable store has
    /// committed the successful terminal turn.
    pub fn session_checkpointed(
        &mut self,
        session_id: &str,
        binding: AcpResumeBinding,
    ) -> Result<(), String> {
        let session = self
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| "checkpointed ACP session is unknown".to_owned())?;
        session.resume = Some(binding);
        Ok(())
    }

    /// Removes a session whose runtime worker could not be constructed after
    /// the sans-I/O state machine admitted `session/new`.
    pub fn discard_session(&mut self, session_id: &str) {
        self.sessions.remove(session_id);
        self.pending_loads.remove(session_id);
    }

    fn session_prompt(&mut self, id: Value, params: &Value) -> AcpAction {
        if !self.initialized {
            return AcpAction::Respond(error_response(
                id,
                -32002,
                "session/prompt before initialize",
            ));
        }
        if !self.authorization.allows(AcpScope::Tasks) {
            return AcpAction::Refused {
                protocol: Some(authorization_error(id, AcpScope::Tasks)),
                refusal: AcpRefusalFact::delegation_required(
                    AcpMethod::SessionPrompt,
                    params,
                    AcpScope::Tasks,
                ),
            };
        }
        let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/prompt requires a sessionId",
            ));
        };
        let Some(session) = self.sessions.get_mut(session_id) else {
            return AcpAction::Respond(error_response(
                id,
                -32002,
                &format!("unknown session {session_id}"),
            ));
        };
        if session.prompt_in_flight {
            return AcpAction::Respond(error_response(
                id,
                -32002,
                "a prompt is already in flight for this session",
            ));
        }
        let Some(blocks) = params.get("prompt").and_then(Value::as_array) else {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/prompt requires a prompt content-block array",
            ));
        };
        let prompt_text = blocks
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        if prompt_text.trim().is_empty() {
            return AcpAction::Respond(error_response(
                id,
                -32602,
                "session/prompt carried no non-empty text content blocks",
            ));
        }
        session.prompt_in_flight = true;
        AcpAction::StartPrompt {
            request_id: id,
            session_id: session_id.to_owned(),
            governance_scope: session.governance_scope,
            prompt_text,
            cwd: session.cwd.clone(),
            resume: session.resume.clone(),
        }
    }

    fn session_cancel(&mut self, params: &Value) -> AcpAction {
        if !self.authorization.allows(AcpScope::Tasks) {
            // `session/cancel` is a notification. Refusing it without a
            // response is the JSON-RPC-safe fail-closed behaviour.
            return AcpAction::Refused {
                protocol: None,
                refusal: AcpRefusalFact::delegation_required(
                    AcpMethod::SessionCancel,
                    params,
                    AcpScope::Tasks,
                ),
            };
        }
        let Some(session_id) = params.get("sessionId").and_then(Value::as_str) else {
            return AcpAction::None;
        };
        match self.sessions.get(session_id) {
            Some(session) if session.prompt_in_flight => AcpAction::CancelPrompt {
                session_id: session_id.to_owned(),
            },
            // Fire-and-forget: cancel for idle/unknown sessions is a no-op.
            _ => AcpAction::None,
        }
    }

    /// A `session/update` notification streaming one agent message chunk.
    #[must_use]
    pub fn agent_message_chunk(&self, session_id: &str, text: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": { "type": "text", "text": text },
                },
            },
        })
    }

    /// Additive Company OS viewport event carried over ACP. The event has
    /// already been sanitized by the authenticated host/runtime boundary;
    /// clients that do not understand the extension safely ignore it.
    #[must_use]
    pub fn company_os_event(&self, session_id: &str, event: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "company_os_event",
                    "event": event,
                    "_meta": { "schema": "company_os.viewport_event.v1" },
                },
            },
        })
    }

    /// The terminal response for a prompt started by
    /// [`AcpAction::StartPrompt`]; clears the in-flight state.
    pub fn prompt_response(
        &mut self,
        request_id: Value,
        session_id: &str,
        stop_reason: AcpStopReason,
    ) -> Value {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.prompt_in_flight = false;
        }
        json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": { "stopReason": stop_reason.wire() },
        })
    }

    /// A failed provider/runtime turn. Unlike a model-authored refusal, this
    /// preserves the sanitized operational reason for the ACP client.
    pub fn prompt_error(&mut self, request_id: Value, session_id: &str, message: &str) -> Value {
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.prompt_in_flight = false;
        }
        error_response(request_id, -32004, message)
    }
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn authorization_error(id: Value, scope: AcpScope) -> Value {
    error_response(
        id,
        -32003,
        &format!(
            "authorization required: verified principal lacks required scope {}",
            scope.slug()
        ),
    )
}

fn bounded_session_id(params: &Value) -> Option<String> {
    params
        .get("sessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|session_id| !session_id.is_empty() && session_id.len() <= 256)
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authorized_agent() -> AcpAgent {
        AcpAgent::with_authorization(
            "hsm-agent",
            "0.1.0",
            AcpAuthorization::verified(
                "company-test",
                "agent-test",
                [AcpScope::Tasks, AcpScope::Tools, AcpScope::WorkspaceFiles],
            )
            .unwrap(),
        )
    }

    fn initialized() -> AcpAgent {
        let mut agent = authorized_agent();
        agent.handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                    "params": {"protocolVersion": ACP_PROTOCOL_VERSION,
                               "clientCapabilities": {}}}),
            || unreachable!("initialize mints no session"),
        );
        agent
    }

    fn with_session() -> (AcpAgent, String) {
        let mut agent = initialized();
        let action = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "session/new",
                    "params": {"cwd": "/workspace"}}),
            || "sess-1".to_owned(),
        );
        let AcpAction::Respond(response) = action else {
            panic!("session/new must respond");
        };
        let session_id = response["result"]["sessionId"].as_str().unwrap().to_owned();
        (agent, session_id)
    }

    #[test]
    fn initialize_echoes_a_supported_version_and_advertises_honest_capabilities() {
        let mut agent = authorized_agent();
        let AcpAction::Respond(response) = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                    "params": {"protocolVersion": 1}}),
            || unreachable!(),
        ) else {
            panic!("initialize must respond");
        };
        assert_eq!(response["result"]["protocolVersion"], 1);
        let capabilities = &response["result"]["agentCapabilities"];
        assert_eq!(capabilities["loadSession"], false);
        assert_eq!(capabilities["promptCapabilities"]["image"], false);
        assert_eq!(
            response["result"]["authMethods"],
            json!(["company_principal_token"])
        );
        assert_eq!(response["result"]["_hsm"]["companyId"], "company-test");
    }

    #[test]
    fn session_loading_is_advertised_only_when_the_host_enables_resume_authority() {
        let mut disabled = authorized_agent();
        let AcpAction::Respond(disabled_response) = disabled.handle(
            &json!({"jsonrpc":"2.0","id":0,"method":"initialize",
                    "params":{"protocolVersion":1}}),
            || unreachable!(),
        ) else {
            panic!("initialize must respond");
        };
        assert_eq!(
            disabled_response["result"]["agentCapabilities"]["loadSession"],
            false
        );

        let mut enabled = authorized_agent().with_session_loading(true);
        let AcpAction::Respond(enabled_response) = enabled.handle(
            &json!({"jsonrpc":"2.0","id":0,"method":"initialize",
                    "params":{"protocolVersion":1}}),
            || unreachable!(),
        ) else {
            panic!("initialize must respond");
        };
        assert_eq!(
            enabled_response["result"]["agentCapabilities"]["loadSession"],
            true
        );
    }

    #[test]
    fn session_load_is_an_authenticated_host_action_and_binds_resume_identity() {
        let mut agent = authorized_agent().with_session_loading(true);
        let _ = agent.handle(
            &json!({"jsonrpc":"2.0","id":0,"method":"initialize",
                    "params":{"protocolVersion":1}}),
            || unreachable!(),
        );
        let action = agent.handle(
            &json!({"jsonrpc":"2.0","id":1,"method":"session/load",
                    "params":{"sessionId":"session-a","cwd":"/workspace"}}),
            || unreachable!("loading preserves the durable session id"),
        );
        assert_eq!(
            action,
            AcpAction::LoadSession {
                request_id: json!(1),
                session_id: "session-a".into(),
                cwd: "/workspace".into(),
                governance_scope: AcpScope::Tasks,
                consumer_id: "agent-test".into(),
            }
        );

        let response = agent
            .session_loaded(
                json!(1),
                "session-a",
                "/workspace",
                3,
                &format!("sha256:{}", "a".repeat(64)),
            )
            .expect("host-verified checkpoint binds the session");
        assert_eq!(response["result"]["sessionId"], "session-a");
        assert_eq!(response["result"]["_hsm"]["generation"], 3);

        let prompt = agent.handle(
            &json!({"jsonrpc":"2.0","id":2,"method":"session/prompt",
                    "params":{"sessionId":"session-a",
                              "prompt":[{"type":"text","text":"continue"}]}}),
            || unreachable!(),
        );
        let AcpAction::StartPrompt { resume, .. } = prompt else {
            panic!("loaded session must accept a prompt");
        };
        assert_eq!(resume.unwrap().generation, 3);
    }

    #[test]
    fn an_unsupported_version_gets_the_latest_supported_not_an_error() {
        let mut agent = authorized_agent();
        let AcpAction::Respond(response) = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                    "params": {"protocolVersion": 99}}),
            || unreachable!(),
        ) else {
            panic!("initialize must respond");
        };
        // Spec: reply with the latest supported version; the client decides.
        assert_eq!(response["result"]["protocolVersion"], ACP_PROTOCOL_VERSION);
    }

    #[test]
    fn the_prompt_lifecycle_splits_into_start_updates_and_terminal() {
        let (mut agent, session_id) = with_session();
        let action = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt",
                    "params": {"sessionId": session_id,
                               "prompt": [{"type": "text", "text": "hello"},
                                          {"type": "resource",
                                           "resource": {"uri": "file:///x"}},
                                          {"type": "text", "text": "world"}]}}),
            || unreachable!(),
        );
        let AcpAction::StartPrompt {
            request_id,
            session_id,
            governance_scope: _,
            prompt_text,
            cwd,
            ..
        } = action
        else {
            panic!("a valid prompt must start a turn, got {action:?}");
        };
        assert_eq!(prompt_text, "hello\nworld", "text blocks joined in order");
        assert_eq!(cwd, "/workspace");

        let chunk = agent.agent_message_chunk(&session_id, "thinking…");
        assert_eq!(chunk["method"], "session/update");
        assert_eq!(
            chunk["params"]["update"]["sessionUpdate"],
            "agent_message_chunk"
        );

        let trace = agent.company_os_event(
            &session_id,
            json!({"type":"trace","label":"Checking evidence"}),
        );
        assert_eq!(
            trace["params"]["update"]["sessionUpdate"],
            "company_os_event"
        );
        assert_eq!(
            trace["params"]["update"]["_meta"]["schema"],
            "company_os.viewport_event.v1"
        );
        assert_eq!(chunk["params"]["update"]["content"]["type"], "text");

        let terminal = agent.prompt_response(request_id, &session_id, AcpStopReason::EndTurn);
        assert_eq!(terminal["result"]["stopReason"], "end_turn");
        assert_eq!(terminal["id"], 2);
    }

    #[test]
    fn one_prompt_in_flight_per_session_and_unknown_sessions_are_refused() {
        let (mut agent, session_id) = with_session();
        let prompt = json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt",
                            "params": {"sessionId": session_id,
                                       "prompt": [{"type": "text", "text": "go"}]}});
        assert!(matches!(
            agent.handle(&prompt, || unreachable!()),
            AcpAction::StartPrompt { .. }
        ));
        let AcpAction::Respond(second) = agent.handle(&prompt, || unreachable!()) else {
            panic!("a second prompt must be refused");
        };
        assert_eq!(second["error"]["code"], -32002);

        let AcpAction::Respond(unknown) = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
                    "params": {"sessionId": "nope",
                               "prompt": [{"type": "text", "text": "go"}]}}),
            || unreachable!(),
        ) else {
            panic!("unknown session must be refused");
        };
        assert_eq!(unknown["error"]["code"], -32002);
    }

    #[test]
    fn cancel_is_fire_and_forget_and_finishes_with_the_cancelled_stop_reason() {
        let (mut agent, session_id) = with_session();
        // Cancel while idle: a no-op notification.
        assert_eq!(
            agent.handle(
                &json!({"jsonrpc": "2.0", "method": "session/cancel",
                        "params": {"sessionId": session_id}}),
                || unreachable!(),
            ),
            AcpAction::None
        );
        let AcpAction::StartPrompt { request_id, .. } = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt",
                    "params": {"sessionId": session_id,
                               "prompt": [{"type": "text", "text": "go"}]}}),
            || unreachable!(),
        ) else {
            panic!("prompt must start");
        };
        assert_eq!(
            agent.handle(
                &json!({"jsonrpc": "2.0", "method": "session/cancel",
                        "params": {"sessionId": session_id}}),
                || unreachable!(),
            ),
            AcpAction::CancelPrompt {
                session_id: session_id.clone()
            }
        );
        let terminal = agent.prompt_response(request_id, &session_id, AcpStopReason::Cancelled);
        assert_eq!(terminal["result"]["stopReason"], "cancelled");
        // The session is reusable after the cancelled turn settles.
        assert!(matches!(
            agent.handle(
                &json!({"jsonrpc": "2.0", "id": 4, "method": "session/prompt",
                        "params": {"sessionId": session_id,
                                   "prompt": [{"type": "text", "text": "again"}]}}),
                || unreachable!(),
            ),
            AcpAction::StartPrompt { .. }
        ));
    }

    #[test]
    fn ordering_unknown_methods_and_malformed_messages_yield_jsonrpc_errors() {
        let mut agent = authorized_agent();
        // session/new before initialize.
        let AcpAction::Respond(early) = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "session/new",
                    "params": {"cwd": "/w"}}),
            || "sess-x".to_owned(),
        ) else {
            panic!("must respond");
        };
        assert_eq!(early["error"]["code"], -32002);

        let mut agent = initialized();
        let AcpAction::Respond(unknown) = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 9, "method": "session/load", "params": {}}),
            || unreachable!(),
        ) else {
            panic!("must respond");
        };
        assert_eq!(unknown["error"]["code"], -32601);

        let AcpAction::Respond(malformed) =
            agent.handle(&json!("not an object"), || unreachable!())
        else {
            panic!("must respond");
        };
        assert_eq!(malformed["error"]["code"], -32600);
        // Unknown notification: ignored.
        assert_eq!(
            agent.handle(
                &json!({"jsonrpc": "2.0", "method": "something/else", "params": {}}),
                || unreachable!(),
            ),
            AcpAction::None
        );
    }

    #[test]
    fn an_unconfigured_adapter_denies_session_authority() {
        let mut agent = AcpAgent::new("hsm-agent", "0.1.0");
        let _ = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                    "params": {"protocolVersion": ACP_PROTOCOL_VERSION}}),
            || unreachable!(),
        );
        let AcpAction::Refused {
            protocol: Some(response),
            refusal,
        } = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "session/new",
                    "params": {"cwd": "/workspace"}}),
            || unreachable!(),
        )
        else {
            panic!("unauthorized session must produce a response");
        };
        assert_eq!(response["error"]["code"], -32003);
        assert!(response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("company_os:tasks"));
        assert_eq!(refusal.method, AcpMethod::SessionNew);
        assert_eq!(refusal.reason, "delegation_required");
    }

    #[test]
    fn a_prompt_action_carries_the_verified_session_scope() {
        let (mut agent, session_id) = with_session();
        let AcpAction::StartPrompt {
            governance_scope, ..
        } = agent.handle(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt",
                    "params": {"sessionId": session_id,
                               "prompt": [{"type": "text", "text": "go"}]}}),
            || unreachable!(),
        )
        else {
            panic!("prompt must be admitted");
        };
        assert_eq!(governance_scope, AcpScope::Tasks);
    }
}

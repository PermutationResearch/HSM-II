//! Headless streaming-JSON adapter over the canonical agent lifecycle.

use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use hsm_agent_core::{
    AgentError, AgentEvent, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_provider_http::{
    AnthropicConfig, AnthropicModel, HttpModel, LocalHttpConfig, LocalHttpModel,
    OpenAiCompatibleConfig, OpenAiCompatibleModel, ProviderAcceptedEvidence,
    ProviderDispatchJournal, ProviderFinishEvidence, ProviderIntentEvidence,
};
use hsm_agent_runtime::resume::{
    CheckpointError, CompactionCheckpoint, PrincipalScope, ResumeClaim, ResumeClaimError,
    ResumeStore, ResumeStoreError, SessionCheckpoint, WorkspaceFingerprint,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use hsm_agent_transport::ReplayOverrides;
use hsm_agent_transport::{
    DurableTurnCursor, EventDetail, ProviderResumeState, ProviderTurnExecutor, RecoveryCapability,
    ReplayProvider, ReplayRecording,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};

mod compression;
pub mod host_handoff;
mod mcp_bridge;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, clap::ValueEnum)]
pub enum ProviderProtocol {
    #[default]
    OpenAiCompatible,
    Anthropic,
    LocalHttp,
}

#[derive(Clone, Debug)]
pub struct HeadlessConfig {
    pub provider_protocol: ProviderProtocol,
    pub provider_base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub request_timeout: Duration,
    pub max_attempts: u32,
    pub system_prompt: Option<String>,
    /// Optional caller-owned append-only provider evidence journal. The
    /// minimal path does not create or touch one unless this is explicitly
    /// supplied. When present, a repeated session id restores its turn
    /// high-water mark instead of reusing an earlier provider operation key.
    pub journal_path: Option<PathBuf>,
    /// Optional immutable host-model authority snapshot. When present it is
    /// copied into provider evidence and streaming event receipts; the
    /// adapter never invents one from a model string alone.
    pub host_model_binding: Option<serde_json::Value>,
}

/// Configuration for the persistent ACP stdio server.
#[derive(Clone, Debug)]
pub struct AcpServerConfig {
    pub runtime: HeadlessConfig,
    pub authorization: acp::AcpAuthorization,
    pub agent_name: String,
    pub agent_version: String,
    /// Optional host-owned durable resume authority. Session loading is not
    /// advertised unless this complete authority is present.
    pub resume_authority: Option<AcpResumeAuthority>,
    /// Host-owned durable Company OS refusal recorder. Recording is
    /// best-effort evidence detached from the JSON-RPC response path: a slow
    /// or failing recorder never delays, changes, or suppresses the refusal.
    pub refusal_recorder: Option<Arc<dyn AcpRefusalRecorder>>,
}

#[async_trait::async_trait]
pub trait AcpRefusalRecorder: std::fmt::Debug + Send + Sync {
    async fn record(
        &self,
        authorization: &acp::AcpAuthorization,
        refusal: &acp::AcpRefusalFact,
    ) -> anyhow::Result<()>;
}

#[derive(Debug, thiserror::Error)]
enum AcpLoadPreparationError {
    #[error("resume store failed while loading the checkpoint: {0}")]
    Store(#[from] ResumeStoreError),
    #[error("resume checkpoint {session_id:?} does not exist")]
    CheckpointNotFound { session_id: String },
    #[error("{0}")]
    WorkspaceMismatch(String),
    #[error("resume checkpoint principal scope does not match host authority")]
    PrincipalScopeMismatch,
    #[error("resume checkpoint policy digest does not match host authority")]
    PolicyMismatch,
    #[error("resume checkpoint contains an effect requiring reconciliation")]
    ReconciliationRequired,
    #[error("resume checkpoint is invalid: {0}")]
    InvalidCheckpoint(CheckpointError),
    #[error("resume runtime preparation failed: {0}")]
    Runtime(anyhow::Error),
    #[error("resume claim was refused: {0}")]
    Claim(#[from] ResumeClaimError),
}

impl AcpLoadPreparationError {
    fn refusal_reason(&self) -> Option<&'static str> {
        match self {
            Self::CheckpointNotFound { .. } => Some("resume_checkpoint_not_found"),
            Self::WorkspaceMismatch(_) => Some("resume_workspace_mismatch"),
            Self::PrincipalScopeMismatch => Some("resume_principal_scope_mismatch"),
            Self::PolicyMismatch => Some("resume_policy_mismatch"),
            Self::ReconciliationRequired => Some("resume_reconciliation_required"),
            Self::Claim(ResumeClaimError::StoreUnavailable) => None,
            Self::Claim(error) => Some(resume_claim_refusal_reason(error)),
            Self::Store(_) | Self::InvalidCheckpoint(_) | Self::Runtime(_) => None,
        }
    }
}

#[derive(Clone)]
pub struct AcpResumeAuthority {
    store: Arc<dyn ResumeStore>,
    workspace_root: PathBuf,
    workspace: WorkspaceFingerprint,
    policy_digest: String,
}

impl std::fmt::Debug for AcpResumeAuthority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AcpResumeAuthority")
            .field("store", &"<durable resume store>")
            .field("workspace_root", &self.workspace_root)
            .field("workspace", &self.workspace)
            .field("policy_digest", &self.policy_digest)
            .finish()
    }
}

impl AcpResumeAuthority {
    pub fn new(
        store: Arc<dyn ResumeStore>,
        workspace_root: impl AsRef<Path>,
        workspace: WorkspaceFingerprint,
        policy_digest: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let workspace_root = std::fs::canonicalize(workspace_root.as_ref()).map_err(|error| {
            anyhow::anyhow!(
                "trusted ACP workspace root {} is unavailable: {error}",
                workspace_root.as_ref().display()
            )
        })?;
        let policy_digest = policy_digest.into();
        SessionCheckpoint::new(
            "acp-resume-authority-validation",
            Vec::new(),
            0,
            workspace.clone(),
            PrincipalScope {
                company_id: "authority-validation".into(),
                principal: "authority-validation".into(),
                capabilities: vec![acp::AcpScope::Tasks.slug().into()],
            },
            policy_digest.clone(),
            empty_compaction(0),
            Vec::new(),
        )
        .map_err(|error| anyhow::anyhow!("invalid ACP resume authority: {error}"))?;
        Ok(Self {
            store,
            workspace_root,
            workspace,
            policy_digest,
        })
    }

    fn principal_scope(&self, authorization: &acp::AcpAuthorization) -> PrincipalScope {
        PrincipalScope {
            company_id: authorization.company_id().to_owned(),
            principal: authorization.principal().to_owned(),
            capabilities: authorization
                .scopes()
                .map(|scope| scope.slug().to_owned())
                .collect(),
        }
    }

    fn validate_loaded_checkpoint(
        &self,
        checkpoint: &SessionCheckpoint,
        authorization: &acp::AcpAuthorization,
        cwd: &str,
    ) -> Result<(), AcpLoadPreparationError> {
        self.validate_cwd(cwd)
            .map_err(|error| AcpLoadPreparationError::WorkspaceMismatch(error.to_string()))?;
        if checkpoint.workspace != self.workspace {
            return Err(AcpLoadPreparationError::WorkspaceMismatch(
                "resume checkpoint workspace fingerprint does not match host authority".into(),
            ));
        }
        let mut expected_principal = self.principal_scope(authorization);
        expected_principal.capabilities.sort();
        if checkpoint.principal_scope != expected_principal {
            return Err(AcpLoadPreparationError::PrincipalScopeMismatch);
        }
        if checkpoint.policy_digest != self.policy_digest {
            return Err(AcpLoadPreparationError::PolicyMismatch);
        }
        if checkpoint
            .recovery_plan()
            .map_err(AcpLoadPreparationError::InvalidCheckpoint)?
            .blocked_on_reconciliation
        {
            return Err(AcpLoadPreparationError::ReconciliationRequired);
        }
        Ok(())
    }

    fn validate_cwd(&self, cwd: &str) -> anyhow::Result<()> {
        let cwd = std::fs::canonicalize(cwd)
            .map_err(|error| anyhow::anyhow!("requested ACP workspace is unavailable: {error}"))?;
        if cwd != self.workspace_root {
            anyhow::bail!("requested ACP workspace does not match trusted resume authority");
        }
        Ok(())
    }
}

const EMPTY_SHA256: &str =
    "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn empty_compaction(item_count: usize) -> CompactionCheckpoint {
    CompactionCheckpoint {
        generation: 0,
        source_item_count: item_count,
        retained_item_count: item_count,
        dropped_digest: EMPTY_SHA256.into(),
        recall_artifacts: Vec::new(),
    }
}

const HOST_MODEL_BINDING_SCHEMA_V1: &str = "hsm.company_os.host_model_binding.v1";

/// Validate the non-secret host authority snapshot before any provider client
/// or journal is initialized.  The CLI crate intentionally keeps this as JSON
/// rather than depending on the full Company OS crate, but it enforces the
/// same immutable shape and source/authority pairings.
pub fn validate_host_model_binding<'a>(
    binding: Option<&'a Value>,
    expected_model: Option<&str>,
) -> anyhow::Result<&'a Value> {
    let binding = binding.ok_or_else(|| {
        anyhow::anyhow!("host_model_binding is required; a raw model name is not model authority")
    })?;
    let object = binding
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("host_model_binding must be a JSON object"))?;
    let required = [
        "schema",
        "provider",
        "model",
        "source",
        "attestation",
        "fallback_policy",
        "effective_model",
    ];
    if required.iter().any(|key| !object.contains_key(*key)) {
        anyhow::bail!("host_model_binding is incomplete; required authority fields are missing");
    }
    if object.get("schema").and_then(Value::as_str) != Some(HOST_MODEL_BINDING_SCHEMA_V1) {
        anyhow::bail!("host_model_binding schema is unsupported");
    }
    let token = |name: &str| -> anyhow::Result<&str> {
        let value = object
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("host_model_binding {name} must be a string"))?;
        let trimmed = value.trim();
        if trimmed.is_empty()
            || trimmed.len() > 256
            || trimmed.chars().any(char::is_whitespace)
            || trimmed.chars().any(char::is_control)
        {
            anyhow::bail!("host_model_binding {name} is invalid");
        }
        Ok(trimmed)
    };
    let provider = token("provider")?.to_ascii_lowercase();
    let model = token("model")?;
    let source = token("source")?;
    let fallback_policy = token("fallback_policy")?;
    let effective_model = token("effective_model")?;
    let attestation = object
        .get("attestation")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("host_model_binding attestation is missing"))?;
    let authority = attestation
        .get("authority")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 256
                && !value.chars().any(char::is_whitespace)
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| anyhow::anyhow!("host_model_binding attestation authority is invalid"))?;
    let reference = attestation
        .get("reference")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 256
                && !value.chars().any(char::is_whitespace)
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| anyhow::anyhow!("host_model_binding attestation reference is invalid"))?;
    let _ = (reference, provider.as_str());
    let requested_model = match object.get("requested_model") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let requested = value.as_str().ok_or_else(|| {
                anyhow::anyhow!("host_model_binding requested_model must be a string")
            })?;
            let requested = requested.trim();
            if requested.is_empty()
                || requested.len() > 256
                || requested.chars().any(char::is_whitespace)
                || requested.chars().any(char::is_control)
            {
                anyhow::bail!("host_model_binding requested_model is invalid");
            }
            Some(requested)
        }
    };
    let fallback_reason = match object.get("fallback_reason") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let reason = value.as_str().ok_or_else(|| {
                anyhow::anyhow!("host_model_binding fallback_reason must be a string")
            })?;
            let reason = reason.trim();
            if reason.is_empty() || reason.len() > 512 || reason.chars().any(char::is_control) {
                anyhow::bail!("host_model_binding fallback_reason is invalid");
            }
            Some(reason)
        }
    };
    match source {
        "codex_host" if provider == "codex" && authority == "codex" => {
            if fallback_policy != "deny" || fallback_reason.is_some() {
                anyhow::bail!("Codex host binding must deny fallback and omit a reason");
            }
        }
        "claude_host" if provider == "claude" && authority == "claude" => {
            if fallback_policy != "deny" || fallback_reason.is_some() {
                anyhow::bail!("Claude host binding must deny fallback and omit a reason");
            }
        }
        "zeron_selected" if authority == "zeron" => {
            const ZERON_PROVIDERS: [&str; 14] = [
                "anthropic",
                "google",
                "gemini",
                "ollama",
                "openai",
                "openrouter",
                "claude",
                "claude-code",
                "codex",
                "pi",
                "omp",
                "subs",
                "subscription",
                "local",
            ];
            if !ZERON_PROVIDERS.contains(&provider.as_str()) {
                anyhow::bail!("Zeron binding provider is not an admitted lane");
            }
            if fallback_policy != "deny" || fallback_reason.is_some() {
                anyhow::bail!("Zeron host binding must deny fallback and omit a reason");
            }
        }
        "company_adopted_fallback" if authority == "company_os" => {
            if fallback_policy != "company_adopted" || fallback_reason.is_none() {
                anyhow::bail!("Company-adopted binding requires a fallback policy and reason");
            }
        }
        _ => anyhow::bail!("host_model_binding source, provider, or attestation contradicts"),
    }
    if model != effective_model
        && !(source == "company_adopted_fallback" && requested_model == Some(model))
    {
        anyhow::bail!("host_model_binding model/effective_model contradict");
    }
    if requested_model.is_some_and(|requested| requested != model) {
        anyhow::bail!("host_model_binding requested_model contradicts model");
    }
    if let Some(expected_model) = expected_model {
        let expected_model = expected_model.trim();
        if expected_model.is_empty() || expected_model != effective_model {
            anyhow::bail!("configured model contradicts the authenticated host model binding");
        }
    }
    Ok(binding)
}

fn open_journal(path: &Path) -> anyhow::Result<File> {
    Ok(OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?)
}

fn open_locked_journal(path: &Path) -> anyhow::Result<File> {
    // A one-shot headless turn releases the lock when it ends, so concurrent
    // runs on one journal wait their turn.
    let file = open_journal(path)?;
    file.lock()?;
    Ok(file)
}

fn open_server_locked_journal(path: &Path) -> anyhow::Result<File> {
    // An ACP server keeps the lock for its whole lifetime, so waiting on
    // another holder would stall the host's session with no diagnostic.
    let file = open_journal(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => anyhow::bail!(
            "ACP provider journal {} is locked by another process; an ACP server holds its journal for its whole lifetime, so each concurrent ACP process needs its own --journal-path",
            path.display()
        ),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

fn append_journal(file: &File, record: &serde_json::Value) -> anyhow::Result<()> {
    // Serialize before touching the append-only file so each record is written
    // as one buffer while the process-wide journal lock is held. The lock is
    // retained for the full canonical turn, coupling high-water allocation to
    // every intent/accepted/finish append and preventing duplicate turn keys.
    let mut encoded = serde_json::to_vec(record)?;
    encoded.push(b'\n');
    let mut writer = file;
    writer.write_all(&encoded)?;
    file.sync_all()?;
    Ok(())
}

struct FileProviderJournal {
    file: Arc<File>,
    model: String,
    host_model_binding: Option<serde_json::Value>,
}

impl FileProviderJournal {
    fn new(
        file: Arc<File>,
        model: impl Into<String>,
        host_model_binding: Option<serde_json::Value>,
    ) -> Self {
        Self {
            file,
            model: model.into(),
            host_model_binding,
        }
    }
}

impl ProviderDispatchJournal for FileProviderJournal {
    fn record_intent(&self, evidence: ProviderIntentEvidence<'_>) -> Result<(), String> {
        append_journal(
            &self.file,
            &json!({
                "schema": "hsm.headless-provider-journal.v1",
                "kind": "provider_intent",
                "session_id": evidence.session_id,
                "turn": evidence.turn,
                "idempotency_key": evidence.idempotency_key,
                "attempt": evidence.attempt,
                "request_sha256": evidence.request_sha256,
                "model": self.model,
                "host_model_binding": self.host_model_binding,
            }),
        )
        .map_err(|error| format!("{error:#}"))
    }

    fn record_accepted(&self, evidence: ProviderAcceptedEvidence<'_>) -> Result<(), String> {
        append_journal(
            &self.file,
            &json!({
                "schema": "hsm.headless-provider-journal.v1",
                "kind": "provider_accepted",
                "session_id": evidence.session_id,
                "turn": evidence.turn,
                "idempotency_key": evidence.idempotency_key,
                "attempt": evidence.attempt,
                "response_sha256": evidence.response_sha256,
                "model": self.model,
                "host_model_binding": self.host_model_binding,
            }),
        )
        .map_err(|error| format!("{error:#}"))
    }

    fn record_finish(&self, evidence: ProviderFinishEvidence<'_>) -> Result<(), String> {
        append_journal(
            &self.file,
            &json!({
                "schema": "hsm.headless-provider-journal.v1",
                "kind": "provider_finish",
                "session_id": evidence.session_id,
                "turn": evidence.turn,
                "idempotency_key": evidence.idempotency_key,
                "attempt": evidence.attempt,
                "model": self.model,
                "host_model_binding": self.host_model_binding,
            }),
        )
        .map_err(|error| format!("{error:#}"))
    }
}

fn load_durable_cursor(file: &File, session_id: &str) -> anyhow::Result<DurableTurnCursor> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    let mut content = String::new();
    reader.read_to_string(&mut content)?;
    let mut last = 0_u64;
    for (index, line) in content.lines().enumerate() {
        let record: serde_json::Value = serde_json::from_str(line).map_err(|error| {
            anyhow::anyhow!("invalid provider journal line {}: {error}", index + 1)
        })?;
        if record["schema"] != "hsm.headless-provider-journal.v1" {
            anyhow::bail!("unrecognized provider journal schema at line {}", index + 1);
        }
        if record["session_id"].as_str() == Some(session_id) {
            let turn = record["turn"].as_u64().ok_or_else(|| {
                anyhow::anyhow!("provider journal line {} lacks a numeric turn", index + 1)
            })?;
            last = last.max(turn);
        }
    }
    Ok(DurableTurnCursor::from_last_allocated(last))
}

/// Runs one canonical turn and writes each ordered event as one JSON line.
///
/// Returns `true` only when both the typed turn result and terminal event are
/// successful. Provider failures still return `Ok(false)` after their
/// `run.failed` event is written.
pub async fn run_streaming_json(
    config: HeadlessConfig,
    prompt: String,
    session_id: String,
    writer: &mut impl Write,
) -> anyhow::Result<bool> {
    run_streaming_json_with_prefix(config, prompt, session_id, writer, None).await
}

/// As run_streaming_json, with a caller-reviewed reference on the first request only.
pub async fn run_streaming_json_with_prefix(
    config: HeadlessConfig,
    prompt: String,
    session_id: String,
    writer: &mut impl Write,
    prefix: Option<hsm_agent_provider_http::ProjectPrefix>,
) -> anyhow::Result<bool> {
    validate_host_model_binding(config.host_model_binding.as_ref(), Some(&config.model))?;
    if prefix.is_some() && config.provider_protocol != ProviderProtocol::OpenAiCompatible {
        anyhow::bail!("project references require an OpenAI-compatible chat transport");
    }
    let journal = match config.journal_path.clone() {
        Some(journal_path) => Some(Arc::new(
            tokio::task::spawn_blocking(move || open_locked_journal(&journal_path))
                .await
                .map_err(|error| anyhow::anyhow!("provider journal lock task failed: {error}"))??,
        )),
        None => None,
    };
    let (mut runtime, _) = build_runtime_session_with_resume(
        &config,
        &session_id,
        journal,
        RuntimeSurface::HeadlessCli,
        None,
        None,
        prefix,
    )?;
    let host_model_binding = config.host_model_binding.clone();
    let terminal = runtime
        .run_turn(prompt, |event| {
            write_event_with_binding(writer, event, host_model_binding.as_ref())
        })
        .await?;
    Ok(terminal.is_success())
}

/// Runs the canonical runtime over a recorded `AgentEvent` JSONL stream. No
/// provider URL, credentials, or network transport are consulted.
pub async fn run_replay_streaming_json(
    recording_jsonl: &str,
    prompt: String,
    writer: &mut impl Write,
) -> anyhow::Result<bool> {
    run_replay_streaming_json_with_overrides_and_timeout(
        recording_jsonl,
        None,
        prompt,
        writer,
        None,
    )
    .await
}

/// Runs keyless replay with an optional versioned fault-override sidecar.
/// Captured AgentEvent JSONL remains immutable evidence; the sidecar only
/// changes deterministic provider behavior for the selected frame indexes.
pub async fn run_replay_streaming_json_with_overrides(
    recording_jsonl: &str,
    overrides_json: Option<&str>,
    prompt: String,
    writer: &mut impl Write,
) -> anyhow::Result<bool> {
    run_replay_streaming_json_with_overrides_and_timeout(
        recording_jsonl,
        overrides_json,
        prompt,
        writer,
        None,
    )
    .await
}

/// Replay entrypoint with an optional bounded cancellation deadline. A
/// `cancelled` sidecar fault is delivered after the selected model-call-start
/// event; a `hang` fault is bounded by `timeout`. This keeps CLI fixtures
/// deterministic instead of allowing a fault fixture to hang the process.
#[allow(
    clippy::excessive_nesting,
    reason = "replay event streaming state machine"
)]
pub async fn run_replay_streaming_json_with_overrides_and_timeout(
    recording_jsonl: &str,
    overrides_json: Option<&str>,
    prompt: String,
    writer: &mut impl Write,
    timeout: Option<Duration>,
) -> anyhow::Result<bool> {
    let mut recording = ReplayRecording::from_jsonl(recording_jsonl)
        .map_err(|error| anyhow::anyhow!("invalid replay recording: {error}"))?;
    if let Some(overrides_json) = overrides_json {
        let overrides: ReplayOverrides = serde_json::from_str(overrides_json)
            .map_err(|error| anyhow::anyhow!("invalid replay override sidecar: {error}"))?;
        recording
            .apply_overrides(&overrides)
            .map_err(|error| anyhow::anyhow!("invalid replay override sidecar: {error}"))?;
    }
    let provider = ReplayProvider::new(recording.clone())
        .map_err(|error| anyhow::anyhow!("invalid replay provider: {error}"))?;
    let mut runtime = RuntimeSession::new(
        RuntimeSurface::HeadlessCli,
        recording.session_id.clone(),
        ProviderTurnExecutor::new(
            provider.clone(),
            RecoveryCapability::ReconcileOnly,
            DurableTurnCursor::fresh(),
        ),
    )?;
    let cancellation_frame = recording
        .frames
        .iter()
        .enumerate()
        .find_map(|(index, frame)| {
            matches!(
                frame.fault,
                Some(hsm_agent_transport::ReplayFault::Cancelled)
            )
            .then_some(index)
        });
    let bounded_fault = recording.frames.iter().any(|frame| {
        matches!(
            frame.fault,
            Some(
                hsm_agent_transport::ReplayFault::Hang
                    | hsm_agent_transport::ReplayFault::Cancelled
            )
        )
    });
    let terminal = if bounded_fault {
        let (started_tx, started_rx) = oneshot::channel::<()>();
        let mut started_tx = Some(started_tx);
        let deadline = timeout.unwrap_or_else(|| Duration::from_secs(1));
        let cancellation = async move {
            if let Some(target_frame) = cancellation_frame {
                tokio::select! {
                    _ = started_rx => {},
                    _ = tokio::time::sleep(deadline) => {},
                }
                let _ = target_frame;
            } else {
                tokio::time::sleep(deadline).await;
            }
        };
        runtime
            .run_turn_with_cancel(
                prompt,
                move |event| {
                    if let Some(target_frame) = cancellation_frame {
                        if event.kind == AgentEventKind::ModelCallStarted {
                            let payload: serde_json::Value = event.decode_payload()?;
                            if payload
                                .get("model_call")
                                .and_then(serde_json::Value::as_u64)
                                == Some((target_frame + 1) as u64)
                            {
                                if let Some(sender) = started_tx.take() {
                                    let _ = sender.send(());
                                }
                            }
                        }
                    }
                    write_event(writer, event)
                },
                cancellation,
            )
            .await?
    } else {
        runtime
            .run_turn(prompt, |event| write_event(writer, event))
            .await?
    };
    provider.finish().map_err(|error| {
        anyhow::anyhow!("replay did not consume its recording exactly: {error}")
    })?;
    Ok(terminal.is_success())
}

type ProviderStateCapture = Arc<Mutex<Option<ProviderResumeState>>>;

struct StateCapturingExecutor {
    inner: ProviderTurnExecutor<HttpModel>,
    state: ProviderStateCapture,
}

impl TurnExecutor for StateCapturingExecutor {
    fn cancellation_drain_timeout(&self) -> Duration {
        self.inner.cancellation_drain_timeout()
    }

    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let result = self.inner.execute(prompt, events, cancellation).await;
        if result.is_ok() {
            let mut state = self
                .state
                .lock()
                .map_err(|_| AgentError::Turn("provider resume state lock is poisoned".into()))?;
            *state = Some(self.inner.resume_state());
        }
        result
    }
}

fn build_runtime_session_with_resume(
    config: &HeadlessConfig,
    session_id: &str,
    journal: Option<Arc<File>>,
    surface: RuntimeSurface,
    mcp_catalog: Option<Arc<mcp_bridge::McpToolCatalog>>,
    resume: Option<ProviderResumeState>,
    prefix: Option<hsm_agent_provider_http::ProjectPrefix>,
) -> anyhow::Result<(RuntimeSession, ProviderStateCapture)> {
    let durable_cursor = config
        .journal_path
        .as_deref()
        .map(|path| load_durable_cursor_from_path(path, session_id))
        .transpose()?
        .unwrap_or_else(DurableTurnCursor::fresh);
    let durable_high_water = durable_cursor.last_allocated();
    if config.journal_path.is_some()
        && resume
            .as_ref()
            .is_some_and(|state| state.provider_turn_cursor > durable_high_water)
    {
        anyhow::bail!("resume checkpoint provider cursor is ahead of the durable provider journal");
    }
    let effective_cursor = DurableTurnCursor::from_last_allocated(
        resume.as_ref().map_or(durable_high_water, |state| {
            state.provider_turn_cursor.max(durable_high_water)
        }),
    );
    let mcp_journal_file = journal.clone();
    let journal = journal.map(|file| {
        Arc::new(FileProviderJournal::new(
            file,
            config.model.clone(),
            config.host_model_binding.clone(),
        )) as Arc<dyn ProviderDispatchJournal>
    });
    let service = match config.provider_protocol {
        ProviderProtocol::OpenAiCompatible => {
            let mut provider_config = OpenAiCompatibleConfig::new(
                config.provider_base_url.clone(),
                config.model.clone(),
                config.request_timeout,
            )
            .with_api_key(config.api_key.clone());
            provider_config.project_prefix = prefix;
            let model = match journal {
                Some(journal) => OpenAiCompatibleModel::with_journal(provider_config, journal),
                None => OpenAiCompatibleModel::new(provider_config),
            }?;
            HttpModel::OpenAiCompatible(model)
        }
        ProviderProtocol::Anthropic => {
            let api_key = config
                .api_key
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Anthropic provider requires --api-key-env"))?;
            let provider_config = AnthropicConfig::new(
                config.provider_base_url.clone(),
                api_key,
                config.model.clone(),
                config.request_timeout,
            );
            let model = match journal {
                Some(journal) => AnthropicModel::with_journal(provider_config, journal),
                None => AnthropicModel::new(provider_config),
            }?;
            HttpModel::Anthropic(model)
        }
        ProviderProtocol::LocalHttp => {
            if config.api_key.is_some() {
                anyhow::bail!(
                    "local-http provider is keyless; use open-ai-compatible for an authenticated local gateway"
                );
            }
            let provider_config = LocalHttpConfig::new(
                config.provider_base_url.clone(),
                config.model.clone(),
                config.request_timeout,
            );
            let model = match journal {
                Some(journal) => LocalHttpModel::with_journal(provider_config, journal),
                None => LocalHttpModel::new(provider_config),
            }?;
            HttpModel::Local(model)
        }
    };
    let mut executor =
        ProviderTurnExecutor::new(service, RecoveryCapability::ReconcileOnly, effective_cursor);
    if let Some(resume) = resume {
        executor = executor.restored_transcript(resume.transcript);
    }
    if surface == RuntimeSurface::HeadlessCli {
        executor = executor.minimal_limits().event_detail(EventDetail::Compact);
    }
    executor = executor.max_attempts(config.max_attempts.max(1));
    if let Some(system_prompt) = config.system_prompt.clone() {
        executor = executor.system_prompt(system_prompt);
    }
    if let Some(mcp_catalog) = mcp_catalog {
        let file = mcp_journal_file.ok_or_else(|| {
            anyhow::anyhow!(
                "governed MCP tools require an append-only provider journal for receipts"
            )
        })?;
        let pilot_enabled = surface == RuntimeSurface::ProtocolAdapter
            && hsm_agent_transport::task_aware_compression_enabled();
        executor = compression::install(executor, config, &mcp_catalog, file, pilot_enabled)?;
    }
    let state = Arc::new(Mutex::new(None));
    let executor = StateCapturingExecutor {
        inner: executor,
        state: state.clone(),
    };
    let runtime = RuntimeSession::new(surface, session_id, executor)?;
    let runtime = if surface == RuntimeSurface::HeadlessCli {
        runtime.without_diagnostics()
    } else {
        runtime
    };
    Ok((runtime, state))
}

fn load_durable_cursor_from_path(
    path: &Path,
    session_id: &str,
) -> anyhow::Result<DurableTurnCursor> {
    let file = OpenOptions::new().read(true).open(path)?;
    load_durable_cursor(&file, session_id)
}

enum AcpWorkerCommand {
    Prompt {
        request_id: serde_json::Value,
        prompt: String,
    },
    Cancel,
}

enum AcpWorkerEvent {
    Chunk {
        session_id: String,
        text: String,
    },
    CompanyOs {
        session_id: String,
        event: serde_json::Value,
    },
    Finished {
        session_id: String,
        request_id: serde_json::Value,
        stop_reason: acp::AcpStopReason,
        resume: Option<acp::AcpResumeBinding>,
    },
    Refused {
        session_id: String,
        request_id: serde_json::Value,
        refusal: acp::AcpRefusalFact,
    },
    Failed {
        session_id: String,
        request_id: serde_json::Value,
        message: String,
        retire_worker: bool,
        refusal: Option<acp::AcpRefusalFact>,
    },
    LeaseLost {
        session_id: String,
        message: String,
        refusal: acp::AcpRefusalFact,
    },
}

fn resume_claim_refusal_reason(error: &ResumeClaimError) -> &'static str {
    match error {
        ResumeClaimError::NotFound { .. } => "resume_checkpoint_not_found",
        ResumeClaimError::GenerationMismatch { .. } => "resume_generation_mismatch",
        ResumeClaimError::AlreadyClaimed { .. } => "resume_already_claimed",
        ResumeClaimError::InvalidClaim => "resume_claim_invalid",
        ResumeClaimError::LeaseExpired => "resume_lease_expired",
        ResumeClaimError::InvalidConsumer => "resume_consumer_invalid",
        ResumeClaimError::StoreUnavailable => "resume_authority_unavailable",
    }
}

struct AcpResumeLifecycle {
    authority: AcpResumeAuthority,
    principal_scope: PrincipalScope,
    checkpoint: Option<SessionCheckpoint>,
    claim: Option<ResumeClaim>,
}

impl AcpResumeLifecycle {
    fn renewal_interval(&self) -> Duration {
        let lease_ms = self.authority.store.lease_duration().as_millis();
        Duration::from_millis((lease_ms / 3).max(1).try_into().unwrap_or(u64::MAX))
    }

    async fn renew_claim(&mut self) -> Result<(), ResumeClaimError> {
        let Some(claim) = self.claim.clone() else {
            return Ok(());
        };
        self.claim = Some(self.authority.store.renew(&claim).await?);
        Ok(())
    }

    async fn release_claim(&mut self) -> anyhow::Result<()> {
        let Some(claim) = self.claim.clone() else {
            return Ok(());
        };
        self.authority.store.release(&claim).await?;
        self.claim = None;
        Ok(())
    }

    async fn settle(
        &mut self,
        session_id: &str,
        captured: &ProviderStateCapture,
    ) -> anyhow::Result<acp::AcpResumeBinding> {
        let state = captured
            .lock()
            .map_err(|_| anyhow::anyhow!("provider resume state lock is poisoned"))?
            .clone()
            .ok_or_else(|| anyhow::anyhow!("successful turn exported no provider resume state"))?;
        let transcript = state
            .transcript
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        let next = if let Some(current) = self.checkpoint.as_ref() {
            if !transcript.starts_with(&current.transcript) {
                anyhow::bail!(
                    "provider transcript is not a prefix continuation of the durable checkpoint"
                );
            }
            current.continue_with(
                transcript[current.transcript.len()..].to_vec(),
                state.provider_turn_cursor,
                Vec::new(),
            )?
        } else {
            SessionCheckpoint::new(
                session_id,
                transcript.clone(),
                state.provider_turn_cursor,
                self.authority.workspace.clone(),
                self.principal_scope.clone(),
                self.authority.policy_digest.clone(),
                empty_compaction(transcript.len()),
                Vec::new(),
            )?
        };
        if let Some(claim) = self.claim.take() {
            self.authority.store.complete(&claim, next.clone()).await?;
        } else {
            self.authority
                .store
                .save(
                    next.clone(),
                    self.checkpoint.as_ref().map(|value| value.generation),
                )
                .await?;
        }
        let binding = acp::AcpResumeBinding {
            generation: next.generation,
            checkpoint_digest: next.checkpoint_digest.clone(),
        };
        self.checkpoint = Some(next);
        Ok(binding)
    }
}

fn sanitize_acp_text(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if [
        "authorization:",
        "bearer ",
        "sk-or-",
        "sk-proj-",
        "chain of thought",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return "[redacted by Company OS]".to_owned();
    }
    text.chars().take(16 * 1024).collect()
}

fn sanitize_acp_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(object) => serde_json::Value::Object(
            object
                .into_iter()
                .map(|(key, value)| {
                    let normalized = key
                        .chars()
                        .filter(|character| character.is_ascii_alphanumeric())
                        .collect::<String>()
                        .to_ascii_lowercase();
                    let value = if matches!(
                        normalized.as_str(),
                        "token"
                            | "apikey"
                            | "authorization"
                            | "cookie"
                            | "password"
                            | "secret"
                            | "privatereasoning"
                            | "chainofthought"
                    ) {
                        serde_json::Value::String("[redacted by Company OS]".to_owned())
                    } else {
                        sanitize_acp_value(value)
                    };
                    (key, value)
                })
                .collect(),
        ),
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(sanitize_acp_value).collect())
        }
        serde_json::Value::String(text) => serde_json::Value::String(sanitize_acp_text(&text)),
        other => other,
    }
}

#[allow(clippy::excessive_nesting, reason = "runtime event projection table")]
fn runtime_event_projection(
    session_id: &str,
    kind: AgentEventKind,
    payload: serde_json::Value,
    binding: Option<&serde_json::Value>,
) -> Option<AcpWorkerEvent> {
    let payload = sanitize_acp_value(payload);
    let mut event = match kind {
        AgentEventKind::ReasoningSummaryDelta => json!({
            "type": "trace",
            "label": payload.get("content").and_then(serde_json::Value::as_str).unwrap_or_default(),
        }),
        AgentEventKind::ToolCall => {
            let call_id = payload
                .get("call_id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("tool");
            let name = payload
                .get("name")
                .or_else(|| payload.get("tool_name"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("governed_action");
            let input = payload
                .get("input")
                .cloned()
                .or_else(|| payload.get("arguments").cloned())
                .unwrap_or(serde_json::Value::Null);
            let mut event =
                json!({ "type": "tool_started", "call_id": call_id, "name": name, "input": input });
            if std::env::var("HSM_ACP_MCP_REQUIRED").ok().as_deref() == Some("1") {
                if let Some(object) = event.as_object_mut() {
                    object.insert("kind".into(), Value::String("mcp".into()));
                    object.insert(
                        "server".into(),
                        Value::String(
                            if mcp_bridge::is_desktop_tool(name) {
                                "company-os-desktop"
                            } else {
                                "company-os"
                            }
                            .into(),
                        ),
                    );
                    object.insert("tool".into(), Value::String(name.to_owned()));
                }
            }
            event
        }
        AgentEventKind::ToolResult => {
            let call_id = payload
                .get("call_id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("tool");
            let success = payload
                .get("success")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or_else(|| {
                    payload.get("status").and_then(serde_json::Value::as_str) == Some("completed")
                });
            let output = payload
                .get("result")
                .or_else(|| payload.get("output"))
                .or_else(|| payload.get("message"))
                .map(|value| match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_default();
            let mut event = json!({ "type": "tool_completed", "call_id": call_id, "success": success, "output": output });
            if std::env::var("HSM_ACP_MCP_REQUIRED").ok().as_deref() == Some("1") {
                if let Some(object) = event.as_object_mut() {
                    object.insert("kind".into(), Value::String("mcp".into()));
                    object.insert("server".into(), Value::String("company-os".into()));
                }
            }
            event
        }
        _ => return None,
    };
    if let Some(binding) = binding {
        if let Some(object) = event.as_object_mut() {
            object.insert("host_model_binding".into(), binding.clone());
            if let Some(provider) = binding.get("provider").and_then(Value::as_str) {
                object.insert("provider".into(), Value::String(provider.into()));
            }
            if let Some(model) = binding.get("effective_model").and_then(Value::as_str) {
                object.insert("model".into(), Value::String(model.into()));
                object.insert("effective_model".into(), Value::String(model.into()));
            }
            if let Some(source) = binding.get("source").and_then(Value::as_str) {
                object.insert("model_source".into(), Value::String(source.into()));
            }
            if let Some(reason) = binding.get("fallback_reason").and_then(Value::as_str) {
                object.insert("fallback_reason".into(), Value::String(reason.into()));
            }
        }
    }
    Some(AcpWorkerEvent::CompanyOs {
        session_id: session_id.to_owned(),
        event,
    })
}

fn spawn_acp_worker(
    session_id: String,
    cwd: String,
    scope: acp::AcpScope,
    runtime: RuntimeSession,
    captured_state: ProviderStateCapture,
    resume_lifecycle: Option<AcpResumeLifecycle>,
    host_model_binding: Option<serde_json::Value>,
    events: mpsc::UnboundedSender<AcpWorkerEvent>,
) -> mpsc::UnboundedSender<AcpWorkerCommand> {
    let (commands, receiver) = mpsc::unbounded_channel();
    tokio::spawn(acp_worker_loop(
        session_id,
        cwd,
        scope,
        runtime,
        captured_state,
        resume_lifecycle,
        host_model_binding,
        receiver,
        events,
    ));
    commands
}

#[allow(
    clippy::excessive_nesting,
    reason = "ACP worker lifecycle state machine"
)]
async fn acp_worker_loop(
    session_id: String,
    cwd: String,
    scope: acp::AcpScope,
    mut runtime: RuntimeSession,
    captured_state: ProviderStateCapture,
    mut resume_lifecycle: Option<AcpResumeLifecycle>,
    host_model_binding: Option<serde_json::Value>,
    mut commands: mpsc::UnboundedReceiver<AcpWorkerCommand>,
    events: mpsc::UnboundedSender<AcpWorkerEvent>,
) {
    let renewal_interval = resume_lifecycle
        .as_ref()
        .map(AcpResumeLifecycle::renewal_interval)
        .unwrap_or(Duration::from_secs(60));
    let mut lease_heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + renewal_interval,
        renewal_interval,
    );
    loop {
        let command = tokio::select! {
            command = commands.recv() => command,
            _ = lease_heartbeat.tick(), if resume_lifecycle.as_ref().is_some_and(|lifecycle| lifecycle.claim.is_some()) => {
                let renewal = resume_lifecycle
                    .as_mut()
                    .expect("lease heartbeat requires a resume lifecycle")
                    .renew_claim()
                    .await;
                if let Err(error) = renewal {
                    let _ = events.send(AcpWorkerEvent::LeaseLost {
                        session_id: session_id.clone(),
                        message: sanitize_acp_text(&format!("durable resume lease lost: {error:#}")),
                        refusal: acp::AcpRefusalFact::dispatch_refused(
                            acp::AcpMethod::SessionLoad,
                            resume_claim_refusal_reason(&error),
                            Some(session_id.clone()),
                        ),
                    });
                    break;
                }
                continue;
            }
        };
        let Some(command) = command else {
            if let Some(lifecycle) = resume_lifecycle.as_mut() {
                let _ = lifecycle.release_claim().await;
            }
            break;
        };
        match command {
            AcpWorkerCommand::Cancel => {
                // Cancellation is meaningful only while a turn is selected
                // below; an idle cancel is intentionally a no-op.
            }
            AcpWorkerCommand::Prompt { request_id, prompt } => {
                if scope != acp::AcpScope::Tasks {
                    let _ = events.send(AcpWorkerEvent::Refused {
                        session_id: session_id.clone(),
                        request_id,
                        refusal: acp::AcpRefusalFact::delegation_refused(
                            acp::AcpMethod::SessionPrompt,
                            "delegation_required",
                            Some(session_id.clone()),
                        ),
                    });
                    continue;
                }

                let (cancel_sender, cancel_receiver) = oneshot::channel();
                let mut cancel_sender = Some(cancel_sender);
                let event_sender = events.clone();
                let event_session = session_id.clone();
                let event_binding = host_model_binding.clone();
                let mut saw_delta = false;
                let mut emitted_assistant_text = false;
                let contextual_prompt =
                    format!("The editor session working directory is {cwd}.\n\n{prompt}");
                let mut turn = Box::pin(runtime.run_turn_with_cancel(
                    contextual_prompt,
                    move |event| {
                        let payload: serde_json::Value = event.decode_payload()?;
                        let text = payload
                            .get("content")
                            .and_then(serde_json::Value::as_str)
                            .or_else(|| payload.get("text").and_then(serde_json::Value::as_str))
                            .or_else(|| {
                                payload
                                    .get("final_message")
                                    .and_then(serde_json::Value::as_str)
                            })
                            .unwrap_or_default();
                        let emit = match event.kind {
                            AgentEventKind::AssistantDelta => {
                                saw_delta = true;
                                true
                            }
                            AgentEventKind::AssistantMessage => !saw_delta,
                            AgentEventKind::RunCompleted => !emitted_assistant_text,
                            _ => false,
                        };
                        if emit && !text.is_empty() {
                            emitted_assistant_text = true;
                            let _ = event_sender.send(AcpWorkerEvent::Chunk {
                                session_id: event_session.clone(),
                                text: sanitize_acp_text(text),
                            });
                        }
                        if let Some(projected) = runtime_event_projection(
                            &event_session,
                            event.kind,
                            payload,
                            event_binding.as_ref(),
                        ) {
                            let _ = event_sender.send(projected);
                        }
                        Ok(())
                    },
                    async move {
                        let _ = cancel_receiver.await;
                    },
                ));
                let mut cancelled = false;
                let mut commands_open = true;
                let mut lease_lost = None;
                let result = loop {
                    tokio::select! {
                        result = &mut turn => break result,
                        _ = lease_heartbeat.tick(), if lease_lost.is_none() && resume_lifecycle.as_ref().is_some_and(|lifecycle| lifecycle.claim.is_some()) => {
                            if let Err(error) = resume_lifecycle
                                .as_mut()
                                .expect("lease heartbeat requires a resume lifecycle")
                                .renew_claim()
                                .await
                            {
                                lease_lost = Some((
                                    sanitize_acp_text(&format!("durable resume lease lost: {error:#}")),
                                    resume_claim_refusal_reason(&error),
                                ));
                                if let Some(sender) = cancel_sender.take() {
                                    let _ = sender.send(());
                                }
                            }
                        }
                        command = commands.recv(), if commands_open => {
                            match command {
                                Some(AcpWorkerCommand::Cancel) => {
                                    cancelled = true;
                                    if let Some(sender) = cancel_sender.take() {
                                        let _ = sender.send(());
                                    }
                                }
                                Some(AcpWorkerCommand::Prompt { .. }) => {
                                    // The protocol state machine refuses a second prompt before it reaches this worker.
                                }
                                None => {
                                    commands_open = false;
                                    cancelled = true;
                                    if let Some(sender) = cancel_sender.take() {
                                        let _ = sender.send(());
                                    }
                                }
                            }
                        }
                    }
                };
                if let Some((message, reason)) = lease_lost {
                    let _ = events.send(AcpWorkerEvent::Failed {
                        session_id: session_id.clone(),
                        request_id,
                        message,
                        retire_worker: true,
                        refusal: Some(acp::AcpRefusalFact::dispatch_refused(
                            acp::AcpMethod::SessionPrompt,
                            reason,
                            Some(session_id.clone()),
                        )),
                    });
                    break;
                } else if cancelled {
                    let _ = events.send(AcpWorkerEvent::Finished {
                        session_id: session_id.clone(),
                        request_id,
                        stop_reason: acp::AcpStopReason::Cancelled,
                        resume: None,
                    });
                } else {
                    match result {
                        Ok(RuntimeTerminal::Completed(_)) => {
                            let resume = if let Some(lifecycle) = resume_lifecycle.as_mut() {
                                match lifecycle.settle(&session_id, &captured_state).await {
                                    Ok(binding) => Some(binding),
                                    Err(error) => {
                                        let _ = events.send(AcpWorkerEvent::Failed {
                                            session_id: session_id.clone(),
                                            request_id,
                                            message: sanitize_acp_text(&format!(
                                                "durable resume settlement failed: {error:#}"
                                            )),
                                            retire_worker: true,
                                            refusal: None,
                                        });
                                        break;
                                    }
                                }
                            } else {
                                None
                            };
                            let _ = events.send(AcpWorkerEvent::Finished {
                                session_id: session_id.clone(),
                                request_id,
                                stop_reason: acp::AcpStopReason::EndTurn,
                                resume,
                            });
                        }
                        Ok(RuntimeTerminal::Failed(error)) => {
                            let _ = events.send(AcpWorkerEvent::Failed {
                                session_id: session_id.clone(),
                                request_id,
                                message: sanitize_acp_text(&error.to_string()),
                                retire_worker: false,
                                refusal: None,
                            });
                        }
                        Err(error) => {
                            let _ = events.send(AcpWorkerEvent::Failed {
                                session_id: session_id.clone(),
                                request_id,
                                message: sanitize_acp_text(&error.to_string()),
                                retire_worker: false,
                                refusal: None,
                            });
                        }
                    }
                }
                if !commands_open {
                    break;
                }
            }
        }
    }
}

async fn prepare_loaded_acp_worker(
    authority: &AcpResumeAuthority,
    authorization: &acp::AcpAuthorization,
    runtime_config: &HeadlessConfig,
    journal: Option<Arc<File>>,
    mcp_catalog: Option<Arc<mcp_bridge::McpToolCatalog>>,
    session_id: &str,
    cwd: &str,
    consumer_id: &str,
) -> Result<
    (
        RuntimeSession,
        ProviderStateCapture,
        AcpResumeLifecycle,
        SessionCheckpoint,
    ),
    AcpLoadPreparationError,
> {
    let checkpoint = authority.store.load(session_id).await?.ok_or_else(|| {
        AcpLoadPreparationError::CheckpointNotFound {
            session_id: session_id.to_owned(),
        }
    })?;
    authority.validate_loaded_checkpoint(&checkpoint, authorization, cwd)?;
    let resume = ProviderResumeState {
        transcript: serde_json::from_value(serde_json::Value::Array(checkpoint.transcript.clone()))
            .map_err(|error| {
                AcpLoadPreparationError::Runtime(anyhow::anyhow!(
                    "resume transcript schema is invalid: {error}"
                ))
            })?,
        provider_turn_cursor: checkpoint.provider_turn_cursor,
    };
    let (runtime, captured_state) = build_runtime_session_with_resume(
        runtime_config,
        session_id,
        journal,
        RuntimeSurface::ProtocolAdapter,
        mcp_catalog,
        Some(resume),
        None,
    )
    .map_err(AcpLoadPreparationError::Runtime)?;
    let claim = authority
        .store
        .claim(session_id, checkpoint.generation, consumer_id)
        .await?;
    let lifecycle = AcpResumeLifecycle {
        authority: authority.clone(),
        principal_scope: authority.principal_scope(authorization),
        checkpoint: Some(checkpoint.clone()),
        claim: Some(claim),
    };
    Ok((runtime, captured_state, lifecycle, checkpoint))
}

/// Runs the persistent ACP JSON-RPC line transport over the canonical runtime.
///
/// The caller supplies an authorization object produced by the normal Company
/// OS admission path. An unconfigured adapter may complete `initialize` so a
/// viewport can render its authorization panel, but `session/new` and every
/// governed action remain denied. The server keeps one runtime session per ACP
/// session and serializes all outbound frames so concurrent editor sessions
/// cannot interleave JSON lines.
pub async fn run_acp_stdio<R, W>(
    config: AcpServerConfig,
    reader: R,
    mut writer: W,
) -> anyhow::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    validate_host_model_binding(
        config.runtime.host_model_binding.as_ref(),
        Some(&config.runtime.model),
    )?;
    let journal = match config.runtime.journal_path.clone() {
        Some(journal_path) => Some(Arc::new(
            tokio::task::spawn_blocking(move || open_server_locked_journal(&journal_path))
                .await
                .map_err(|error| {
                    anyhow::anyhow!("ACP provider journal lock task failed: {error}")
                })??,
        )),
        None => None,
    };
    let mcp_required = std::env::var("HSM_ACP_MCP_REQUIRED").ok().as_deref() == Some("1");
    if mcp_required && !config.authorization.allows(acp::AcpScope::Tools) {
        anyhow::bail!("Company OS MCP tools require the host-verified company_os:tools scope");
    }
    let mcp_catalog = if config.authorization.allows(acp::AcpScope::Tasks)
        && config.authorization.allows(acp::AcpScope::Tools)
    {
        mcp_bridge::McpToolCatalog::from_environment()
            .await
            .map_err(|error| {
                anyhow::anyhow!("Company OS MCP bridge initialization failed: {error}")
            })?
            .map(Arc::new)
    } else {
        None
    };
    if mcp_catalog.is_some() && journal.is_none() {
        anyhow::bail!("governed MCP tools require an append-only provider journal for receipts");
    }
    if mcp_catalog.is_some() && config.resume_authority.is_some() {
        anyhow::bail!(
            "session loading with governed tools requires Company OS effect-checkpoint authority; the ACP adapter cannot synthesize exactly-once effect evidence"
        );
    }
    let mut agent = acp::AcpAgent::with_authorization(
        config.agent_name.clone(),
        config.agent_version.clone(),
        config.authorization.clone(),
    )
    .with_session_loading(config.resume_authority.is_some());
    let (events, mut event_receiver) = mpsc::unbounded_channel();
    let mut sessions: HashMap<String, mpsc::UnboundedSender<AcpWorkerCommand>> = HashMap::new();
    let mut lines = reader.lines();
    let mut next_session = 0_u64;
    let connection_nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let connection_consumer_id = format!(
        "{}:{}:{connection_nonce}",
        config.authorization.principal(),
        std::process::id()
    );

    loop {
        tokio::select! {
            Some(event) = event_receiver.recv() => {
                match event {
                    AcpWorkerEvent::Chunk { session_id, text } => {
                        write_acp_json_line(&mut writer, &agent.agent_message_chunk(&session_id, &text)).await?;
                    }
                    AcpWorkerEvent::CompanyOs { session_id, event } => {
                        write_acp_json_line(&mut writer, &agent.company_os_event(&session_id, event)).await?;
                    }
                    AcpWorkerEvent::Finished { session_id, request_id, stop_reason, resume } => {
                        if let Some(binding) = resume {
                            agent
                                .session_checkpointed(&session_id, binding)
                                .map_err(anyhow::Error::msg)?;
                        }
                        write_acp_json_line(&mut writer, &agent.prompt_response(request_id, &session_id, stop_reason)).await?;
                    }
                    AcpWorkerEvent::Refused { session_id, request_id, refusal } => {
                        record_acp_refusal(&config, &refusal);
                        write_acp_json_line(
                            &mut writer,
                            &agent.prompt_response(
                                request_id,
                                &session_id,
                                acp::AcpStopReason::Refusal,
                            ),
                        )
                        .await?;
                    }
                    AcpWorkerEvent::Failed { session_id, request_id, message, retire_worker, refusal } => {
                        if let Some(refusal) = refusal.as_ref() {
                            record_acp_refusal(&config, refusal);
                        }
                        write_acp_json_line(&mut writer, &agent.prompt_error(request_id, &session_id, &message)).await?;
                        if retire_worker {
                            sessions.remove(&session_id);
                            agent.discard_session(&session_id);
                        }
                    }
                    AcpWorkerEvent::LeaseLost { session_id, message, refusal } => {
                        record_acp_refusal(&config, &refusal);
                        write_acp_json_line(
                            &mut writer,
                            &agent.company_os_event(&session_id, json!({
                                "type": "resume_lease_lost",
                                "code": "resume_lease_lost",
                                "message": message,
                            })),
                        ).await?;
                        sessions.remove(&session_id);
                        agent.discard_session(&session_id);
                    }
                }
            }
            line = lines.next_line() => {
                let Some(line) = line? else {
                    for worker in sessions.values() {
                        let _ = worker.send(AcpWorkerCommand::Cancel);
                    }
                    break;
                };
                if line.len() > 1024 * 1024 {
                    write_acp_json_line(&mut writer, &json!({
                        "jsonrpc":"2.0",
                        "id":null,
                        "error":{"code":-32600,"message":"ACP frame exceeds 1 MiB"}
                    })).await?;
                    continue;
                }
                let message: serde_json::Value = match serde_json::from_str(&line) {
                    Ok(message) => message,
                    Err(error) => {
                        write_acp_json_line(&mut writer, &json!({
                            "jsonrpc":"2.0",
                            "id":null,
                            "error":{"code":-32700,"message":format!("invalid JSON: {error}")}
                        })).await?;
                        continue;
                    }
                };
                let method = message.get("method").and_then(serde_json::Value::as_str).unwrap_or_default();
                let action = agent.handle(&message, || {
                    next_session = next_session.saturating_add(1);
                    format!(
                        "acp-session-{}-{connection_nonce}-{next_session}",
                        std::process::id()
                    )
                });
                match action {
                    acp::AcpAction::Refused { protocol, refusal } => {
                        record_acp_refusal(&config, &refusal);
                        if let Some(response) = protocol {
                            write_acp_json_line(&mut writer, &response).await?;
                        }
                    }
                    acp::AcpAction::Respond(response) => {
                        let new_session_id = (method == "session/new")
                            .then(|| response["result"]["sessionId"].as_str())
                            .flatten()
                            .map(ToOwned::to_owned);
                        if let Some(session_id) = new_session_id {
                            let cwd = message["params"]["cwd"].as_str().unwrap_or(".").to_owned();
                            let resume_lifecycle = match config.resume_authority.as_ref() {
                                Some(authority) => {
                                    if let Err(error) = authority.validate_cwd(&cwd) {
                                        agent.discard_session(&session_id);
                                        write_acp_json_line(&mut writer, &json!({
                                            "jsonrpc": "2.0",
                                            "id": response["id"].clone(),
                                            "error": {"code": -32005, "message": sanitize_acp_text(&error.to_string())},
                                        })).await?;
                                        continue;
                                    }
                                    Some(AcpResumeLifecycle {
                                        authority: authority.clone(),
                                        principal_scope: authority.principal_scope(&config.authorization),
                                        checkpoint: None,
                                        claim: None,
                                    })
                                }
                                None => None,
                            };
                            let (runtime, captured_state) = match build_runtime_session_with_resume(
                                &config.runtime,
                                &session_id,
                                journal.clone(),
                                RuntimeSurface::ProtocolAdapter,
                                mcp_catalog.clone(),
                                None,
                                None,
                            ) {
                                Ok(runtime) => runtime,
                                Err(error) => {
                                    agent.discard_session(&session_id);
                                    write_acp_json_line(&mut writer, &json!({
                                        "jsonrpc": "2.0",
                                        "id": response["id"].clone(),
                                        "error": {"code": -32005, "message": sanitize_acp_text(&error.to_string())},
                                    })).await?;
                                    continue;
                                }
                            };
                            let worker = spawn_acp_worker(
                                session_id.clone(),
                                cwd,
                                acp::AcpScope::Tasks,
                                runtime,
                                captured_state,
                                resume_lifecycle,
                                config.runtime.host_model_binding.clone(),
                                events.clone(),
                            );
                            sessions.insert(session_id, worker);
                        }
                        write_acp_json_line(&mut writer, &response).await?;
                    }
                    acp::AcpAction::StartPrompt { request_id, session_id, prompt_text, .. } => {
                        if let Some(worker) = sessions.get(&session_id) {
                            let _ = worker.send(AcpWorkerCommand::Prompt { request_id, prompt: prompt_text });
                        } else {
                            record_acp_refusal(
                                &config,
                                &acp::AcpRefusalFact::dispatch_refused(
                                    acp::AcpMethod::SessionPrompt,
                                    "runtime_worker_missing",
                                    Some(session_id.clone()),
                                ),
                            );
                            let response = agent.prompt_response(
                                request_id,
                                &session_id,
                                acp::AcpStopReason::Refusal,
                            );
                            write_acp_json_line(&mut writer, &response).await?;
                        }
                    }
                    acp::AcpAction::CancelPrompt { session_id } => {
                        if let Some(worker) = sessions.get(&session_id) {
                            let _ = worker.send(AcpWorkerCommand::Cancel);
                        }
                    }
                    acp::AcpAction::LoadSession { request_id, session_id, cwd, governance_scope, consumer_id } => {
                        let Some(authority) = config.resume_authority.as_ref() else {
                            record_acp_refusal(
                                &config,
                                &acp::AcpRefusalFact::dispatch_refused(
                                    acp::AcpMethod::SessionLoad,
                                    "resume_authority_unavailable",
                                    Some(session_id.clone()),
                                ),
                            );
                            write_acp_json_line(
                                &mut writer,
                                &agent.session_load_failed(
                                    request_id,
                                    &session_id,
                                    "session loading is unavailable",
                                ),
                            ).await?;
                            continue;
                        };
                        if consumer_id != config.authorization.principal() {
                            record_acp_refusal(
                                &config,
                                &acp::AcpRefusalFact::delegation_refused(
                                    acp::AcpMethod::SessionLoad,
                                    "consumer_identity_mismatch",
                                    Some(session_id.clone()),
                                ),
                            );
                            write_acp_json_line(
                                &mut writer,
                                &agent.session_load_failed(
                                    request_id,
                                    &session_id,
                                    "session load consumer identity contradicts host authorization",
                                ),
                            ).await?;
                            continue;
                        }
                        match prepare_loaded_acp_worker(
                            authority,
                            &config.authorization,
                            &config.runtime,
                            journal.clone(),
                            mcp_catalog.clone(),
                            &session_id,
                            &cwd,
                            &connection_consumer_id,
                        ).await {
                            Ok((runtime, captured_state, lifecycle, checkpoint)) => {
                                let response = agent
                                    .session_loaded(
                                        request_id,
                                        &session_id,
                                        &cwd,
                                        checkpoint.generation,
                                        &checkpoint.checkpoint_digest,
                                    )
                                    .map_err(anyhow::Error::msg)?;
                                let worker = spawn_acp_worker(
                                    session_id.clone(),
                                    cwd,
                                    governance_scope,
                                    runtime,
                                    captured_state,
                                    Some(lifecycle),
                                    config.runtime.host_model_binding.clone(),
                                    events.clone(),
                                );
                                sessions.insert(session_id, worker);
                                write_acp_json_line(&mut writer, &response).await?;
                            }
                            Err(error) => {
                                if let Some(reason) = error.refusal_reason() {
                                    record_acp_refusal(
                                        &config,
                                        &acp::AcpRefusalFact::dispatch_refused(
                                            acp::AcpMethod::SessionLoad,
                                            reason,
                                            Some(session_id.clone()),
                                        ),
                                    );
                                }
                                let response = agent.session_load_failed(
                                    request_id,
                                    &session_id,
                                    &sanitize_acp_text(&error.to_string()),
                                );
                                write_acp_json_line(&mut writer, &response).await?;
                            }
                        }
                    }
                    acp::AcpAction::None => {}
                }
            }
            else => {
                break;
            }
        }
    }
    Ok(())
}

/// Receipts are best-effort evidence, never control flow: the durable write is
/// detached from the JSON-RPC path so a slow or wedged ledger cannot delay the
/// refusal response, and a write failure is only logged.
fn record_acp_refusal(config: &AcpServerConfig, refusal: &acp::AcpRefusalFact) {
    match config.refusal_recorder.as_ref() {
        Some(recorder) => {
            let recorder = Arc::clone(recorder);
            let authorization = config.authorization.clone();
            let refusal = refusal.clone();
            tokio::spawn(async move {
                if let Err(error) = recorder.record(&authorization, &refusal).await {
                    eprintln!(
                        "ACP refusal receipt write failed for {} ({}): {error:#}",
                        refusal.method.slug(),
                        refusal.reason,
                    );
                }
            });
        }
        None => {
            eprintln!(
                "ACP refusal receipt unavailable for {} ({})",
                refusal.method.slug(),
                refusal.reason,
            );
        }
    }
}

async fn write_acp_json_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &serde_json::Value,
) -> anyhow::Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

fn write_event(writer: &mut impl Write, event: &AgentEvent) -> anyhow::Result<()> {
    serde_json::to_writer(&mut *writer, event)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

fn write_event_with_binding(
    writer: &mut impl Write,
    event: &AgentEvent,
    binding: Option<&serde_json::Value>,
) -> anyhow::Result<()> {
    let Some(binding) = binding else {
        return write_event(writer, event);
    };
    let mut value = serde_json::to_value(event)?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("agent event did not serialize as an object"))?;
    object.insert("host_model_binding".to_owned(), binding.clone());
    if let Some(provider) = binding.get("provider").and_then(serde_json::Value::as_str) {
        object.insert(
            "provider".to_owned(),
            serde_json::Value::String(provider.to_owned()),
        );
    }
    if let Some(model) = binding
        .get("effective_model")
        .and_then(serde_json::Value::as_str)
    {
        object.insert(
            "effective_model".to_owned(),
            serde_json::Value::String(model.to_owned()),
        );
        object.insert(
            "model".to_owned(),
            serde_json::Value::String(model.to_owned()),
        );
    }
    if let Some(source) = binding.get("source").and_then(serde_json::Value::as_str) {
        object.insert(
            "model_source".to_owned(),
            serde_json::Value::String(source.to_owned()),
        );
    }
    if let Some(requested_model) = binding
        .get("requested_model")
        .and_then(serde_json::Value::as_str)
    {
        object.insert(
            "requested_model".to_owned(),
            serde_json::Value::String(requested_model.to_owned()),
        );
    }
    if let Some(fallback_reason) = binding
        .get("fallback_reason")
        .and_then(serde_json::Value::as_str)
    {
        object.insert(
            "fallback_reason".to_owned(),
            serde_json::Value::String(fallback_reason.to_owned()),
        );
    }
    serde_json::to_writer(&mut *writer, &value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

pub fn write_synthetic_failure(
    writer: &mut impl Write,
    session_id: &str,
    error: &str,
) -> anyhow::Result<()> {
    write_synthetic_failure_at(writer, session_id, 1, error)
}

fn write_synthetic_failure_at(
    writer: &mut impl Write,
    session_id: &str,
    seq: u64,
    error: &str,
) -> anyhow::Result<()> {
    serde_json::to_writer(
        &mut *writer,
        &json!({
            "protocol_version": 1,
            "session_id": session_id,
            "seq": seq,
            "type": "run.failed",
            "payload": { "turn": 0, "error": error, "source": "headless.adapter" }
        }),
    )?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Sans-IO Agent Client Protocol agent-side core (bead hsm-acp-server-mode-4we).
pub mod acp;

// The blocking facade moved to `crates/hsm-agent-bindings` when the language
// shells landed (bead hsm-nanocodex-bindings-e5n). It lived here only because
// no bindings crate existed yet, and keeping it here would have put this
// crate's CLI dependencies (clap, reqwest) on the path of every Python
// extension and WASM artifact that wraps it.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use crate::company_os::host_model_binding::HostModelBinding;
use crate::company_os::runtime_control_protocol::ControlRequest;
use crate::company_os::runtime_event::RuntimeUsage;

/// Event type carrying why the worker loop ended.
pub(crate) const AGENT_LOOP_STOP_EVENT: &str = "agent_loop_stop";

/// Failure class for a failed or cancelled run from why its worker loop
/// ended, as `agent_loop_<reason>`. A loop that produced an answer
/// (`finalize_tool`, `plain_answer`) did not cause the failure.
pub(crate) fn agent_loop_failure_class(
    run_status: &str,
    stop_reason: Option<&str>,
) -> Option<String> {
    if !matches!(run_status, "error" | "cancelled") {
        return None;
    }
    stop_reason
        .filter(|reason| !matches!(*reason, "finalize_tool" | "plain_answer"))
        .map(|reason| format!("agent_loop_{reason}"))
}

const COMPLETION_CALLBACK_TIMEOUT_SECS: u64 = 10;

#[derive(Clone, Debug, Serialize)]
pub struct RuntimeActivitySnapshot {
    pub last_activity_ms: i64,
    pub tool_name: Option<String>,
    pub call_id: Option<String>,
    pub phase: String,
}

#[derive(Clone, Debug)]
struct RuntimeActivityState {
    last_activity_ms: i64,
    tool_name: Option<String>,
    call_id: Option<String>,
    phase: String,
}

impl Default for RuntimeActivityState {
    fn default() -> Self {
        Self {
            last_activity_ms: chrono::Utc::now().timestamp_millis(),
            tool_name: None,
            call_id: None,
            phase: "idle".to_string(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompletionEvent {
    pub event_type: String,
    pub task_key: Option<String>,
    pub tool_name: Option<String>,
    pub call_id: Option<String>,
    pub success: bool,
    pub message: String,
    pub ts_ms: i64,
    /// Structured tool input payload for `tool_start` notifications.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    /// When `event_type` is `stream_event`, carries an Anthropic Messages API stream
    /// event object (e.g. `content_block_delta` with `text_delta`). Company Console
    /// NDJSON mirrors these as top-level `{ "type": "stream_event", "event": … }`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_event: Option<Value>,
    /// Byte length of the tool's output result. Only set on `tool_complete` events.
    /// Used by post-run validation to distinguish meaningful tool output from empty results.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_len: Option<usize>,
    /// Bounded, already-redacted Company OS MCP result envelope for operator
    /// presentation. This is a compatibility broadcast field; governance and
    /// durable truth remain owned by Company OS receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_data: Option<Value>,
    /// Closed observations from the authenticated fixed operator baseline only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_baseline: Option<company_os_core::workspace_security::WorkspaceBaselineReceiptV1>,
    /// Additive model/usage projection retained for compatibility consumers;
    /// durable Company OS receipts also store the complete binding snapshot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_model_binding: Option<HostModelBinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<RuntimeUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Provider-neutral retry/compaction/action and operator projections.
    /// These remain bounded JSON at the compatibility seam; the v2 runtime
    /// envelope validates the typed projections before durable append.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires_action: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hooks: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_progress: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Value>,
    /// Owning company, stamped at the publication seam from the active
    /// company scope. A company stream delivers only its own events, and an
    /// event published outside any company scope reaches no company stream.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_id: Option<uuid::Uuid>,
}

impl CompletionEvent {
    /// Construct a provider call receipt without inventing a task key.  The
    /// publication seam fills the task-local correlation key and immutable
    /// host binding, so native workers can persist usage/cost alongside their
    /// tool receipts without passing run identity through every LLM adapter.
    pub fn model_call(success: bool, message: String) -> Self {
        let mut event = Self::background_completion("", success, message);
        event.task_key = None;
        event.event_type = if success {
            "model_call_completed".into()
        } else {
            "model_call_failed".into()
        };
        event
    }

    pub fn tool_start(tool_name: &str, call_id: &str, message: String) -> Self {
        Self {
            event_type: "tool_start".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success: true,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    pub fn tool_start_with_input(
        tool_name: &str,
        call_id: &str,
        input: Value,
        message: String,
    ) -> Self {
        Self {
            event_type: "tool_start".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success: true,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: Some(input),
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    /// Provider-agnostic incremental tool-input preview event emitted before execution starts.
    pub fn tool_start_delta(tool_name: &str, call_id: &str, input: Value, message: String) -> Self {
        Self {
            event_type: "tool_start_delta".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success: true,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: Some(input),
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    pub fn tool_error(tool_name: &str, call_id: &str, message: String) -> Self {
        Self {
            event_type: "tool_error".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success: false,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    pub fn tool_completion(tool_name: &str, call_id: &str, success: bool, message: String) -> Self {
        Self {
            event_type: "tool_complete".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    /// Like `tool_completion` but carries the byte length of the tool's output result.
    /// Preferred when the output is available so post-run validation can require meaningful content.
    pub fn tool_completion_with_output(
        tool_name: &str,
        call_id: &str,
        success: bool,
        message: String,
        output_len: usize,
    ) -> Self {
        Self {
            event_type: "tool_complete".to_string(),
            task_key: None,
            tool_name: Some(tool_name.to_string()),
            call_id: Some(call_id.to_string()),
            success,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: None,
            output_len: Some(output_len),
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    pub fn background_completion(task_key: &str, success: bool, message: String) -> Self {
        Self {
            event_type: "background_completion".to_string(),
            task_key: Some(task_key.to_string()),
            tool_name: None,
            call_id: None,
            success,
            message,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: None,
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }

    /// Publish a Claude-compatible partial stream event for operator UIs.
    pub fn anthropic_stream_event(event: Value) -> Self {
        Self {
            event_type: "stream_event".to_string(),
            task_key: None,
            tool_name: None,
            call_id: None,
            success: true,
            message: String::new(),
            ts_ms: chrono::Utc::now().timestamp_millis(),
            input: None,
            stream_event: Some(event),
            output_len: None,
            structured_data: None,
            workspace_baseline: None,
            host_model_binding: None,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            company_id: None,
        }
    }
}

static ACTIVITY: OnceLock<RwLock<RuntimeActivityState>> = OnceLock::new();
static EVENTS: OnceLock<broadcast::Sender<CompletionEvent>> = OnceLock::new();
static CALLBACK_URL: OnceLock<Option<String>> = OnceLock::new();

/// A bounded, bidirectional control lane for a provider-bound host session.
///
/// The HTTP/MCP control protocol owns authentication, idempotency, and durable
/// receipts.  The host that actually owns a provider process owns this small
/// in-process registration and drains the receiver from its event loop.  A
/// missing registration is an explicit refusal rather than a claimed effect.
struct LiveControlSession {
    sender: mpsc::Sender<ControlRequest>,
    registration_id: uuid::Uuid,
}

type ControlRegistry = Mutex<HashMap<uuid::Uuid, LiveControlSession>>;

fn control_registry() -> &'static ControlRegistry {
    static REGISTRY: OnceLock<ControlRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn control_registry_lock() -> std::sync::MutexGuard<'static, HashMap<uuid::Uuid, LiveControlSession>>
{
    control_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Registration handle for one provider-bound control executor. Dropping it
/// removes only the exact registration, so a replacement attempt cannot be
/// deregistered by an older host process.
#[derive(Debug)]
pub struct ControlSession {
    run_id: uuid::Uuid,
    registration_id: uuid::Uuid,
}

impl Drop for ControlSession {
    fn drop(&mut self) {
        let mut registry = control_registry_lock();
        if registry
            .get(&self.run_id)
            .is_some_and(|session| session.registration_id == self.registration_id)
        {
            registry.remove(&self.run_id);
        }
    }
}

/// Registers the host-side receiver for the typed controls that need a live
/// provider/session executor. The queue is bounded; callers receive a typed
/// refusal when it is full or the session has already closed.
pub fn register_control_session(
    run_id: uuid::Uuid,
    capacity: usize,
) -> (ControlSession, mpsc::Receiver<ControlRequest>) {
    let (sender, receiver) = mpsc::channel(capacity.max(1));
    let registration_id = uuid::Uuid::new_v4();
    control_registry_lock().insert(
        run_id,
        LiveControlSession {
            sender,
            registration_id,
        },
    );
    (
        ControlSession {
            run_id,
            registration_id,
        },
        receiver,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlDispatchError {
    NoLiveSession,
    QueueFull,
    SessionClosed,
}

impl std::fmt::Display for ControlDispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoLiveSession => write!(f, "no live provider control executor is registered"),
            Self::QueueFull => write!(f, "provider control executor queue is full"),
            Self::SessionClosed => write!(f, "provider control executor is closed"),
        }
    }
}

impl std::error::Error for ControlDispatchError {}

/// Deliver one already-authenticated control to the host executor. The
/// request is moved into the bounded queue; no provider effect is claimed
/// until that host emits its normal runtime event/receipt.
pub fn dispatch_control(request: ControlRequest) -> Result<(), ControlDispatchError> {
    let sender = {
        let registry = control_registry_lock();
        registry
            .get(&request.run_id)
            .map(|session| session.sender.clone())
            .ok_or(ControlDispatchError::NoLiveSession)?
    };
    sender.try_send(request).map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => ControlDispatchError::QueueFull,
        mpsc::error::TrySendError::Closed(_) => ControlDispatchError::SessionClosed,
    })
}

/// Spawn the bounded drain owned by a live provider/session host.
///
/// `register_control_session` intentionally exposes the raw receiver for
/// hosts that already have an event loop.  New hosts should use this helper so
/// a registered session cannot accidentally accept controls without draining
/// them.  The executor owns the provider effect and must publish its normal
/// runtime event/receipt; this helper only delivers authenticated requests and
/// logs a bounded failure when the host reports one.
pub fn spawn_control_executor<E, Fut>(
    run_id: uuid::Uuid,
    capacity: usize,
    executor: E,
) -> ControlExecutorHandle
where
    E: Fn(ControlRequest) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(), String>> + Send + 'static,
{
    let (session, mut receiver) = register_control_session(run_id, capacity);
    let task = tokio::spawn(async move {
        while let Some(request) = receiver.recv().await {
            if let Err(error) = executor(request).await {
                tracing::warn!(
                    run_id = %run_id,
                    error_len = error.len(),
                    "live runtime-control executor refused a delivered control"
                );
            }
        }
    });
    ControlExecutorHandle {
        session: Some(session),
        task,
    }
}

/// Owns a live control registration and its bounded drain task. Dropping the
/// handle closes the registration before the host can receive another
/// request, and aborts the drain so a stale host cannot outlive its session.
pub struct ControlExecutorHandle {
    session: Option<ControlSession>,
    task: JoinHandle<()>,
}

impl std::fmt::Debug for ControlExecutorHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ControlExecutorHandle")
            .field("registered", &self.session.is_some())
            .field("task_finished", &self.task.is_finished())
            .finish()
    }
}

impl Drop for ControlExecutorHandle {
    fn drop(&mut self) {
        self.task.abort();
        // Explicitly release the registry entry now rather than waiting for
        // field drop order. The receiver task is aborted above, so no control
        // can be consumed after the host declares the session gone.
        self.session.take();
    }
}

tokio::task_local! {
    static COMPLETION_TASK_KEY: String;
}

/// Run one owned dispatch future under an exact completion-event correlation key.
///
/// The scope follows awaited work but intentionally does not leak into independently
/// spawned tasks. Events from such detached work remain unscoped and consumers must
/// drop them instead of guessing ownership.
pub async fn with_completion_task_key<F>(task_key: String, future: F) -> F::Output
where
    F: Future,
{
    COMPLETION_TASK_KEY.scope(task_key, future).await
}

fn activity_state() -> &'static RwLock<RuntimeActivityState> {
    ACTIVITY.get_or_init(|| RwLock::new(RuntimeActivityState::default()))
}

fn event_sender() -> &'static broadcast::Sender<CompletionEvent> {
    EVENTS.get_or_init(|| {
        let (tx, _rx) = broadcast::channel(1024);
        tx
    })
}

fn callback_url() -> Option<&'static str> {
    CALLBACK_URL
        .get_or_init(|| {
            std::env::var("HSM_COMPLETION_CALLBACK_URL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .as_deref()
}

pub fn mark_tool_activity(tool_name: &str, call_id: &str, phase: &str) {
    if let Ok(mut g) = activity_state().write() {
        g.last_activity_ms = chrono::Utc::now().timestamp_millis();
        g.tool_name = Some(tool_name.to_string());
        g.call_id = Some(call_id.to_string());
        g.phase = phase.to_string();
    }
}

pub fn mark_runtime_idle() {
    if let Ok(mut g) = activity_state().write() {
        g.last_activity_ms = chrono::Utc::now().timestamp_millis();
        g.phase = "idle".to_string();
    }
}

pub fn activity_snapshot() -> RuntimeActivitySnapshot {
    if let Ok(g) = activity_state().read() {
        RuntimeActivitySnapshot {
            last_activity_ms: g.last_activity_ms,
            tool_name: g.tool_name.clone(),
            call_id: g.call_id.clone(),
            phase: g.phase.clone(),
        }
    } else {
        RuntimeActivitySnapshot {
            last_activity_ms: chrono::Utc::now().timestamp_millis(),
            tool_name: None,
            call_id: None,
            phase: "unknown".to_string(),
        }
    }
}

pub fn idle_for_ms() -> i64 {
    let now = chrono::Utc::now().timestamp_millis();
    let last = activity_snapshot().last_activity_ms;
    now.saturating_sub(last)
}

pub fn is_truly_idle(timeout_ms: i64) -> bool {
    let snap = activity_snapshot();
    snap.phase == "idle"
        && chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(snap.last_activity_ms)
            > timeout_ms
}

pub fn subscribe_completions() -> broadcast::Receiver<CompletionEvent> {
    event_sender().subscribe()
}

pub fn publish_completion(mut event: CompletionEvent) {
    if event.task_key.is_none() {
        event.task_key = COMPLETION_TASK_KEY.try_with(Clone::clone).ok();
    }
    if event.company_id.is_none() {
        event.company_id = crate::company_os::model_gateway::active_company_id();
    }
    // The model gateway scope is the runtime's immutable authority boundary.
    // Producers should not have to remember to copy the binding onto every
    // compatibility event (tool start, delta, completion, or error): doing so
    // at the publication seam prevents an event from escaping the bound run
    // with a misleadingly model-free projection.  An explicitly supplied
    // binding is preserved so contradictory producers can still be rejected by
    // the durable receipt path rather than silently overwritten here.
    if event.host_model_binding.is_none() {
        if let Some(binding) = crate::company_os::model_gateway::active_host_model_binding() {
            event.provider = Some(binding.provider.clone());
            event.model = Some(binding.effective_model.clone());
            event.requested_model = binding.requested_model.clone();
            event.effective_model = Some(binding.effective_model.clone());
            event.model_source = Some(binding.source.clone());
            event.fallback_reason = binding.fallback_reason.clone();
            event.host_model_binding = Some(binding);
        }
    }
    let _ = event_sender().send(event.clone());
    if let Some(url) = callback_url() {
        let url = url.to_string();
        tokio::spawn(async move {
            let Ok(url) = crate::tools::security::validate_outbound_url(&url) else {
                tracing::warn!("completion callback URL rejected by outbound policy");
                return;
            };
            let Ok(client) = completion_callback_client() else {
                tracing::warn!("failed to build completion callback HTTP client");
                return;
            };
            match client.post(url).json(&event).send().await {
                Ok(resp) if resp.status().is_success() => {}
                Ok(resp) => {
                    tracing::warn!(
                        status = %resp.status(),
                        "completion callback returned non-success status"
                    );
                }
                Err(e) => {
                    tracing::warn!(error = %e, "completion callback request failed");
                }
            }
        });
    }
}

fn completion_callback_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(COMPLETION_CALLBACK_TIMEOUT_SECS))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn loop_stop_reason_classifies_only_failed_runs_it_explains() {
        assert_eq!(
            agent_loop_failure_class("error", Some("turn_cap")).as_deref(),
            Some("agent_loop_turn_cap")
        );
        assert_eq!(
            agent_loop_failure_class("cancelled", Some("loop_guard")).as_deref(),
            Some("agent_loop_loop_guard")
        );
        assert_eq!(
            agent_loop_failure_class("error", Some("plain_answer")),
            None
        );
        assert_eq!(agent_loop_failure_class("success", Some("turn_cap")), None);
        assert_eq!(agent_loop_failure_class("error", None), None);
    }

    #[tokio::test]
    async fn completion_scope_correlates_concurrent_dispatches_without_attributing_unscoped_events()
    {
        let mut events = subscribe_completions();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));

        let publish_scoped =
            |task_key: &'static str,
             call_id: &'static str,
             barrier: std::sync::Arc<tokio::sync::Barrier>| {
                tokio::spawn(with_completion_task_key(task_key.to_string(), async move {
                    barrier.wait().await;
                    publish_completion(CompletionEvent::tool_start(
                        "bash",
                        call_id,
                        "starting".to_string(),
                    ));
                }))
            };
        let a = publish_scoped("run-a:generation-a", "call-a", barrier.clone());
        let b = publish_scoped("run-b:generation-b", "call-b", barrier.clone());
        barrier.wait().await;
        publish_completion(CompletionEvent::tool_start(
            "bash",
            "call-unscoped",
            "starting".to_string(),
        ));
        a.await.expect("dispatch A publisher must join");
        b.await.expect("dispatch B publisher must join");

        let observed = tokio::time::timeout(Duration::from_secs(1), async {
            let mut observed = HashMap::new();
            while observed.len() < 3 {
                let event = events.recv().await.expect("completion sender remains open");
                let Some(call_id) = event.call_id else {
                    continue;
                };
                if matches!(call_id.as_str(), "call-a" | "call-b" | "call-unscoped") {
                    observed.insert(call_id, event.task_key);
                }
            }
            observed
        })
        .await
        .expect("target completion event deadline");

        assert_eq!(
            observed.get("call-a"),
            Some(&Some("run-a:generation-a".to_string()))
        );
        assert_eq!(
            observed.get("call-b"),
            Some(&Some("run-b:generation-b".to_string()))
        );
        assert_eq!(observed.get("call-unscoped"), Some(&None));
    }

    #[tokio::test]
    async fn host_model_scope_stamps_compatibility_events_at_publication() {
        let binding = HostModelBinding {
            schema: crate::company_os::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
            provider: "ollama".into(),
            model: "qwen2.5:1.5b".into(),
            source: crate::company_os::host_model_binding::SOURCE_COMPANY_ADOPTED_FALLBACK.into(),
            attestation: crate::company_os::host_model_binding::HostModelAttestation {
                authority: "company_os".into(),
                reference: "company_active_model:qwen2.5:1.5b".into(),
            },
            fallback_policy: "company_adopted".into(),
            fallback_reason: Some("unattended test fallback".into()),
            requested_model: None,
            effective_model: "qwen2.5:1.5b".into(),
        };
        let mut events = subscribe_completions();
        crate::company_os::model_gateway::with_host_model_binding(binding.clone(), async {
            publish_completion(CompletionEvent::tool_start(
                "read",
                "host-binding-publication",
                "starting".into(),
            ));
        })
        .await;

        let event = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = events.recv().await.expect("completion sender remains open");
                if event.call_id.as_deref() == Some("host-binding-publication") {
                    break event;
                }
            }
        })
        .await
        .expect("bound completion event deadline");
        assert_eq!(event.host_model_binding, Some(binding));
        assert_eq!(event.provider.as_deref(), Some("ollama"));
        assert_eq!(event.model.as_deref(), Some("qwen2.5:1.5b"));
        assert_eq!(
            event.model_source.as_deref(),
            Some("company_adopted_fallback")
        );
        assert_eq!(
            event.fallback_reason.as_deref(),
            Some("unattended test fallback")
        );
    }

    #[tokio::test]
    async fn completion_scope_never_overwrites_an_explicit_event_key() {
        let mut events = subscribe_completions();
        with_completion_task_key("ambient-run:generation".to_string(), async {
            let mut event =
                CompletionEvent::tool_start("bash", "explicit-key", "starting".to_string());
            event.task_key = Some("explicit-owner".to_string());
            publish_completion(event);
        })
        .await;

        let event = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = events.recv().await.expect("completion sender remains open");
                if event.call_id.as_deref() == Some("explicit-key") {
                    break event;
                }
            }
        })
        .await
        .expect("completion event deadline");
        assert_eq!(event.task_key.as_deref(), Some("explicit-owner"));
    }

    #[tokio::test]
    async fn rich_compatibility_fields_are_retained_for_v2_lifting() {
        let binding = HostModelBinding::host_selected(
            crate::company_os::host_model_binding::SOURCE_CLAUDE_HOST,
            "claude",
            "claude-opus-5",
            "sha256:rich-compat",
        )
        .expect("valid host binding");
        let mut events = subscribe_completions();
        let rich_run_id = uuid::Uuid::new_v4();
        let rich_task_id = uuid::Uuid::new_v4();
        crate::company_os::model_gateway::with_host_model_binding(binding.clone(), async {
            let mut event = CompletionEvent::background_completion(
                "rich-compat-run",
                true,
                "done".into(),
            );
            event.retry = Some(serde_json::json!({"attempt": 2}));
            event.compaction = Some(serde_json::json!({"state": "none"}));
            event.requires_action = Some(serde_json::json!({
                "kind": "permission",
                "status": "waiting",
                "payload_digest": "sha256:action"
            }));
            event.hooks = Some(serde_json::json!({"digest": "sha256:hook"}));
            event.task_progress = Some(serde_json::json!({
                "schema": crate::company_os::runtime_control_protocol::TASK_PROGRESS_SCHEMA_V1,
                "task_id": rich_task_id,
                "run_id": rich_run_id,
                "parent_run_id": null,
                "status": "running",
                "completed_steps": 1,
                "total_steps": 2,
                "output_refs": ["receipt:1"],
                "stop_state": null,
                "dependency_notifications": []
            }));
            event.context = Some(serde_json::json!({
                "schema": crate::company_os::runtime_control_protocol::CONTEXT_INSPECTION_SCHEMA_V1,
                "run_id": rich_run_id,
                "system_prompt": {"redacted": true, "available": false, "source": "test"},
                "tools": {"redacted": true, "available": false, "source": "test"},
                "deferred_tools": {"redacted": true, "available": false, "source": "test"},
                "memory": {"redacted": true, "available": false, "source": "test"},
                "messages": {"redacted": true, "available": false, "source": "test"},
                "attachments": {"redacted": true, "available": false, "source": "test"},
                "model_window": null,
                "reserved_output_budget": null,
                "compaction": {"state": "unknown"}
            }));
            event.permission = Some(serde_json::json!({
                "schema": crate::company_os::runtime_control_protocol::PERMISSION_PROVENANCE_SCHEMA_V1,
                "scope": "tool:read",
                "source": "policy",
                "reason": "read-only",
                "expires_at_ms": null,
                "input_digest": "sha256:permission",
                "classification": "temporary"
            }));
            event.mcp = Some(serde_json::json!({
                "schema": crate::company_os::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                "connector_id": "github",
                "status": "connected",
                "capabilities": ["resources"],
                "enabled": true,
                "reconnect_allowed": true,
                "oauth_state": "ready",
                "resource_count": 1,
                "prompt_count": 0,
                "elicitation_pending": false
            }));
            publish_completion(event);
        })
        .await;

        let event = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = events.recv().await.expect("completion sender remains open");
                if event.task_key.as_deref() == Some("rich-compat-run") {
                    break event;
                }
            }
        })
        .await
        .expect("rich compatibility event deadline");
        assert_eq!(event.host_model_binding, Some(binding));
        assert_eq!(event.retry, Some(serde_json::json!({"attempt": 2})));
        assert_eq!(
            event
                .requires_action
                .as_ref()
                .and_then(|v| v.get("kind"))
                .and_then(Value::as_str),
            Some("permission")
        );
        let rich = crate::company_os::runtime_event::RuntimeEventV2::from_completion(
            &event,
            rich_run_id,
            0,
        );
        rich.validate().expect("rich compatibility event validates");
        assert_eq!(rich.retry, event.retry);
        assert_eq!(rich.compaction, event.compaction);
        assert_eq!(rich.hooks, event.hooks);
        assert_eq!(rich.task_progress, event.task_progress);
        assert_eq!(rich.context, event.context);
        assert_eq!(rich.permission, event.permission);
        assert_eq!(rich.mcp, event.mcp);
    }

    #[tokio::test]
    async fn typed_controls_reach_only_the_registered_live_executor() {
        let run_id = uuid::Uuid::new_v4();
        let (_registration, mut receiver) = register_control_session(run_id, 1);
        let now = chrono::Utc::now().timestamp_millis();
        let request = ControlRequest {
            schema: crate::company_os::runtime_control_protocol::RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id: uuid::Uuid::new_v4(),
            run_id,
            operation: crate::company_os::runtime_control_protocol::ControlOperation::SetModel,
            idempotency_key: "control-test-1".into(),
            principal: crate::company_os::runtime_control_protocol::ControlPrincipal {
                subject: "operator".into(),
                authority: "company_os".into(),
                capability: "run:model_change".into(),
            },
            authentication: crate::company_os::runtime_control_protocol::ControlAuthentication {
                scheme: "verified_mutation_admission".into(),
                key_id: "test-key".into(),
                proof: "test-proof".into(),
                request_digest: None,
                issued_at_ms: now - 1,
                expires_at_ms: now + 1_000,
            },
            payload: serde_json::json!({}),
        };
        dispatch_control(request.clone()).expect("registered executor accepts a control");
        let delivered = receiver.recv().await.expect("control is delivered");
        assert_eq!(delivered.request_id, request.request_id);

        let other = ControlRequest {
            run_id: uuid::Uuid::new_v4(),
            ..request
        };
        assert_eq!(
            dispatch_control(other),
            Err(ControlDispatchError::NoLiveSession)
        );
    }

    #[tokio::test]
    async fn spawned_control_executor_drains_and_closes_with_the_live_session() {
        let run_id = uuid::Uuid::new_v4();
        let request_id = uuid::Uuid::new_v4();
        let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
        let seen_tx = std::sync::Arc::new(std::sync::Mutex::new(Some(seen_tx)));
        let callback_tx = seen_tx.clone();
        let handle = spawn_control_executor(run_id, 1, move |request| {
            let seen_tx = callback_tx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            async move {
                if let Some(seen_tx) = seen_tx {
                    let _ = seen_tx.send(request.request_id);
                }
                Ok(())
            }
        });
        let now = chrono::Utc::now().timestamp_millis();
        let request = ControlRequest {
            schema: crate::company_os::runtime_control_protocol::RUNTIME_CONTROL_SCHEMA_V1.into(),
            request_id,
            run_id,
            operation: crate::company_os::runtime_control_protocol::ControlOperation::Interrupt,
            idempotency_key: "control-drain-test".into(),
            principal: crate::company_os::runtime_control_protocol::ControlPrincipal {
                subject: "operator".into(),
                authority: "company_os".into(),
                capability: "run:interrupt".into(),
            },
            authentication: crate::company_os::runtime_control_protocol::ControlAuthentication {
                scheme: "verified_mutation_admission".into(),
                key_id: "test-key".into(),
                proof: "test-proof".into(),
                request_digest: None,
                issued_at_ms: now - 1,
                expires_at_ms: now + 1_000,
            },
            payload: Value::Null,
        };
        dispatch_control(request.clone()).expect("live executor accepts a control");
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), seen_rx)
                .await
                .expect("executor drain deadline")
                .expect("executor should report the request"),
            request_id
        );
        drop(handle);
        assert_eq!(
            dispatch_control(ControlRequest {
                request_id: uuid::Uuid::new_v4(),
                ..request
            }),
            Err(ControlDispatchError::NoLiveSession)
        );
    }
}

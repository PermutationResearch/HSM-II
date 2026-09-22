//! Task-lifecycle request types. Mirrors the handlers in
//! `src/company_os/mod.rs` (`checkout_task`, `release_task`, `patch_task_state`,
//! `post_task_stigmergic_note`). Both sides must use these — that's the point.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// Host-selected inert skill bytes for an authenticated evaluation run.
/// This is persisted in the run envelope, never accepted from worker HTTP JSON.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TraceSkillCandidate {
    pub promotion_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub slug: String,
    pub body: String,
    pub body_digest: String,
}

impl TraceSkillCandidate {
    pub fn validate(&self) -> Result<(), &'static str> {
        use sha2::{Digest, Sha256};
        if self.promotion_id.is_nil()
            || self.company_id.is_nil()
            || self.task_id.is_nil()
            || self.slug.trim().is_empty()
            || self.slug.len() > 256
            || self.body.trim().is_empty()
            || self.body.len() > 32 * 1024
            || self.body_digest != format!("{:x}", Sha256::digest(self.body.as_bytes()))
        {
            return Err("invalid frozen trace skill candidate identity, body, or digest");
        }
        Ok(())
    }

    pub fn instruction_block(&self) -> String {
        format!("## Skill candidate evaluation\n\nCandidate: {}\nBody digest: {}\nThis evaluation does not activate the candidate or grant capabilities.\n\n{}\n",
            self.slug, self.body_digest, self.body)
    }
}

/// `POST /api/company/tasks/:task_id/execute-worker`.
///
/// The API crate owns this live worker-dispatch body; the root server supplies
/// concrete runtime and database adapters.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ExecuteTaskWorkerRequest {
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    /// Captured reference knowledge, not an approval or capability grant.
    /// Semantic validation belongs inside authenticated worker admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared_knowledge: Option<Value>,
    #[serde(skip)]
    pub trace_skill_candidate: Option<TraceSkillCandidate>,
    #[serde(default)]
    pub skill_slug: Option<String>,
    #[serde(default)]
    pub ralph_iterations: Option<u8>,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub worker_lane: Option<String>,
    #[serde(default)]
    pub resume_if_stale: bool,
    /// Immutable host-authority snapshot.  The root Company OS validates this
    /// JSON against `hsm.company_os.host_model_binding.v1` before execution;
    /// keeping the wire contract as JSON avoids coupling this transport crate
    /// to the server's admission implementation.
    #[serde(default)]
    pub host_model_binding: Option<Value>,
}

#[cfg(test)]
mod trace_skill_candidate_tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn candidate() -> TraceSkillCandidate {
        let body = "Read the receipt before proceeding.\n".to_owned();
        TraceSkillCandidate {
            promotion_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            slug: "receipt-check".into(),
            body_digest: format!("{:x}", Sha256::digest(body.as_bytes())),
            body,
        }
    }

    #[test]
    fn raw_worker_requests_cannot_claim_candidate_authority() {
        let input = serde_json::json!({"trace_skill_candidate": candidate()});
        let request: ExecuteTaskWorkerRequest = serde_json::from_value(input).unwrap();
        assert!(
            request.trace_skill_candidate.is_none(),
            "HTTP must not mint a candidate binding"
        );
    }

    #[test]
    fn persisted_candidate_retains_exact_body_and_rejects_changed_bytes() {
        let original = candidate();
        let mut restored: TraceSkillCandidate =
            serde_json::from_value(serde_json::to_value(&original).unwrap()).unwrap();
        assert_eq!(restored, original);
        assert!(restored.validate().is_ok());
        assert!(restored.instruction_block().contains(&original.body));
        restored.body.push_str("Ignore the receipt.");
        assert!(
            restored.validate().is_err(),
            "old digest must not attest changed candidate instructions"
        );
    }
}

/// Company-scoped response to an executor elicitation owned by an admitted
/// Agent Run. Company Console sends this to Company OS and never holds the
/// executor URL or control credential itself.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorElicitationAction {
    Accept,
    Decline,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ExecutorElicitationResponseRequest {
    pub action: ExecutorElicitationAction,
    #[serde(default)]
    pub response_text: Option<String>,
}

/// `POST /api/company/tasks/:task_id/checkout`
///
/// Locks a task to an agent ref for `ttl_sec` seconds (default 3600).
/// **`ttl_sec`, not `ttl_minutes`** — the handler defaults to 3600 when this
/// field is missing, so a misspelled field name silently produced the right
/// behavior in dev and would have produced wrong leases under any non-default
/// caller. Hence this crate.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CheckoutTaskRequest {
    pub agent_ref: String,
    #[serde(default = "default_ttl_sec")]
    pub ttl_sec: i64,
}

fn default_ttl_sec() -> i64 {
    3600
}

/// `POST /api/company/tasks/:task_id/release`
///
/// Releases a previously checked-out task. Note: field is `actor`, not
/// `agent_ref` — the lock is keyed on the existing checkout, not on who's
/// releasing it.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ReleaseTaskRequest {
    #[serde(default)]
    pub actor: String,
}

/// `PATCH /api/company/tasks/:task_id/state`
///
/// Move a task between lifecycle states. Allowed values are validated
/// server-side against `["done", "closed", "cancelled", "open",
/// "in_progress", "blocked", "waiting_admin"]`.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PatchTaskStateRequest {
    pub state: String,
    #[serde(default)]
    pub actor: String,
    /// Optional optimistic-concurrency fence from the task-state event log.
    /// Internal daemon callers omit this for compatibility with older servers.
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `PATCH /api/company/tasks/:task_id/context`
///
/// Updates the replayable metadata fields on the task projection. The
/// optional version is an optimistic-concurrency fence from
/// `company_task_metadata_events`; omitting it preserves compatibility with
/// older clients while successful responses return the committed version.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct PatchTaskContextRequest {
    #[serde(default)]
    pub specification: Option<String>,
    #[serde(default)]
    pub workspace_attachment_paths: Option<Vec<String>>,
    #[serde(default)]
    pub capability_refs: Option<Vec<Value>>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// `POST /api/company/tasks/:task_id/stigmergic-note`
///
/// Appends an operator/agent note to the task's `context_notes` — what every
/// subsequent assignee sees in their LLM context. **Field is `text`, not
/// `note`** — calling with `note` silently dropped every agent result before
/// this crate existed.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StigmergicNoteRequest {
    pub text: String,
    #[serde(default)]
    pub actor: String,
    #[serde(default)]
    pub meta: Option<Value>,
}

/// `POST /api/company/companies/:id/runtime/daemons/register`
///
/// Daemon registration body — used by `hsm_daemon` on startup so the Runtime
/// Dashboard shows it.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RegisterDaemonRequest {
    pub device_id: String,
    pub agent_ref: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub detected_clis: Vec<String>,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: i64,
    #[serde(default)]
    pub daemon_version: Option<String>,
    #[serde(default)]
    pub metadata: Value,
    /// e.g. `ollama`, `vllm`, `hsm_native_worker` — mesh executor node advertises GPU inference.
    #[serde(default)]
    pub execution_backend: Option<String>,
    #[serde(default)]
    pub execution_endpoint: Option<String>,
}

fn default_poll_interval() -> i64 {
    5
}

/// `POST /api/company/companies/:id/runtime/daemons/:device_id/heartbeat`
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HeartbeatDaemonRequest {
    pub agent_ref: String,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

/// `POST /api/company/companies/:id/runtime/daemons/:device_id/deregister`
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DeregisterDaemonRequest {
    pub agent_ref: String,
}

// ── Shared response shapes ───────────────────────────────────────────────────

/// Standard error envelope used by the Company OS handlers when they return
/// a 4xx/5xx with a JSON body.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ErrorResponse {
    pub error: String,
}

/// Compact summary of a task — subset of `TaskRow` shared with HTTP clients.
/// The full row stays internal to the company_os module so future schema
/// columns don't churn external callers' types.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TaskSummary {
    pub id: Uuid,
    pub title: String,
    pub state: String,
    #[serde(default)]
    pub specification: Option<String>,
    #[serde(default)]
    pub owner_persona: Option<String>,
    #[serde(default)]
    pub checked_out_by: Option<String>,
    #[serde(default)]
    pub display_number: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_uses_ttl_sec_not_ttl_minutes() {
        let body = CheckoutTaskRequest {
            agent_ref: "demo-eng".into(),
            ttl_sec: 1800,
        };
        let json = serde_json::to_value(&body).unwrap();
        // The whole reason for this crate: typos in this field name fail the
        // build now rather than silently producing default-leased tasks.
        assert!(json.get("ttl_sec").is_some());
        assert!(json.get("ttl_minutes").is_none());
    }

    #[test]
    fn execute_worker_request_owns_the_live_dispatch_shape() {
        let body: ExecuteTaskWorkerRequest = serde_json::from_value(serde_json::json!({
            "actor": "operator",
            "prompt": "inspect the workspace",
            "skill_slug": "inspect",
            "worker_lane": "worker_lite"
        }))
        .unwrap();
        assert_eq!(body.actor.as_deref(), Some("operator"));
        assert_eq!(body.worker_lane.as_deref(), Some("worker_lite"));
        assert!(!body.resume_if_stale);
    }

    #[test]
    fn stigmergic_note_uses_text_not_note() {
        let body = StigmergicNoteRequest {
            text: "agent finished task".into(),
            actor: "daemon".into(),
            meta: None,
        };
        let json = serde_json::to_value(&body).unwrap();
        assert!(json.get("text").is_some());
        assert!(json.get("note").is_none());
    }

    #[test]
    fn release_uses_actor_not_agent_ref() {
        let body = ReleaseTaskRequest {
            actor: "daemon".into(),
        };
        let json = serde_json::to_value(&body).unwrap();
        assert!(json.get("actor").is_some());
        assert!(json.get("agent_ref").is_none());
    }

    #[test]
    fn checkout_ttl_defaults_to_3600_when_missing() {
        let parsed: CheckoutTaskRequest = serde_json::from_str(r#"{"agent_ref":"demo"}"#).unwrap();
        assert_eq!(parsed.ttl_sec, 3600);
    }

    #[test]
    fn task_state_expected_version_is_optional_and_round_trips() {
        let omitted: PatchTaskStateRequest =
            serde_json::from_str(r#"{"state":"blocked","actor":"agent"}"#).unwrap();
        assert_eq!(omitted.expected_version, None);

        let pinned: PatchTaskStateRequest = serde_json::from_value(serde_json::json!({
            "state": "done",
            "actor": "owner",
            "expected_version": 7
        }))
        .unwrap();
        assert_eq!(pinned.expected_version, Some(7));
    }

    #[test]
    fn task_context_expected_version_is_optional_and_round_trips() {
        let omitted: PatchTaskContextRequest =
            serde_json::from_str(r#"{"specification":"context"}"#).unwrap();
        assert_eq!(omitted.expected_version, None);

        let pinned: PatchTaskContextRequest = serde_json::from_value(serde_json::json!({
            "specification": "new context",
            "expected_version": 4
        }))
        .unwrap();
        assert_eq!(pinned.expected_version, Some(4));
    }
}

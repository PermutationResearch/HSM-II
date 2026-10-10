//! Advisor notes for live runs (bead `hsm-run-advisor-role-bqb`, first slice).
//!
//! A watcher model that follows a run's event stream may post bounded
//! advisory notes — concerns, blockers, drift — into the run's channel.
//! **Advice is prose, never control**: this module exposes no mutation,
//! pause, or steering surface; a note is an ordinary receipted
//! `agent_channel` message whose sender is an explicit `advisor:`-prefixed
//! principal and whose attachment marks it as advisory, so downstream
//! consumers can weight or ignore it.
//!
//! This slice is the governed posting core: principal discipline, per-run
//! note budget, byte bounds, and run-scoped envelopes. The event-stream
//! subscription loop and model selection/cost gating through
//! `model_governance` compose above it in a later slice.
//!
//! Budget accounting is authoritative from the channel ledger itself (the
//! count of advisory messages this advisor already posted for this run), so
//! a crashed or restarted advisor cannot reset its budget.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use company_os_core::run_advisor::{
    self as advisor_core, AdvisorBudget, AdvisorContext, AdvisorDecision, AdvisorScope,
    AdvisoryKind, AdvisoryProposal,
};
use serde_json::{json, Value};
use sha2::Digest;
use sqlx::PgPool;
use uuid::Uuid;

use super::agent_channel::{send_message, EnvelopeScope};

/// Marker prefix every advisor principal must carry. The prefix is identity
/// discipline, not authority: an advisor principal holds no capability beyond
/// channel membership.
pub const ADVISOR_PRINCIPAL_PREFIX: &str = "advisor:";

/// Attachment kind marking a message as advisory.
pub const ADVISOR_NOTE_KIND: &str = "run_advisor_note";

/// Company metadata key for the per-company advisor switch.
pub const ADVISOR_POLICY_KEY: &str = "run_advisor_enabled";

/// Environment fallback for [`ADVISOR_POLICY_KEY`].
pub const ADVISOR_POLICY_ENV: &str = "HSM_RUN_ADVISOR_ENABLED";

/// Whether this company has the run advisor switched on.
///
/// Off by default, and that default is deliberate in a way the identically
/// shaped `enforce_delegation` default is not. There, off-by-default is a
/// documented security gap, because the setting *withholds* a control. Here it
/// withholds nothing: the advisor holds no mutation capability, so a disabled
/// advisor costs no safety. What it does cost an operator is a second model
/// reading every run event and posting prose into run channels — money and
/// noise. Opting in to that is the operator's call, so silence means off.
///
/// Precedence matches every other company policy: company metadata, then the
/// environment default, then off.
pub async fn advisor_enabled_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(super::work_package_governance::policy_setting_named_tx(
        tx,
        company_id,
        ADVISOR_POLICY_KEY,
        ADVISOR_POLICY_ENV,
        // Feature toggle, not a security posture: stays off by default.
        false,
    )
    .await?
    .effective)
}

/// Pool wrapper over [`advisor_enabled_tx`].
pub async fn advisor_enabled(pool: &PgPool, company_id: Uuid) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let enabled = advisor_enabled_tx(&mut tx, company_id).await?;
    tx.rollback().await?;
    Ok(enabled)
}

/// Bounds for advisor notes on one run.
#[derive(Clone, Copy, Debug)]
pub struct AdvisorNotePolicy {
    /// Maximum advisory notes one advisor may post for one run.
    pub max_notes_per_run: u32,
    /// Maximum note body size in bytes (before posting).
    pub max_note_bytes: usize,
}

impl Default for AdvisorNotePolicy {
    fn default() -> Self {
        Self {
            max_notes_per_run: 8,
            max_note_bytes: 2 * 1024,
        }
    }
}

/// Outcome of posting one advisory note.
#[derive(Clone, Debug)]
pub struct AdvisorNoteOutcome {
    pub message_id: Uuid,
    /// Notes this advisor has now posted for this run (including this one).
    pub notes_used: u32,
}

/// One explicitly registered run the advisor may observe.
///
/// The channel id is caller-provided because channels are a coordination
/// projection rather than a hidden run-authority foreign key. The watcher
/// therefore cannot discover a foreign tenant channel from a run id alone.
#[derive(Clone, Debug)]
pub struct AdvisorWatch {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub channel_id: Uuid,
    pub advisor_principal: String,
    pub policy: AdvisorNotePolicy,
    pub after_seq: i64,
    pub poll_interval: Duration,
}

impl AdvisorWatch {
    #[must_use]
    pub fn new(
        company_id: Uuid,
        run_id: Uuid,
        channel_id: Uuid,
        advisor_principal: impl Into<String>,
    ) -> Self {
        Self {
            company_id,
            run_id,
            channel_id,
            advisor_principal: advisor_principal.into(),
            policy: AdvisorNotePolicy::default(),
            after_seq: 0,
            poll_interval: Duration::from_secs(15),
        }
    }
}

/// Model output before the pure advisor decision layer inspects it.
#[derive(Clone, Debug)]
pub struct AdvisorModelProposal {
    pub kind: AdvisoryKind,
    pub body: String,
    pub concern_key: String,
}

/// Read-only model boundary for one advisor watch.
///
/// Implementations may call a provider, but they receive only the selected
/// model id and read-only event rows. They do not receive a task mutator,
/// channel writer, or control-plane handle.
#[async_trait]
pub trait AdvisorEvaluator: Send + Sync {
    async fn propose(
        &self,
        scope: AdvisorScope,
        model_id: &str,
        events: &[super::run_execution_events::RunExecutionEventRow],
    ) -> Result<Option<AdvisorModelProposal>, String>;
}

/// Default provider-backed evaluator. The gateway scope is installed by the
/// watcher before this boundary is crossed, so model choice and spend policy
/// remain Company OS decisions rather than environment-only hints.
#[derive(Clone)]
pub struct LlmAdvisorEvaluator {
    client: Arc<crate::llm::LlmClient>,
    system_prompt: String,
}

impl LlmAdvisorEvaluator {
    pub fn from_environment() -> anyhow::Result<Self> {
        Ok(Self {
            client: Arc::new(crate::llm::LlmClient::new()?),
            system_prompt: "You are a read-only run advisor. Return JSON only. If there is no actionable concern, return {\"emit\":false}. Otherwise return {\"emit\":true,\"kind\":\"concern|blocker|drift\",\"body\":\"one bounded prose note\",\"concern_key\":\"stable short key\"}. Advice is prose only and must never contain commands, tool calls, or control instructions.".to_owned(),
        })
    }

    #[must_use]
    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Self {
        self.system_prompt = system_prompt.into();
        self
    }
}

#[async_trait]
impl AdvisorEvaluator for LlmAdvisorEvaluator {
    async fn propose(
        &self,
        scope: AdvisorScope,
        model_id: &str,
        events: &[super::run_execution_events::RunExecutionEventRow],
    ) -> Result<Option<AdvisorModelProposal>, String> {
        let event_context = events
            .iter()
            .map(|event| {
                json!({
                    "event_seq": event.event_seq,
                    "event_type": event.event_type,
                    "phase": event.phase,
                    "lane": event.lane,
                    "backend": event.backend,
                    "model": event.model,
                    "tool_name": event.tool_name,
                    "duration_ms": event.duration_ms,
                    "error_code": event.error_code,
                    "fallback_reason": event.fallback_reason,
                    "payload_present": !event.payload.0.is_null(),
                })
            })
            .collect::<Vec<_>>();
        let request = crate::llm::LlmRequest {
            model: model_id.to_owned(),
            messages: vec![
                crate::llm::Message::system(self.system_prompt.clone()),
                crate::llm::Message::user(
                    json!({
                        "scope": scope,
                        "events": event_context,
                    })
                    .to_string(),
                ),
            ],
            temperature: 0.0,
            max_tokens: Some(400),
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let response = self
            .client
            .chat(request)
            .await
            .map_err(|error| format!("advisor model call failed: {error}"))?;
        super::model_gateway::log_from_active_response(
            &response.model,
            started.elapsed().as_millis() as u64,
            &json!({
                "prompt_tokens": response.usage.prompt_tokens,
                "completion_tokens": response.usage.completion_tokens,
                "total_tokens": response.usage.total_tokens,
            }),
            None,
        );
        parse_advisor_model_response(&response.content)
    }
}

fn parse_advisor_model_response(raw: &str) -> Result<Option<AdvisorModelProposal>, String> {
    let trimmed = raw.trim();
    let json_text = match (trimmed.find('{'), trimmed.rfind('}')) {
        (Some(start), Some(end)) if start <= end => &trimmed[start..=end],
        _ if trimmed.eq_ignore_ascii_case("none") => return Ok(None),
        _ => return Err("advisor model returned neither JSON nor none".to_owned()),
    };
    let value: Value = serde_json::from_str(json_text)
        .map_err(|error| format!("advisor JSON was invalid: {error}"))?;
    if value.get("emit").and_then(Value::as_bool) == Some(false) {
        return Ok(None);
    }
    let kind = match value.get("kind").and_then(Value::as_str) {
        Some("concern") => AdvisoryKind::Concern,
        Some("blocker") => AdvisoryKind::Blocker,
        Some("drift") => AdvisoryKind::Drift,
        _ => return Err("advisor JSON kind must be concern, blocker, or drift".to_owned()),
    };
    let body = value
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| "advisor JSON body is required".to_owned())?
        .trim()
        .to_owned();
    let concern_key = value
        .get("concern_key")
        .and_then(Value::as_str)
        .ok_or_else(|| "advisor JSON concern_key is required".to_owned())?
        .trim()
        .to_owned();
    Ok(Some(AdvisorModelProposal {
        kind,
        body,
        concern_key,
    }))
}

/// Posts one bounded advisory note into `channel_id` for `run_id`.
///
/// The advisor must already be a member of the channel (membership is granted
/// through the ordinary governed channel surface, not here), and must carry
/// the `advisor:` principal prefix. The per-run budget is counted from the
/// channel ledger, so it survives advisor restarts and cannot be reset by the
/// caller.
///
/// # Errors
///
/// A message when the principal is not an advisor principal, the note is
/// empty/over-bound, the budget is exhausted, or the channel refuses the
/// send (non-membership, rate caps, and every other channel rule apply
/// unchanged — advice gets no special authority).
pub async fn post_advisor_note(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    run_id: Uuid,
    advisor_principal: &str,
    note: &str,
    policy: AdvisorNotePolicy,
) -> Result<AdvisorNoteOutcome, String> {
    post_advisor_advisory(
        pool,
        company_id,
        channel_id,
        run_id,
        advisor_principal,
        AdvisoryKind::Concern,
        "legacy-note",
        note,
        policy,
    )
    .await
}

pub async fn post_advisor_advisory(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    run_id: Uuid,
    advisor_principal: &str,
    kind: AdvisoryKind,
    concern_key: &str,
    note: &str,
    policy: AdvisorNotePolicy,
) -> Result<AdvisorNoteOutcome, String> {
    if !advisor_principal.starts_with(ADVISOR_PRINCIPAL_PREFIX)
        || advisor_principal.len() <= ADVISOR_PRINCIPAL_PREFIX.len()
    {
        return Err(format!(
            "advisor notes require an `{ADVISOR_PRINCIPAL_PREFIX}`-prefixed principal"
        ));
    }
    let trimmed = note.trim();
    if trimmed.is_empty() {
        return Err("an advisor note must not be empty".to_owned());
    }
    if trimmed.len() > policy.max_note_bytes {
        return Err(format!(
            "advisor note of {} bytes exceeds the {}-byte bound",
            trimmed.len(),
            policy.max_note_bytes
        ));
    }
    let concern_key = concern_key.trim();
    if concern_key.is_empty() {
        return Err("an advisor concern key must not be empty".to_owned());
    }

    // The per-company switch is checked HERE, in the one function every
    // advisory note goes through, rather than in each caller. A caller-side
    // check is a check somebody eventually forgets, and the failure mode is a
    // disabled company silently getting advisor traffic.
    //
    // Honest about what this is not: the switch is read on its own connection
    // and the send happens after, so an operator who disables the advisor
    // between the two can still see one in-flight note land. Closing that
    // window would mean holding a transaction across `send_message`, which
    // takes its own — the starvation shape hsm-20f exists to remove. A single
    // extra advisory note after a disable is a far smaller cost than that, and
    // the budget still bounds it.
    if !advisor_enabled(pool, company_id)
        .await
        .map_err(|error| format!("advisor policy lookup failed: {error}"))?
    {
        return Err(format!(
            "the run advisor is disabled for this company (set \
             work_package_policy.{ADVISOR_POLICY_KEY} or {ADVISOR_POLICY_ENV} to enable)"
        ));
    }

    // Authoritative budget: count this advisor's advisory messages for this
    // run from the ledger itself.
    let used: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM agent_channel_messages
            WHERE company_id = $1 AND channel_id = $2 AND sender = $3
              AND run_id = $4
              AND attachment_refs @> $5"#,
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(advisor_principal)
    .bind(run_id)
    .bind(json!([{ "kind": ADVISOR_NOTE_KIND }]))
    .fetch_one(pool)
    .await
    .map_err(|error| format!("advisor budget lookup failed: {error}"))?;
    if used >= i64::from(policy.max_notes_per_run) {
        return Err(format!(
            "advisor note budget of {} for this run is exhausted",
            policy.max_notes_per_run
        ));
    }

    // One idempotency key per (advisor, run, ordinal): a crash-retry of the
    // same ordinal collapses instead of double-posting.
    let ordinal = used + 1;
    let idempotency_key = format!("advisor-note-{run_id}-{advisor_principal}-{ordinal}");
    let scope = EnvelopeScope {
        task_id: None,
        run_id: Some(run_id),
        attempt: None,
        bead_id: None,
    };
    // Attachments are references only (channel rule) — the advisor identity
    // and ordinal travel in the reference URI.
    let attachment_refs = json!([{
        "kind": ADVISOR_NOTE_KIND,
        "advisory_kind": kind.slug(),
        "concern_key": concern_key,
        "ref": format!(
            "company-os://runs/{run_id}/advisor-notes/{}/{ordinal}",
            urlencoding::encode(advisor_principal)
        ),
    }]);
    let (message, _created) = send_message(
        pool,
        company_id,
        channel_id,
        advisor_principal,
        &idempotency_key,
        trimmed,
        attachment_refs,
        &scope,
    )
    .await
    .map_err(|error| format!("advisor note refused by the channel: {error}"))?;

    Ok(AdvisorNoteOutcome {
        message_id: message.id,
        notes_used: u32::try_from(ordinal).unwrap_or(u32::MAX),
    })
}

/// The result of one read-only event drain and optional model observation.
#[derive(Debug)]
pub struct AdvisorTickOutcome {
    pub last_seq: i64,
    pub observed_events: u32,
    pub decision: Option<AdvisorDecision>,
}

/// Resolve an adopted, currently evidenced model for the advisor.
///
/// The active-model ledger is the choice gate; current eval evidence is
/// required before the advisor can spend provider capacity on it.
pub async fn select_advisor_model(pool: &PgPool, company_id: Uuid) -> Result<String, String> {
    let model = super::model_governance::resolve_runtime_model(pool, company_id)
        .await
        .map_err(|error| format!("advisor model lookup failed: {error}"))?
        .ok_or_else(|| "no company active model is adopted for the advisor".to_owned())?;
    let score = super::model_governance::latest_model_score(pool, company_id, &model)
        .await
        .map_err(|error| format!("advisor model evidence lookup failed: {error}"))?;
    if !score.is_some_and(f64::is_finite) {
        return Err(format!(
            "active advisor model {model:?} has no current eval evidence"
        ));
    }
    Ok(model)
}

async fn raised_concern_keys(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    run_id: Uuid,
    advisor_principal: &str,
) -> Result<Vec<String>, String> {
    let refs: Vec<Value> = sqlx::query_scalar(
        r#"SELECT attachment_refs FROM agent_channel_messages
           WHERE company_id=$1 AND channel_id=$2 AND run_id=$3
             AND sender=$4 AND attachment_refs @> $5"#,
    )
    .bind(company_id)
    .bind(channel_id)
    .bind(run_id)
    .bind(advisor_principal)
    .bind(json!([{ "kind": ADVISOR_NOTE_KIND }]))
    .fetch_all(pool)
    .await
    .map_err(|error| format!("advisor concern history lookup failed: {error}"))?;
    Ok(refs
        .iter()
        .flat_map(Value::as_array)
        .filter_map(|items| {
            items.iter().find_map(|item| {
                item.get("concern_key")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
        })
        .collect())
}

/// Drain one bounded batch of run events and, when enabled, ask the read-only
/// evaluator for at most one typed advisory proposal.
pub async fn run_advisor_tick(
    pool: &PgPool,
    watch: &AdvisorWatch,
    evaluator: &dyn AdvisorEvaluator,
) -> Result<AdvisorTickOutcome, String> {
    let run_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_runs WHERE id=$1 AND company_id=$2)")
            .bind(watch.run_id)
            .bind(watch.company_id)
            .fetch_one(pool)
            .await
            .map_err(|error| format!("advisor run scope lookup failed: {error}"))?;
    if !run_exists {
        return Err("advisor watch run is missing or belongs to another company".to_owned());
    }

    let events =
        super::run_execution_events::list_after_seq(pool, watch.run_id, watch.after_seq, 200)
            .await
            .map_err(|error| format!("advisor event subscription failed: {error}"))?;
    let last_seq = events
        .last()
        .map_or(watch.after_seq, |event| event.event_seq);
    if events.is_empty() {
        return Ok(AdvisorTickOutcome {
            last_seq,
            observed_events: 0,
            decision: None,
        });
    }

    let enabled = advisor_enabled(pool, watch.company_id)
        .await
        .map_err(|error| format!("advisor policy lookup failed: {error}"))?;
    let used: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM agent_channel_messages
           WHERE company_id=$1 AND channel_id=$2 AND sender=$3 AND run_id=$4
             AND attachment_refs @> $5"#,
    )
    .bind(watch.company_id)
    .bind(watch.channel_id)
    .bind(&watch.advisor_principal)
    .bind(watch.run_id)
    .bind(json!([{ "kind": ADVISOR_NOTE_KIND }]))
    .fetch_one(pool)
    .await
    .map_err(|error| format!("advisor budget lookup failed: {error}"))?;

    let decision = if !enabled {
        AdvisorDecision::Suppress(advisor_core::SuppressReason::Disabled)
    } else {
        let mut budget = AdvisorBudget::new(watch.policy.max_notes_per_run);
        for _ in 0..used.clamp(0, i64::from(watch.policy.max_notes_per_run)) {
            budget.spend();
        }
        if budget.is_exhausted() {
            AdvisorDecision::Suppress(advisor_core::SuppressReason::BudgetExhausted)
        } else {
            let model_id = select_advisor_model(pool, watch.company_id).await?;
            let task_id: Option<Uuid> =
                sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id=$1 AND company_id=$2")
                    .bind(watch.run_id)
                    .bind(watch.company_id)
                    .fetch_one(pool)
                    .await
                    .map_err(|error| format!("advisor task scope lookup failed: {error}"))?;
            let gateway = super::model_gateway::enter_company_llm_scope(
                pool,
                Some(pool),
                watch.company_id,
                None,
                task_id,
                watch.run_id,
                None,
                None,
                None,
                None,
                None,
            )
            .await?;
            // The advisor is a supervised, unattended model call attached to
            // an existing run.  It therefore cannot inherit the run's host
            // picker or an ambient process default; bind it to the same
            // parity-gated Company model that `select_advisor_model` just
            // evidenced.  The binding is scoped only to this proposal call
            // and is never written over the observed run's immutable host
            // authority.
            let advisor_binding =
                super::host_model_binding::HostModelBinding::company_adopted_fallback(&model_id)
                    .map_err(|error| format!("advisor host model binding failed: {error}"))?;
            let proposal = super::model_gateway::with_company_llm_scope(
                gateway,
                super::model_gateway::with_host_model_binding(
                    advisor_binding,
                    evaluator.propose(
                        AdvisorScope::new(watch.company_id, watch.run_id),
                        &model_id,
                        &events,
                    ),
                ),
            )
            .await?;
            let raised = raised_concern_keys(
                pool,
                watch.company_id,
                watch.channel_id,
                watch.run_id,
                &watch.advisor_principal,
            )
            .await?;
            let context = AdvisorContext {
                scope: AdvisorScope::new(watch.company_id, watch.run_id),
                enabled,
                budget,
                raised: &raised,
            };
            proposal.map_or_else(
                || {
                    AdvisorDecision::Suppress(advisor_core::SuppressReason::Rejected(
                        advisor_core::AdvisoryRejection::EmptyBody,
                    ))
                },
                |proposal| {
                    advisor_core::decide(
                        &context,
                        watch.company_id,
                        watch.run_id,
                        AdvisoryProposal {
                            kind: proposal.kind,
                            body: &proposal.body,
                            concern_key: &proposal.concern_key,
                        },
                    )
                },
            )
        }
    };

    if let AdvisorDecision::Emit(note) = &decision {
        post_advisor_advisory(
            pool,
            watch.company_id,
            watch.channel_id,
            watch.run_id,
            &watch.advisor_principal,
            note.kind(),
            note.concern_key(),
            note.body(),
            watch.policy,
        )
        .await?;
    }

    Ok(AdvisorTickOutcome {
        last_seq,
        observed_events: u32::try_from(events.len()).unwrap_or(u32::MAX),
        decision: Some(decision),
    })
}

const ADVISOR_ERROR_KIND: &str = "run_advisor_error";

/// Best-effort durable error receipt. It is deliberately separate from note
/// budget accounting: an advisor failure must remain visible even when notes
/// are exhausted, while the run itself continues unaffected.
pub async fn post_advisor_error_receipt(
    pool: &PgPool,
    company_id: Uuid,
    channel_id: Uuid,
    run_id: Uuid,
    advisor_principal: &str,
    error: &str,
) -> Result<Uuid, String> {
    let bounded = error.chars().take(512).collect::<String>();
    let idempotency_key = format!(
        "advisor-error-{run_id}-{:x}",
        sha2::Sha256::digest(bounded.as_bytes())
    );
    let scope = EnvelopeScope {
        task_id: None,
        run_id: Some(run_id),
        attempt: None,
        bead_id: None,
    };
    let (message, _) = send_message(
        pool,
        company_id,
        channel_id,
        advisor_principal,
        &idempotency_key,
        &format!("run advisor error: {bounded}"),
        json!([{ "kind": ADVISOR_ERROR_KIND, "ref": format!("company-os://runs/{run_id}/advisor-errors") }]),
        &scope,
    )
    .await
    .map_err(|error| format!("advisor error receipt refused by the channel: {error}"))?;
    Ok(message.id)
}

/// Start one supervised, fire-and-forget watcher. A model/provider failure is
/// recorded as an advisor error receipt and never returned to the run owner.
pub fn start_advisor_watch(
    pool: PgPool,
    watch: AdvisorWatch,
    evaluator: Arc<dyn AdvisorEvaluator>,
) -> Option<tokio::task::JoinHandle<()>> {
    if std::env::var("HSM_RUN_ADVISOR_WORKER")
        .map(|value| value.trim() == "0")
        .unwrap_or(false)
    {
        return None;
    }
    const NAME: &str = "run-advisor";
    let cursor = Arc::new(std::sync::Mutex::new(watch.after_seq));
    let interval = watch.poll_interval.max(Duration::from_secs(1));
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let pool = pool.clone();
            let watch = watch.clone();
            let evaluator = Arc::clone(&evaluator);
            let cursor = Arc::clone(&cursor);
            async move {
                loop {
                    let after_seq = cursor.lock().map(|value| *value).unwrap_or(watch.after_seq);
                    let mut current = watch.clone();
                    current.after_seq = after_seq;
                    match run_advisor_tick(&pool, &current, evaluator.as_ref()).await {
                        Ok(outcome) => {
                            if let Ok(mut value) = cursor.lock() {
                                *value = outcome.last_seq;
                            }
                            super::worker_supervisor::heartbeat(NAME);
                        }
                        Err(error) => {
                            super::worker_supervisor::tick_failed(NAME, "run_advisor_tick_failed");
                            if let Err(receipt_error) = post_advisor_error_receipt(
                                &pool,
                                current.company_id,
                                current.channel_id,
                                current.run_id,
                                &current.advisor_principal,
                                &error,
                            )
                            .await
                            {
                                tracing::warn!(
                                    target: "hsm_run_advisor",
                                    "advisor error receipt failed: {receipt_error}"
                                );
                            }
                        }
                    }
                    tokio::time::sleep(interval).await;
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::super::agent_channel::{add_named_channel_member, ensure_channel, ChannelSpec};
    use super::*;

    /// A company with the advisor SWITCHED ON.
    ///
    /// The switch is off by default, so every test about note mechanics has to
    /// opt in — otherwise it would pass by being refused at the switch and
    /// prove nothing about the thing it names. `company_advisor_disabled` is
    /// the deliberate opposite, used only by the switch tests.
    async fn company(pool: &PgPool) -> Uuid {
        let company_id = company_advisor_disabled(pool).await;
        sqlx::query(
            "UPDATE companies SET metadata = jsonb_set(
                 COALESCE(metadata, '{}'::jsonb), '{work_package_policy}',
                 COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || jsonb_build_object($2::text, true), true)
             WHERE id = $1",
        )
        .bind(company_id)
        .bind(ADVISOR_POLICY_KEY)
        .execute(pool)
        .await
        .expect("enable advisor");
        company_id
    }

    async fn company_advisor_disabled(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Advisor Co', '/tmp/advisor', '{}')
               RETURNING id"#,
        )
        .bind(format!("advisor-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn advisor_channel(pool: &PgPool, company_id: Uuid) -> Uuid {
        let channel = ensure_channel(
            pool,
            company_id,
            &ChannelSpec::Named("run-42".into()),
            "operator-1",
        )
        .await
        .expect("channel");
        add_named_channel_member(
            pool,
            company_id,
            channel.id,
            "advisor:watcher-1",
            "operator-1",
        )
        .await
        .expect("advisor membership");
        channel.id
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_advisor_note_is_a_receipted_run_scoped_channel_message(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let outcome = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "the run is re-fetching the same file in a loop",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect("advisor note");
        assert_eq!(outcome.notes_used, 1);

        let (sender, stored_run, refs): (String, Option<Uuid>, serde_json::Value) = sqlx::query_as(
            "SELECT sender, run_id, attachment_refs FROM agent_channel_messages
                  WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(outcome.message_id)
        .fetch_one(&pool)
        .await
        .expect("stored note");
        assert_eq!(sender, "advisor:watcher-1");
        assert_eq!(stored_run, Some(run_id));
        assert_eq!(refs[0]["kind"], ADVISOR_NOTE_KIND);
        let reference = refs[0]["ref"].as_str().unwrap();
        assert!(reference.contains(&run_id.to_string()));
        assert!(reference.contains("advisor%3Awatcher-1"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_per_run_budget_is_ledger_authoritative_and_exhausts(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let policy = AdvisorNotePolicy {
            max_notes_per_run: 2,
            ..AdvisorNotePolicy::default()
        };
        for expected in 1..=2u32 {
            let outcome = post_advisor_note(
                &pool,
                company_id,
                channel_id,
                run_id,
                "advisor:watcher-1",
                &format!("note {expected}"),
                policy,
            )
            .await
            .expect("budgeted note");
            assert_eq!(outcome.notes_used, expected);
        }
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "one too many",
            policy,
        )
        .await
        .expect_err("budget must exhaust");
        assert!(error.contains("exhausted"), "{error}");

        // A DIFFERENT run has its own budget.
        post_advisor_note(
            &pool,
            company_id,
            channel_id,
            Uuid::new_v4(),
            "advisor:watcher-1",
            "fresh run, fresh budget",
            policy,
        )
        .await
        .expect("independent per-run budget");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn non_advisor_principals_empty_and_oversized_notes_are_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let policy = AdvisorNotePolicy::default();

        for (principal, note) in [("watcher-1", "no prefix"), ("advisor:", "empty suffix")] {
            let error = post_advisor_note(
                &pool, company_id, channel_id, run_id, principal, note, policy,
            )
            .await
            .expect_err("principal discipline");
            assert!(error.contains("advisor:"), "{error}");
        }
        assert!(post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "   ",
            policy
        )
        .await
        .is_err());
        let oversized = "x".repeat(policy.max_note_bytes + 1);
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            &oversized,
            policy,
        )
        .await
        .expect_err("byte bound");
        assert!(error.contains("bound"), "{error}");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_non_member_advisor_is_refused_by_the_channel_not_privileged(pool: PgPool) {
        let company_id = company(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            Uuid::new_v4(),
            "advisor:unaffiliated",
            "I should not be able to post here",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect_err("non-member advisor must be refused");
        assert!(
            error.contains("refused by the channel"),
            "advice gets no special channel authority: {error}"
        );
    }

    /// The switch defaults OFF, and the refusal happens before the note is
    /// posted rather than after.
    ///
    /// Asserting the error string alone would be vacuous — a typo in the
    /// channel name produces a refusal too. So this also proves nothing landed
    /// in the channel: an advisor that is refused but still writes is exactly
    /// the failure an operator turning the switch off is trying to prevent.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_advisor_is_disabled_by_default_and_posts_nothing(pool: PgPool) {
        let company_id = company_advisor_disabled(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();

        assert!(
            !advisor_enabled(&pool, company_id)
                .await
                .expect("policy read"),
            "a company that has never set the key must read as disabled"
        );

        let error = post_advisor_note(
            &pool,
            company_id,
            channel_id,
            run_id,
            "advisor:watcher-1",
            "this must not be posted",
            AdvisorNotePolicy::default(),
        )
        .await
        .expect_err("a disabled advisor must be refused");
        assert!(
            error.contains("disabled for this company"),
            "the refusal must name the switch, not something else: {error}"
        );

        let posted: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM agent_channel_messages
              WHERE company_id = $1 AND channel_id = $2 AND run_id = $3",
        )
        .bind(company_id)
        .bind(channel_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(posted, 0, "a refused advisor must leave no message behind");
    }

    /// The switch is a switch in both directions: the same call that was
    /// refused above succeeds once an operator enables it, so the refusal is
    /// attributable to the policy and not to some unrelated precondition.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn enabling_the_switch_admits_the_same_note(pool: PgPool) {
        let company_id = company_advisor_disabled(&pool).await;
        let channel_id = advisor_channel(&pool, company_id).await;
        let run_id = Uuid::new_v4();
        let post = |company_id, channel_id, run_id| {
            post_advisor_note(
                &pool,
                company_id,
                channel_id,
                run_id,
                "advisor:watcher-1",
                "same note, both times",
                AdvisorNotePolicy::default(),
            )
        };

        post(company_id, channel_id, run_id)
            .await
            .expect_err("refused while disabled");

        sqlx::query(
            "UPDATE companies SET metadata = jsonb_set(
                 COALESCE(metadata, '{}'::jsonb), '{work_package_policy}',
                 COALESCE(metadata->'work_package_policy', '{}'::jsonb)
                   || jsonb_build_object($2::text, true), true)
             WHERE id = $1",
        )
        .bind(company_id)
        .bind(ADVISOR_POLICY_KEY)
        .execute(&pool)
        .await
        .expect("enable advisor");

        let outcome = post(company_id, channel_id, run_id)
            .await
            .expect("admitted once enabled");
        assert_eq!(outcome.notes_used, 1);
    }

    /// One company's switch does not reach another's. The advisor is a
    /// per-company capability, and a global read of the key would hand every
    /// tenant whatever the first one chose.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_switch_does_not_leak_across_companies(pool: PgPool) {
        let enabled = company(&pool).await;
        let disabled = company_advisor_disabled(&pool).await;
        assert!(advisor_enabled(&pool, enabled).await.expect("policy read"));
        assert!(!advisor_enabled(&pool, disabled).await.expect("policy read"));
    }
}

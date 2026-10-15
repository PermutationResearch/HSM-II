//! Universal action lifecycle: `explain → plan → preview → approve → execute → verify`.
//!
//! An action is identified by the digest of its canonical plan input
//! (company, capability, intent, entity bindings, evidence). Each step is a
//! `governance_events` receipt with `subject_type = navigator_action` and
//! `subject_id = action_id`; the current state of an action is derived from
//! its receipts, never from a navigator-owned table. `execute` lowers the
//! action into exactly one canonical task through `create_task_tx`,
//! deduplicated by the action digest, so a replay or a Radar acceptance can
//! never create a second task.
//!
//! Intents that cannot be fulfilled are recorded as capability gaps
//! (`subject_type = capability_gap`, `subject_id = fingerprint`). Frequency is
//! the receipt count per fingerprint; Outcome Radar turns open gaps into
//! proposals whose acceptance creates the deduplicated missing-capability task.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Extension, Json,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::company_os::http_api::VerifiedMutationAdmission;
use crate::company_os::work_package_governance::{redact_text, redact_value, SCOPE_TASKS};
use crate::console::ConsoleState;

use super::context::{self, Binding};
use super::ApiError;

pub(crate) const ACTION_SCHEMA: &str = "hsm.company_os.navigator_action.v1";
pub(crate) const GAP_SCHEMA: &str = "hsm.company_os.capability_gap.v1";
pub(crate) const SUBJECT_ACTION: &str = "navigator_action";
pub(crate) const SUBJECT_GAP: &str = "capability_gap";
pub(crate) const RECEIPT_PLANNED: &str = "company_navigator_action_planned";
pub(crate) const RECEIPT_PREVIEWED: &str = "company_navigator_action_previewed";
pub(crate) const RECEIPT_APPROVED: &str = "company_navigator_action_approved";
pub(crate) const RECEIPT_REJECTED: &str = "company_navigator_action_rejected";
pub(crate) const RECEIPT_EXECUTED: &str = "company_navigator_action_executed";
pub(crate) const RECEIPT_VERIFIED: &str = "company_navigator_action_verified";
pub(crate) const RECEIPT_GAP: &str = "company_navigator_capability_gap";

const MAX_INTENT_CHARS: usize = 4000;
const MAX_NOTE_CHARS: usize = 1000;
const MAX_BINDINGS: usize = 16;
const MAX_EVIDENCE: usize = 32;
const LIST_LIMIT: i64 = 50;

fn db(context: &str, error: sqlx::Error) -> ApiError {
    crate::company_os::db_err(context, error)
}

fn bad(msg: &str) -> ApiError {
    crate::company_os::bad_request(msg)
}

// ---------------------------------------------------------------------------
// Receipts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct Receipt {
    pub id: Uuid,
    pub actor: String,
    pub action: String,
    pub created_at: String,
    pub payload: Value,
}

async fn receipts_for_action_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    action_id: &str,
) -> Result<Vec<Receipt>, ApiError> {
    let rows = sqlx::query(
        r#"SELECT id, actor, action, created_at::text AS created_at, payload
           FROM governance_events
           WHERE company_id=$1 AND subject_type=$2 AND subject_id=$3
           ORDER BY created_at, id"#,
    )
    .bind(company_id)
    .bind(SUBJECT_ACTION)
    .bind(action_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db("navigator action receipts", error))?;
    Ok(rows
        .iter()
        .map(|row| Receipt {
            id: row.get("id"),
            actor: row.get("actor"),
            action: row.get("action"),
            created_at: row.get("created_at"),
            payload: row.get::<SqlxJson<Value>, _>("payload").0,
        })
        .collect())
}

async fn record_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    governance: &Value,
) -> Result<Uuid, ApiError> {
    crate::company_os::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        action,
        subject_type,
        subject_id,
        redact_value(&payload),
        governance,
    )
    .await
}

/// Redact a plan payload the way its operand fields are actually consumed:
/// wholesale for sensitive keys (defense in depth), `redact_text` for every
/// other string. Unlike `record_tx`'s `redact_value`, this does not run the
/// high-entropy secret heuristic, because `execute_action_tx` reads this
/// receipt's `task_preview`/`evidence_refs` back out verbatim to build the
/// task's title, specification, capability refs and evidence refs -- the same
/// operand fields `create_task_tx` itself redacts with `redact_text`. Using
/// the stricter heuristic here would permanently turn legitimate high-entropy
/// identifiers (message ids, crypto addresses) into "[redacted]" in the
/// created task, with no way to recover them later.
fn redact_operand_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (key, v) in map {
                if crate::company_os::work_package_governance::key_is_sensitive(key) {
                    out.insert(key.clone(), Value::String("[redacted]".to_owned()));
                } else {
                    out.insert(key.clone(), redact_operand_value(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_operand_value).collect()),
        Value::String(s) => Value::String(redact_text(s)),
        other => other.clone(),
    }
}

/// Record the `planned` receipt specifically -- see `redact_operand_value`
/// for why it cannot share `record_tx`'s redaction.
async fn record_plan_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action_id: &str,
    payload: Value,
    governance: &Value,
) -> Result<Uuid, ApiError> {
    crate::company_os::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        RECEIPT_PLANNED,
        SUBJECT_ACTION,
        action_id,
        redact_operand_value(&payload),
        governance,
    )
    .await
}

// ---------------------------------------------------------------------------
// Action state derived from receipts
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct ActionState {
    pub action_id: String,
    pub planned: Receipt,
    pub previewed: Option<Receipt>,
    pub approval: Option<Receipt>,
    pub executed: Option<Receipt>,
    pub verified: Option<Receipt>,
}

impl ActionState {
    fn from_receipts(action_id: &str, receipts: Vec<Receipt>) -> Option<Self> {
        let mut planned = None;
        let mut previewed = None;
        let mut approval = None;
        let mut executed = None;
        let mut verified = None;
        for receipt in receipts {
            match receipt.action.as_str() {
                RECEIPT_PLANNED => planned.get_or_insert(receipt),
                RECEIPT_PREVIEWED => previewed.get_or_insert(receipt),
                RECEIPT_APPROVED | RECEIPT_REJECTED => approval.get_or_insert(receipt),
                RECEIPT_EXECUTED => executed.get_or_insert(receipt),
                // The newest verification wins: a re-verification after a
                // repair must be able to flip a failed verdict.
                RECEIPT_VERIFIED => {
                    verified = Some(receipt);
                    continue;
                }
                _ => continue,
            };
        }
        Some(Self {
            action_id: action_id.to_owned(),
            planned: planned?,
            previewed,
            approval,
            executed,
            verified,
        })
    }

    pub fn plan(&self) -> &Value {
        &self.planned.payload
    }

    pub fn capability_id(&self) -> &str {
        self.plan()["capability_id"].as_str().unwrap_or("")
    }

    pub fn approval_required(&self) -> bool {
        self.plan()["approval_required"].as_bool().unwrap_or(true)
    }

    pub fn approved(&self) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|receipt| receipt.action == RECEIPT_APPROVED)
    }

    pub fn rejected(&self) -> bool {
        self.approval
            .as_ref()
            .is_some_and(|receipt| receipt.action == RECEIPT_REJECTED)
    }

    pub fn task_id(&self) -> Option<Uuid> {
        self.executed
            .as_ref()
            .and_then(|receipt| receipt.payload["task_id"].as_str())
            .and_then(|id| Uuid::parse_str(id).ok())
    }

    pub fn status(&self) -> &'static str {
        if let Some(verified) = &self.verified {
            return if verified.payload["status"] == "verified" {
                "verified"
            } else {
                "verification_failed"
            };
        }
        if self.executed.is_some() {
            return "executed";
        }
        if self.rejected() {
            return "rejected";
        }
        if self.approved() {
            return "approved";
        }
        if self.previewed.is_some() {
            return "previewed";
        }
        "planned"
    }

    pub fn next_action(&self) -> String {
        match self.status() {
            "planned" => "preview: POST …/preview to see the exact task this action would create".into(),
            "previewed" if self.approval_required() => {
                "approve: an active owner/admin other than the planner posts {\"decision\":\"approve\"} to …/approve".into()
            }
            "previewed" | "approved" => {
                "execute: POST …/execute (or accept the proposal in Outcome Radar) to create the canonical task".into()
            }
            "rejected" => "closed: the approver rejected this action; plan a revised action if still needed".into(),
            "executed" => "verify: POST …/verify to prove the task and receipts are bound".into(),
            "verified" => match (self.task_display_number(), self.task_id()) {
                (Some(number), Some(id)) => {
                    format!("track task #{number} ({id}); Outcome Radar surfaces follow-ups")
                }
                _ => "track the created task; Outcome Radar surfaces follow-ups".into(),
            },
            // execute_action_tx returns its idempotent early-execution outcome
            // once `executed` is set, so re-running execute cannot repair a
            // failed verification; the task or its receipts drifted and need
            // direct inspection (or a fresh action if the task is gone).
            _ => "investigate: verification failed and execute will not repair it (it is idempotent once executed); inspect the failed checks and fix the task or its receipts directly, or plan a new action if the task no longer exists".into(),
        }
    }

    fn task_display_number(&self) -> Option<i64> {
        self.executed
            .as_ref()
            .and_then(|receipt| receipt.payload["task_display_number"].as_i64())
    }

    fn receipt_evidence(&self) -> Vec<Value> {
        let mut out = Vec::new();
        let mut push = |step: &str, receipt: &Receipt| {
            out.push(json!({
                "step": step,
                "receipt_id": receipt.id,
                "action": receipt.action,
                "actor": receipt.actor,
                "recorded_at": receipt.created_at,
            }));
        };
        push("plan", &self.planned);
        if let Some(receipt) = &self.previewed {
            push("preview", receipt);
        }
        if let Some(receipt) = &self.approval {
            push("approve", receipt);
        }
        if let Some(receipt) = &self.executed {
            push("execute", receipt);
        }
        if let Some(receipt) = &self.verified {
            push("verify", receipt);
        }
        out
    }

    pub fn receipt_ids(&self) -> Vec<Uuid> {
        self.receipt_evidence()
            .iter()
            .filter_map(|r| {
                r["receipt_id"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
            })
            .collect()
    }

    /// The one result envelope every step shares.
    pub fn envelope(&self, company_id: Uuid, step: &str) -> Value {
        let plan = self.plan();
        let approval_status = if !self.approval_required() {
            "not_required"
        } else if self.approved() {
            "approved"
        } else if self.rejected() {
            "rejected"
        } else {
            "pending"
        };
        json!({
            "schema": ACTION_SCHEMA,
            "company_id": company_id,
            "action_id": self.action_id,
            "capability_id": self.capability_id(),
            "capability_title": plan["capability_title"],
            "step": step,
            "status": self.status(),
            "intent": plan["intent"],
            "entity_bindings": plan["entity_bindings"],
            "changed_state": {
                "task_id": self.task_id(),
                "task_display_number": self.task_display_number(),
                "task_state": self.executed.as_ref().map(|r| r["task_state"].clone()).unwrap_or(Value::Null),
                "task_preview": plan["task_preview"],
            },
            "evidence": {
                "evidence_refs": plan["evidence_refs"],
                "receipts": self.receipt_evidence(),
                "verification": self.verified.as_ref().map(|r| r.payload["checks"].clone()).unwrap_or(Value::Null),
            },
            "receipt_ids": self.receipt_ids(),
            "approval": {
                "required": self.approval_required(),
                "status": approval_status,
                "decided_by": self.approval.as_ref().map(|r| r.actor.clone()),
                "decided_at": self.approval.as_ref().map(|r| r.created_at.clone()),
                "note": self.approval.as_ref().map(|r| r.payload["note"].clone()).unwrap_or(Value::Null),
                "planned_by": self.planned.actor,
            },
            "next_action": self.next_action(),
            "radar_id": format!("navigator:{}", self.planned.id),
            "routes": super::routes(Some(company_id))["actions"],
        })
    }

    /// Compact row for lists and cross-domain context.
    pub fn summary(&self) -> Value {
        json!({
            "action_id": self.action_id,
            "capability_id": self.capability_id(),
            "status": self.status(),
            "title": self.plan()["task_preview"]["title"],
            "entity_bindings": self.plan()["entity_bindings"],
            "task_id": self.task_id(),
            "planned_by": self.planned.actor,
            "planned_at": self.planned.created_at,
            "next_action": self.next_action(),
            "radar_id": format!("navigator:{}", self.planned.id),
        })
    }
}

impl std::ops::Index<&str> for Receipt {
    type Output = Value;
    fn index(&self, key: &str) -> &Value {
        &self.payload[key]
    }
}

pub(crate) async fn load_action_state_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    action_id: &str,
) -> Result<Option<ActionState>, ApiError> {
    let receipts = receipts_for_action_tx(tx, company_id, action_id).await?;
    Ok(ActionState::from_receipts(action_id, receipts))
}

pub(crate) async fn load_action_state(
    pool: &PgPool,
    company_id: Uuid,
    action_id: &str,
) -> Result<Option<ActionState>, ApiError> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db("navigator action read", error))?;
    let state = load_action_state_tx(&mut tx, company_id, action_id).await?;
    tx.commit()
        .await
        .map_err(|error| db("navigator action read commit", error))?;
    Ok(state)
}

/// Actions whose plan binds `canonical_ref` (used by the entity resolver).
pub(crate) async fn actions_bound_to(
    pool: &PgPool,
    company_id: Uuid,
    canonical_ref: &str,
    limit: i64,
) -> Result<Vec<Value>, ApiError> {
    let needle = json!([{ "canonical_ref": canonical_ref }]);
    let action_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT subject_id FROM governance_events
           WHERE company_id=$1 AND action=$2 AND subject_type=$3
             AND payload -> 'entity_bindings' @> $4
           ORDER BY created_at DESC LIMIT $5"#,
    )
    .bind(company_id)
    .bind(RECEIPT_PLANNED)
    .bind(SUBJECT_ACTION)
    .bind(SqlxJson(needle))
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|error| db("navigator actions bound to entity", error))?;
    let mut out = Vec::new();
    for action_id in action_ids {
        if let Some(state) = load_action_state(pool, company_id, &action_id).await? {
            out.push(state.summary());
        }
    }
    Ok(out)
}

/// Actions that created `task_id` (used by the entity resolver).
pub(crate) async fn actions_for_task(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Vec<Value>, ApiError> {
    let action_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT subject_id FROM governance_events
           WHERE company_id=$1 AND action=$2 AND subject_type=$3
             AND payload ->> 'task_id' = $4
           ORDER BY created_at DESC LIMIT 10"#,
    )
    .bind(company_id)
    .bind(RECEIPT_EXECUTED)
    .bind(SUBJECT_ACTION)
    .bind(task_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(|error| db("navigator actions for task", error))?;
    let mut out = Vec::new();
    for action_id in action_ids {
        if let Some(state) = load_action_state(pool, company_id, &action_id).await? {
            out.push(state.summary());
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlanBody {
    /// Catalogue id. `null` means the agent found no capability for the
    /// intent; the navigator then records a capability gap.
    #[serde(default)]
    capability_id: Option<String>,
    /// Object matching the capability's `input_schema`: `<kind>_ref` entity
    /// references, `intent`, optional `evidence_refs`.
    #[serde(default)]
    input: Value,
    /// Directly responsible persona for the lowered task.
    #[serde(default)]
    owner_persona: Option<String>,
    #[serde(default)]
    priority: Option<i32>,
    #[serde(default)]
    due_at: Option<DateTime<Utc>>,
    /// Why this matters; kept on gap receipts so the roadmap carries impact.
    #[serde(default)]
    business_impact: Option<String>,
}

fn clean_text(value: Option<&str>, max: usize, field: &str) -> Result<Option<String>, ApiError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let cleaned = redact_text(
        value
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim(),
    );
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.chars().count() > max {
        return Err(bad(&format!(
            "{field} must contain at most {max} characters"
        )));
    }
    Ok(Some(cleaned))
}

fn input_intent(input: &Value) -> Result<String, ApiError> {
    clean_text(input["intent"].as_str(), MAX_INTENT_CHARS, "input.intent")?
        .ok_or_else(|| bad("input.intent is required"))
}

/// `<kind>_ref` keys of the input object, as `(kind, raw reference)`.
fn input_bindings(input: &Value) -> Result<Vec<(String, String)>, ApiError> {
    let Some(object) = input.as_object() else {
        return Err(bad("input must be an object"));
    };
    let mut out = Vec::new();
    for (key, value) in object {
        let Some(kind) = key.strip_suffix("_ref") else {
            continue;
        };
        let Some(raw) = value.as_str() else {
            return Err(bad(&format!("input.{key} must be a string reference")));
        };
        let raw = raw.trim();
        if raw.is_empty() || raw.chars().count() > 256 {
            return Err(bad(&format!("input.{key} must be 1..256 characters")));
        }
        if context::domain(kind).is_none() {
            return Err(bad(&format!(
                "input.{key}: `{kind}` is not a known entity domain"
            )));
        }
        out.push((kind.to_owned(), raw.to_owned()));
    }
    if out.len() > MAX_BINDINGS {
        return Err(bad(&format!(
            "at most {MAX_BINDINGS} entity references per action"
        )));
    }
    out.sort();
    Ok(out)
}

fn input_evidence(input: &Value) -> Result<Vec<String>, ApiError> {
    // A present-but-wrong-shaped evidence_refs (e.g. a single string instead
    // of an array) must be rejected, not silently treated as "no evidence
    // supplied" -- the caller did supply evidence, and the plan would
    // otherwise misreport it as absent.
    let items = match &input["evidence_refs"] {
        Value::Null => return Ok(Vec::new()),
        Value::Array(items) => items,
        _ => return Err(bad("input.evidence_refs must be an array of strings")),
    };
    if items.len() > MAX_EVIDENCE {
        return Err(bad(&format!("at most {MAX_EVIDENCE} evidence_refs")));
    }
    let mut out = items
        .iter()
        .map(|item| {
            item.as_str()
                .map(|s| redact_text(s.trim()))
                .filter(|s| !s.is_empty() && s.chars().count() <= 512)
                .ok_or_else(|| bad("evidence_refs entries must be non-empty strings (max 512)"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    out.sort();
    out.dedup();
    Ok(out)
}

fn shorten(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    let prefix = value
        .chars()
        .take(max.saturating_sub(1))
        .collect::<String>();
    format!("{prefix}…")
}

fn slug(value: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in value.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_owned()
}

pub(crate) fn action_digest(
    company_id: Uuid,
    capability_id: &str,
    intent: &str,
    bindings: &[Binding],
    evidence_refs: &[String],
    owner_persona: Option<&str>,
    priority: Option<i32>,
    due_at: Option<DateTime<Utc>>,
) -> String {
    let mut refs = bindings
        .iter()
        .map(|b| b.canonical_ref.clone())
        .collect::<Vec<_>>();
    refs.sort();
    // owner_persona/priority/due_at are part of the digest so that
    // re-planning the same intent/bindings/evidence with a corrected owner,
    // priority or due date gets a distinct action_id instead of silently
    // returning (and executing) the stale original plan.
    crate::company_os::event_signatures::payload_digest(&json!({
        "schema": ACTION_SCHEMA,
        "company_id": company_id,
        "capability_id": capability_id,
        "intent": intent,
        "entity_bindings": refs,
        "evidence_refs": evidence_refs,
        "owner_persona": owner_persona,
        "priority": priority,
        "due_at": due_at.map(|d| d.to_rfc3339()),
    }))
}

struct PlanInput<'a> {
    capability: &'a Value,
    intent: &'a str,
    bindings: &'a [Binding],
    evidence_refs: &'a [String],
    owner_persona: Option<&'a str>,
    priority: Option<i32>,
    due_at: Option<DateTime<Utc>>,
}

fn build_plan(company_id: Uuid, action_id: &str, input: PlanInput<'_>) -> Value {
    let capability_id = input.capability["id"].as_str().unwrap_or("");
    let capability_title = input.capability["title"].as_str().unwrap_or(capability_id);
    let approval_required = input.capability["approval"] == "required";
    let binding_lines = input
        .bindings
        .iter()
        .map(|b| format!("- {} ({})", b.canonical_ref, b.status))
        .collect::<Vec<_>>()
        .join("\n");
    let evidence_lines = if input.evidence_refs.is_empty() {
        "- none supplied".to_owned()
    } else {
        input
            .evidence_refs
            .iter()
            .map(|e| format!("- {e}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let title = format!(
        "{}: {}",
        capability_title
            .chars()
            .enumerate()
            .map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c })
            .collect::<String>(),
        shorten(input.intent, 96)
    );
    let specification = format!(
        "{intent}\n\nCapability: {capability_id}\nNavigator action: {action_id}\n\nEntity bindings:\n{binding_lines}\n\nEvidence:\n{evidence_lines}\n\nLifecycle: explain → plan → preview → approve → execute → verify. Receipts are keyed by the action id above.",
        intent = input.intent,
    );
    let mut capability_refs = vec![
        json!({"kind": "ticket", "ref": format!("navigator:{action_id}"), "role": "navigator_action"}),
        json!({"kind": "label", "ref": format!("capability:{capability_id}")}),
    ];
    for binding in input.bindings {
        capability_refs.push(json!({
            "kind": "label",
            "ref": format!("entity:{}", binding.canonical_ref),
        }));
    }
    let mut tags = vec!["company-navigator".to_owned()];
    if input.capability["source"] == super::PROPERTY_PACK_SOURCE {
        tags.push("property-operations".to_owned());
    }
    tags.push(format!("capability:{}", slug(capability_id)));
    let mut dedupe_keys = vec![format!("navigator:{action_id}")];
    dedupe_keys.extend(
        input
            .bindings
            .iter()
            .map(|b| format!("entity:{}:{}", b.canonical_ref, capability_id)),
    );
    json!({
        "schema": ACTION_SCHEMA,
        "action_id": action_id,
        "company_id": company_id,
        "capability_id": capability_id,
        "capability_title": capability_title,
        "capability_source": input.capability["source"],
        "effect": input.capability["effect"],
        "risk_class": input.capability["risk_class"],
        "approval_required": approval_required,
        "intent": input.intent,
        "entity_bindings": input.bindings.iter().map(Binding::to_json).collect::<Vec<_>>(),
        "evidence_refs": input.evidence_refs,
        "task_preview": {
            "title": title,
            "specification": specification,
            "source": "api",
            "source_ref": format!("navigator:{action_id}"),
            "intent": capability_id,
            "capability_refs": capability_refs,
            "tags": tags,
            "dedupe_keys": dedupe_keys,
            "owner_persona": input.owner_persona,
            "priority": input.priority,
            "due_at": input.due_at.map(|d| d.to_rfc3339()),
            "requires_human": approval_required,
        },
        "steps": super::ACTION_LIFECYCLE,
        "expected_receipts": input.capability["expected_receipts"],
    })
}

/// A plan that stopped before a receipt could be written. Same envelope
/// shape, so callers parse one thing.
fn blocked_envelope(
    company_id: Uuid,
    status: &str,
    reason: &str,
    capability_id: Option<&str>,
    bindings: &[Binding],
    plan: Option<Value>,
    next_action: &str,
) -> Value {
    json!({
        "schema": ACTION_SCHEMA,
        "company_id": company_id,
        "action_id": plan.as_ref().and_then(|p| p["action_id"].as_str()).map(str::to_owned),
        "capability_id": capability_id,
        "capability_title": plan.as_ref().map(|p| p["capability_title"].clone()).unwrap_or(Value::Null),
        "step": "plan",
        "status": status,
        "reason": reason,
        "intent": plan.as_ref().map(|p| p["intent"].clone()).unwrap_or(Value::Null),
        "entity_bindings": bindings.iter().map(Binding::to_json).collect::<Vec<_>>(),
        "changed_state": {"task_id": Value::Null, "task_preview": plan.as_ref().map(|p| p["task_preview"].clone()).unwrap_or(Value::Null)},
        "evidence": {"evidence_refs": plan.as_ref().map(|p| p["evidence_refs"].clone()).unwrap_or(json!([])), "receipts": []},
        "receipt_ids": [],
        "approval": {"required": plan.as_ref().map(|p| p["approval_required"].clone()).unwrap_or(Value::Null), "status": "not_started"},
        "next_action": next_action,
        "routes": super::routes(Some(company_id))["actions"],
    })
}

// ---------------------------------------------------------------------------
// Capability gaps
// ---------------------------------------------------------------------------

const STOPWORDS: &[&str] = &[
    "about", "after", "again", "against", "because", "before", "being", "between", "could", "does",
    "doing", "during", "each", "from", "have", "having", "into", "more", "most", "need", "other",
    "over", "please", "should", "some", "such", "than", "that", "their", "them", "then", "there",
    "these", "they", "this", "those", "through", "under", "until", "very", "want", "were", "what",
    "when", "where", "which", "while", "will", "with", "would", "your",
];

/// Stable terms for gap deduplication: lowercase alphanumeric words of at
/// least four characters, stopwords removed, sorted, capped at eight.
fn intent_terms(intent: &str) -> Vec<String> {
    let mut terms = intent
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4 && !STOPWORDS.contains(w))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    terms.sort();
    terms.dedup();
    terms.truncate(8);
    terms
}

pub(crate) fn gap_fingerprint(
    requested_capability_id: Option<&str>,
    entity_kinds: &[String],
    intent: &str,
) -> String {
    crate::company_os::event_signatures::payload_digest(&json!({
        "schema": GAP_SCHEMA,
        "requested_capability_id": requested_capability_id,
        "entity_kinds": entity_kinds,
        "intent_terms": intent_terms(intent),
    }))
}

fn suggested_capabilities(intent: &str, entity_kinds: &[String]) -> Vec<String> {
    let terms = intent_terms(intent);
    let mut scored = super::property_capabilities()
        .into_iter()
        .filter_map(|capability| {
            let id = capability["id"].as_str()?.to_owned();
            let haystack = format!(
                "{} {} {}",
                id.replace('.', " "),
                capability["title"].as_str().unwrap_or(""),
                capability["description"].as_str().unwrap_or("")
            )
            .to_lowercase();
            let kinds = capability["entity_types"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
                .unwrap_or_default();
            let score = terms
                .iter()
                .filter(|t| haystack.contains(t.as_str()))
                .count()
                + entity_kinds
                    .iter()
                    .filter(|k| kinds.contains(&k.as_str()))
                    .count()
                    * 2;
            (score > 0).then_some((score, id))
        })
        .collect::<Vec<_>>();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(3).map(|(_, id)| id).collect()
}

struct GapRecordInput<'a> {
    requested_capability_id: Option<&'a str>,
    intent: &'a str,
    raw_bindings: &'a [(String, String)],
    missing: Value,
    business_impact: Option<&'a str>,
    dri: Option<&'a str>,
}

async fn gap_frequency_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    fingerprint: &str,
) -> Result<(i64, Option<Uuid>, Option<String>), ApiError> {
    let row = sqlx::query(
        r#"SELECT count(*)::bigint AS frequency,
                  (array_agg(id ORDER BY created_at, id))[1] AS first_receipt_id,
                  min(created_at)::text AS first_seen
           FROM governance_events
           WHERE company_id=$1 AND action=$2 AND subject_type=$3 AND subject_id=$4"#,
    )
    .bind(company_id)
    .bind(RECEIPT_GAP)
    .bind(SUBJECT_GAP)
    .bind(fingerprint)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db("navigator gap frequency", error))?;
    Ok((
        row.get("frequency"),
        row.get("first_receipt_id"),
        row.get("first_seen"),
    ))
}

fn gap_envelope(
    company_id: Uuid,
    fingerprint: &str,
    input: &GapRecordInput<'_>,
    suggested: &[String],
    frequency: i64,
    first_receipt_id: Option<Uuid>,
    first_seen: Option<String>,
    receipt_id: Option<Uuid>,
) -> Value {
    json!({
        "schema": GAP_SCHEMA,
        "company_id": company_id,
        "action_id": Value::Null,
        "step": "plan",
        "status": "gap",
        "fingerprint": fingerprint,
        "requested_capability_id": input.requested_capability_id,
        "intent": input.intent,
        "entity_bindings": input.raw_bindings.iter().map(|(kind, raw)| json!({"kind": kind, "input_ref": raw})).collect::<Vec<_>>(),
        "missing": input.missing,
        "suggested_capabilities": suggested,
        "business_impact": input.business_impact,
        "dri": input.dri,
        "frequency": frequency,
        "first_seen": first_seen,
        "recorded": receipt_id.is_some(),
        "changed_state": {"task_id": Value::Null},
        "evidence": {"receipts": receipt_id.map(|id| vec![json!({"step":"plan","receipt_id":id,"action":RECEIPT_GAP})]).unwrap_or_default()},
        "receipt_ids": receipt_id.map(|id| vec![id]).unwrap_or_default(),
        "approval": {"required": false, "status": "not_applicable"},
        "radar_id": first_receipt_id.map(|id| format!("gap:{id}")),
        "next_action": if receipt_id.is_some() {
            "review the capability gap in Outcome Radar; accepting it creates the deduplicated missing-capability task"
        } else {
            "safe mode blocked recording; retry once safe mode is disabled"
        },
        "routes": super::routes(Some(company_id)),
    })
}

// ---------------------------------------------------------------------------
// Mutation gate shared by every POST step
// ---------------------------------------------------------------------------

struct Admitted {
    actor: String,
    governance: Value,
}

async fn admit_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
) -> Result<Admitted, ApiError> {
    admit_tx_with_scope(tx, company_id, headers, admission, SCOPE_TASKS).await
}

async fn admit_tx_with_scope(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<Admitted, ApiError> {
    crate::company_os::http_api::lock_mutation_authority_tx(tx, company_id, scope).await?;
    let (actor, governance) = crate::company_os::http_api::revalidate_mutation_admission_tx(
        tx, headers, admission, scope,
    )
    .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("company-navigator:{company_id}"))
        .execute(&mut **tx)
        .await
        .map_err(|error| db("navigator action lock", error))?;
    Ok(Admitted { actor, governance })
}

fn pool_of(state: &ConsoleState) -> Result<PgPool, ApiError> {
    state
        .company_db
        .clone()
        .ok_or_else(crate::company_os::no_db)
}

pub(crate) async fn plan_action(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<PlanBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = pool_of(&state)?;
    crate::company_os::verify_company(&pool, company_id).await?;
    admission.require_company(company_id)?;

    let intent = input_intent(&body.input)?;
    let raw_bindings = input_bindings(&body.input)?;
    let evidence_refs = input_evidence(&body.input)?;
    let owner_persona = clean_text(body.owner_persona.as_deref(), 120, "owner_persona")?;
    let business_impact = clean_text(
        body.business_impact.as_deref(),
        MAX_NOTE_CHARS,
        "business_impact",
    )?;
    let requested = body
        .capability_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let safe_mode = super::safe_mode_enabled(&pool, company_id).await?;

    let capability = requested.and_then(super::find_lowerable_capability);
    let Some(capability) = capability else {
        // A catalogued capability that does not lower through the task
        // lifecycle is not a gap: the capability exists, its path differs.
        if let Some(id) = requested {
            if super::catalogue_entry(id, safe_mode).is_some() {
                return Ok(Json(blocked_envelope(
                    company_id,
                    "unsupported_lowering",
                    "this capability executes through the governed run capability path or is a read-only projection; the navigator task lifecycle does not lower it",
                    Some(id),
                    &[],
                    None,
                    "call the capability's own route, or plan a property-operations capability",
                )));
            }
        }
        let entity_kinds = raw_bindings
            .iter()
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        let fingerprint = gap_fingerprint(requested, &entity_kinds, &intent);
        let suggested = suggested_capabilities(&intent, &entity_kinds);
        let gap = GapRecordInput {
            requested_capability_id: requested,
            intent: &intent,
            raw_bindings: &raw_bindings,
            missing: json!({
                "kind": "capability",
                "detail": match requested {
                    Some(id) => format!("`{id}` is not in the capability catalogue"),
                    None => "no catalogued capability matched the intent".to_owned(),
                },
                "entity_kinds": entity_kinds,
            }),
            business_impact: business_impact.as_deref(),
            dri: owner_persona.as_deref(),
        };
        if safe_mode {
            return Ok(Json(gap_envelope(
                company_id,
                &fingerprint,
                &gap,
                &suggested,
                0,
                None,
                None,
                None,
            )));
        }
        let mut tx = pool
            .begin()
            .await
            .map_err(|e| db("navigator gap begin", e))?;
        let admitted = admit_tx(&mut tx, company_id, &headers, &admission).await?;
        let receipt_id = record_tx(
            &mut tx,
            company_id,
            &admitted.actor,
            RECEIPT_GAP,
            SUBJECT_GAP,
            &fingerprint,
            json!({
                "schema": GAP_SCHEMA,
                "fingerprint": fingerprint,
                "requested_capability_id": gap.requested_capability_id,
                "intent": gap.intent,
                "entity_bindings": gap.raw_bindings.iter().map(|(kind, raw)| json!({"kind": kind, "input_ref": raw})).collect::<Vec<_>>(),
                "missing": gap.missing,
                "suggested_capabilities": suggested,
                "business_impact": gap.business_impact,
                "dri": gap.dri,
            }),
            &admitted.governance,
        )
        .await?;
        let (frequency, first_receipt_id, first_seen) =
            gap_frequency_tx(&mut tx, company_id, &fingerprint).await?;
        tx.commit()
            .await
            .map_err(|e| db("navigator gap commit", e))?;
        return Ok(Json(gap_envelope(
            company_id,
            &fingerprint,
            &gap,
            &suggested,
            frequency,
            first_receipt_id,
            first_seen,
            Some(receipt_id),
        )));
    };

    let capability_id = capability["id"].as_str().unwrap_or_default().to_owned();
    // Required input keys come from the published input_schema, so the
    // catalogue and the lifecycle can never disagree.
    let missing_required = capability["input_schema"]["required"]
        .as_array()
        .map(|required| {
            required
                .iter()
                .filter_map(Value::as_str)
                .filter(|key| body.input.get(*key).is_none())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if !missing_required.is_empty() {
        return Err(bad(&format!(
            "input is missing required keys: {}",
            missing_required.join(", ")
        )));
    }
    let accepted_kinds = capability["entity_types"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some((kind, _)) = raw_bindings
        .iter()
        .find(|(kind, _)| !accepted_kinds.contains(&kind.as_str()))
    {
        return Err(bad(&format!(
            "`{capability_id}` does not accept `{kind}_ref`; accepted: {}",
            accepted_kinds.join(", ")
        )));
    }

    let mut bindings = Vec::with_capacity(raw_bindings.len());
    for (kind, raw) in &raw_bindings {
        bindings.push(context::resolve_binding(&pool, company_id, kind, raw).await?);
    }
    let action_id = action_digest(
        company_id,
        &capability_id,
        &intent,
        &bindings,
        &evidence_refs,
        owner_persona.as_deref(),
        body.priority,
        body.due_at,
    );
    let plan = build_plan(
        company_id,
        &action_id,
        PlanInput {
            capability: &capability,
            intent: &intent,
            bindings: &bindings,
            evidence_refs: &evidence_refs,
            owner_persona: owner_persona.as_deref(),
            priority: body.priority,
            due_at: body.due_at,
        },
    );
    if let Some(unresolved) = bindings
        .iter()
        .find(|b| matches!(b.status, "unresolved" | "ambiguous"))
    {
        return Ok(Json(blocked_envelope(
            company_id,
            "blocked_unresolved_entity",
            &format!(
                "`{}` is {} in its canonical store",
                unresolved.input_ref, unresolved.status
            ),
            Some(&capability_id),
            &bindings,
            Some(plan),
            "resolve the entity via …/navigator/context and plan again with its canonical reference",
        )));
    }
    if safe_mode {
        return Ok(Json(blocked_envelope(
            company_id,
            "blocked_safe_mode",
            "global safe mode denies mutations; the plan is shown but not recorded",
            Some(&capability_id),
            &bindings,
            Some(plan),
            "an owner/admin disables safe mode, then plan again",
        )));
    }

    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db("navigator plan begin", e))?;
    let admitted = admit_tx(&mut tx, company_id, &headers, &admission).await?;
    let existing = load_action_state_tx(&mut tx, company_id, &action_id).await?;
    let state = match existing {
        Some(state) => state,
        None => {
            record_plan_tx(
                &mut tx,
                company_id,
                &admitted.actor,
                &action_id,
                plan,
                &admitted.governance,
            )
            .await?;
            load_action_state_tx(&mut tx, company_id, &action_id)
                .await?
                .ok_or_else(|| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":"planned receipt was not readable in its own transaction"})),
                    )
                })?
        }
    };
    tx.commit()
        .await
        .map_err(|e| db("navigator plan commit", e))?;
    Ok(Json(state.envelope(company_id, "plan")))
}

// ---------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------

fn validate_action_id(action_id: &str) -> Result<(), ApiError> {
    if action_id.len() != 64 || !action_id.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad("action_id must be the 64-hex action digest"));
    }
    Ok(())
}

pub(crate) async fn preview_action(
    State(state): State<ConsoleState>,
    Path((company_id, action_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    validate_action_id(&action_id)?;
    let pool = pool_of(&state)?;
    crate::company_os::verify_company(&pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db("navigator preview begin", e))?;
    let admitted = admit_tx(&mut tx, company_id, &headers, &admission).await?;
    let Some(mut action) = load_action_state_tx(&mut tx, company_id, &action_id).await? else {
        return Err(crate::company_os::not_found("navigator action not found"));
    };
    if action.previewed.is_none() {
        record_tx(
            &mut tx,
            company_id,
            &admitted.actor,
            RECEIPT_PREVIEWED,
            SUBJECT_ACTION,
            &action_id,
            json!({
                "schema": ACTION_SCHEMA,
                "action_id": action_id,
                "capability_id": action.capability_id(),
                "task_preview": action.plan()["task_preview"],
                "approval_required": action.approval_required(),
                "would_change": {
                    "tasks": "insert one row deduplicated by navigator:<action_id>",
                    "task_events": "one `created` event",
                    "governance_events": ["task_created", RECEIPT_EXECUTED],
                },
            }),
            &admitted.governance,
        )
        .await?;
        action = load_action_state_tx(&mut tx, company_id, &action_id)
            .await?
            .unwrap_or(action);
    }
    tx.commit()
        .await
        .map_err(|e| db("navigator preview commit", e))?;
    Ok(Json(action.envelope(company_id, "preview")))
}

// ---------------------------------------------------------------------------
// Approve
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApproveBody {
    decision: ApprovalDecision,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ApprovalDecision {
    Approve,
    Reject,
}

pub(crate) async fn approve_action(
    State(state): State<ConsoleState>,
    Path((company_id, action_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    Json(body): Json<ApproveBody>,
) -> Result<Json<Value>, ApiError> {
    validate_action_id(&action_id)?;
    let note = clean_text(body.note.as_deref(), MAX_NOTE_CHARS, "note")?;
    let pool = pool_of(&state)?;
    crate::company_os::verify_company(&pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db("navigator approve begin", e))?;
    let admitted = match admit_tx_with_scope(
        &mut tx,
        company_id,
        &headers,
        &admission,
        crate::company_os::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await
    {
        Ok(admitted) => admitted,
        Err(refusal) => {
            // A principal that is not a live human membership is refused by
            // the human-approval revalidation; receipt it on this action.
            drop(tx);
            if crate::company_os::agent_oversight::is_reserved_authority_refusal(&refusal) {
                crate::company_os::http_worker::record_governance_refusal(
                    &state,
                    company_id,
                    &admission.actor,
                    "navigator_action_approval_refused",
                    SUBJECT_ACTION,
                    action_id.clone(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let Some(mut action) = load_action_state_tx(&mut tx, company_id, &action_id).await? else {
        return Err(crate::company_os::not_found("navigator action not found"));
    };
    if action.executed.is_some() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"navigator action already executed; approval is closed"})),
        ));
    }
    let requested = match body.decision {
        ApprovalDecision::Approve => RECEIPT_APPROVED,
        ApprovalDecision::Reject => RECEIPT_REJECTED,
    };
    if let Some(existing) = &action.approval {
        if existing.action != requested {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"navigator action already has a different approval decision"})),
            ));
        }
        tx.commit()
            .await
            .map_err(|e| db("navigator approve commit", e))?;
        let mut envelope = action.envelope(company_id, "approve");
        envelope["idempotent"] = json!(true);
        return Ok(Json(envelope));
    }
    if action.planned.actor.eq_ignore_ascii_case(&admitted.actor) {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "navigator_action_approval_separation_required",
                "code": "navigator_action_approval_separation_required",
                "reason_code": "navigator_action_approval_separation_required",
                "detail": "the planning principal cannot decide its own action",
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %action_id, %error, "navigator separation refusal rollback failed");
        }
        crate::company_os::http_worker::record_governance_refusal(
            &state,
            company_id,
            &admitted.actor,
            "navigator_action_approval_refused",
            SUBJECT_ACTION,
            action_id.clone(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let Some(human_authority) =
        crate::company_os::tool_call_approvals::active_human_decider_authority_tx(
            &mut tx,
            company_id,
            &admitted.actor,
            &admitted.governance,
        )
        .await
        .map_err(|error| db("navigator human approver authority", error))?
    else {
        let refusal = crate::company_os::tool_call_approvals::human_membership_required();
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %action_id, %error, "navigator approval refusal rollback failed");
        }
        crate::company_os::http_worker::record_governance_refusal(
            &state,
            company_id,
            &admitted.actor,
            "navigator_action_approval_refused",
            SUBJECT_ACTION,
            action_id.clone(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    if !human_authority.role.eq_ignore_ascii_case("owner")
        && !human_authority.role.eq_ignore_ascii_case("admin")
    {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"active owner/admin human membership required to approve a navigator action",
                "code":"owner_admin_authority_required",
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %action_id, %error, "navigator approval refusal rollback failed");
        }
        crate::company_os::http_worker::record_governance_refusal(
            &state,
            company_id,
            &admitted.actor,
            "navigator_action_approval_refused",
            SUBJECT_ACTION,
            action_id.clone(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let proposer_governance: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT payload->'governance' FROM governance_events
             WHERE company_id=$1 AND id=$2 AND subject_type=$3
               AND subject_id=$4 AND action=$5"#,
    )
    .bind(company_id)
    .bind(action.planned.id)
    .bind(SUBJECT_ACTION)
    .bind(&action_id)
    .bind(RECEIPT_PLANNED)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db("navigator planner identity lookup", error))?;
    if let Some(proposer_governance) = proposer_governance {
        let proposer_token_id = proposer_governance
            .0
            .get("principal_token_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        let proposer_human_identity = if let Some(token_id) = proposer_token_id {
            sqlx::query_scalar::<_, Uuid>(
                r#"SELECT membership.human_identity_id
                     FROM company_principal_tokens token
                     JOIN company_human_memberships membership
                       ON membership.company_id=token.company_id
                      AND membership.id=token.principal_id
                    WHERE token.company_id=$1 AND token.id=$2
                      AND token.principal_kind='human_membership'"#,
            )
            .bind(company_id)
            .bind(token_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db("navigator planner human identity lookup", error))?
        } else {
            None
        };
        if proposer_human_identity == Some(human_authority.human_identity_id) {
            let refusal = (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error":"navigator_action_approval_separation_required",
                    "code":"navigator_action_approval_separation_required",
                    "detail":"the human who planned this action cannot decide it, even through another principal",
                })),
            );
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %action_id, %error, "navigator approval refusal rollback failed");
            }
            crate::company_os::http_worker::record_governance_refusal(
                &state,
                company_id,
                &admitted.actor,
                "navigator_action_approval_refused",
                SUBJECT_ACTION,
                action_id.clone(),
                refusal.0,
                &refusal.1 .0,
            )
            .await;
            return Err(refusal);
        }
    }
    record_tx(
        &mut tx,
        company_id,
        &admitted.actor,
        requested,
        SUBJECT_ACTION,
        &action_id,
        json!({
            "schema": ACTION_SCHEMA,
            "action_id": action_id,
            "capability_id": action.capability_id(),
            "decision": if requested == RECEIPT_APPROVED { "approve" } else { "reject" },
            "note": note,
            "planned_by": action.planned.actor,
            "task_preview_title": action.plan()["task_preview"]["title"],
            "human_authority": {
                "principal_token_id": human_authority.token_id,
                "membership_id": human_authority.membership_id,
                "human_identity_id": human_authority.human_identity_id,
                "role": human_authority.role,
            },
        }),
        &admitted.governance,
    )
    .await?;
    action = load_action_state_tx(&mut tx, company_id, &action_id)
        .await?
        .unwrap_or(action);
    tx.commit()
        .await
        .map_err(|e| db("navigator approve commit", e))?;
    let mut envelope = action.envelope(company_id, "approve");
    envelope["idempotent"] = json!(false);
    Ok(Json(envelope))
}

// ---------------------------------------------------------------------------
// Execute
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct ExecutionOutcome {
    pub action_id: String,
    pub task_id: Uuid,
    pub task_display_number: i32,
    pub executed_receipt_id: Uuid,
    pub idempotent: bool,
    pub envelope: Value,
}

/// The single execution path. The navigator's `execute` step and Outcome
/// Radar's acceptance of a `navigator:` proposal both call this; the caller
/// holds the `SCOPE_TASKS` admission and the mutation authority lock.
pub(crate) async fn execute_action_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
    action_id: &str,
) -> Result<ExecutionOutcome, ApiError> {
    validate_action_id(action_id)?;
    let Some(action) = load_action_state_tx(tx, company_id, action_id).await? else {
        return Err(crate::company_os::not_found("navigator action not found"));
    };
    if let (Some(executed), Some(task_id)) = (&action.executed, action.task_id()) {
        return Ok(ExecutionOutcome {
            action_id: action_id.to_owned(),
            task_id,
            task_display_number: executed.payload["task_display_number"]
                .as_i64()
                .unwrap_or(0) as i32,
            executed_receipt_id: executed.id,
            idempotent: true,
            envelope: action.envelope(company_id, "execute"),
        });
    }
    if action.rejected() {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"navigator action was rejected; it cannot execute"})),
        ));
    }
    if action.approval_required() && !action.approved() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "navigator_action_approval_required",
                "action_id": action_id,
                "next_action": action.next_action(),
            })),
        ));
    }
    let preview = &action.plan()["task_preview"];
    let due_at = preview["due_at"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let strings = |value: &Value| -> Option<Vec<String>> {
        value.as_array().map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
    };
    let created = crate::company_os::http_tasks::create_task_tx(
        tx,
        company_id,
        actor,
        governance,
        crate::company_os::http_tasks::CreateTaskBody {
            title: preview["title"]
                .as_str()
                .unwrap_or("Navigator action")
                .to_owned(),
            specification: preview["specification"].as_str().map(str::to_owned),
            capability_refs: preview["capability_refs"].as_array().cloned(),
            source: Some("api".into()),
            source_ref: preview["source_ref"].as_str().map(str::to_owned),
            intent: Some(format!("navigator.{}", action.capability_id())),
            evidence_refs: strings(&action.plan()["evidence_refs"]),
            dedupe_keys: strings(&preview["dedupe_keys"]),
            tags: strings(&preview["tags"]),
            owner_persona: preview["owner_persona"].as_str().map(str::to_owned),
            priority: preview["priority"].as_i64().map(|p| p as i32),
            due_at,
            ..Default::default()
        },
    )
    .await?;
    let task = created.task;
    let executed_receipt_id = record_tx(
        tx,
        company_id,
        actor,
        RECEIPT_EXECUTED,
        SUBJECT_ACTION,
        action_id,
        json!({
            "schema": ACTION_SCHEMA,
            "action_id": action_id,
            "capability_id": action.capability_id(),
            "task_id": task.id,
            "task_display_number": task.display_number,
            "task_state": task.state,
            "requires_human": task.requires_human,
            "entity_bindings": action.plan()["entity_bindings"],
            "approved_by": action.approval.as_ref().map(|r| r.actor.clone()),
        }),
        governance,
    )
    .await?;
    let after = load_action_state_tx(tx, company_id, action_id)
        .await?
        .unwrap_or(action);
    Ok(ExecutionOutcome {
        action_id: action_id.to_owned(),
        task_id: task.id,
        task_display_number: task.display_number,
        executed_receipt_id,
        idempotent: false,
        envelope: after.envelope(company_id, "execute"),
    })
}

pub(crate) async fn execute_action(
    State(state): State<ConsoleState>,
    Path((company_id, action_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    validate_action_id(&action_id)?;
    let pool = pool_of(&state)?;
    crate::company_os::verify_company(&pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db("navigator execute begin", e))?;
    let admitted = admit_tx(&mut tx, company_id, &headers, &admission).await?;
    let outcome = execute_action_tx(
        &mut tx,
        company_id,
        &admitted.actor,
        &admitted.governance,
        &action_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db("navigator execute commit", e))?;
    let mut envelope = outcome.envelope;
    envelope["idempotent"] = json!(outcome.idempotent);
    Ok(Json(envelope))
}

// ---------------------------------------------------------------------------
// Verify
// ---------------------------------------------------------------------------

async fn verification_checks_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    action: &ActionState,
) -> Result<(bool, Vec<Value>), ApiError> {
    let mut checks = Vec::new();
    let mut push = |name: &str, passed: bool, detail: String| {
        checks.push(json!({"check": name, "passed": passed, "detail": detail}));
    };
    push(
        "planned_receipt",
        true,
        format!("{} by {}", action.planned.id, action.planned.actor),
    );
    if action.approval_required() {
        push(
            "approval_receipt",
            action.approved(),
            match &action.approval {
                Some(receipt) => format!("{} ({})", receipt.id, receipt.action),
                None => "no approval receipt".to_owned(),
            },
        );
    }
    let Some(executed) = &action.executed else {
        push(
            "executed_receipt",
            false,
            "action has not executed".to_owned(),
        );
        return Ok((false, checks));
    };
    push("executed_receipt", true, executed.id.to_string());
    let Some(task_id) = action.task_id() else {
        push(
            "task_present",
            false,
            "executed receipt carries no task_id".to_owned(),
        );
        return Ok((false, checks));
    };
    let task = sqlx::query(
        "SELECT state, display_number, capability_refs FROM tasks WHERE id=$1 AND company_id=$2",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db("navigator verify task", error))?;
    let Some(task) = task else {
        push(
            "task_present",
            false,
            format!("task {task_id} not found in this company"),
        );
        return Ok((false, checks));
    };
    let state: String = task.get("state");
    let display_number: i32 = task.get("display_number");
    push(
        "task_present",
        true,
        format!("task #{display_number} state={state}"),
    );
    let refs: SqlxJson<Value> = task.get("capability_refs");
    let bound = refs.0.as_array().is_some_and(|items| {
        items.iter().any(|item| {
            item["kind"] == "ticket" && item["ref"] == format!("navigator:{}", action.action_id)
        })
    });
    push(
        "task_bound_to_action",
        bound,
        "capability_refs carries ticket navigator:<action_id>".to_owned(),
    );
    let task_created: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM governance_events
           WHERE company_id=$1 AND action='task_created' AND subject_type='task' AND subject_id=$2
           ORDER BY created_at LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db("navigator verify task receipt", error))?;
    push(
        "task_created_receipt",
        task_created.is_some(),
        task_created
            .map(|id| id.to_string())
            .unwrap_or_else(|| "no task_created receipt".to_owned()),
    );
    let all = checks.iter().all(|c| c["passed"] == true);
    Ok((all, checks))
}

pub(crate) async fn verify_action(
    State(state): State<ConsoleState>,
    Path((company_id, action_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    validate_action_id(&action_id)?;
    let pool = pool_of(&state)?;
    crate::company_os::verify_company(&pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db("navigator verify begin", e))?;
    let admitted = admit_tx(&mut tx, company_id, &headers, &admission).await?;
    let Some(mut action) = load_action_state_tx(&mut tx, company_id, &action_id).await? else {
        return Err(crate::company_os::not_found("navigator action not found"));
    };
    let (passed, checks) = verification_checks_tx(&mut tx, company_id, &action).await?;
    let status = if passed { "verified" } else { "failed" };
    let same_as_last = action.verified.as_ref().is_some_and(|receipt| {
        receipt.payload["status"] == status && receipt.payload["checks"] == json!(checks)
    });
    if action.executed.is_some() && !same_as_last {
        record_tx(
            &mut tx,
            company_id,
            &admitted.actor,
            RECEIPT_VERIFIED,
            SUBJECT_ACTION,
            &action_id,
            json!({
                "schema": ACTION_SCHEMA,
                "action_id": action_id,
                "capability_id": action.capability_id(),
                "status": status,
                "checks": checks,
                "task_id": action.task_id(),
            }),
            &admitted.governance,
        )
        .await?;
        action = load_action_state_tx(&mut tx, company_id, &action_id)
            .await?
            .unwrap_or(action);
    }
    tx.commit()
        .await
        .map_err(|e| db("navigator verify commit", e))?;
    let mut envelope = action.envelope(company_id, "verify");
    if action.executed.is_none() {
        envelope["status"] = json!("verification_failed");
        envelope["evidence"]["verification"] = json!(checks);
        envelope["next_action"] = json!(action.next_action());
    }
    Ok(Json(envelope))
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

pub(crate) async fn get_action(
    State(state): State<ConsoleState>,
    Path((company_id, action_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    validate_action_id(&action_id)?;
    let pool = super::read_gate(&state, company_id, &headers).await?;
    let Some(action) = load_action_state(&pool, company_id, &action_id).await? else {
        return Err(crate::company_os::not_found("navigator action not found"));
    };
    let step = match action.status() {
        "planned" => "plan",
        "previewed" => "preview",
        "approved" | "rejected" => "approve",
        "executed" => "execute",
        _ => "verify",
    };
    Ok(Json(action.envelope(company_id, step)))
}

pub(crate) async fn list_actions(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = super::read_gate(&state, company_id, &headers).await?;
    let action_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT subject_id FROM governance_events
           WHERE company_id=$1 AND action=$2 AND subject_type=$3
           ORDER BY created_at DESC, id DESC LIMIT $4"#,
    )
    .bind(company_id)
    .bind(RECEIPT_PLANNED)
    .bind(SUBJECT_ACTION)
    .bind(LIST_LIMIT)
    .fetch_all(&pool)
    .await
    .map_err(|error| db("navigator actions list", error))?;
    let mut actions = Vec::with_capacity(action_ids.len());
    for action_id in action_ids {
        if let Some(action) = load_action_state(&pool, company_id, &action_id).await? {
            actions.push(action.summary());
        }
    }
    Ok(Json(json!({
        "schema": "hsm.company_os.navigator_actions.v1",
        "company_id": company_id,
        "actions": actions,
        "summary": {
            "count": actions.len(),
            "awaiting_approval": actions.iter().filter(|a| matches!(a["status"].as_str(), Some("planned") | Some("previewed"))).count(),
            "approved_unexecuted": actions.iter().filter(|a| a["status"] == "approved").count(),
            "executed": actions.iter().filter(|a| matches!(a["status"].as_str(), Some("executed") | Some("verified") | Some("verification_failed"))).count(),
        },
        "routes": super::routes(Some(company_id))["actions"],
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(kind: &str, selector: &str) -> Binding {
        Binding {
            input_ref: selector.to_owned(),
            canonical_ref: format!("{kind}:{selector}"),
            kind: kind.to_owned(),
            status: "by_reference",
            summary: json!({}),
        }
    }

    #[test]
    fn action_digest_is_order_independent_and_tenant_bound() {
        let company = Uuid::from_u128(7);
        let a = action_digest(
            company,
            "property.lease.renewal",
            "Renew lease 4B",
            &[
                binding("property", "velora-12"),
                binding("lease", "4B-2026"),
            ],
            &["mail:1".into()],
            None,
            None,
            None,
        );
        let b = action_digest(
            company,
            "property.lease.renewal",
            "Renew lease 4B",
            &[
                binding("lease", "4B-2026"),
                binding("property", "velora-12"),
            ],
            &["mail:1".into()],
            None,
            None,
            None,
        );
        let other_tenant = action_digest(
            Uuid::from_u128(8),
            "property.lease.renewal",
            "Renew lease 4B",
            &[
                binding("lease", "4B-2026"),
                binding("property", "velora-12"),
            ],
            &["mail:1".into()],
            None,
            None,
            None,
        );
        assert_eq!(a, b);
        assert_ne!(a, other_tenant);
        assert_eq!(a.len(), 64);
        assert!(validate_action_id(&a).is_ok());
        assert!(validate_action_id("not-a-digest").is_err());
    }

    #[test]
    fn gap_fingerprint_ignores_wording_noise_but_not_meaning() {
        let kinds = vec!["property".to_string()];
        let a = gap_fingerprint(
            None,
            &kinds,
            "Please schedule the ELEVATOR inspection for velora tower",
        );
        let b = gap_fingerprint(None, &kinds, "schedule elevator inspection, velora tower!!");
        let c = gap_fingerprint(None, &kinds, "schedule plumbing repair velora tower");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(
            a,
            gap_fingerprint(
                Some("x.y"),
                &kinds,
                "schedule elevator inspection velora tower"
            )
        );
    }

    #[test]
    fn suggested_capabilities_rank_by_intent_and_entity_overlap() {
        let suggested = suggested_capabilities(
            "the lease renewal for the resident is due",
            &["lease".to_string(), "resident".to_string()],
        );
        assert_eq!(
            suggested.first().map(String::as_str),
            Some("property.lease.renewal")
        );
        assert!(suggested.len() <= 3);
    }

    #[test]
    fn plan_builds_a_task_preview_bound_to_the_action_and_entities() {
        let company = Uuid::from_u128(1);
        let capability =
            super::super::find_lowerable_capability("property.maintenance.triage").unwrap();
        let bindings = [binding("property", "velora-12"), binding("unit", "4B")];
        let evidence = vec!["mail:abc".to_string()];
        let action_id = action_digest(
            company,
            "property.maintenance.triage",
            "Leak under sink",
            &bindings,
            &evidence,
            None,
            None,
            None,
        );
        let plan = build_plan(
            company,
            &action_id,
            PlanInput {
                capability: &capability,
                intent: "Leak under sink",
                bindings: &bindings,
                evidence_refs: &evidence,
                owner_persona: Some("operator"),
                priority: Some(70),
                due_at: None,
            },
        );
        assert_eq!(plan["approval_required"], true);
        let refs = plan["task_preview"]["capability_refs"].as_array().unwrap();
        assert!(refs
            .iter()
            .any(|r| r["kind"] == "ticket" && r["ref"] == format!("navigator:{action_id}")));
        assert!(refs
            .iter()
            .any(|r| r["kind"] == "label" && r["ref"] == "entity:property:velora-12"));
        assert!(refs
            .iter()
            .any(|r| r["kind"] == "label" && r["ref"] == "entity:unit:4B"));
        assert!(refs
            .iter()
            .all(|r| matches!(r["kind"].as_str(), Some("ticket") | Some("label"))));
        assert_eq!(
            plan["task_preview"]["dedupe_keys"][0],
            format!("navigator:{action_id}")
        );
        assert!(plan["task_preview"]["tags"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t == "property-operations"));
        assert_eq!(plan["task_preview"]["requires_human"], true);
    }

    fn receipt(action: &str, actor: &str, payload: Value) -> Receipt {
        Receipt {
            id: Uuid::new_v4(),
            actor: actor.into(),
            action: action.into(),
            created_at: "2026-09-02T00:00:00Z".into(),
            payload,
        }
    }

    #[test]
    fn action_state_derives_status_and_next_action_from_receipts() {
        let plan = json!({"capability_id":"property.lease.renewal","approval_required":true,"task_preview":{"title":"t"}});
        let planned = receipt(RECEIPT_PLANNED, "planner", plan.clone());
        let state = ActionState::from_receipts("a", vec![planned.clone()]).unwrap();
        assert_eq!(state.status(), "planned");
        assert!(state.next_action().starts_with("preview"));

        let state = ActionState::from_receipts(
            "a",
            vec![
                planned.clone(),
                receipt(RECEIPT_PREVIEWED, "planner", json!({})),
            ],
        )
        .unwrap();
        assert_eq!(state.status(), "previewed");
        assert!(state.next_action().starts_with("approve"));

        let state = ActionState::from_receipts(
            "a",
            vec![
                planned.clone(),
                receipt(RECEIPT_APPROVED, "owner", json!({"decision":"approve"})),
            ],
        )
        .unwrap();
        assert_eq!(state.status(), "approved");
        assert!(state.approved());
        assert!(state.next_action().starts_with("execute"));

        let task_id = Uuid::new_v4();
        let state = ActionState::from_receipts(
            "a",
            vec![
                planned.clone(),
                receipt(RECEIPT_APPROVED, "owner", json!({"decision":"approve"})),
                receipt(
                    RECEIPT_EXECUTED,
                    "planner",
                    json!({"task_id": task_id, "task_display_number": 12}),
                ),
                receipt(
                    RECEIPT_VERIFIED,
                    "planner",
                    json!({"status":"failed","checks":[]}),
                ),
                receipt(
                    RECEIPT_VERIFIED,
                    "planner",
                    json!({"status":"verified","checks":[]}),
                ),
            ],
        )
        .unwrap();
        assert_eq!(state.status(), "verified");
        assert_eq!(state.task_id(), Some(task_id));
        assert!(state.next_action().contains("#12"));
        let envelope = state.envelope(Uuid::from_u128(1), "verify");
        assert_eq!(envelope["schema"], ACTION_SCHEMA);
        assert_eq!(envelope["approval"]["status"], "approved");
        assert_eq!(envelope["receipt_ids"].as_array().unwrap().len(), 4);

        assert!(
            ActionState::from_receipts("a", vec![receipt(RECEIPT_EXECUTED, "x", json!({}))])
                .is_none()
        );
    }
}

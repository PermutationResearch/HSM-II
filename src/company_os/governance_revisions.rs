//! Append-only governance lifecycle for memory, skill, policy, and child-plan
//! revisions.
//!
//! The event log is the source of truth.  Projections may index committed
//! revisions, but this module never updates or deletes a prior revision and it
//! never treats a model-authored rationale as promotion evidence.

use hsm_api_contract::{
    canonical_input_digest, PlanStepEvidenceV1, ReplayEvidenceMaterial, ReplayVerificationLimits,
    ReplayVerificationV1,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::BTreeMap;
use uuid::Uuid;

pub const GOVERNANCE_REVISION_SCHEMA_V1: &str = "hsm.company_os.governance_revision.v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernanceRevisionPhase {
    Candidate,
    Reviewed,
    Committed,
    Archived,
}

impl GovernanceRevisionPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Reviewed => "reviewed",
            Self::Committed => "committed",
            Self::Archived => "archived",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GovernanceReviewDecision {
    Approved,
    Rejected,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GovernanceReview {
    pub reviewer_principal: String,
    pub decision: GovernanceReviewDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GovernanceRevisionEvent {
    pub schema: String,
    pub revision_id: Uuid,
    pub company_id: Uuid,
    pub subject_type: String,
    pub subject_id: String,
    pub phase: GovernanceRevisionPhase,
    pub actor_principal: String,
    pub content_digest: String,
    pub parent_revision_digest: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<GovernanceReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_verification: Option<ReplayVerificationV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_event_id: Option<Uuid>,
    pub event_digest: String,
}

impl GovernanceRevisionEvent {
    pub fn seal(mut self) -> Result<Self, String> {
        self.evidence_ids.sort();
        self.evidence_ids.dedup();
        self.event_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != GOVERNANCE_REVISION_SCHEMA_V1 {
            return Err("unsupported governance revision schema".into());
        }
        if self.revision_id.is_nil() || self.company_id.is_nil() {
            return Err("revision and company ids must be non-nil".into());
        }
        if !portable(&self.subject_type) || !portable(&self.subject_id) {
            return Err("revision subject identity is not portable".into());
        }
        validate_digest("content_digest", &self.content_digest)?;
        validate_digest("parent_revision_digest", &self.parent_revision_digest)?;
        validate_principal(&self.actor_principal, "actor_principal")?;
        if self.evidence_ids.iter().any(Uuid::is_nil) {
            return Err("evidence ids must be non-nil".into());
        }
        match self.phase {
            GovernanceRevisionPhase::Candidate => {
                if self.review.is_some()
                    || self.replay_verification.is_some()
                    || self.previous_event_id.is_some()
                {
                    return Err("candidate events cannot contain lifecycle successors".into());
                }
            }
            GovernanceRevisionPhase::Reviewed => {
                if self.replay_verification.is_some() {
                    return Err("reviewed events cannot contain replay verification".into());
                }
                let review = self
                    .review
                    .as_ref()
                    .ok_or_else(|| "reviewed events require a review decision".to_owned())?;
                validate_principal(&review.reviewer_principal, "review.reviewer_principal")?;
                if review.reviewer_principal != self.actor_principal {
                    return Err("review reviewer must match the event actor principal".into());
                }
                if review.note.as_ref().is_some_and(|note| note.len() > 4_096) {
                    return Err("review note is too long".into());
                }
            }
            GovernanceRevisionPhase::Committed => {
                if self.review.is_some() {
                    return Err("committed events cannot contain a review object".into());
                }
                let verification = self
                    .replay_verification
                    .as_ref()
                    .ok_or_else(|| "committed events require replay verification".to_owned())?;
                verification
                    .validate()
                    .map_err(|error| format!("replay verification: {error}"))?;
                if self.evidence_ids != verification.evidence_ids {
                    return Err("committed evidence ids must match replay verification".into());
                }
            }
            GovernanceRevisionPhase::Archived => {
                if self.review.is_some() || self.replay_verification.is_some() {
                    return Err("archived events cannot contain active lifecycle data".into());
                }
            }
        }
        let expected = self.canonical_digest()?;
        if self.event_digest != expected {
            return Err(format!(
                "revision event digest mismatch; expected {expected}"
            ));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Value::Object(object) = &mut value {
            object.remove("eventDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

/// Append one lifecycle event and enforce the state machine against the
/// latest event for this revision.  `governance_events` has append-only
/// database triggers; this function adds the semantic transition check.
pub async fn append_revision_event(
    pool: &PgPool,
    event: &GovernanceRevisionEvent,
) -> Result<Uuid, String> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("governance revision transaction: {error}"))?;
    let id = append_revision_event_tx(&mut tx, event).await?;
    tx.commit()
        .await
        .map_err(|error| format!("governance revision commit: {error}"))?;
    Ok(id)
}

/// Transaction-owned lifecycle boundary used by memory publication: the proof,
/// review event and published revision cannot commit independently.
pub async fn append_revision_event_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    event: &GovernanceRevisionEvent,
) -> Result<Uuid, String> {
    event.validate()?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(event.company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(verification) = &event.replay_verification {
        verify_replay_tx(tx, event.company_id, verification).await?;
    }
    // A revision has one linear lifecycle. Serialize candidates and
    // transitions even when no row exists yet; `FOR UPDATE` alone cannot
    // protect the empty-set candidate race.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 83))")
        .bind(format!(
            "{}:{}:{}",
            event.company_id, event.subject_type, event.revision_id
        ))
        .execute(&mut **tx)
        .await
        .map_err(|error| format!("governance revision lock: {error}"))?;
    let previous: Option<(Uuid, String, Value)> = sqlx::query_as(
        "SELECT e.id, e.payload->>'phase', e.payload FROM governance_events_stored e
         WHERE e.company_id=$1 AND e.subject_type=$2 AND e.subject_id=$3
           AND e.origin='system' AND e.action LIKE 'governance_revision_%'
           AND NOT EXISTS(SELECT 1 FROM governance_events_stored successor
               WHERE successor.company_id=e.company_id AND successor.subject_type=e.subject_type
                 AND successor.subject_id=e.subject_id AND successor.origin='system'
                 AND successor.payload->>'previousEventId'=e.id::text)
         LIMIT 1 FOR UPDATE OF e",
    )
    .bind(event.company_id)
    .bind(&event.subject_type)
    .bind(&event.revision_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("governance revision previous lookup: {error}"))?;
    validate_transition(event, previous.as_ref())?;
    let payload = serde_json::to_value(event)
        .map_err(|error| format!("governance revision serialization: {error}"))?;
    let action = format!("governance_revision_{}", event.phase.as_str());
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events
             (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1,$2,$3,$4,$5,$6,$7,'system')
         RETURNING id",
    )
    .bind(event.company_id)
    .bind(&event.actor_principal)
    .bind(action)
    .bind(&event.subject_type)
    .bind(event.revision_id.to_string())
    .bind(sqlx::types::Json(payload))
    .bind(
        if matches!(event.phase, GovernanceRevisionPhase::Archived) {
            "info"
        } else {
            "warning"
        },
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| format!("governance revision append: {error}"))?;
    Ok(id)
}

/// Resolve only immutable, tenant-bound settled task-event artifacts. Candidate
/// supplied bytes and locator URLs are never used as verification material.
pub async fn verify_replay_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    verification: &ReplayVerificationV1,
) -> Result<(), String> {
    verification.validate().map_err(|error| error.to_string())?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    let mut owned = BTreeMap::new();
    for evidence_id in &verification.evidence_ids {
        let rows: Vec<(Uuid, i64, Value)> = sqlx::query_as(
            "SELECT task_id,seq,payload FROM task_events
             WHERE company_id=$1 AND event_type='executable_plan_step_evidence'
               AND payload->>'evidenceId'=$2 ORDER BY seq LIMIT 2",
        )
        .bind(company_id)
        .bind(evidence_id.to_string())
        .fetch_all(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
        if rows.len() != 1 {
            return Err(format!(
                "evidence {evidence_id} must resolve to one immutable tenant event"
            ));
        }
        let (task_id, evidence_seq, payload) = &rows[0];
        let evidence: PlanStepEvidenceV1 =
            serde_json::from_value(payload.clone()).map_err(|error| error.to_string())?;
        evidence.validate().map_err(|error| error.to_string())?;
        if evidence.company_id != company_id
            || evidence.task_id != Some(*task_id)
            || evidence.evidence_id != *evidence_id
        {
            return Err("evidence identity differs from its immutable event".into());
        }
        let result_id = evidence
            .artifact
            .artifact_id
            .strip_prefix("task_event:")
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| "only settled task-event evidence can be replayed".to_string())?;
        let result: Option<(i64, Value)> = sqlx::query_as(
            "SELECT seq,payload FROM task_events
             WHERE id=$1 AND company_id=$2 AND task_id=$3
               AND event_type='executable_plan_step_result'",
        )
        .bind(result_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
        let (seq, artifact) =
            result.ok_or_else(|| "settled evidence artifact missing".to_string())?;
        if u64::try_from(seq).ok() != Some(evidence.sequence)
            || seq >= *evidence_seq
            || artifact.get("schema").and_then(Value::as_str)
                != Some("hsm.company_os.plan_step_result.v1")
            || artifact.get("evidenceId").and_then(Value::as_str)
                != Some(evidence_id.to_string().as_str())
            || artifact.get("runId").and_then(Value::as_str)
                != Some(evidence.run_id.to_string().as_str())
            || artifact.get("planDigest").and_then(Value::as_str)
                != Some(evidence.plan_digest.as_str())
            || artifact.get("inputDigest").and_then(Value::as_str)
                != Some(evidence.input_digest.as_str())
            || artifact.get("nodeId").and_then(Value::as_str) != Some(evidence.node_id.as_str())
            || artifact.get("invocationKey").and_then(Value::as_str)
                != Some(evidence.invocation_key.as_str())
        {
            return Err("settled artifact is not bound to the declared evidence occurrence".into());
        }
        if artifact.get("effect")
            != Some(&serde_json::to_value(&evidence.effect).map_err(|error| error.to_string())?)
        {
            return Err("settled artifact effect differs from its evidence".into());
        }
        let bytes = hsm_api_contract::canonical_json_bytes(&artifact);
        owned.insert(*evidence_id, (evidence, bytes));
    }
    let materials = owned
        .iter()
        .map(|(id, (evidence, bytes))| {
            (
                *id,
                ReplayEvidenceMaterial {
                    evidence,
                    artifact_bytes: bytes,
                },
            )
        })
        .collect();
    if !hsm_api_contract::replay_verification(
        verification,
        &materials,
        ReplayVerificationLimits::default(),
    )
    .map_err(|error| error.to_string())?
    {
        return Err("evidence replay predicate rejected the candidate".into());
    }
    Ok(())
}

pub async fn append_candidate(
    pool: &PgPool,
    company_id: Uuid,
    revision_id: Uuid,
    subject_type: &str,
    subject_id: &str,
    actor_principal: &str,
    content_digest: &str,
    parent_revision_digest: &str,
) -> Result<Uuid, String> {
    append_candidate_with_evidence(
        pool,
        company_id,
        revision_id,
        subject_type,
        subject_id,
        actor_principal,
        content_digest,
        parent_revision_digest,
        Vec::new(),
    )
    .await
}

/// Append a candidate with explicit evidence linkage. The compatibility
/// [`append_candidate`] helper remains available for callers that are only
/// registering a draft; promotion still requires deterministic replay proof.
pub async fn append_candidate_with_evidence(
    pool: &PgPool,
    company_id: Uuid,
    revision_id: Uuid,
    subject_type: &str,
    subject_id: &str,
    actor_principal: &str,
    content_digest: &str,
    parent_revision_digest: &str,
    evidence_ids: Vec<Uuid>,
) -> Result<Uuid, String> {
    append_revision_event(
        pool,
        &GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id,
            company_id,
            subject_type: subject_type.into(),
            subject_id: subject_id.into(),
            phase: GovernanceRevisionPhase::Candidate,
            actor_principal: actor_principal.into(),
            content_digest: content_digest.into(),
            parent_revision_digest: parent_revision_digest.into(),
            evidence_ids,
            review: None,
            replay_verification: None,
            previous_event_id: None,
            event_digest: String::new(),
        }
        .seal()?,
    )
    .await
}

/// Append the reviewer decision for a candidate revision.  The candidate's
/// content and parent digests are copied verbatim; a reviewer cannot silently
/// rewrite the object while changing only its lifecycle phase.
pub async fn append_reviewed(
    pool: &PgPool,
    candidate: &GovernanceRevisionEvent,
    previous_event_id: Uuid,
    reviewer_principal: &str,
    review: GovernanceReview,
) -> Result<Uuid, String> {
    if candidate.phase != GovernanceRevisionPhase::Candidate {
        return Err("review transition requires a candidate event".into());
    }
    let event = GovernanceRevisionEvent {
        schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
        revision_id: candidate.revision_id,
        company_id: candidate.company_id,
        subject_type: candidate.subject_type.clone(),
        subject_id: candidate.subject_id.clone(),
        phase: GovernanceRevisionPhase::Reviewed,
        actor_principal: reviewer_principal.into(),
        content_digest: candidate.content_digest.clone(),
        parent_revision_digest: candidate.parent_revision_digest.clone(),
        evidence_ids: candidate.evidence_ids.clone(),
        review: Some(review),
        replay_verification: None,
        previous_event_id: Some(previous_event_id),
        event_digest: String::new(),
    }
    .seal()?;
    append_revision_event(pool, &event).await
}

/// Append a committed revision.  The replay verification is the deterministic
/// promotion gate; it must reference exactly the evidence IDs on the event.
pub async fn append_committed(
    pool: &PgPool,
    reviewed: &GovernanceRevisionEvent,
    previous_event_id: Uuid,
    committer_principal: &str,
    replay_verification: ReplayVerificationV1,
) -> Result<Uuid, String> {
    if reviewed.phase != GovernanceRevisionPhase::Reviewed {
        return Err("commit transition requires a reviewed event".into());
    }
    let evidence_ids = replay_verification.evidence_ids.clone();
    let event = GovernanceRevisionEvent {
        schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
        revision_id: reviewed.revision_id,
        company_id: reviewed.company_id,
        subject_type: reviewed.subject_type.clone(),
        subject_id: reviewed.subject_id.clone(),
        phase: GovernanceRevisionPhase::Committed,
        actor_principal: committer_principal.into(),
        content_digest: reviewed.content_digest.clone(),
        parent_revision_digest: reviewed.parent_revision_digest.clone(),
        evidence_ids,
        review: None,
        replay_verification: Some(replay_verification),
        previous_event_id: Some(previous_event_id),
        event_digest: String::new(),
    }
    .seal()?;
    append_revision_event(pool, &event).await
}

/// Archive a reviewed (including rejected) or committed revision. Archival is
/// a visible lifecycle event and never a delete/update of the source record.
pub async fn append_archived(
    pool: &PgPool,
    prior: &GovernanceRevisionEvent,
    previous_event_id: Uuid,
    actor_principal: &str,
) -> Result<Uuid, String> {
    if !matches!(
        prior.phase,
        GovernanceRevisionPhase::Reviewed | GovernanceRevisionPhase::Committed
    ) {
        return Err("only reviewed or committed revisions can be archived".into());
    }
    let event = GovernanceRevisionEvent {
        schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
        revision_id: prior.revision_id,
        company_id: prior.company_id,
        subject_type: prior.subject_type.clone(),
        subject_id: prior.subject_id.clone(),
        phase: GovernanceRevisionPhase::Archived,
        actor_principal: actor_principal.into(),
        content_digest: prior.content_digest.clone(),
        parent_revision_digest: prior.parent_revision_digest.clone(),
        evidence_ids: prior.evidence_ids.clone(),
        review: None,
        replay_verification: None,
        previous_event_id: Some(previous_event_id),
        event_digest: String::new(),
    }
    .seal()?;
    append_revision_event(pool, &event).await
}

fn validate_transition(
    event: &GovernanceRevisionEvent,
    previous: Option<&(Uuid, String, Value)>,
) -> Result<(), String> {
    match (previous, event.phase) {
        (None, GovernanceRevisionPhase::Candidate) => {
            if event.previous_event_id.is_some() {
                return Err("candidate cannot reference a previous event".into());
            }
        }
        (Some((id, phase, previous_payload)), next) => {
            if event.previous_event_id != Some(*id) {
                return Err("revision event must reference the latest lifecycle event".into());
            }
            for (field, value) in [
                ("revisionId", event.revision_id.to_string()),
                ("companyId", event.company_id.to_string()),
                ("subjectType", event.subject_type.clone()),
                ("subjectId", event.subject_id.clone()),
                ("contentDigest", event.content_digest.clone()),
                ("parentRevisionDigest", event.parent_revision_digest.clone()),
            ] {
                if previous_payload.get(field).and_then(Value::as_str) != Some(value.as_str()) {
                    return Err(format!("governance revision lineage field {field} changed"));
                }
            }
            let mut previous_evidence = previous_payload
                .get("evidenceIds")
                .and_then(Value::as_array)
                .map_or(&[] as &[Value], Vec::as_slice)
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .and_then(|value| Uuid::parse_str(value).ok())
                        .ok_or_else(|| "governance revision evidence id is malformed".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            previous_evidence.sort();
            if previous_evidence != event.evidence_ids {
                return Err("governance revision evidence linkage changed".into());
            }
            let allowed = matches!(
                (phase.as_str(), next),
                ("candidate", GovernanceRevisionPhase::Reviewed)
                    | ("reviewed", GovernanceRevisionPhase::Committed)
                    | ("reviewed", GovernanceRevisionPhase::Archived)
                    | ("committed", GovernanceRevisionPhase::Archived)
            );
            if !allowed {
                return Err(format!(
                    "invalid governance revision transition {phase} -> {next:?}"
                ));
            }
            if phase == "reviewed" && next == GovernanceRevisionPhase::Committed {
                let approved = previous
                    .and_then(|(_, _, payload)| payload.get("review"))
                    .and_then(|review| review.get("decision"))
                    .and_then(Value::as_str)
                    == Some("approved");
                if !approved {
                    return Err("a rejected review cannot be committed".into());
                }
            }
            if matches!(
                next,
                GovernanceRevisionPhase::Reviewed | GovernanceRevisionPhase::Committed
            ) && previous
                .and_then(|(_, _, payload)| payload.get("actorPrincipal"))
                .and_then(Value::as_str)
                == Some(event.actor_principal.as_str())
            {
                return Err("lifecycle review/promotion requires a distinct principal".into());
            }
        }
        (None, _) => return Err("first governance revision event must be candidate".into()),
    }
    Ok(())
}

fn validate_principal(value: &str, field: &str) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
        return Err(format!("{field} must be a bounded principal"));
    }
    Ok(())
}

fn portable(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
        })
}

fn validate_digest(field: &str, value: &str) -> Result<(), String> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(format!("{field} must be a sha256 digest"));
    };
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{field} must be a 64-character sha256 digest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    #[test]
    fn candidate_requires_content_and_parent_digests() {
        let event = GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            subject_type: "skill".into(),
            subject_id: "skill/close-stale".into(),
            phase: GovernanceRevisionPhase::Candidate,
            actor_principal: "agent:writer".into(),
            content_digest: digest('a'),
            parent_revision_digest: digest('b'),
            evidence_ids: Vec::new(),
            review: None,
            replay_verification: None,
            previous_event_id: None,
            event_digest: String::new(),
        }
        .seal()
        .unwrap();
        assert!(event.validate().is_ok());
    }

    #[test]
    fn committed_event_requires_replay_verification() {
        let event = GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            subject_type: "policy".into(),
            subject_id: "policy/1".into(),
            phase: GovernanceRevisionPhase::Committed,
            actor_principal: "operator:reviewer".into(),
            content_digest: digest('a'),
            parent_revision_digest: digest('b'),
            evidence_ids: Vec::new(),
            review: None,
            replay_verification: None,
            previous_event_id: Some(Uuid::new_v4()),
            event_digest: String::new(),
        };
        assert!(event.seal().is_err());
    }

    #[test]
    fn reviewed_event_rejects_actor_reviewer_mismatch() {
        let event = GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            subject_type: "skill".into(),
            subject_id: "skill/close-stale".into(),
            phase: GovernanceRevisionPhase::Reviewed,
            actor_principal: "agent:proposer".into(),
            content_digest: digest('a'),
            parent_revision_digest: digest('b'),
            evidence_ids: Vec::new(),
            review: Some(GovernanceReview {
                reviewer_principal: "operator:reviewer".into(),
                decision: GovernanceReviewDecision::Approved,
                note: None,
            }),
            replay_verification: None,
            previous_event_id: Some(Uuid::new_v4()),
            event_digest: String::new(),
        };
        let error = event
            .seal()
            .expect_err("reviewer and event actor must be the same principal");
        assert!(error.contains("reviewer must match"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revision_events_are_system_origin_and_cannot_restart_a_lifecycle(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("governance-revision-{}", Uuid::new_v4()))
        .bind("Governance revision test")
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let event = GovernanceRevisionEvent {
            schema: GOVERNANCE_REVISION_SCHEMA_V1.into(),
            revision_id: Uuid::new_v4(),
            company_id,
            subject_type: "skill".into(),
            subject_id: "skill/close-stale".into(),
            phase: GovernanceRevisionPhase::Candidate,
            actor_principal: "agent:writer".into(),
            content_digest: digest('a'),
            parent_revision_digest: digest('b'),
            evidence_ids: Vec::new(),
            review: None,
            replay_verification: None,
            previous_event_id: None,
            event_digest: String::new(),
        }
        .seal()
        .expect("candidate event");

        let event_id = append_revision_event(&pool, &event)
            .await
            .expect("append candidate");
        let origin: String = sqlx::query_scalar(
            "SELECT origin FROM governance_events WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(event_id)
        .fetch_one(&pool)
        .await
        .expect("stored origin");
        assert_eq!(origin, "system");
        assert!(append_revision_event(&pool, &event).await.is_err());
    }
}

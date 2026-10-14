//! Coverage + enforcement for ship / promote / audit / metric-gate product rules.
//!
//! Four invariants (see `docs/agent-os-program/OPERATING_SUMMARY.md`):
//! 1. Ship paths use typed, verifier-checkable artifacts (not prose-only).
//! 2. Promotion requires trace + re-test + distinct verifier.
//! 3. Decision-affecting actions append `governance_events` (Postgres audit chain).
//! 4. Promotion only when metrics improve; regressions auto-revert (see `run_auto_revert_checks`).

use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::quality_ratchet::BoundVerdict;
use super::separate_verifier;

pub const ARTIFACT_SCHEMA_VERSION: &str = "1";

/// Allowed `meta.artifact_kind` / `meta.kind` values for ship surfaces.
pub const SHIP_ARTIFACT_KINDS: &[&str] = &[
    "harness_overlay",
    "harness_policy_delta",
    "improvement_patch",
    "eval_pack_candidate",
    "policy_snippet",
    "playbook",
];

/// Activation domains choose their requirements here; request payloads never
/// get to weaken them. Publication-only domains should not use this interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromotionDomain {
    ExperimentRegistry,
    RuntimePolicy,
    Selector,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvidenceDisposition {
    Verified { receipt_id: Uuid },
    NotApplicable { reason: String },
}

#[derive(Clone, Debug)]
pub struct ActivationEvidence {
    pub candidate_digest: String,
    pub baseline_digest: Option<String>,
    pub proposer_principal_id: Uuid,
    pub verifier_principal_id: Uuid,
    pub held_out_evaluation: EvidenceDisposition,
    pub canary: EvidenceDisposition,
    pub rollback_target_digest: Option<String>,
    pub rollback_plan_present: bool,
}

fn valid_sha256_digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Fail-closed activation gate. Unlike diagnostic artifact validation, this
/// deliberately ignores `HSM_PROMOTION_GATES_STRICT`: environment variables
/// cannot turn an activation endpoint into an evidence bypass.
pub fn require_activation_evidence(
    domain: PromotionDomain,
    evidence: &ActivationEvidence,
) -> Result<Value, (StatusCode, Json<Value>)> {
    if !valid_sha256_digest(&evidence.candidate_digest) {
        return Err(gate_error(
            "promotion_candidate_digest_required",
            "Activation requires an exact canonical candidate digest",
            json!({"candidate_digest":evidence.candidate_digest}),
        ));
    }
    let baseline = evidence.baseline_digest.as_deref().ok_or_else(|| {
        gate_error(
            "promotion_baseline_digest_required",
            "Activation requires the exact rollback baseline digest",
            json!({}),
        )
    })?;
    if !valid_sha256_digest(baseline) || baseline == evidence.candidate_digest {
        return Err(gate_error(
            "promotion_baseline_digest_invalid",
            "The rollback baseline must be a distinct canonical digest",
            json!({"baseline_digest":baseline}),
        ));
    }
    if evidence.proposer_principal_id == evidence.verifier_principal_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"separate_verifier_required",
                "message":"Activation requires a verifier principal distinct from the proposer",
            })),
        ));
    }
    let EvidenceDisposition::Verified {
        receipt_id: evaluation_receipt_id,
    } = evidence.held_out_evaluation
    else {
        return Err(gate_error(
            "promotion_held_out_evaluation_required",
            "Activation requires server-verified held-out evaluation evidence",
            json!({}),
        ));
    };
    if !evidence.rollback_plan_present
        || evidence.rollback_target_digest.as_deref() != Some(baseline)
    {
        return Err(gate_error(
            "promotion_rollback_readiness_required",
            "Activation requires an executable rollback plan bound to the exact baseline digest",
            json!({"baseline_digest":baseline,"rollback_target_digest":evidence.rollback_target_digest}),
        ));
    }
    let canary_required = matches!(
        domain,
        PromotionDomain::RuntimePolicy | PromotionDomain::Selector
    );
    let canary_receipt_id = match &evidence.canary {
        EvidenceDisposition::Verified { receipt_id } => Some(*receipt_id),
        EvidenceDisposition::NotApplicable { reason }
            if !canary_required && !reason.trim().is_empty() =>
        {
            None
        }
        _ if canary_required => {
            return Err(gate_error(
                "promotion_canary_required",
                "This activation domain requires verified canary evidence",
                json!({"domain":format!("{domain:?}")}),
            ));
        }
        _ => {
            return Err(gate_error(
                "promotion_canary_disposition_required",
                "Promotion evidence must prove a canary or explain why it is not applicable",
                json!({"domain":format!("{domain:?}")}),
            ));
        }
    };
    Ok(json!({
        "schema":"hsm.company_os.activation_gate.verdict.v1",
        "verdict":"pass",
        "domain":format!("{domain:?}"),
        "candidate_digest":evidence.candidate_digest,
        "baseline_digest":baseline,
        "proposer_principal_id":evidence.proposer_principal_id,
        "verifier_principal_id":evidence.verifier_principal_id,
        "held_out_evaluation_receipt_id":evaluation_receipt_id,
        "canary_receipt_id":canary_receipt_id,
        "rollback_target_digest":evidence.rollback_target_digest,
    }))
}

fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            matches!(t.as_str(), "1" | "true" | "yes" | "on")
        }
        Err(_) => default,
    }
}

/// When false, validators log and allow (escape hatch for local dev only).
pub fn strict_enforcement_enabled() -> bool {
    env_bool("HSM_PROMOTION_GATES_STRICT", true)
}

pub fn gate_error(code: &str, message: &str, details: Value) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({
            "error": code,
            "message": message,
            "details": details,
        })),
    )
}

fn meta_str(meta: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = meta.get(*k).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// Typed ship artifact: requires kind + schema + trace/run provenance.
pub fn validate_ship_artifact_meta(
    meta: &mut Value,
    authenticated_verifier: Option<(&str, Uuid)>,
    recorded_proposer: Option<&str>,
    recorded_proposer_human_identity_id: Option<Uuid>,
) -> Result<(), (StatusCode, Json<Value>)> {
    // Authentication is not a validation strictness toggle. Even the local
    // escape hatch may not turn a submitted platform-operator string into an
    // authority claim.
    if meta.get("promote").and_then(|v| v.as_bool()) == Some(true) {
        let proposer = meta_str(meta, &["proposed_by", "author", "actor"]).ok_or_else(|| {
            gate_error(
                "promotion_proposer_required",
                "Promotion requires a proposer identity for the separate-verifier comparison",
                json!({}),
            )
        })?;
        let recorded_proposer = recorded_proposer.ok_or_else(|| {
            gate_error(
                "promotion_proposer_provenance_required",
                "Promotion requires an authenticated recorded proposal",
                json!({}),
            )
        })?;
        if !separate_verifier::actors_same(&proposer, recorded_proposer) {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "promotion_proposer_does_not_match_recorded_proposal",
                    "claimed_proposer": proposer,
                    "recorded_proposer": recorded_proposer,
                })),
            ));
        }
        let claimed_verifier = meta_str(meta, &["verified_by", "reviewer", "approved_by"]);
        let (verifier_actor, verifier_human_identity_id) =
            authenticated_verifier.ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({
                        "error": "authenticated_promotion_verifier_required",
                        "message": "Promotion requires an active human-membership verifier",
                    })),
                )
            })?;
        if claimed_verifier
            .as_deref()
            .is_some_and(|claimed| !separate_verifier::actors_same(verifier_actor, claimed))
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error":"verifier_does_not_match_authenticated_principal",
                    "context":"harness_artifact_promote",
                    "claimed_verifier":claimed_verifier,
                    "authenticated_verifier":verifier_actor,
                })),
            ));
        }
        // A human proposer is compared by immutable human identity; an agent
        // proposer is a different principal kind from the human verifier, and
        // the names must still differ.
        let same_principal = match recorded_proposer_human_identity_id {
            Some(proposer_identity) => proposer_identity == verifier_human_identity_id,
            None => separate_verifier::actors_same(verifier_actor, recorded_proposer),
        };
        if same_principal {
            return Err(separate_verifier::separate_verifier_error(
                "harness_artifact_promote",
                verifier_actor,
                recorded_proposer,
            ));
        }
        meta.as_object_mut().expect("object checked above").extend([
            ("proposed_by".to_string(), json!(recorded_proposer)),
            ("verified_by".to_string(), json!(verifier_actor)),
        ]);
    }

    if !strict_enforcement_enabled() {
        return Ok(());
    }
    if !meta.is_object() {
        return Err(gate_error(
            "typed_artifact_required",
            "Ship artifacts must include a JSON meta object (not prose-only)",
            json!({ "hint": "meta: { artifact_kind, schema_version, source_trace_id | source_run_id }" }),
        ));
    }

    let kind = meta_str(meta, &["artifact_kind", "kind"]).ok_or_else(|| {
        gate_error(
            "typed_artifact_required",
            "meta.artifact_kind (or meta.kind) is required",
            json!({ "allowed": SHIP_ARTIFACT_KINDS }),
        )
    })?;
    let kind_norm = kind.to_ascii_lowercase();
    if !SHIP_ARTIFACT_KINDS.contains(&kind_norm.as_str()) {
        return Err(gate_error(
            "typed_artifact_invalid_kind",
            "meta.artifact_kind is not in the allowed ship taxonomy",
            json!({ "artifact_kind": kind_norm, "allowed": SHIP_ARTIFACT_KINDS }),
        ));
    }

    let schema = meta_str(meta, &["schema_version", "artifact_schema_version"]).unwrap_or_default();
    if schema != ARTIFACT_SCHEMA_VERSION {
        return Err(gate_error(
            "typed_artifact_schema",
            "meta.schema_version must match the supported artifact schema",
            json!({ "expected": ARTIFACT_SCHEMA_VERSION, "got": schema }),
        ));
    }

    let has_trace = meta_str(
        meta,
        &[
            "source_trace_id",
            "trace_id",
            "source_run_id",
            "run_id",
            "agent_run_id",
        ],
    )
    .is_some();
    if !has_trace {
        return Err(gate_error(
            "typed_artifact_provenance",
            "Ship artifacts must cite trace or run provenance in meta",
            json!({ "required_one_of": ["source_trace_id", "source_run_id", "trace_id", "run_id"] }),
        ));
    }

    Ok(())
}

/// Improvement-run / harness promotion bundle: trace + re-test + metric movement.
///
/// `baseline` is supplied by whoever opened the improvement run, and
/// `metrics.improved` is likewise self-asserted — so on their own these check
/// that the candidate beat a number the proposer chose. `ratchet` is the
/// independent half: the best value this company has actually demonstrated for
/// the same primary metric, which no proposer can restate. A promotion must
/// satisfy both, and the ratchet is checked even when the proposer asserts
/// `improved: true`, because that assertion is precisely what a drifting
/// baseline makes cheap.
pub fn require_promotion_evidence(
    baseline: &Value,
    candidate: &Value,
    metrics: &Value,
    gate: &Value,
    ratchet: &BoundVerdict,
) -> Result<(), (StatusCode, Json<Value>)> {
    let allow_without_retest = gate
        .get("allow_without_retest")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let retest_passed = metrics
        .get("retest_passed")
        .and_then(|v| v.as_bool())
        .or_else(|| metrics.get("replay_passed").and_then(|v| v.as_bool()))
        .unwrap_or(false);
    if !allow_without_retest && !retest_passed {
        return Err(gate_error(
            "promotion_retest_required",
            "Promotion requires metrics_meta.retest_passed (or replay_passed) after re-test",
            json!({ "allow_without_retest": allow_without_retest }),
        ));
    }

    let has_trace = meta_str(
        metrics,
        &["trace_id", "source_trace_id", "eval_pack_run_id"],
    )
    .or_else(|| {
        meta_str(
            candidate,
            &["trace_id", "source_trace_id", "source_run_id", "run_id"],
        )
    })
    .is_some();
    if !has_trace {
        return Err(gate_error(
            "promotion_trace_required",
            "Promotion requires trace provenance in metrics_meta or candidate_meta",
            json!({ "required_one_of": ["trace_id", "source_trace_id", "source_run_id"] }),
        ));
    }

    if !metric_improved(baseline, candidate, metrics, gate) {
        return Err(gate_error(
            "promotion_metric_gate",
            "Promotion requires primary metric improvement vs baseline (or metrics.improved=true with metric_delta)",
            json!({
                "primary_metric": primary_metric_key(gate),
                "baseline": baseline.get(primary_metric_key(gate)),
                "candidate": candidate.get(primary_metric_key(gate)),
                "metric_delta": metrics.get("metric_delta"),
                "improved": metrics.get("improved"),
            }),
        ));
    }

    // Improving on a self-declared baseline is not the same as being good. A
    // run can beat the number it nominated and still sit below what this
    // company has already demonstrated it can do.
    if !ratchet.passes() {
        return Err(gate_error(
            "promotion_quality_ratchet",
            &ratchet.refusal_reason().unwrap_or_else(|| {
                "Promotion candidate is below the demonstrated quality floor".to_string()
            }),
            json!({
                "primary_metric": primary_metric_key(gate),
                "candidate": candidate.get(primary_metric_key(gate)),
                "quality_ratchet": ratchet.as_evidence(),
            }),
        ));
    }

    Ok(())
}

pub fn primary_metric_key(gate: &Value) -> &str {
    gate.get("primary_metric")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("score")
}

fn metric_number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
}

pub fn metric_improved(baseline: &Value, candidate: &Value, metrics: &Value, gate: &Value) -> bool {
    if metrics.get("improved").and_then(|v| v.as_bool()) == Some(true) {
        if let Some(delta) = metrics.get("metric_delta").and_then(metric_number) {
            return delta > 0.0;
        }
        return true;
    }
    let key = primary_metric_key(gate);
    let allow_flat = gate
        .get("allow_flat_promotion")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    match (
        baseline.get(key).and_then(metric_number),
        candidate.get(key).and_then(metric_number),
    ) {
        (Some(b), Some(c)) if c > b => true,
        (Some(b), Some(c)) if (c - b).abs() < f64::EPSILON => allow_flat,
        _ => false,
    }
}

/// Append a decision-affecting audit row inside the caller's state transaction.
pub async fn record_governance_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: &str,
    payload: Value,
    decision: Option<&str>,
    severity: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, decision, severity)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
    )
    .bind(company_id)
    .bind(actor.trim())
    .bind(action)
    .bind(subject_type)
    .bind(subject_id)
    .bind(sqlx::types::Json(payload))
    .bind(decision)
    .bind(severity)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Post-promotion health: true when automation should revert a promoted run.
pub fn should_auto_revert(metrics: &Value, threshold_pct: f64) -> Option<String> {
    if metrics.get("improved").and_then(|v| v.as_bool()) == Some(false) {
        return Some("auto-revert: metrics.improved=false".to_string());
    }
    let current = metrics
        .get("current_regression_pct")
        .and_then(metric_number)
        .unwrap_or(0.0);
    if current > threshold_pct {
        return Some(format!(
            "auto-revert: regression {current:.2}% > {threshold_pct:.2}%"
        ));
    }
    if metrics.get("retest_passed").and_then(|v| v.as_bool()) == Some(false) {
        return Some("auto-revert: post-promotion retest failed".to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ship_artifact_requires_kind_schema_trace() {
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "1");
        let mut bad = json!({ "kind": "note" });
        assert!(validate_ship_artifact_meta(&mut bad, None, None, None).is_err());
        let verifier = ("reviewer-b", Uuid::from_u128(2));
        let mut ok = json!({
            "artifact_kind": "harness_policy_delta",
            "schema_version": "1",
            "source_run_id": "550e8400-e29b-41d4-a716-446655440000",
            "proposed_by": "worker-a",
            "promote": true,
            "verified_by": "reviewer-b"
        });
        assert!(validate_ship_artifact_meta(
            &mut ok,
            Some(verifier),
            Some("worker-a"),
            Some(Uuid::from_u128(1))
        )
        .is_ok());
        assert_eq!(ok["verified_by"], "reviewer-b");
        std::env::remove_var("HSM_PROMOTION_GATES_STRICT");
    }

    fn promotion(proposer: &str, verifier: &str) -> Value {
        json!({
            "artifact_kind": "harness_policy_delta",
            "schema_version": "1",
            "source_run_id": "run-1",
            "proposed_by": proposer,
            "promote": true,
            "verified_by": verifier
        })
    }

    #[test]
    fn a_human_may_promote_an_agent_authored_proposal() {
        let mut artifact = promotion("worker-agent", "alice");
        assert!(validate_ship_artifact_meta(
            &mut artifact,
            Some(("alice", Uuid::from_u128(7))),
            Some("worker-agent"),
            None,
        )
        .is_ok());
        assert_eq!(artifact["verified_by"], "alice");
    }

    #[test]
    fn the_same_human_cannot_propose_and_promote_under_another_name() {
        let mut artifact = promotion("alice-laptop", "alice-phone");
        let refused = validate_ship_artifact_meta(
            &mut artifact,
            Some(("alice-phone", Uuid::from_u128(7))),
            Some("alice-laptop"),
            Some(Uuid::from_u128(7)),
        );
        assert!(
            refused.is_err(),
            "one human identity verified its own proposal"
        );
    }

    #[test]
    fn an_agent_proposal_cannot_be_promoted_by_its_own_name() {
        let mut artifact = promotion("worker", "worker");
        assert!(validate_ship_artifact_meta(
            &mut artifact,
            Some(("worker", Uuid::from_u128(9))),
            Some("worker"),
            None,
        )
        .is_err());
    }

    #[test]
    fn promoted_artifact_rejects_a_forged_platform_verifier() {
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "1");
        let verifier = ("worker-a", Uuid::from_u128(1));
        let mut artifact = json!({
            "artifact_kind": "harness_policy_delta",
            "schema_version": "1",
            "source_run_id": "run-1",
            "proposed_by": "worker-a",
            "promote": true,
            "verified_by": "operator"
        });
        assert!(validate_ship_artifact_meta(
            &mut artifact,
            Some(verifier),
            Some("worker-a"),
            Some(Uuid::from_u128(1))
        )
        .is_err());
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "0");
        assert!(
            validate_ship_artifact_meta(
                &mut artifact,
                None,
                Some("worker-a"),
                Some(Uuid::from_u128(1))
            )
            .is_err(),
            "the local validation escape hatch must not disable verifier authentication"
        );
        let mut missing_proposer = json!({
            "artifact_kind": "harness_policy_delta",
            "schema_version": "1",
            "source_run_id": "run-1",
            "promote": true
        });
        assert!(
            validate_ship_artifact_meta(
                &mut missing_proposer,
                Some(verifier),
                Some("worker-a"),
                Some(Uuid::from_u128(1))
            )
            .is_err(),
            "promotion must identify the subject of the separate-verifier comparison"
        );
        std::env::remove_var("HSM_PROMOTION_GATES_STRICT");
    }

    #[test]
    fn promotion_requires_retest_trace_and_delta() {
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "1");
        let gate = json!({ "primary_metric": "score" });
        let baseline = json!({ "score": 0.5 });
        let candidate = json!({ "score": 0.6, "source_run_id": "r1" });
        let unbounded = BoundVerdict::Unbounded;
        let metrics_fail = json!({ "retest_passed": false });
        assert!(require_promotion_evidence(
            &baseline,
            &candidate,
            &metrics_fail,
            &gate,
            &unbounded
        )
        .is_err());
        let metrics_ok = json!({
            "retest_passed": true,
            "trace_id": "t1",
            "improved": true,
            "metric_delta": 0.1
        });
        assert!(
            require_promotion_evidence(&baseline, &candidate, &metrics_ok, &gate, &unbounded)
                .is_ok()
        );
        std::env::remove_var("HSM_PROMOTION_GATES_STRICT");
    }

    #[test]
    fn activation_gate_cannot_be_disabled_by_environment() {
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "0");
        let principal = Uuid::from_u128(1);
        let evidence = ActivationEvidence {
            candidate_digest: format!("sha256:{}", "a".repeat(64)),
            baseline_digest: Some(format!("sha256:{}", "b".repeat(64))),
            proposer_principal_id: principal,
            verifier_principal_id: principal,
            held_out_evaluation: EvidenceDisposition::NotApplicable {
                reason: "deliberately invalid test evidence".into(),
            },
            canary: EvidenceDisposition::NotApplicable {
                reason: "deliberately invalid test evidence".into(),
            },
            rollback_target_digest: None,
            rollback_plan_present: false,
        };
        let error = require_activation_evidence(PromotionDomain::RuntimePolicy, &evidence)
            .expect_err("activation must remain gated when local diagnostics are relaxed");
        assert_eq!(error.1 .0["error"], "separate_verifier_required");
        std::env::remove_var("HSM_PROMOTION_GATES_STRICT");
    }

    #[test]
    fn domain_requirements_distinguish_canary_from_not_applicable() {
        let baseline = format!("sha256:{}", "b".repeat(64));
        let evidence = ActivationEvidence {
            candidate_digest: format!("sha256:{}", "a".repeat(64)),
            baseline_digest: Some(baseline.clone()),
            proposer_principal_id: Uuid::from_u128(1),
            verifier_principal_id: Uuid::from_u128(2),
            held_out_evaluation: EvidenceDisposition::Verified {
                receipt_id: Uuid::from_u128(3),
            },
            canary: EvidenceDisposition::NotApplicable {
                reason: "registry status is inert until a domain actuator consumes it".into(),
            },
            rollback_target_digest: Some(baseline),
            rollback_plan_present: true,
        };
        assert!(
            require_activation_evidence(PromotionDomain::ExperimentRegistry, &evidence).is_ok()
        );
        assert_eq!(
            require_activation_evidence(PromotionDomain::RuntimePolicy, &evidence)
                .expect_err("runtime policy requires a canary")
                .1
                 .0["error"],
            "promotion_canary_required"
        );
        assert_eq!(
            require_activation_evidence(PromotionDomain::Selector, &evidence)
                .expect_err("runtime selectors require a canary")
                .1
                 .0["error"],
            "promotion_canary_required"
        );
    }

    #[test]
    fn a_self_declared_baseline_cannot_buy_a_promotion_below_the_ratchet() {
        std::env::set_var("HSM_PROMOTION_GATES_STRICT", "1");
        let gate = json!({ "primary_metric": "score" });
        // The proposer nominates a baseline it has already beaten and asserts
        // improvement — both of which it controls. Under the old signature
        // this promoted.
        let baseline = json!({ "score": 0.40 });
        let candidate = json!({ "score": 0.55, "source_run_id": "r1" });
        let metrics = json!({
            "retest_passed": true,
            "trace_id": "t1",
            "improved": true,
            "metric_delta": 0.15
        });
        assert!(
            metric_improved(&baseline, &candidate, &metrics, &gate),
            "the relative gate is satisfied — that is the whole problem"
        );

        let below = BoundVerdict::Below {
            bound: 0.90,
            floor: 0.85,
            value: 0.55,
        };
        let err = require_promotion_evidence(&baseline, &candidate, &metrics, &gate, &below)
            .expect_err("must refuse a candidate below the demonstrated floor");
        assert_eq!(err.1 .0["error"], "promotion_quality_ratchet");

        // An eval-pack edit leaves no comparable bound. That is missing
        // evidence, not a clean slate, so it must not promote either.
        let unverified = BoundVerdict::NoComparableEvidence {
            carried: super::super::quality_ratchet::CarriedBound {
                value: 0.90,
                dataset_content_hash: "b".repeat(64),
            },
        };
        assert!(
            require_promotion_evidence(&baseline, &candidate, &metrics, &gate, &unverified)
                .is_err(),
            "an instrument change must not clear the standard"
        );
        std::env::remove_var("HSM_PROMOTION_GATES_STRICT");
    }

    #[test]
    fn auto_revert_on_regression() {
        let m = json!({ "current_regression_pct": 12.0 });
        assert!(should_auto_revert(&m, 5.0).is_some());
    }
}

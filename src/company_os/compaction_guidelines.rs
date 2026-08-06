//! ACON `compaction_guideline` surface (bead hsm-lcm-frontier-compaction-08o5.5).
//!
//! Learned compression guidelines through the existing self-improvement
//! governance posture, without an LLM anywhere in the loop:
//!
//! 1. **Evidence** — [`crate::eval::CompactionFailurePair`] artifacts from the
//!    paired-run collector (08o5.4): turns where full context passed and the
//!    compacted run failed, with the exact dropped spans the failure needed.
//! 2. **Proposal** — [`derive_rule`] deterministically turns one pair into a
//!    candidate [`GuidelineRule`] (missed keyword → marker pattern);
//!    [`ingest_failure_pairs`] stores proposals in
//!    `self_improvement_proposals` (surface `compaction_guideline`, status
//!    `proposed`, never auto-apply-eligible).
//! 3. **Replay (static)** — [`replay_rule`] proves the rule makes the loss
//!    detectable: with the rule active, the needed span is inventoried and a
//!    summary lacking the evidence is refused by `admit_compaction`. No
//!    counterfactual execution is claimed, matching the replay stance in
//!    `docs/company-os/SELF_IMPROVEMENT_CLOSED_LOOP.md`.
//! 4. **Apply / rollback** — [`apply_proposal`] activates a row in
//!    `compaction_guidelines` (rules only ADD markers, so activation can only
//!    make the gate stricter); [`deactivate_guideline`] rolls back and marks
//!    the proposal `rolled_back`, re-opening the failure class.
//! 5. **Consumption** — hosts load [`load_active_rules`] into
//!    `LcmConfig::guideline_rules`; `inventory_markers_with_rules` applies
//!    them at gate time.

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::eval::CompactionFailurePair;
use crate::lcm::semantic_quality::{
    self, admit_compaction, CompactionProposal, GuidelineRule, Marker, MarkerKind,
    MAX_EVIDENCE_CHARS,
};

pub const COMPACTION_GUIDELINE_SURFACE: &str = "compaction_guideline";

/// Deterministically derive a candidate rule from one failure pair: the
/// first missed keyword of length >= 3 becomes the pattern. Returns `None`
/// when the pair carries no usable keyword or no needed span (nothing to
/// learn from).
///
/// The kind is always [`MarkerKind::Constraint`], and that is load-bearing
/// rather than cosmetic. `score_compaction` only escalates to `Verdict::Fail`
/// (which `admit_compaction` refuses) when a *critical* marker is lost;
/// `CRITICAL_MARKERS` contains `Constraint` but not `FileReference` or
/// `HandoffFact`. A rule tagged with a non-critical kind would degrade to
/// `Verdict::Degraded` on loss — which is admitted — so the rule could never
/// cause the refusal it was learned for, leaving the whole surface inert. A
/// learned guideline is semantically a preservation constraint ("this span
/// must survive compaction"), so `Constraint` is both correct and effective.
pub fn derive_rule(pair: &CompactionFailurePair) -> Option<GuidelineRule> {
    if pair.needed_spans.is_empty() {
        return None;
    }
    let keyword = pair
        .missed_keywords
        .iter()
        .find(|k| k.trim().len() >= 3)?
        .trim()
        .to_lowercase();
    Some(GuidelineRule {
        kind: MarkerKind::Constraint,
        pattern: keyword,
    })
}

/// The collector records dropped spans as `"{role}: {content}"`, but the
/// real marker inventory only ever sees `content` (the role is a separate
/// tuple element). Leaving the prefix on would make `summary.contains(...)`
/// fail for EVERY rule marker — no summary reproduces a role label — so the
/// evidence would always read as lost and the replay's refusal check would
/// be vacuously true again, just by a different route.
fn strip_role_prefix(span: &str) -> &str {
    const ROLES: [&str; 7] = [
        "user",
        "assistant",
        "system",
        "tool",
        "summary",
        "file",
        "compaction_pointer",
    ];
    match span.split_once(": ") {
        Some((head, rest)) if ROLES.contains(&head.trim().to_lowercase().as_str()) => rest,
        _ => span,
    }
}

/// Outcome of the static replay check for one candidate rule.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GuidelineReplay {
    pub passed: bool,
    /// True when the rule inventoried at least one marker from the needed span.
    pub span_inventoried: bool,
    /// True when a summary lacking the evidence was refused with the rule active.
    pub lossy_summary_refused: bool,
}

/// Static replay: prove the rule makes the pair's loss detectable.
///
/// With the rule active, `inventory_markers_with_rules` over the pair's
/// needed spans must produce at least one marker, and `admit_compaction` of
/// the pair's actual (evidence-lacking) compacted response as the summary
/// must refuse. Both checks are pure evaluation over recorded evidence.
pub fn replay_rule(pair: &CompactionFailurePair, rule: &GuidelineRule) -> GuidelineReplay {
    // Build the rule's markers directly rather than through
    // `inventory_markers_with_rules`: that function deliberately drops rule
    // hits in a window with no built-in markers (rules may only strengthen an
    // already-scoreable window), and a bare needed span usually has none. The
    // question this replay asks is narrower and unaffected by that guard —
    // "if this rule's marker were inventoried, would the compacted response
    // have lost it?" — so the marker is constructed from the rule itself,
    // bounded identically to the real inventory so `summary.contains` compares
    // like for like.
    let pattern = rule.pattern.to_lowercase();
    let markers: Vec<Marker> = pair
        .needed_spans
        .iter()
        .filter(|span| span.to_lowercase().contains(&pattern))
        .map(|span| Marker {
            kind: rule.kind,
            evidence: strip_role_prefix(span)
                .trim()
                .chars()
                .take(MAX_EVIDENCE_CHARS)
                .collect(),
        })
        .collect();
    let span_inventoried = !markers.is_empty();

    // preserved_recent_turns MUST satisfy MIN_PRESERVED_RECENT_TURNS. Below
    // it, `admit_compaction` refuses on that structural precondition before
    // it ever consults the marker verdict, so `lossy_summary_refused` would
    // be vacuously true and the replay check would prove nothing about
    // evidence loss. Saturating it isolates the marker verdict as the only
    // thing this replay is testing.
    let proposal = CompactionProposal {
        summary: pair.compacted_response.clone(),
        source_ids: vec![format!("pair-{}-turn-{}", pair.task_id, pair.turn_index)],
        preserved_recent_turns: semantic_quality::MIN_PRESERVED_RECENT_TURNS,
        pre_compaction_leaf: format!("pair-{}-leaf", pair.task_id),
    };
    let admission = admit_compaction(&markers, &proposal);
    // The compacted response failed precisely because it lacks the evidence;
    // with the rule inventorying that evidence, admission must refuse it.
    let lossy_summary_refused = span_inventoried && !admission.admitted;

    GuidelineReplay {
        passed: span_inventoried && lossy_summary_refused,
        span_inventoried,
        lossy_summary_refused,
    }
}

/// Store one proposal per derivable pair. Status `proposed`,
/// `auto_apply_eligible = false` — application always requires the explicit
/// governed path. Returns the created proposal ids.
pub async fn ingest_failure_pairs(
    pool: &PgPool,
    company_id: Uuid,
    pairs: &[CompactionFailurePair],
) -> anyhow::Result<Vec<Uuid>> {
    let mut created = Vec::new();
    for pair in pairs {
        let Some(rule) = derive_rule(pair) else {
            continue;
        };
        let patch = serde_json::json!({ "rule": rule, "pair": pair });
        let rationale = format!(
            "Paired-run divergence: task {} turn {} scored {:.2} with full context but {:.2} compacted; \
             {} dropped span(s) carried the missed evidence.",
            pair.task_id,
            pair.turn_index,
            pair.full_score,
            pair.compacted_score,
            pair.needed_spans.len(),
        );
        let id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO self_improvement_proposals
                 (company_id, proposal_type, target_surface, patch_kind, proposed_patch,
                  rationale, status, auto_apply_eligible)
               VALUES ($1, 'compaction_guideline', $2, 'marker_inventory_rule', $3, $4,
                       'proposed', false)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(COMPACTION_GUIDELINE_SURFACE)
        .bind(&patch)
        .bind(&rationale)
        .fetch_one(pool)
        .await?;
        created.push(id);
    }
    Ok(created)
}

/// Run the static replay for a stored proposal and persist the verdict
/// (`replay_passed` / `replay_failed` + report). Returns the verdict.
pub async fn replay_proposal(pool: &PgPool, proposal_id: Uuid) -> anyhow::Result<bool> {
    let patch: serde_json::Value = sqlx::query_scalar(
        r#"SELECT proposed_patch FROM self_improvement_proposals
           WHERE id = $1 AND target_surface = $2 AND status = 'proposed'"#,
    )
    .bind(proposal_id)
    .bind(COMPACTION_GUIDELINE_SURFACE)
    .fetch_one(pool)
    .await?;
    let rule: GuidelineRule = serde_json::from_value(patch["rule"].clone())?;
    let pair: CompactionFailurePair = serde_json::from_value(patch["pair"].clone())?;
    let replay = replay_rule(&pair, &rule);
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET replay_report = $2,
               replay_passed = $3,
               status = CASE WHEN $3 THEN 'replay_passed' ELSE 'replay_failed' END,
               replayed_at = now(),
               updated_at = now()
           WHERE id = $1"#,
    )
    .bind(proposal_id)
    .bind(serde_json::to_value(&replay)?)
    .bind(replay.passed)
    .execute(pool)
    .await?;
    Ok(replay.passed)
}

/// Activate a replay-passed proposal's rule. Fails when the proposal is not
/// in `replay_passed` (the gate order cannot be skipped). Returns the
/// guideline row id.
pub async fn apply_proposal(pool: &PgPool, proposal_id: Uuid) -> anyhow::Result<Uuid> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, serde_json::Value)> = sqlx::query_as(
        r#"SELECT company_id, proposed_patch FROM self_improvement_proposals
           WHERE id = $1 AND target_surface = $2 AND status = 'replay_passed'
           FOR UPDATE"#,
    )
    .bind(proposal_id)
    .bind(COMPACTION_GUIDELINE_SURFACE)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((company_id, patch)) = row else {
        anyhow::bail!("proposal {proposal_id} is not a replay-passed compaction guideline");
    };
    let rule: GuidelineRule = serde_json::from_value(patch["rule"].clone())?;
    let kind = serde_json::to_value(rule.kind)?
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default();
    let guideline_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO compaction_guidelines (company_id, proposal_id, rule_kind, rule_pattern)
           VALUES ($1, $2, $3, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(&kind)
    .bind(&rule.pattern)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status = 'applied', applied_at = now(), updated_at = now()
           WHERE id = $1"#,
    )
    .bind(proposal_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(guideline_id)
}

/// Roll an ineffective rule back: deactivate the guideline and mark its
/// proposal `rolled_back` so the failure class re-opens for a fresh proposal.
pub async fn deactivate_guideline(pool: &PgPool, guideline_id: Uuid) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let proposal_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE compaction_guidelines
           SET active = false, deactivated_at = now()
           WHERE id = $1 AND active
           RETURNING proposal_id"#,
    )
    .bind(guideline_id)
    .fetch_optional(&mut *tx)
    .await?;
    // A silent no-op would report a rollback that never happened, leaving the
    // rule active AND the proposal un-rolled-back. Fail loudly instead.
    let Some(proposal_id) = proposal_id else {
        anyhow::bail!("guideline {guideline_id} is not active; nothing was rolled back");
    };
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status = 'rolled_back', updated_at = now()
           WHERE id = $1"#,
    )
    .bind(proposal_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Active rules for a company, for `LcmConfig::guideline_rules`.
pub async fn load_active_rules(
    pool: &PgPool,
    company_id: Uuid,
) -> anyhow::Result<Vec<GuidelineRule>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        r#"SELECT rule_kind, rule_pattern FROM compaction_guidelines
           WHERE company_id = $1 AND active
           ORDER BY created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut rules = Vec::with_capacity(rows.len());
    for (kind, pattern) in rows {
        let kind: MarkerKind = serde_json::from_value(serde_json::Value::String(kind))?;
        rules.push(GuidelineRule { kind, pattern });
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(missed: &[&str], needed: &[&str]) -> CompactionFailurePair {
        CompactionFailurePair {
            task_id: "t1".into(),
            turn_index: 0,
            session: 1,
            failing_step: "which database did we choose?".into(),
            expected_keywords: missed.iter().map(|s| s.to_string()).collect(),
            missed_keywords: missed.iter().map(|s| s.to_string()).collect(),
            full_score: 1.0,
            compacted_score: 0.0,
            compacted_response: "not sure".into(),
            dropped_spans: needed.iter().map(|s| s.to_string()).collect(),
            needed_spans: needed.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn derive_rule_always_emits_a_critical_constraint() {
        // Every derived rule must carry a CRITICAL kind, otherwise losing its
        // evidence only degrades (which is admitted) and the rule can never
        // cause the refusal it was learned for.
        for p in [
            pair(&["crates/vcs-broker"], &["assistant: it lives in crates/vcs-broker"]),
            pair(&["postgres"], &["assistant: we chose postgres"]),
        ] {
            let rule = derive_rule(&p).expect("rule");
            assert_eq!(rule.kind, MarkerKind::Constraint);
            assert!(
                semantic_quality::CRITICAL_MARKERS.contains(&rule.kind),
                "a non-critical rule kind would make the surface inert"
            );
        }
        assert_eq!(
            derive_rule(&pair(&["crates/vcs-broker"], &["assistant: crates/vcs-broker"]))
                .unwrap()
                .pattern,
            "crates/vcs-broker"
        );

        // Nothing to learn from: no needed span, or keyword too short.
        assert!(derive_rule(&pair(&["postgres"], &[])).is_none());
        assert!(derive_rule(&pair(&["ok"], &["assistant: ok"])).is_none());
    }

    #[test]
    fn role_prefixes_are_stripped_from_rule_evidence() {
        assert_eq!(strip_role_prefix("assistant: we chose postgres"), "we chose postgres");
        assert_eq!(strip_role_prefix("user: hello"), "hello");
        // Not a role label: left intact (a real summary line may contain ": ").
        assert_eq!(strip_role_prefix("Decision: ship it"), "Decision: ship it");
        assert_eq!(strip_role_prefix("no colon here"), "no colon here");
    }

    #[test]
    fn replay_passes_when_rule_makes_loss_detectable() {
        let p = pair(&["postgres"], &["assistant: we chose postgres for the ledger"]);
        let rule = derive_rule(&p).expect("rule");
        let replay = replay_rule(&p, &rule);
        assert!(replay.span_inventoried, "rule must inventory the span");
        assert!(
            replay.lossy_summary_refused,
            "the evidence-lacking compacted response must be refused"
        );
        assert!(replay.passed);
    }

    /// The invariant the whole surface rests on. Mutation-checked: revert the
    /// `if !markers.is_empty()` guard in `inventory_markers_with_rules` and
    /// this fails — a rule makes the markerless window scoreable, its
    /// evidence is present in the summary, the verdict becomes `Pass`, and a
    /// window the gate had refused is admitted.
    #[test]
    fn a_rule_can_never_rescue_a_window_the_gate_refuses() {
        // No built-in markers anywhere: no tagged lines, no dotted paths.
        let window = [("assistant", "we went with postgres in the end")];
        let baseline = semantic_quality::inventory_markers(window.iter().copied());
        assert!(baseline.is_empty(), "fixture must be markerless: {baseline:?}");

        let rule = GuidelineRule {
            kind: MarkerKind::Constraint,
            pattern: "postgres".into(),
        };
        let with_rule = semantic_quality::inventory_markers_with_rules(
            window.iter().copied(),
            std::slice::from_ref(&rule),
        );
        assert!(
            with_rule.is_empty(),
            "a rule must not add the first marker to an unscoreable window: {with_rule:?}"
        );

        // End to end through the gate: a summary that CONTAINS the evidence
        // (so the rule's marker would be 'preserved' -> Pass) must still be
        // refused, exactly as it was before the rule existed.
        let proposal = CompactionProposal {
            summary: "we went with postgres in the end".into(),
            source_ids: vec!["n1".into()],
            preserved_recent_turns: semantic_quality::MIN_PRESERVED_RECENT_TURNS,
            pre_compaction_leaf: "leaf".into(),
        };
        assert!(!admit_compaction(&baseline, &proposal).admitted);
        assert!(
            !admit_compaction(&with_rule, &proposal).admitted,
            "the rule flipped a refusal into an admission"
        );
    }

    /// Rules must still be able to STRENGTHEN a scoreable window: losing the
    /// rule's evidence has to escalate to a refusal.
    #[test]
    fn a_rule_refuses_a_scoreable_window_that_drops_its_evidence() {
        let window = [(
            "assistant",
            "Decision: ship it\nthe broker lives in crates/vcs-broker",
        )];
        let rule = GuidelineRule {
            kind: MarkerKind::Constraint,
            pattern: "crates/vcs-broker".into(),
        };
        let markers = semantic_quality::inventory_markers_with_rules(
            window.iter().copied(),
            std::slice::from_ref(&rule),
        );
        // Summary keeps the built-in Decision marker but drops the rule's span.
        let proposal = CompactionProposal {
            summary: "Decision: ship it".into(),
            source_ids: vec!["n1".into()],
            preserved_recent_turns: semantic_quality::MIN_PRESERVED_RECENT_TURNS,
            pre_compaction_leaf: "leaf".into(),
        };
        let without_rule = semantic_quality::inventory_markers(window.iter().copied());
        assert!(
            admit_compaction(&without_rule, &proposal).admitted,
            "baseline: dropping only a non-critical file ref is Degraded -> admitted"
        );
        assert!(
            !admit_compaction(&markers, &proposal).admitted,
            "with the rule adopted, dropping its evidence must refuse"
        );
    }

    /// Mutation-checked: set `preserved_recent_turns` back to 1 and this
    /// fails — admission would refuse on the structural precondition for
    /// every input, making the replay check vacuously true.
    #[test]
    fn replay_refusal_is_decided_by_markers_not_a_structural_precondition() {
        // A pair whose compacted response DOES contain the evidence: the
        // rule's marker is preserved, so the marker verdict is Pass and the
        // only honest verdict is "this rule does not prove the loss".
        let mut p = pair(&["postgres"], &["assistant: we chose postgres"]);
        p.compacted_response = "Decision: we chose postgres after review".into();
        let rule = derive_rule(&p).expect("rule");
        let replay = replay_rule(&p, &rule);
        assert!(replay.span_inventoried);
        assert!(
            !replay.lossy_summary_refused,
            "a summary that PRESERVES the evidence must not count as refused"
        );
        assert!(!replay.passed);
    }

    #[test]
    fn replay_fails_for_a_rule_that_cannot_see_the_span() {
        let p = pair(&["postgres"], &["assistant: we chose postgres"]);
        let unrelated = GuidelineRule {
            kind: MarkerKind::HandoffFact,
            pattern: "kafka".into(),
        };
        let replay = replay_rule(&p, &unrelated);
        assert!(!replay.span_inventoried);
        assert!(!replay.passed);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn guideline_lifecycle_ingest_replay_apply_rollback(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, metadata)
               VALUES ('cg-test', 'CG Test', '{}'::jsonb) RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let pairs = vec![pair(&["postgres"], &["assistant: we chose postgres"])];
        let proposals = ingest_failure_pairs(&pool, company_id, &pairs).await.unwrap();
        assert_eq!(proposals.len(), 1);
        let proposal_id = proposals[0];

        // Gate order cannot be skipped: apply before replay must fail.
        assert!(apply_proposal(&pool, proposal_id).await.is_err());

        assert!(replay_proposal(&pool, proposal_id).await.unwrap());
        let guideline_id = apply_proposal(&pool, proposal_id).await.unwrap();

        let rules = load_active_rules(&pool, company_id).await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].pattern, "postgres");
        assert_eq!(rules[0].kind, MarkerKind::Constraint);

        deactivate_guideline(&pool, guideline_id).await.unwrap();
        assert!(load_active_rules(&pool, company_id).await.unwrap().is_empty());
        let status: String = sqlx::query_scalar(
            r#"SELECT status FROM self_improvement_proposals WHERE id = $1"#,
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "rolled_back");
    }
}

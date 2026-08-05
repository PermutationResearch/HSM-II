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
    self, admit_compaction, CompactionProposal, GuidelineRule, MarkerKind,
};

pub const COMPACTION_GUIDELINE_SURFACE: &str = "compaction_guideline";

/// Deterministically derive a candidate rule from one failure pair: the
/// first missed keyword of length >= 3 becomes the pattern. Path-shaped
/// keywords (containing `/`) classify as `FileReference`; everything else is
/// a `HandoffFact` (a fact later steps needed). Returns `None` when the pair
/// carries no usable keyword or no needed span (nothing to learn from).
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
    let kind = if keyword.contains('/') {
        MarkerKind::FileReference
    } else {
        MarkerKind::HandoffFact
    };
    Some(GuidelineRule {
        kind,
        pattern: keyword,
    })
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
    let rules = std::slice::from_ref(rule);
    let markers = semantic_quality::inventory_markers_with_rules(
        pair.needed_spans
            .iter()
            .map(|span| ("assistant", span.as_str())),
        rules,
    );
    let span_inventoried = !markers.is_empty();

    let proposal = CompactionProposal {
        summary: pair.compacted_response.clone(),
        source_ids: vec![format!("pair-{}-turn-{}", pair.task_id, pair.turn_index)],
        preserved_recent_turns: 1,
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
    if let Some(proposal_id) = proposal_id {
        sqlx::query(
            r#"UPDATE self_improvement_proposals
               SET status = 'rolled_back', updated_at = now()
               WHERE id = $1"#,
        )
        .bind(proposal_id)
        .execute(&mut *tx)
        .await?;
    }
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
    fn derive_rule_classifies_paths_and_facts() {
        let path_pair = pair(&["crates/vcs-broker"], &["assistant: it lives in crates/vcs-broker"]);
        let rule = derive_rule(&path_pair).expect("rule");
        assert_eq!(rule.kind, MarkerKind::FileReference);
        assert_eq!(rule.pattern, "crates/vcs-broker");

        let fact_pair = pair(&["postgres"], &["assistant: we chose postgres"]);
        let rule = derive_rule(&fact_pair).expect("rule");
        assert_eq!(rule.kind, MarkerKind::HandoffFact);

        // Nothing to learn from: no needed span, or keyword too short.
        assert!(derive_rule(&pair(&["postgres"], &[])).is_none());
        assert!(derive_rule(&pair(&["ok"], &["assistant: ok"])).is_none());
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
        assert_eq!(rules[0].kind, MarkerKind::HandoffFact);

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

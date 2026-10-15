//! ACON `compaction_guideline` surface (bead hsm-lcm-frontier-compaction-08o5.5).
//!
//! Learned compression guidelines through the existing self-improvement
//! governance posture, without an LLM anywhere in the loop:
//!
//! 1. **Evidence** — [`CompactionFailurePair`] artifacts (ledger-owned, produced by the eval runner) from the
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
//! 4. **Apply / rollback helpers** — [`apply_proposal`] can activate a row in
//!    `compaction_guidelines` and [`deactivate_guideline`] can deactivate it.
//!    These helpers are not connected to the generic governed route yet; an
//!    owner decision is required before production adoption is claimed.
//! 5. **Consumption** — hosts load [`load_active_rules`] into
//!    `LcmConfig::guideline_rules`; `inventory_markers_with_rules` applies
//!    them at gate time.

use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::compaction_evidence::CompactionFailurePair;
use crate::company_os::work_package_governance::{redact_secret_text, redact_text};
use crate::lcm::semantic_quality::{
    self, admit_compaction, CompactionProposal, GuidelineRule, Marker, MarkerKind,
    MAX_EVIDENCE_CHARS,
};

pub const COMPACTION_GUIDELINE_SURFACE: &str = "compaction_guideline";

#[derive(Clone, Copy, Debug)]
pub struct AppliedGuideline {
    pub guideline_id: Uuid,
    pub apply_id: Uuid,
}

/// Minimum rule pattern length, in CHARACTERS — the unit
/// `compaction_guidelines_pattern_nonempty` counts. Keep these two in step.
const MIN_RULE_PATTERN_CHARS: usize = 3;

/// Cap on how much of a transcript span is persisted into `proposed_patch`.
const MAX_PERSISTED_SPAN_CHARS: usize = 600;

/// Cap on how many spans of each kind are persisted with a proposal.
const MAX_PERSISTED_SPANS: usize = 20;

/// Bound derived keyword and correlation fields stored alongside transcript
/// evidence.
const MAX_PERSISTED_KEYWORDS: usize = 32;
const MAX_PERSISTED_KEYWORD_CHARS: usize = 128;
const MAX_PERSISTED_TASK_ID_CHARS: usize = 128;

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
    // Characters, not bytes (08o5.6). Postgres `length()` in the table's
    // CHECK counts characters, so a 2-character multibyte keyword ("日本", 6
    // bytes) passed here and was then rejected by the database at apply time,
    // stranding the proposal. Count the same unit the constraint counts.
    let keyword = pair
        .missed_keywords
        .iter()
        .find(|k| {
            let trimmed = k.trim();
            trimmed.chars().count() >= MIN_RULE_PATTERN_CHARS
                && redact_secret_text(trimmed) == trimmed
                && trimmed.chars().count() <= MAX_PERSISTED_KEYWORD_CHARS
        })?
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
    // Mirror `inventory_markers_with_rules`'s real construction exactly: one
    // marker per matching TRIMMED LINE, bounded from that line's own start
    // (`MAX_EVIDENCE_CHARS`). Matching over the whole (possibly multi-line)
    // span, or bounding from the whole span's start rather than each line's,
    // tests a different string than the real gate ever builds — a keyword
    // past char 120 of the span, or sitting on a later line, would pass the
    // `contains` filter here while landing outside the truncated evidence, so
    // the replay could pass on a check unrelated to the rule.
    let markers: Vec<Marker> = pair
        .needed_spans
        .iter()
        .map(|span| strip_role_prefix(span))
        .flat_map(str::lines)
        .map(str::trim)
        .filter(|line| line.to_lowercase().contains(&pattern))
        .map(|line| Marker {
            kind: rule.kind,
            evidence: line.chars().take(MAX_EVIDENCE_CHARS).collect(),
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
        let bounded_pair = bounded_pair_for_patch(pair, &rule.pattern)?;
        let patch = serde_json::json!({ "rule": rule, "pair": bounded_pair });
        let rationale = format!(
            "Paired-run divergence: task {} turn {} scored {:.2} with full context but {:.2} compacted; \
             {} dropped span(s) carried the missed evidence.",
            bounded_task_id(&pair.task_id),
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

/// Redact and bound the transcript-derived free-text fields of a pair before
/// it is persisted into `proposed_patch`.
///
/// The pair carries raw transcript spans. Stored verbatim (08o5.6) that put
/// unbounded, unredacted conversation content — including whatever secrets a
/// transcript happened to contain — into a governance row that is read back by
/// operators and replayed later. `failing_step`, `compacted_response` and both
/// span lists are transcript narrative, so all four are redacted with the
/// governance-payload ruleset ([`redact_secret_text`], which also catches the
/// entropy-shaped secrets the gentler `redact_text` leaves alone) and capped
/// in length; the span lists are additionally capped in count.
/// `expected_keywords`, `missed_keywords`, and the task correlation id are
/// redacted and bounded too. The replay only asks whether the derived rule's
/// pattern appears in a needed span, so those spans retain a bounded window
/// around a matching line's keyword while dropped spans use a bounded prefix.
fn bounded_task_id(task_id: &str) -> String {
    redact_text(task_id)
        .chars()
        .take(MAX_PERSISTED_TASK_ID_CHARS)
        .collect()
}

fn bounded_keyword_list(keywords: &[String]) -> Vec<String> {
    keywords
        .iter()
        .take(MAX_PERSISTED_KEYWORDS)
        .map(|keyword| {
            redact_secret_text(keyword)
                .chars()
                .take(MAX_PERSISTED_KEYWORD_CHARS)
                .collect()
        })
        .collect()
}

fn bounded_needed_span(span: &str, pattern: &str) -> String {
    let redacted = redact_secret_text(span);
    let matching_line = strip_role_prefix(&redacted)
        .lines()
        .map(str::trim)
        .find(|line| line.to_lowercase().contains(pattern));
    let Some(line) = matching_line else {
        return redacted.chars().take(MAX_PERSISTED_SPAN_CHARS).collect();
    };
    let lower_line = line.to_lowercase();
    let char_offset: usize = lower_line
        .find(pattern)
        .map(|byte_offset| {
            let lower_chars_before = lower_line[..byte_offset].chars().count();
            let mut lower_char_count = 0;
            let mut original_char_count = 0;
            for character in line.chars() {
                if lower_char_count >= lower_chars_before {
                    break;
                }
                lower_char_count += character.to_lowercase().count();
                original_char_count += 1;
            }
            original_char_count
        })
        .unwrap_or(0);
    let start = char_offset.saturating_sub(MAX_PERSISTED_SPAN_CHARS / 4);
    line.chars()
        .skip(start)
        .take(MAX_PERSISTED_SPAN_CHARS)
        .collect()
}

fn bounded_pair_for_patch(
    pair: &CompactionFailurePair,
    pattern: &str,
) -> anyhow::Result<serde_json::Value> {
    let bound_text = |text: &str| -> String {
        redact_secret_text(text)
            .chars()
            .take(MAX_PERSISTED_SPAN_CHARS)
            .collect()
    };
    let bound_spans = |spans: &[String]| -> Vec<String> {
        spans
            .iter()
            .take(MAX_PERSISTED_SPANS)
            .map(|span| bound_text(span))
            .collect()
    };
    let mut value = serde_json::to_value(pair)?;
    value["task_id"] = serde_json::json!(bounded_task_id(&pair.task_id));
    value["expected_keywords"] = serde_json::json!(bounded_keyword_list(&pair.expected_keywords));
    value["missed_keywords"] = serde_json::json!(bounded_keyword_list(&pair.missed_keywords));
    value["failing_step"] = serde_json::json!(bound_text(&pair.failing_step));
    value["compacted_response"] = serde_json::json!(bound_text(&pair.compacted_response));
    value["dropped_spans"] = serde_json::json!(bound_spans(&pair.dropped_spans));
    value["needed_spans"] = serde_json::json!(pair
        .needed_spans
        .iter()
        .take(MAX_PERSISTED_SPANS)
        .map(|span| bounded_needed_span(span, pattern))
        .collect::<Vec<_>>());
    Ok(value)
}

/// Run the static replay for a stored proposal and persist the verdict
/// (`replay_passed` / `replay_failed` + report). Returns the verdict.
pub async fn replay_proposal(pool: &PgPool, proposal_id: Uuid) -> anyhow::Result<bool> {
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM self_improvement_proposals WHERE id = $1")
            .bind(proposal_id)
            .fetch_one(pool)
            .await?;
    let mut tx = pool.begin().await?;
    let passed = replay_proposal_tx(&mut tx, company_id, proposal_id).await?;
    tx.commit().await?;
    Ok(passed)
}

/// Transaction-bound replay used by the governed self-improvement route and
/// background cycle, keeping the proposal lock and verdict in their caller's
/// authority transaction.
pub async fn replay_proposal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
) -> anyhow::Result<bool> {
    // One transaction, row locked for its duration, and the write guarded on
    // the same status the read required (08o5.6). Previously the SELECT and the
    // UPDATE were separate unguarded statements: two concurrent replays, or a
    // replay racing an apply, could observe 'proposed', have the row move to
    // 'applied' underneath them, and then stamp it back to 'replay_passed' —
    // regressing an already-adopted guideline to an un-applied state while its
    // compaction_guidelines row stayed active.
    let patch: Option<serde_json::Value> = sqlx::query_scalar(
        r#"SELECT proposed_patch FROM self_improvement_proposals
           WHERE id = $1 AND target_surface = $2 AND company_id = $3
             AND status = 'proposed'
           FOR UPDATE"#,
    )
    .bind(proposal_id)
    .bind(COMPACTION_GUIDELINE_SURFACE)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(patch) = patch else {
        anyhow::bail!("proposal {proposal_id} is not a proposed compaction guideline");
    };
    let rule: GuidelineRule = serde_json::from_value(patch["rule"].clone())?;
    let pair: CompactionFailurePair = serde_json::from_value(patch["pair"].clone())?;
    let replay = replay_rule(&pair, &rule);
    let updated = sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET replay_report = $2,
               replay_passed = $3,
               status = CASE WHEN $3 THEN 'replay_passed' ELSE 'replay_failed' END,
               replayed_at = now(),
               updated_at = now()
           WHERE id = $1 AND company_id = $4 AND status = 'proposed'"#,
    )
    .bind(proposal_id)
    .bind(serde_json::to_value(&replay)?)
    .bind(replay.passed)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    if updated.rows_affected() == 0 {
        anyhow::bail!("proposal {proposal_id} left 'proposed' during replay; verdict not recorded");
    }
    Ok(replay.passed)
}

/// Activate a replay-passed proposal's rule. Fails when the proposal is not
/// in `replay_passed` (the gate order cannot be skipped). Returns the
/// guideline row id.
///
pub async fn apply_proposal(pool: &PgPool, proposal_id: Uuid) -> anyhow::Result<Uuid> {
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM self_improvement_proposals WHERE id = $1")
            .bind(proposal_id)
            .fetch_one(pool)
            .await?;
    // Validate a configured bridge before changing authoritative state.
    let _ = crate::lcm::guideline_snapshot::configured_target()?;
    let mut tx = pool.begin().await?;
    let applied = apply_proposal_tx(
        &mut tx,
        company_id,
        proposal_id,
        COMPACTION_GUIDELINE_SURFACE,
    )
    .await?;
    tx.commit().await?;
    // The database apply is already committed. Return a contextual error so
    // the caller knows it must not retry the apply as though the transaction
    // had rolled back; the active snapshot still needs an explicit refresh.
    if let Err(error) = refresh_configured_snapshot(pool, company_id).await {
        return Err(anyhow::anyhow!(
            "proposal {proposal_id} was committed as guideline {}, but configured snapshot refresh failed; do not retry the apply: {error}",
            applied.guideline_id
        ));
    }
    Ok(applied.guideline_id)
}

/// Transaction-bound governed adoption. Unlike generic instruction patches,
/// a compaction guideline is materialized only in `compaction_guidelines`; it
/// must never become a prompt skill with an object serialized as free text.
pub async fn apply_proposal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    approved_by: &str,
) -> anyhow::Result<AppliedGuideline> {
    let row: Option<serde_json::Value> = sqlx::query_scalar(
        r#"SELECT proposed_patch FROM self_improvement_proposals
           WHERE id = $1 AND target_surface = $2 AND company_id = $3
             AND status = 'replay_passed' AND replay_passed = true
           FOR UPDATE"#,
    )
    .bind(proposal_id)
    .bind(COMPACTION_GUIDELINE_SURFACE)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(patch) = row else {
        anyhow::bail!("proposal {proposal_id} is not a replay-passed compaction guideline");
    };
    let rule: GuidelineRule = serde_json::from_value(patch["rule"].clone())?;
    // An unserializable kind used to coerce to "" (08o5.6). That empty string
    // would be stored, then fail to deserialize back in `load_active_rules` —
    // which returns Err for the WHOLE company, disabling every other guideline
    // it had legitimately adopted. Refuse the single bad row instead.
    let kind = rule_kind_str(rule.kind)?;
    // The active-rule index is partial and UNIQUE, so a second proposal deriving
    // the same (company, kind, pattern) used to abort the transaction and strand
    // its proposal in 'replay_passed' forever. Adoption is idempotent: the
    // desired end state — that rule active for that company — already holds.
    let inserted: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO compaction_guidelines (company_id, proposal_id, rule_kind, rule_pattern)
           VALUES ($1, $2, $3, $4)
           ON CONFLICT (company_id, rule_kind, rule_pattern) WHERE active DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(&kind)
    .bind(&rule.pattern)
    .fetch_optional(&mut **tx)
    .await?;
    let (guideline_id, duplicate_of) = match inserted {
        Some(id) => (id, None),
        None => {
            let existing: Uuid = sqlx::query_scalar(
                r#"SELECT id FROM compaction_guidelines
                   WHERE company_id = $1 AND rule_kind = $2 AND rule_pattern = $3 AND active"#,
            )
            .bind(company_id)
            .bind(&kind)
            .bind(&rule.pattern)
            .fetch_one(&mut **tx)
            .await?;
            (existing, Some(existing))
        }
    };
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status = 'applied', applied_at = now(), updated_at = now()
           WHERE id = $1 AND company_id = $2 AND status = 'replay_passed'"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    // Keep an apply row for governance traceability. The current compaction
    // proposal does not carry a failure_event_id, so the generic effectiveness
    // sweep cannot identify its failure class or measure this baseline; it
    // must not be described as automatic effectiveness rollback.
    let pre_failure_count = patch["pair"]["needed_spans"]
        .as_array()
        .map(|spans| spans.len() as i32)
        .unwrap_or(0);
    let apply_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO self_improvement_applies
             (company_id, proposal_id, gate_mode, approved_by, outcome, evidence, pre_failure_count)
           VALUES ($1, $2, 'governed_manual', $3, 'applied', $4, $5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(approved_by)
    .bind(sqlx::types::Json(serde_json::json!({
        "guideline_id": guideline_id,
        "rule_kind": kind,
        "rule_pattern": rule.pattern,
        "duplicate_of_active_guideline": duplicate_of,
    })))
    .bind(pre_failure_count)
    .fetch_one(&mut **tx)
    .await?;
    Ok(AppliedGuideline {
        guideline_id,
        apply_id,
    })
}

/// The stored `rule_kind`, or an error rather than a silent empty string.
fn rule_kind_str(kind: MarkerKind) -> anyhow::Result<String> {
    serde_json::to_value(kind)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("marker kind {kind:?} does not serialize to a string"))
}

/// Roll an ineffective rule back: deactivate the guideline and mark its
/// proposal `rolled_back` so the failure class re-opens for a fresh proposal.
pub async fn deactivate_guideline(pool: &PgPool, guideline_id: Uuid) -> anyhow::Result<()> {
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM compaction_guidelines WHERE id = $1")
            .bind(guideline_id)
            .fetch_one(pool)
            .await?;
    let _ = crate::lcm::guideline_snapshot::configured_target()?;
    let mut tx = pool.begin().await?;
    deactivate_guideline_tx(&mut tx, company_id, guideline_id).await?;
    tx.commit().await?;
    // The database deactivation is already committed. Return a contextual
    // error so the caller knows it must not retry as though the transaction
    // had rolled back; the active snapshot still needs an explicit refresh.
    if let Err(error) = refresh_configured_snapshot(pool, company_id).await {
        return Err(anyhow::anyhow!(
            "guideline {guideline_id} was committed inactive, but configured snapshot refresh failed; do not retry the rollback: {error}"
        ));
    }
    Ok(())
}

pub async fn deactivate_guideline_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    guideline_id: Uuid,
) -> anyhow::Result<Uuid> {
    let proposal_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE compaction_guidelines
           SET active = false, deactivated_at = now()
           WHERE id = $1 AND company_id = $2 AND active
           RETURNING proposal_id"#,
    )
    .bind(guideline_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    // A silent no-op would report a rollback that never happened, leaving the
    // rule active AND the proposal un-rolled-back. Fail loudly instead.
    let Some(proposal_id) = proposal_id else {
        anyhow::bail!("guideline {guideline_id} is not active; nothing was rolled back");
    };
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status = 'rolled_back', updated_at = now()
           WHERE id = $1 AND company_id = $2 AND status = 'applied'"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    // `apply_proposal_tx`'s ON CONFLICT DO NOTHING path lets a duplicate
    // proposal converge on an already-active rule without ever becoming that
    // row's own `proposal_id` — it only appears in its own
    // `self_improvement_applies.evidence.guideline_id`. Roll every such
    // proposal back too, or its failure class never re-opens even though the
    // guideline it "applied" is now inactive.
    sqlx::query(
        r#"UPDATE self_improvement_proposals p
           SET status = 'rolled_back', updated_at = now()
           FROM self_improvement_applies a
           WHERE a.proposal_id = p.id
             AND p.id <> $1
             AND p.company_id = $2
             AND p.target_surface = $3
             AND p.status = 'applied'
             AND a.evidence->>'guideline_id' = $4"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .bind(COMPACTION_GUIDELINE_SURFACE)
    .bind(guideline_id.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(proposal_id)
}

/// Deactivate the active rule owned by an applied proposal while the generic
/// effectiveness sweep holds its transaction. The caller owns the proposal
/// and apply-ledger status changes. `None` means this proposal converged on a
/// duplicate rule owned by another proposal, so rollback must not deactivate
/// the shared active rule.
pub async fn deactivate_proposal_rule_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
) -> anyhow::Result<Option<Uuid>> {
    let guideline_id: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE compaction_guidelines
           SET active = false, deactivated_at = now()
           WHERE company_id = $1 AND proposal_id = $2 AND active
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(guideline_id)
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

/// Refresh the configured bridge only when it is bound to the company whose
/// authoritative rules changed. A configuration error is never treated as an
/// empty snapshot.
pub async fn refresh_configured_snapshot(
    pool: &PgPool,
    changed_company_id: Uuid,
) -> anyhow::Result<()> {
    let Some((path, configured_company_id)) = crate::lcm::guideline_snapshot::configured_target()?
    else {
        return Ok(());
    };
    if configured_company_id != changed_company_id {
        return Ok(());
    }
    let rules = load_active_rules(pool, configured_company_id).await?;
    crate::lcm::guideline_snapshot::write_snapshot(&path, configured_company_id, &rules)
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
            pair(
                &["crates/vcs-broker"],
                &["assistant: it lives in crates/vcs-broker"],
            ),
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
            derive_rule(&pair(
                &["crates/vcs-broker"],
                &["assistant: crates/vcs-broker"]
            ))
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
        assert_eq!(
            strip_role_prefix("assistant: we chose postgres"),
            "we chose postgres"
        );
        assert_eq!(strip_role_prefix("user: hello"), "hello");
        // Not a role label: left intact (a real summary line may contain ": ").
        assert_eq!(strip_role_prefix("Decision: ship it"), "Decision: ship it");
        assert_eq!(strip_role_prefix("no colon here"), "no colon here");
    }

    #[test]
    fn replay_passes_when_rule_makes_loss_detectable() {
        let p = pair(
            &["postgres"],
            &["assistant: we chose postgres for the ledger"],
        );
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
        assert!(
            baseline.is_empty(),
            "fixture must be markerless: {baseline:?}"
        );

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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn guideline_lifecycle_ingest_replay_apply_rollback(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, metadata)
               VALUES ('cg-test', 'CG Test', '{}'::jsonb) RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let pairs = vec![pair(&["postgres"], &["assistant: we chose postgres"])];
        let proposals = ingest_failure_pairs(&pool, company_id, &pairs)
            .await
            .unwrap();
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
        assert!(load_active_rules(&pool, company_id)
            .await
            .unwrap()
            .is_empty());
        let status: String =
            sqlx::query_scalar(r#"SELECT status FROM self_improvement_proposals WHERE id = $1"#)
                .bind(proposal_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "rolled_back");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn serialized_artifact_to_applied_snapshot_changes_admission(pool: PgPool) {
        let company_id = company(&pool, "cg-e2e").await;
        let failure_pair = pair(
            &["postgres"],
            &["assistant: we chose postgres for the ledger"],
        );
        let directory = tempfile::tempdir().unwrap();
        let artifact_path = directory.path().join("compaction-pairs.json");
        crate::company_os::compaction_evidence::write_compaction_failure_pairs(
            &artifact_path,
            std::slice::from_ref(&failure_pair),
        )
        .unwrap();
        let artifact_pairs: Vec<CompactionFailurePair> =
            serde_json::from_slice(&std::fs::read(&artifact_path).unwrap()).unwrap();

        let source_window = [(
            "assistant",
            "Decision: ship the ledger\nwe chose postgres for the ledger",
        )];
        let proposal = CompactionProposal {
            summary: "Decision: ship the ledger".into(),
            source_ids: vec!["turn-1".into()],
            preserved_recent_turns: semantic_quality::MIN_PRESERVED_RECENT_TURNS,
            pre_compaction_leaf: "leaf-1".into(),
        };
        let baseline = semantic_quality::inventory_markers(source_window.iter().copied());
        assert!(
            admit_compaction(&baseline, &proposal).admitted,
            "before learning, preserving the built-in decision is sufficient"
        );

        let proposal_id = ingest_failure_pairs(&pool, company_id, &artifact_pairs)
            .await
            .unwrap()[0];
        assert!(replay_proposal(&pool, proposal_id).await.unwrap());
        apply_proposal(&pool, proposal_id).await.unwrap();

        let snapshot_path = directory.path().join("active-guidelines.json");
        let active = load_active_rules(&pool, company_id).await.unwrap();
        crate::lcm::guideline_snapshot::write_snapshot(&snapshot_path, company_id, &active)
            .unwrap();
        let consumed =
            crate::lcm::guideline_snapshot::load_snapshot(&snapshot_path, company_id).unwrap();
        let learned = semantic_quality::inventory_markers_with_rules(
            source_window.iter().copied(),
            &consumed,
        );
        assert!(
            !admit_compaction(&learned, &proposal).admitted,
            "the applied rule must make the same evidence-dropping compaction fail closed"
        );
    }

    // ── 08o5.6: guideline lifecycle hardening ────────────────────────────

    async fn company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, metadata)
               VALUES ($1, $1, '{}'::jsonb) RETURNING id"#,
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn replay_cannot_regress_a_proposal_that_left_proposed(pool: PgPool) {
        let company_id = company(&pool, "cg-regress").await;
        let proposals = ingest_failure_pairs(
            &pool,
            company_id,
            &[pair(&["postgres"], &["assistant: we chose postgres"])],
        )
        .await
        .unwrap();
        let proposal_id = proposals[0];
        assert!(replay_proposal(&pool, proposal_id).await.unwrap());
        apply_proposal(&pool, proposal_id).await.unwrap();

        // The proposal is now 'applied' with an active guideline. A second
        // replay must refuse rather than stamp it back to 'replay_passed',
        // which would leave an adopted rule active under an un-applied proposal.
        assert!(
            replay_proposal(&pool, proposal_id).await.is_err(),
            "replaying an applied proposal must not regress its status"
        );
        let status: String =
            sqlx::query_scalar(r#"SELECT status FROM self_improvement_proposals WHERE id = $1"#)
                .bind(proposal_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "applied", "status must survive the refused replay");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_duplicate_derived_rule_applies_idempotently_instead_of_stranding(pool: PgPool) {
        let company_id = company(&pool, "cg-dupe").await;
        // Two different failure pairs deriving the SAME (kind, pattern).
        let proposals = ingest_failure_pairs(
            &pool,
            company_id,
            &[
                pair(&["postgres"], &["assistant: we chose postgres"]),
                pair(&["postgres"], &["assistant: postgres again, elsewhere"]),
            ],
        )
        .await
        .unwrap();
        assert_eq!(proposals.len(), 2);

        assert!(replay_proposal(&pool, proposals[0]).await.unwrap());
        let first = apply_proposal(&pool, proposals[0]).await.unwrap();
        assert!(replay_proposal(&pool, proposals[1]).await.unwrap());
        // Previously this aborted the transaction on the partial unique index
        // and stranded the proposal in 'replay_passed' forever.
        let second = apply_proposal(&pool, proposals[1])
            .await
            .expect("a duplicate rule must not strand its proposal");
        assert_eq!(
            second, first,
            "adoption converges on the existing active rule"
        );

        let status: String =
            sqlx::query_scalar(r#"SELECT status FROM self_improvement_proposals WHERE id = $1"#)
                .bind(proposals[1])
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "applied");
        assert_eq!(
            load_active_rules(&pool, company_id).await.unwrap().len(),
            1,
            "still exactly one active rule"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn applying_records_an_applies_row_so_the_sweep_can_see_it(pool: PgPool) {
        let company_id = company(&pool, "cg-applies").await;
        let proposals = ingest_failure_pairs(
            &pool,
            company_id,
            &[pair(&["postgres"], &["assistant: we chose postgres"])],
        )
        .await
        .unwrap();
        let proposal_id = proposals[0];
        assert!(replay_proposal(&pool, proposal_id).await.unwrap());
        let guideline_id = apply_proposal(&pool, proposal_id).await.unwrap();

        // The row links the proposal to its applied guideline for governance
        // traceability. It does not yet define a usable effectiveness baseline.
        let (outcome, evidence): (String, serde_json::Value) = sqlx::query_as(
            r#"SELECT outcome, evidence FROM self_improvement_applies WHERE proposal_id = $1"#,
        )
        .bind(proposal_id)
        .fetch_one(&pool)
        .await
        .expect("apply must record a self_improvement_applies row");
        assert_eq!(outcome, "applied");
        assert_eq!(
            evidence["guideline_id"].as_str().unwrap(),
            guideline_id.to_string()
        );
        assert_eq!(evidence["rule_pattern"].as_str().unwrap(), "postgres");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_active_guideline_cannot_be_deleted_out_from_under_its_proposal(pool: PgPool) {
        let company_id = company(&pool, "cg-fk").await;
        let proposals = ingest_failure_pairs(
            &pool,
            company_id,
            &[pair(&["postgres"], &["assistant: we chose postgres"])],
        )
        .await
        .unwrap();
        let proposal_id = proposals[0];
        assert!(replay_proposal(&pool, proposal_id).await.unwrap());
        apply_proposal(&pool, proposal_id).await.unwrap();

        // ON DELETE CASCADE used to silently remove the ACTIVE guideline here,
        // stopping a rule from applying with no deactivated_at and no trace.
        let deleted = sqlx::query(r#"DELETE FROM self_improvement_proposals WHERE id = $1"#)
            .bind(proposal_id)
            .execute(&pool)
            .await;
        assert!(
            deleted.is_err(),
            "deleting a proposal must be restricted while its guideline is active"
        );
        assert_eq!(load_active_rules(&pool, company_id).await.unwrap().len(), 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rule_kind_is_constrained_at_the_database(pool: PgPool) {
        let company_id = company(&pool, "cg-kind").await;
        let proposals = ingest_failure_pairs(
            &pool,
            company_id,
            &[pair(&["postgres"], &["assistant: we chose postgres"])],
        )
        .await
        .unwrap();
        // An empty kind is what the old unwrap_or_default() would have stored;
        // one such row made load_active_rules fail for the entire company.
        let bad = sqlx::query(
            r#"INSERT INTO compaction_guidelines (company_id, proposal_id, rule_kind, rule_pattern)
               VALUES ($1, $2, '', 'postgres')"#,
        )
        .bind(company_id)
        .bind(proposals[0])
        .execute(&pool)
        .await;
        assert!(
            bad.is_err(),
            "an unknown rule_kind must be refused by the CHECK"
        );
    }

    #[test]
    fn multibyte_patterns_are_measured_in_the_unit_postgres_counts() {
        // 2 characters, 6 bytes: under the CHECK's minimum, so deriving it would
        // produce a proposal the database refuses at apply time.
        assert!(derive_rule(&pair(&["日本"], &["assistant: 日本"])).is_none());
        // 3 characters, 9 bytes: acceptable to both.
        let rule = derive_rule(&pair(&["日本語"], &["assistant: 日本語"])).expect("3 chars");
        assert_eq!(rule.pattern, "日本語");
    }

    #[test]
    fn persisted_pairs_are_redacted_and_bounded() {
        let mut p = pair(&["postgres"], &["assistant: we chose postgres"]);
        p.dropped_spans = (0..50)
            .map(|i| format!("assistant: span {i} postgres"))
            .collect();
        // An unprefixed high-entropy secret embedded in an otherwise-huge
        // response: only the entropy-aware `redact_secret_text` catches it
        // (the gentler `redact_text` only knows known credential prefixes),
        // and the field is far longer than MAX_PERSISTED_SPAN_CHARS. A fixture
        // that redaction leaves unchanged either way (e.g. a repeated
        // character) proves nothing about whether redaction ran at all.
        const SECRET: &str = "R4tKp9XmZ2vQ7bN1sC8fJ6wL3dH5aE0Y";
        // Spaces on both sides of SECRET matter: `redact_runs` scans maximal
        // alphanumeric runs, so a secret fused onto the padding without a
        // separator would be judged as one long low-entropy run and survive
        // untouched regardless of which redactor is used.
        p.compacted_response = format!("{} {SECRET} {}", "y".repeat(300), "z".repeat(5_000));
        let value = bounded_pair_for_patch(&p, "postgres").unwrap();
        assert_eq!(
            value["dropped_spans"].as_array().unwrap().len(),
            MAX_PERSISTED_SPANS,
            "span count is capped"
        );
        for span in value["dropped_spans"].as_array().unwrap() {
            assert!(span.as_str().unwrap().chars().count() <= MAX_PERSISTED_SPAN_CHARS);
        }
        // Redaction runs over free text using the governance-payload redactor
        // (`redact_secret_text`), and the result is length-capped exactly like
        // the span lists, so neither the raw secret nor the raw length
        // survives into the persisted patch.
        let redacted = value["compacted_response"].as_str().unwrap();
        assert!(
            !redacted.contains(SECRET),
            "an unprefixed high-entropy secret must not survive redaction"
        );
        assert_eq!(
            redacted.chars().count(),
            MAX_PERSISTED_SPAN_CHARS,
            "compacted_response is length-capped like the span lists"
        );
    }
}

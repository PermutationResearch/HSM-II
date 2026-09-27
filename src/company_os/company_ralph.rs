//! Specialized Ralph Loop for Company OS task execution.
//!
//! ## Design
//!
//! **Worker preflight** — a bounded `if-then` planning block (≤5 lines) injected into
//! every worker prompt. Workers fill it in before their first tool call:
//!   - Goal: one sentence, measurable completion condition
//!   - Up to 3 risks with a specific cue→response for each
//!   - One abort condition
//!
//! **Ralph reviewer** — a full `EnhancedPersonalAgent` run with the same tools as the
//! worker, but a verification-only prompt. The reviewer is explicitly instructed NOT to
//! trust the worker's self-report and to check actual DB/memory/event state instead.
//! Narrative evaluation is insufficient; state verification is the standard.
//!
//! **Verdicts**: `Ship` | `Revise { feedback }` | `Blocked { reason }`.
//! A review-mode task fails closed when the reviewer is unavailable: an
//! unverified worker claim is not a successful delivery.

use chrono::Utc;
use uuid::Uuid;

use crate::personal::gateway::{Message, Platform};
use crate::personal::EnhancedPersonalAgent;

// ── Public types ───────────────────────────────────────────────────────────────

/// Verdict returned by the Company OS Ralph reviewer.
#[derive(Debug, Clone)]
pub enum CompanyRalphVerdict {
    /// Task is actually complete — DB/memory/event state confirms the spec was met.
    Ship,
    /// Specific gap found between claimed and actual state — loop continues with feedback.
    Revise { feedback: String },
    /// Task cannot be completed as specified — halt and emit a governance event.
    Blocked { reason: String },
}

/// What the worker loop must do after an independently produced verdict.
///
/// A revision request on the last permitted attempt is deliberately not
/// converted into success. The next action is an explicit failed verification,
/// because there is no remaining attempt in which the model could incorporate
/// that feedback and test its revised judgment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReviewLoopStep {
    Ship,
    Revise { feedback: String },
    RevisionBudgetExhausted { feedback: String },
    Blocked { reason: String },
}

pub(crate) fn next_review_loop_step(
    verdict: CompanyRalphVerdict,
    attempt: usize,
    total_attempts: usize,
) -> ReviewLoopStep {
    debug_assert!(attempt < total_attempts);
    match verdict {
        CompanyRalphVerdict::Ship => ReviewLoopStep::Ship,
        CompanyRalphVerdict::Revise { feedback } if attempt + 1 >= total_attempts => {
            ReviewLoopStep::RevisionBudgetExhausted { feedback }
        }
        CompanyRalphVerdict::Revise { feedback } => ReviewLoopStep::Revise { feedback },
        CompanyRalphVerdict::Blocked { reason } => ReviewLoopStep::Blocked { reason },
    }
}

/// Context the reviewer needs to verify actual state.
pub struct ReviewContext<'a> {
    pub task_id: Uuid,
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_spec: &'a str,
    pub worker_reply: &'a str,
    /// Home directory for `EnhancedPersonalAgent::initialize`.
    pub home: &'a std::path::Path,
    /// Workspace where the reviewed worker turn ran, when one was selected.
    pub workspace_root: Option<&'a std::path::Path>,
    /// Semaphore that serialises cold agent inits (same one the worker uses).
    pub worker_init_sem: &'a tokio::sync::Semaphore,
}

// ── Reviewer ───────────────────────────────────────────────────────────────────

/// Run the Ralph reviewer for one worker turn.
///
/// The reviewer is a full `EnhancedPersonalAgent` with access to all Company OS tools.
/// Its prompt instructs it to verify actual state rather than evaluate the worker's prose.
/// An unavailable reviewer returns `Blocked`, so review-mode work cannot claim
/// success without the independent judgment test it requested.
pub async fn review_worker_output(ctx: ReviewContext<'_>) -> CompanyRalphVerdict {
    let prompt = build_reviewer_prompt(&ctx);

    let _init_permit = ctx.worker_init_sem.acquire().await.ok();
    let init_result = EnhancedPersonalAgent::initialize(ctx.home).await;
    drop(_init_permit);

    let agent = match init_result {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(
                target: "hsm_ralph",
                task_id = %ctx.task_id,
                "Ralph reviewer init failed ({e}) — blocking unverified delivery"
            );
            return CompanyRalphVerdict::Blocked {
                reason: "independent reviewer initialization failed; delivery was not verified"
                    .to_string(),
            };
        }
    };

    let msg = Message {
        id: format!("ralph-review-{}-{}", ctx.task_id, ctx.run_id),
        platform: Platform::Web,
        channel_id: "ralph-reviewer".to_string(),
        channel_name: Some("ralph-reviewer".to_string()),
        user_id: "ralph-reviewer".to_string(),
        user_name: "ralph-reviewer".to_string(),
        content: prompt,
        timestamp: Utc::now(),
        attachments: Vec::new(),
        reply_to: None,
        thread_workspace_root: ctx
            .workspace_root
            .map(|path| path.to_string_lossy().into_owned()),
    };

    // Reviewer gets a shorter timeout — it should only be verifying, not executing.
    // The shared runtime owns the typed terminal; this path cannot settle from
    // the legacy agent future directly.
    match super::native_runtime_adapter::run_native_worker_turn(
        agent,
        super::native_runtime_adapter::NativeRuntimeTurnContext::new(
            hsm_agent_runtime::RuntimeSurface::NativeWorker,
            format!("ralph-review-{}-{}", ctx.task_id, ctx.run_id),
            format!("ralph-review-{}-{}", ctx.task_id, ctx.run_id),
            ctx.company_id.to_string(),
            ctx.task_id.to_string(),
            std::time::Duration::from_secs(120),
        ),
        msg,
    )
    .await
    {
        Ok(reply) => {
            tracing::info!(
                target: "hsm_ralph",
                task_id = %ctx.task_id,
                reply_head = %&reply[..reply.len().min(120)],
                "Ralph reviewer reply received"
            );
            parse_verdict(&reply)
        }
        Err(e) => {
            tracing::warn!(
                target: "hsm_ralph",
                task_id = %ctx.task_id,
                "Ralph reviewer agent error ({e}) — blocking unverified delivery"
            );
            CompanyRalphVerdict::Blocked {
                reason: "independent reviewer did not complete; delivery was not verified"
                    .to_string(),
            }
        }
    }
}

// ── Reviewer prompt ────────────────────────────────────────────────────────────

fn build_reviewer_prompt(ctx: &ReviewContext<'_>) -> String {
    format!(
        "/agent \
## You are the Ralph Reviewer for a Company OS task

Your role is **verification only**. Do not re-execute the task. Do not add work. Do not trust prose.

Words in the worker's reply are not evidence. Actual DB state, context_notes, memory records, \
and governance events are evidence.

---

## Task specification

{spec}

---

## Worker's claimed output (cross-reference only — verify before trusting)

{reply}

---

## Your verification process

Use Company OS tools to check actual state. Work through these steps:

**1. Read task state**
Call the appropriate tool to read the current task record for task_id `{task_id}` \
(company_id `{company_id}`). Check:
- Current `state` field (open / in_progress / done / blocked)
- `context_notes` — what was actually appended, if anything
- Any recent `updated_at` timestamp

**2. Verify specific claims**
For each concrete claim in the worker reply (e.g. \"I wrote X to memory\", \
\"I updated the task state\", \"I called tool Y\"), use:
- `company_memory_search` to confirm memory records exist
- `company_list_tasks` to check related task state
- Any other relevant Company OS tool

**3. Issue your verdict**

End your response with exactly one of the following blocks — no other text after it:

```
SHIP
```
Task is actually complete. DB/memory/event state matches the specification.

```
REVISE
FEEDBACK: [one paragraph — the specific gap between what was claimed and what you found]
```

```
BLOCKED
REASON: [one sentence — why the task cannot be completed: missing info, ambiguous spec, permissions]
```

Your response MUST end with SHIP, REVISE, or BLOCKED.",
        spec = ctx.task_spec,
        reply = ctx.worker_reply,
        task_id = ctx.task_id,
        company_id = ctx.company_id,
    )
}

// ── Verdict parsing ────────────────────────────────────────────────────────────

fn parse_verdict(response: &str) -> CompanyRalphVerdict {
    // Search from the end — the reviewer is instructed to end with the verdict.
    // This way surrounding tool output doesn't confuse the parse.
    let text = response.trim();

    // Walk lines in reverse to find the verdict block
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate().rev() {
        let trimmed = line.trim();
        let upper = trimmed.to_uppercase();

        if upper == "SHIP" {
            return CompanyRalphVerdict::Ship;
        }

        // Case-sensitive on purpose: the prompt requires the bare verdict
        // token in ALL CAPS ("BLOCKED", optionally "BLOCKED REASON: ..." or
        // followed by a REASON: line). Matching on `upper` here would also
        // catch an ordinary-case wrapped continuation line of REVISE feedback
        // that happens to start with "blocked"/"Blocked" as an English word,
        // reporting a terminal Blocked verdict instead of Revise.
        if trimmed.starts_with("BLOCKED") {
            // Look for REASON: on the next line or inline
            let reason = lines
                .get(i + 1)
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .and_then(|l| {
                    let u = l.to_uppercase();
                    if u.starts_with("REASON:") {
                        Some(
                            l[l.to_uppercase().find("REASON:").unwrap() + 7..]
                                .trim()
                                .to_string(),
                        )
                    } else {
                        None
                    }
                })
                .or_else(|| extract_inline(trimmed, "REASON:"))
                .unwrap_or_else(|| {
                    "reviewer determined task cannot be completed as specified".to_string()
                });
            return CompanyRalphVerdict::Blocked { reason };
        }

        // Same reasoning as BLOCKED above: case-sensitive so a BLOCKED
        // REASON line that happens to start with "revise"/"Revise" in
        // ordinary prose cannot be mistaken for the REVISE verdict token.
        if trimmed.starts_with("REVISE") {
            // Look for FEEDBACK: on the next line or inline
            let feedback = lines
                .get(i + 1)
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .and_then(|l| {
                    let u = l.to_uppercase();
                    if u.starts_with("FEEDBACK:") {
                        Some(
                            l[l.to_uppercase().find("FEEDBACK:").unwrap() + 9..]
                                .trim()
                                .to_string(),
                        )
                    } else {
                        // Multi-line feedback: collect until blank or verdict keyword
                        None
                    }
                })
                .or_else(|| {
                    // Collect all lines after REVISE until end
                    let rest: Vec<&str> = lines[i + 1..].iter().map(|l| l.trim()).collect();
                    let joined = rest.join(" ").trim().to_string();
                    if joined.is_empty() {
                        None
                    } else {
                        Some(joined.chars().take(900).collect())
                    }
                })
                .unwrap_or_else(|| {
                    "reviewer requested revision without specific feedback".to_string()
                });
            return CompanyRalphVerdict::Revise { feedback };
        }
    }

    // No verdict found — treat the whole response as REVISE feedback
    // (reviewer may have written findings without the keyword)
    let feedback = text.chars().take(900).collect::<String>();
    tracing::warn!(
        target: "hsm_ralph",
        "Ralph reviewer response contained no SHIP/REVISE/BLOCKED keyword — treating as REVISE"
    );
    CompanyRalphVerdict::Revise { feedback }
}

fn extract_inline(line: &str, label: &str) -> Option<String> {
    // ASCII case folding keeps every byte offset identical to `line`, so `pos`
    // indexes the original text; full Unicode folding can change lengths
    // (e.g. 'ß' -> "SS") and shift the slice into the middle of a character.
    let upper = line.to_ascii_uppercase();
    let label_upper = label.to_ascii_uppercase();
    let pos = upper.find(&label_upper)?;
    let after = line.get(pos + label.len()..)?.trim();
    if after.is_empty() {
        None
    } else {
        Some(after.chars().take(900).collect())
    }
}

// ── Preflight helpers (used by mod.rs to build the worker prompt block) ───────

/// Compact preflight template for standard-risk tasks (default).
/// Workers fill this in before their first tool call — 5 lines, structured, then act.
pub fn preflight_compact() -> &'static str {
    "## Preflight (write this before your first tool call, then act)\n\n\
     **Goal:** [one sentence — measurable completion condition]\n\
     **Risk 1:** [failure mode] → if this happens: [specific response]\n\
     **Risk 2:** [failure mode] → if this happens: [specific response]\n\
     **Risk 3:** [failure mode] → if this happens: [specific response]\n\
     **Abort if:** [one condition — when to stop and call `company_task_requires_human`]\n\n\
     Store this in task notes, then execute without further analysis.\n\
     `company_update_task(task_id=\"…\", notes=\"PREFLIGHT: goal=… risks=… abort=…\")`\n\n"
}

/// Extended preflight for high-risk tasks (destructive, multi-system, expensive, hard to roll back).
/// Same structure, explicit rollback and confirmation gate added.
pub fn preflight_high_risk() -> &'static str {
    "## Preflight — HIGH RISK (write this before your first tool call, then act)\n\n\
     **Goal:** [one sentence — measurable completion condition]\n\
     **Risk 1:** [failure mode] → if this happens: [specific response]\n\
     **Risk 2:** [failure mode] → if this happens: [specific response]\n\
     **Risk 3:** [failure mode] → if this happens: [specific response]\n\
     **Rollback:** [how to undo this task if it fails mid-execution]\n\
     **Confirmation gate:** Before any destructive, expensive, or customer-visible action,\n\
     call `company_task_requires_human` with a clear description of what you are about to do.\n\
     **Abort if:** [one condition — when to stop without completing]\n\n\
     Store this in task notes before touching any tool.\n\
     `company_update_task(task_id=\"…\", notes=\"PREFLIGHT: goal=… risks=… rollback=… abort=…\")`\n\n"
}

// ── Tests ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ship_variants() {
        assert!(matches!(parse_verdict("SHIP"), CompanyRalphVerdict::Ship));
        assert!(matches!(
            parse_verdict("Some analysis.\n\nSHIP"),
            CompanyRalphVerdict::Ship
        ));
        assert!(matches!(
            parse_verdict("tool output\n\nSHIP\n"),
            CompanyRalphVerdict::Ship
        ));
    }

    #[test]
    fn parse_revise_with_feedback_next_line() {
        let input = "I checked the task.\nREVISE\nFEEDBACK: context_notes was never updated.";
        match parse_verdict(input) {
            CompanyRalphVerdict::Revise { feedback } => {
                assert!(feedback.contains("context_notes"));
            }
            other => panic!("expected Revise, got {:?}", other),
        }
    }

    #[test]
    fn parse_blocked_with_reason_next_line() {
        let input = "BLOCKED\nREASON: Connector account for gmail_api does not exist.";
        match parse_verdict(input) {
            CompanyRalphVerdict::Blocked { reason } => {
                assert!(reason.contains("gmail_api"));
            }
            other => panic!("expected Blocked, got {:?}", other),
        }
    }

    #[test]
    fn parse_no_keyword_falls_back_to_revise() {
        match parse_verdict("I found that the task was not actually updated in the database.") {
            CompanyRalphVerdict::Revise { .. } => {}
            other => panic!("expected Revise fallback, got {:?}", other),
        }
    }

    #[test]
    fn parse_verdict_from_end_not_beginning() {
        // Reviewer wraps verdict at the end — tool output before it should not confuse parse
        let input = "company_get_task returned state=in_progress.\n\
                     Memory search found 0 results.\n\
                     REVISE\n\
                     FEEDBACK: Task state was never set to done and no memory was written.";
        match parse_verdict(input) {
            CompanyRalphVerdict::Revise { feedback } => {
                assert!(feedback.contains("done"));
            }
            other => panic!("expected Revise, got {:?}", other),
        }
    }

    #[test]
    fn final_revise_exhausts_the_budget_instead_of_shipping_unverified_work() {
        assert_eq!(
            next_review_loop_step(
                CompanyRalphVerdict::Revise {
                    feedback: "the acceptance criterion was not met".into(),
                },
                1,
                2,
            ),
            ReviewLoopStep::RevisionBudgetExhausted {
                feedback: "the acceptance criterion was not met".into(),
            }
        );
    }

    #[test]
    fn earlier_revise_remains_actionable_feedback() {
        assert_eq!(
            next_review_loop_step(
                CompanyRalphVerdict::Revise {
                    feedback: "run the missing test".into(),
                },
                0,
                2,
            ),
            ReviewLoopStep::Revise {
                feedback: "run the missing test".into(),
            }
        );
    }
}

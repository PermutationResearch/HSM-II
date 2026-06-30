//! Task State Prompt Rendering — renders structured task state into LLM prompt context.
//!
//! When the agent has a TaskState (from LedgerAgent), this module renders
//! it into a text block that can be injected into the system prompt.
//! This makes the agent aware of its own constraints, facts, and history.

use crate::harness::ledger::TaskState;

/// Render task state as a prompt block for the LLM.
///
/// This is what LedgerAgent recommends: the agent should see its own
/// structured state, not just raw facts.
pub fn render_task_state_for_prompt(state: &TaskState) -> String {
    let mut parts = Vec::new();

    // Header
    parts.push(format!("## Task State: {}", state.task_id));

    // Facts observed
    if !state.facts.is_empty() {
        parts.push("### Observed Facts".into());
        for fact in state.facts.iter().rev().take(10) {
            let source = match fact.source {
                crate::harness::ledger::FactSource::UserInput => "user",
                crate::harness::ledger::FactSource::ToolOutput => "tool",
                crate::harness::ledger::FactSource::SystemObservation => "system",
                crate::harness::ledger::FactSource::Inferred => "inferred",
            };
            parts.push(format!(
                "- [{}] {} (confidence: {:.0}%)",
                source,
                fact.statement,
                fact.confidence * 100.0
            ));
        }
    }

    // Active constraints
    let active_constraints: Vec<_> = state.constraints.iter().filter(|c| c.active).collect();
    if !active_constraints.is_empty() {
        parts.push("### Active Constraints".into());
        for constraint in active_constraints {
            let kind = match constraint.kind {
                crate::harness::ledger::ConstraintKind::Hard => "MUST",
                crate::harness::ledger::ConstraintKind::Soft => "should",
                crate::harness::ledger::ConstraintKind::Policy => "POLICY",
            };
            parts.push(format!("- [{}] {}", kind, constraint.description));
        }
    }

    // Conditions met
    let met_conditions: Vec<_> = state.conditions.iter().filter(|c| c.met).collect();
    if !met_conditions.is_empty() {
        parts.push("### Conditions Met".into());
        for cond in met_conditions {
            parts.push(format!("- {} ✓", cond.name));
        }
    }

    // Mutation budget
    parts.push(format!(
        "### Progress\nMutations: {}/{} ({}% used)",
        state.mutation_count,
        state.max_mutations,
        if state.max_mutations > 0 {
            (state.mutation_count as f64 / state.max_mutations as f64 * 100.0) as u32
        } else {
            0
        }
    ));

    // Tools used summary
    if !state.tools_used.is_empty() {
        let tool_counts: std::collections::HashMap<String, usize> =
            state
                .tools_used
                .iter()
                .fold(std::collections::HashMap::new(), |mut acc, t| {
                    *acc.entry(t.tool_name.clone()).or_insert(0) += 1;
                    acc
                });
        let summary: Vec<String> = tool_counts
            .iter()
            .map(|(name, count)| format!("{}(×{})", name, count))
            .collect();
        parts.push(format!("### Tools Used\n{}", summary.join(", ")));
    }

    // Files modified
    if !state.files_modified.is_empty() {
        parts.push(format!(
            "### Files Modified\n{} files changed",
            state.files_modified.len()
        ));
    }

    parts.join("\n")
}

/// Render a compact one-line summary for debugging.
pub fn render_task_state_summary(state: &TaskState) -> String {
    format!(
        "task={} facts={} constraints={} mutations={}/{} tools_used={}",
        state.task_id,
        state.facts.len(),
        state.constraints.iter().filter(|c| c.active).count(),
        state.mutation_count,
        state.max_mutations,
        state.tools_used.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_empty_task_state() {
        let state = TaskState::new("test-task".into(), 1, 100);
        let prompt = render_task_state_for_prompt(&state);
        assert!(prompt.contains("Task State: test-task"));
        assert!(prompt.contains("Mutations: 0/100"));
    }

    #[test]
    fn renders_with_facts() {
        let mut state = TaskState::new("test-task".into(), 1, 100);
        state.observe_fact(
            "experiment gate is exp_12345",
            crate::harness::ledger::FactSource::UserInput,
            0.9,
        );
        let prompt = render_task_state_for_prompt(&state);
        assert!(prompt.contains("experiment gate is exp_12345"));
        assert!(prompt.contains("[user]"));
    }

    #[test]
    fn renders_with_constraints() {
        let mut state = TaskState::new("test-task".into(), 1, 100);
        state.add_constraint(
            "must not delete files",
            crate::harness::ledger::ConstraintKind::Hard,
            vec![],
        );
        let prompt = render_task_state_for_prompt(&state);
        assert!(prompt.contains("[MUST]"));
        assert!(prompt.contains("must not delete files"));
    }

    #[test]
    fn renders_with_tool_usage() {
        let mut state = TaskState::new("test-task".into(), 1, 100);
        state.record_tool_usage("sql_query", None, true);
        state.record_tool_usage("sql_query", None, true);
        state.record_tool_usage("read", None, true);
        let prompt = render_task_state_for_prompt(&state);
        assert!(prompt.contains("sql_query(×2)"));
        assert!(prompt.contains("read(×1)"));
    }

    #[test]
    fn summary_line() {
        let state = TaskState::new("my-task".into(), 1, 50);
        let summary = render_task_state_summary(&state);
        assert!(summary.contains("task=my-task"));
        assert!(summary.contains("mutations=0/50"));
    }
}

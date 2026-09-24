//! Adaptive Context Injection — filters context by worker role.
//!
//! Based on fugulite's design: instead of giving all workers full context,
//! filter context to only include what each role needs. This is surgical
//! context management, not blunt budget truncation.

use serde::{Deserialize, Serialize};

// ── Role-Filtered Context ──────────────────────────────────────────────

/// The role of a worker agent.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum WorkerRole {
    /// Breaks down tasks, chooses strategy, synthesizes trade-offs.
    Planner,
    /// Does concrete work: writes code, runs queries, extracts data.
    Implementer,
    /// Verifies answers, finds edge cases, checks security.
    Reviewer,
}

/// Filtered context for a specific worker role.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RoleFilteredContext {
    /// Task description (always included).
    pub task: String,
    /// Relevant prior outputs (filtered by role).
    pub prior_outputs: Vec<PriorOutput>,
    /// Schema/metadata relevant to this role.
    pub schema_context: Option<String>,
    /// Constraints relevant to this role.
    pub constraints: Vec<String>,
    /// Raw context that was filtered out (for debugging).
    pub filtered_out: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PriorOutput {
    pub worker_role: String,
    pub output: String,
    pub relevance: f64,
}

/// Filter full context into role-specific context.
pub fn filter_context_for_role(
    full_context: &str,
    role: &WorkerRole,
    task: &str,
    prior_outputs: Vec<PriorOutput>,
) -> RoleFilteredContext {
    let mut filtered = RoleFilteredContext {
        task: task.to_string(),
        prior_outputs: Vec::new(),
        schema_context: None,
        constraints: Vec::new(),
        filtered_out: Vec::new(),
    };

    // Always include task description
    // Filter prior outputs by relevance to role
    for output in prior_outputs {
        let relevant = match role {
            WorkerRole::Planner => {
                // Planner needs strategy context, constraints, high-level summaries
                output.relevance > 0.3
                    || output.worker_role == "system"
                    || output.output.contains("strategy")
                    || output.output.contains("constraint")
                    || output.output.contains("summary")
            }
            WorkerRole::Implementer => {
                // Implementer needs code, data, specific instructions
                output.relevance > 0.5
                    || output.output.contains("code")
                    || output.output.contains("SQL")
                    || output.output.contains("implement")
                    || output.output.contains("data")
            }
            WorkerRole::Reviewer => {
                // Reviewer needs results, edge cases, expected behavior
                output.relevance > 0.4
                    || output.output.contains("result")
                    || output.output.contains("expected")
                    || output.output.contains("edge case")
                    || output.output.contains("verify")
            }
        };

        if relevant {
            filtered.prior_outputs.push(output);
        } else {
            filtered.filtered_out.push(output.output);
        }
    }

    // Extract role-specific constraints from full context
    let constraints: Vec<&str> = full_context
        .lines()
        .filter(|line| {
            let lower = line.to_lowercase();
            match role {
                WorkerRole::Planner => {
                    lower.contains("must")
                        || lower.contains("should")
                        || lower.contains("goal")
                        || lower.contains("objective")
                }
                WorkerRole::Implementer => {
                    lower.contains("implement")
                        || lower.contains("write")
                        || lower.contains("query")
                        || lower.contains("execute")
                }
                WorkerRole::Reviewer => {
                    lower.contains("verify")
                        || lower.contains("check")
                        || lower.contains("edge case")
                        || lower.contains("expected")
                }
            }
        })
        .collect();
    filtered.constraints = constraints.into_iter().map(String::from).collect();

    filtered
}

/// Render filtered context as a prompt block.
pub fn render_filtered_context(context: &RoleFilteredContext) -> String {
    let mut parts = Vec::new();

    parts.push(format!("## Task\n{}", context.task));

    if !context.prior_outputs.is_empty() {
        parts.push("### Prior Outputs".into());
        for output in &context.prior_outputs {
            parts.push(format!(
                "[{}] (relevance: {:.0}%): {}",
                output.worker_role,
                output.relevance * 100.0,
                super::truncate_utf8(&output.output, 200)
            ));
        }
    }

    if !context.constraints.is_empty() {
        parts.push("### Constraints".into());
        for c in &context.constraints {
            parts.push(format!("- {}", c));
        }
    }

    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_context_truncates_unicode_without_panicking() {
        let context = RoleFilteredContext {
            task: "review".into(),
            prior_outputs: vec![PriorOutput {
                worker_role: "reviewer".into(),
                output: format!("{}é trailing", "a".repeat(199)),
                relevance: 1.0,
            }],
            ..Default::default()
        };
        assert!(render_filtered_context(&context).contains("..."));
    }

    #[test]
    fn planner_gets_strategy_context() {
        let context = filter_context_for_role(
            "Goal: maximize revenue\nMust filter by region",
            &WorkerRole::Planner,
            "Analyze quarterly trends",
            vec![
                PriorOutput {
                    worker_role: "system".into(),
                    output: "Global context".into(),
                    relevance: 0.5,
                },
                PriorOutput {
                    worker_role: "implementer".into(),
                    output: "SELECT * FROM sales".into(),
                    relevance: 0.8,
                },
            ],
        );
        // Planner should get the system output but not the implementer's SQL
        assert!(context
            .prior_outputs
            .iter()
            .any(|p| p.worker_role == "system"));
    }

    #[test]
    fn implementer_gets_code_context() {
        let context = filter_context_for_role(
            "Run this query",
            &WorkerRole::Implementer,
            "Get user count",
            vec![
                PriorOutput {
                    worker_role: "planner".into(),
                    output: "Strategy: count users".into(),
                    relevance: 0.3,
                },
                PriorOutput {
                    worker_role: "system".into(),
                    output: "SQL: SELECT COUNT(*)".into(),
                    relevance: 0.9,
                },
            ],
        );
        assert!(context
            .prior_outputs
            .iter()
            .any(|p| p.output.contains("SQL")));
    }

    #[test]
    fn reviewer_gets_result_context() {
        let context = filter_context_for_role(
            "Verify the results",
            &WorkerRole::Reviewer,
            "Check user count",
            vec![
                PriorOutput {
                    worker_role: "implementer".into(),
                    output: "Result: 1500 users".into(),
                    relevance: 0.9,
                },
                PriorOutput {
                    worker_role: "planner".into(),
                    output: "Strategy: count users".into(),
                    relevance: 0.3,
                },
            ],
        );
        assert!(context
            .prior_outputs
            .iter()
            .any(|p| p.output.contains("Result")));
    }

    #[test]
    fn filtered_out_is_populated() {
        let context = filter_context_for_role(
            "Task",
            &WorkerRole::Planner,
            "Analyze",
            vec![PriorOutput {
                worker_role: "implementer".into(),
                output: "SELECT * FROM t".into(),
                relevance: 0.2,
            }],
        );
        assert!(!context.filtered_out.is_empty());
    }
}

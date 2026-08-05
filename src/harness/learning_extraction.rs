//! Learning Extraction — processes conversation history to extract learnings.
//!
//! After conversations, this module analyzes the exchange to extract
//! "when X context, apply Y filter/constraint" rules that can be
//! stored as memory entries for future queries.

use serde::{Deserialize, Serialize};

// ── Learning Types ─────────────────────────────────────────────────────

/// A learning extracted from a conversation exchange.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConversationLearning {
    /// What was learned.
    pub insight: String,
    /// The rule/constraint derived.
    pub rule: String,
    /// When this rule applies (context condition).
    pub when_to_apply: String,
    /// Confidence in this learning (0.0-1.0).
    pub confidence: f64,
    /// Source of the learning (correction, discovery, explicit instruction).
    pub source: LearningSource,
    /// Scope (global/personal/contextual).
    pub scope: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LearningSource {
    /// User corrected the agent.
    UserCorrection,
    /// Agent discovered a pattern from data.
    DataDiscovery,
    /// User explicitly told the agent to remember something.
    ExplicitInstruction,
    /// Agent inferred a rule from successful query patterns.
    InferredFromSuccess,
}

/// A single turn in a conversation for analysis.
#[derive(Clone, Debug)]
pub struct ConversationTurn {
    pub role: String,
    pub content: String,
}

// ── Extraction ─────────────────────────────────────────────────────────

/// Extract learnings from a conversation history.
pub fn extract_learnings(turns: &[ConversationTurn]) -> Vec<ConversationLearning> {
    let mut learnings = Vec::new();

    // Strategy 1: Look for user corrections
    for window in turns.windows(2) {
        if let Some(user_turn) = window.first() {
            if let Some(agent_turn) = window.get(1) {
                if user_turn.role == "user" && agent_turn.role == "assistant" {
                    if let Some(learning) = detect_correction_learning(user_turn, agent_turn) {
                        learnings.push(learning);
                    }
                }
            }
        }
    }

    // Strategy 2: Look for explicit "remember this" / "always do X" instructions
    for turn in turns {
        if turn.role == "user" {
            if let Some(learning) = detect_explicit_instruction(turn) {
                learnings.push(learning);
            }
        }
    }

    // Strategy 3: Look for successful query patterns
    let successful_queries: Vec<&str> = turns
        .iter()
        .filter(|t| t.role == "assistant" && t.content.contains("SELECT"))
        .map(|t| t.content.as_str())
        .collect();

    if successful_queries.len() >= 3 {
        if let Some(learning) = detect_success_pattern(&successful_queries) {
            learnings.push(learning);
        }
    }

    learnings
}

fn detect_correction_learning(
    user_turn: &ConversationTurn,
    _agent_turn: &ConversationTurn,
) -> Option<ConversationLearning> {
    let lower = user_turn.content.to_lowercase();

    // Check for correction patterns
    let correction_patterns = [
        ("actually,", "User corrected the agent's approach"),
        (
            "that's wrong",
            "User indicated the agent's result was incorrect",
        ),
        ("instead of", "User provided an alternative approach"),
        ("filter by", "User specified a filter constraint"),
        ("the correct", "User provided the correct method"),
    ];

    for (pattern, source_desc) in correction_patterns {
        if lower.contains(pattern) {
            return Some(ConversationLearning {
                insight: source_desc.to_string(),
                rule: user_turn.content.clone(),
                when_to_apply: "When encountering similar queries about this topic".to_string(),
                confidence: 0.7,
                source: LearningSource::UserCorrection,
                scope: "contextual".into(),
            });
        }
    }

    None
}

fn detect_explicit_instruction(turn: &ConversationTurn) -> Option<ConversationLearning> {
    let lower = turn.content.to_lowercase();

    let instruction_patterns = [
        ("remember this", "Explicitly instructed to remember"),
        (
            "always use",
            "Explicitly instructed to always use a specific approach",
        ),
        (
            "always filter",
            "Explicitly instructed to always apply a filter",
        ),
        ("don't forget", "Explicitly instructed not to forget"),
        (
            "keep in mind",
            "Explicitly instructed to keep something in mind",
        ),
    ];

    for (pattern, source_desc) in instruction_patterns {
        if lower.contains(pattern) {
            return Some(ConversationLearning {
                insight: source_desc.to_string(),
                rule: turn.content.clone(),
                when_to_apply: "Always apply when relevant".into(),
                confidence: 0.9,
                source: LearningSource::ExplicitInstruction,
                scope: "global".into(),
            });
        }
    }

    None
}

fn detect_success_pattern(queries: &[&str]) -> Option<ConversationLearning> {
    // Look for common patterns in successful queries
    let has_join = queries.iter().any(|q| q.to_uppercase().contains("JOIN"));
    let has_where = queries.iter().any(|q| q.to_uppercase().contains("WHERE"));
    let has_group = queries
        .iter()
        .any(|q| q.to_uppercase().contains("GROUP BY"));

    if has_join && has_where {
        Some(ConversationLearning {
            insight: "Successful queries in this context typically use JOINs with WHERE filters"
                .into(),
            rule:
                "When querying similar data, prefer JOIN-based queries with explicit WHERE clauses"
                    .into(),
            when_to_apply: "When querying related tables in this domain".into(),
            confidence: 0.5,
            source: LearningSource::InferredFromSuccess,
            scope: "contextual".into(),
        })
    } else if has_group {
        Some(ConversationLearning {
            insight: "Successful queries in this context use GROUP BY aggregation".into(),
            rule: "When aggregating data, use GROUP BY with appropriate aggregation functions"
                .into(),
            when_to_apply: "When counting or summarizing in this domain".into(),
            confidence: 0.5,
            source: LearningSource::InferredFromSuccess,
            scope: "contextual".into(),
        })
    } else {
        None
    }
}

// ── Formatting ─────────────────────────────────────────────────────────

/// Format learnings for storage in memory.
pub fn format_learnings_for_memory(learnings: &[ConversationLearning]) -> String {
    let mut lines = Vec::new();
    for learning in learnings {
        lines.push(format!(
            "[LEARNING] ({}) {} — Rule: {} | Apply when: {}",
            learning.source_str(),
            learning.insight,
            truncate(&learning.rule, 100),
            learning.when_to_apply
        ));
    }
    lines.join("\n")
}

impl ConversationLearning {
    fn source_str(&self) -> &str {
        match self.source {
            LearningSource::UserCorrection => "correction",
            LearningSource::DataDiscovery => "discovery",
            LearningSource::ExplicitInstruction => "instruction",
            LearningSource::InferredFromSuccess => "inferred",
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}...", &s[..max])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_correction_learning() {
        let turns = vec![
            ConversationTurn {
                role: "user".into(),
                content: "Actually, filter by experiment_gate, not experiment_name".into(),
            },
            ConversationTurn {
                role: "assistant".into(),
                content: "I'll use experiment_gate instead".into(),
            },
        ];
        let learnings = extract_learnings(&turns);
        assert!(!learnings.is_empty());
        assert_eq!(learnings[0].source, LearningSource::UserCorrection);
    }

    #[test]
    fn extracts_explicit_instruction() {
        let turns = vec![ConversationTurn {
            role: "user".into(),
            content: "Remember this: always filter by experiment_gate".into(),
        }];
        let learnings = extract_learnings(&turns);
        assert!(!learnings.is_empty());
        assert_eq!(learnings[0].source, LearningSource::ExplicitInstruction);
        assert_eq!(learnings[0].confidence, 0.9);
    }

    #[test]
    fn no_learning_from_normal_conversation() {
        let turns = vec![
            ConversationTurn {
                role: "user".into(),
                content: "Show me the user growth".into(),
            },
            ConversationTurn {
                role: "assistant".into(),
                content: "Here are the results...".into(),
            },
        ];
        let learnings = extract_learnings(&turns);
        assert!(learnings.is_empty());
    }

    #[test]
    fn format_learnings_works() {
        let learnings = vec![ConversationLearning {
            insight: "User corrected filter".into(),
            rule: "Use experiment_gate".into(),
            when_to_apply: "Always".into(),
            confidence: 0.8,
            source: LearningSource::UserCorrection,
            scope: "global".into(),
        }];
        let formatted = super::format_learnings_for_memory(&learnings);
        assert!(formatted.contains("[LEARNING]"));
        assert!(formatted.contains("correction"));
        assert!(formatted.contains("experiment_gate"));
    }
}

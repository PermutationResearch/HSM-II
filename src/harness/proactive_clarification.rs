//! Proactive Clarification — detects ambiguous queries and asks before proceeding.
//!
//! When the agent receives a query that's vague or missing critical info,
//! it should ask clarifying questions instead of guessing.

use serde::{Deserialize, Serialize};

// ── Ambiguity Detection ────────────────────────────────────────────────

/// Patterns that indicate vague or ambiguous queries.
const AMBIGUITY_SIGNALS: &[(&str, &str)] = &[
    // Time ambiguity
    ("last month", "What date range do you mean by 'last month'?"),
    ("last week", "What date range do you mean by 'last week'?"),
    (
        "recent",
        "How far back should I look? Last 7 days? 30 days?",
    ),
    ("this quarter", "Which quarter? Q1, Q2, Q3, or Q4?"),
    ("this year", "Which year? 2025 or 2026?"),
    // Scope ambiguity
    (
        "all users",
        "Should I include all user types, or filter by specific segments?",
    ),
    (
        "everything",
        "What specifically do you want to see? Tables, metrics, trends?",
    ),
    ("the data", "Which dataset or table are you referring to?"),
    (
        "the system",
        "Which system or service are you asking about?",
    ),
    // Metric ambiguity
    (
        "growth",
        "What metric specifically? User growth, revenue growth, data volume growth?",
    ),
    (
        "performance",
        "What metric? Query latency, throughput, error rate, uptime?",
    ),
    (
        "issues",
        "What kind of issues? Errors, warnings, data quality, performance?",
    ),
    // Filter ambiguity
    ("filtered", "What filters should I apply?"),
    ("specific", "Which specific items are you looking for?"),
    (
        "that table",
        "Which table? Can you provide the full table name?",
    ),
];

/// A detected ambiguity in a user query.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DetectedAmbiguity {
    /// The ambiguous phrase detected.
    pub phrase: String,
    /// Suggested clarifying question.
    pub clarification_question: String,
    /// Confidence that this is actually ambiguous (0.0-1.0).
    pub confidence: f64,
    /// Category of ambiguity.
    pub category: AmbiguityCategory,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum AmbiguityCategory {
    TimeRange,
    Scope,
    Metric,
    Filter,
    Target,
}

/// Detect ambiguities in a user query.
pub fn detect_ambiguities(query: &str) -> Vec<DetectedAmbiguity> {
    let lower = query.to_lowercase();
    let mut ambiguities = Vec::new();

    for (pattern, question) in AMBIGUITY_SIGNALS {
        if lower.contains(pattern) {
            let category = categorize_ambiguity(pattern);
            let confidence = estimate_ambiguity_confidence(pattern, &lower);

            ambiguities.push(DetectedAmbiguity {
                phrase: pattern.to_string(),
                clarification_question: question.to_string(),
                confidence,
                category,
            });
        }
    }

    // Deduplicate by phrase
    ambiguities.sort_by(|a, b| a.phrase.cmp(&b.phrase));
    ambiguities.dedup_by(|a, b| a.phrase == b.phrase);

    ambiguities
}

/// Check if a query should trigger a clarification prompt.
/// Returns true if ambiguities are found with high enough confidence.
pub fn should_clarify(query: &str, threshold: f64) -> Option<String> {
    let ambiguities = detect_ambiguities(query);
    let high_confidence: Vec<_> = ambiguities
        .iter()
        .filter(|a| a.confidence >= threshold)
        .collect();

    if high_confidence.is_empty() {
        return None;
    }

    // Combine questions into a single clarification prompt
    let questions: Vec<&str> = high_confidence
        .iter()
        .map(|a| a.clarification_question.as_str())
        .collect();

    Some(format!(
        "Before I proceed, I need to clarify: {}",
        questions.join(" Also, ")
    ))
}

/// Apply sensible defaults when no clarification is provided.
pub fn apply_defaults(query: &str) -> String {
    let lower = query.to_lowercase();
    let mut result = query.to_string();

    // Default time ranges
    if lower.contains("last month") && !lower.contains("20") {
        // No specific year mentioned — default to last 30 days
        result.push_str(" (for the last 30 days)");
    } else if lower.contains("recent") && !lower.contains("day") && !lower.contains("week") {
        result.push_str(" (for the last 7 days)");
    }

    // Default scope
    if lower.contains("all users") && !lower.contains("segment") {
        result.push_str(" (all user segments)");
    }

    result
}

fn categorize_ambiguity(pattern: &str) -> AmbiguityCategory {
    match pattern {
        "last month" | "last week" | "recent" | "this quarter" | "this year" => {
            AmbiguityCategory::TimeRange
        }
        "all users" | "everything" | "the data" | "the system" => AmbiguityCategory::Scope,
        "growth" | "performance" | "issues" => AmbiguityCategory::Metric,
        "filtered" | "specific" => AmbiguityCategory::Filter,
        "that table" => AmbiguityCategory::Target,
        _ => AmbiguityCategory::Scope,
    }
}

fn estimate_ambiguity_confidence(pattern: &str, query: &str) -> f64 {
    let mut confidence: f64 = 0.6;

    // Very short queries are more ambiguous
    if query.len() < 20 {
        confidence += 0.2;
    }

    // Queries with only one vague signal are more ambiguous
    let signal_count = AMBIGUITY_SIGNALS
        .iter()
        .filter(|(p, _)| query.to_lowercase().contains(p))
        .count();
    if signal_count == 1 {
        confidence += 0.1;
    }

    // Patterns like "that table" are very ambiguous
    match pattern {
        "that table" | "the data" | "the system" | "everything" => {
            confidence += 0.15;
        }
        _ => {}
    }

    confidence.min(1.0_f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_time_ambiguity() {
        let ambiguities = detect_ambiguities("Show me the growth last month");
        assert!(!ambiguities.is_empty());
        assert!(ambiguities
            .iter()
            .any(|a| a.category == AmbiguityCategory::TimeRange));
    }

    #[test]
    fn detects_scope_ambiguity() {
        let ambiguities = detect_ambiguities("Show me everything");
        assert!(!ambiguities.is_empty());
        assert!(ambiguities
            .iter()
            .any(|a| a.category == AmbiguityCategory::Scope));
    }

    #[test]
    fn no_ambiguity_in_specific_query() {
        let ambiguities = detect_ambiguities("Show me active user count for January 2026");
        assert!(ambiguities.is_empty());
    }

    #[test]
    fn should_clarify_with_threshold() {
        let result = should_clarify("Show me that table", 0.5);
        assert!(result.is_some());
        assert!(result.unwrap().contains("clarify"));
    }

    #[test]
    fn no_clarify_for_specific_query() {
        let result = should_clarify("Show me active user count for January 2026", 0.5);
        assert!(result.is_none());
    }

    #[test]
    fn apply_defaults_adds_time_range() {
        let result = apply_defaults("Show me the growth last month");
        assert!(result.contains("last 30 days"));
    }
}

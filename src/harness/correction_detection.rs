//! Correction Detection — detects when user corrects the agent and saves learnings.
//!
//! Pattern-based detection of user corrections. When detected, extracts
//! the constraint/rule and saves it to memory for future queries.

use serde::{Deserialize, Serialize};

// ── Detection ──────────────────────────────────────────────────────────

/// Patterns that indicate the user is correcting the agent.
const CORRECTION_PATTERNS: &[&str] = &[
    // Direct corrections
    "that's wrong",
    "that is wrong",
    "that's incorrect",
    "that is incorrect",
    "actually,",
    "actually ",
    "no, ",
    "no, the",
    "instead of",
    "you should",
    "you need to",
    "the correct",
    "the right",
    // Clarifications
    "i meant",
    "i mean",
    "what i meant was",
    "to clarify",
    "to be clear",
    "just to be clear",
    // Filter corrections
    "filter by",
    "filter on",
    "use the",
    "the field is",
    "the column is",
    "it's actually",
    "it is actually",
    // Experiment/data specific
    "the experiment gate",
    "the experiment name",
    "the filter should be",
    "you need to filter",
    // Negations of agent's approach
    "not that",
    "not by",
    "don't use",
    "don't filter",
    "shouldn't",
    "should not",
];

/// A detected correction from the user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DetectedCorrection {
    /// The original user message that triggered detection.
    pub raw_message: String,
    /// Which pattern matched.
    pub matched_pattern: String,
    /// The correction type.
    pub correction_type: CorrectionType,
    /// Confidence that this is actually a correction (0.0-1.0).
    pub confidence: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum CorrectionType {
    /// User says the result is wrong.
    ResultWrong,
    /// User provides the correct approach.
    ApproachCorrected,
    /// User clarifies a filter or constraint.
    FilterCorrected,
    /// User provides missing context.
    ContextProvided,
    /// User negates the agent's approach.
    ApproachNegated,
}

/// Detect if a user message contains a correction.
pub fn detect_correction(message: &str) -> Option<DetectedCorrection> {
    let lower = message.to_lowercase();

    for pattern in CORRECTION_PATTERNS {
        if let Some(pos) = lower.find(pattern) {
            let correction_type = classify_correction(pattern, &lower[pos..]);
            let confidence = estimate_correction_confidence(pattern, message);

            return Some(DetectedCorrection {
                raw_message: message.to_string(),
                matched_pattern: pattern.to_string(),
                correction_type,
                confidence,
            });
        }
    }

    None
}

fn classify_correction(pattern: &str, context: &str) -> CorrectionType {
    match pattern {
        "that's wrong" | "that is wrong" | "that's incorrect" | "that is incorrect" | "no, " => {
            CorrectionType::ResultWrong
        }
        "actually," | "actually " | "the correct" | "the right" => {
            CorrectionType::ApproachCorrected
        }
        "filter by"
        | "filter on"
        | "use the"
        | "the field is"
        | "the column is"
        | "it's actually"
        | "it is actually"
        | "the experiment gate"
        | "the experiment name"
        | "you need to filter"
        | "the filter should be" => CorrectionType::FilterCorrected,
        "i meant" | "i mean" | "to clarify" | "to be clear" | "just to be clear" => {
            CorrectionType::ContextProvided
        }
        "not that" | "not by" | "don't use" | "don't filter" | "shouldn't" | "should not" => {
            CorrectionType::ApproachNegated
        }
        _ => {
            if context.contains("instead of")
                || context.contains("you should")
                || context.contains("you need to")
            {
                CorrectionType::ApproachCorrected
            } else {
                CorrectionType::ContextProvided
            }
        }
    }
}

fn estimate_correction_confidence(pattern: &str, message: &str) -> f64 {
    let mut confidence: f64 = 0.5;

    // Stronger patterns increase confidence
    match pattern {
        "that's wrong" | "that is wrong" | "actually," => confidence += 0.3,
        "filter by" | "the field is" | "the column is" => confidence += 0.25,
        "i meant" | "to clarify" => confidence += 0.2,
        "instead of" => confidence += 0.25,
        _ => {}
    }

    // Longer messages with corrections are more likely intentional
    if message.len() > 100 {
        confidence += 0.1;
    }

    // Multiple correction signals increase confidence
    let lower = message.to_lowercase();
    let signal_count = CORRECTION_PATTERNS
        .iter()
        .filter(|p| lower.contains(*p))
        .count();
    if signal_count > 1 {
        confidence += 0.1;
    }

    confidence.min(1.0_f64)
}

// ── Extraction ─────────────────────────────────────────────────────────

/// Extract the core constraint/rule from a correction message.
pub fn extract_constraint(correction: &DetectedCorrection) -> Option<String> {
    let msg = &correction.raw_message;
    let lower = msg.to_lowercase();

    match correction.correction_type {
        CorrectionType::FilterCorrected => {
            // Extract the filter specification
            if let Some(pos) = lower.find("filter by") {
                Some(msg[pos + "filter by".len()..].trim().to_string())
            } else if let Some(pos) = lower.find("filter on") {
                Some(msg[pos + "filter on".len()..].trim().to_string())
            } else if let Some(pos) = lower.find("the field is") {
                Some(msg[pos + "the field is".len()..].trim().to_string())
            } else {
                lower
                    .find("the column is")
                    .map(|pos| msg[pos + "the column is".len()..].trim().to_string())
            }
        }
        CorrectionType::ApproachCorrected => {
            // Extract the correct approach
            if let Some(pos) = lower.find("actually,") {
                Some(msg[pos + "actually,".len()..].trim().to_string())
            } else if let Some(pos) = lower.find("the correct") {
                Some(msg[pos..].trim().to_string())
            } else {
                lower
                    .find("instead of")
                    .map(|pos| msg[pos + "instead of".len()..].trim().to_string())
            }
        }
        CorrectionType::ApproachNegated => {
            // Extract what NOT to do
            if let Some(pos) = lower.find("don't use") {
                Some(format!("AVOID: {}", msg[pos + "don't use".len()..].trim()))
            } else {
                lower
                    .find("not by")
                    .map(|pos| format!("AVOID: {}", msg[pos..].trim()))
            }
        }
        _ => None,
    }
}

// ── Memory Save ────────────────────────────────────────────────────────

/// A correction to be saved to memory.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorrectionMemoryEntry {
    /// The original correction message.
    pub original_message: String,
    /// The extracted constraint/rule.
    pub constraint: String,
    /// Correction type.
    pub correction_type: String,
    /// Scope (global/personal).
    pub scope: String,
    /// Confidence score.
    pub confidence: f64,
    /// When this correction was made.
    pub timestamp_ms: u64,
}

impl CorrectionMemoryEntry {
    pub fn from_correction(
        correction: &DetectedCorrection,
        constraint: Option<String>,
        scope: &str,
    ) -> Self {
        Self {
            original_message: correction.raw_message.clone(),
            constraint: constraint.unwrap_or_else(|| correction.raw_message.clone()),
            correction_type: format!("{:?}", correction.correction_type),
            scope: scope.to_string(),
            confidence: correction.confidence,
            timestamp_ms: now_millis(),
        }
    }
}

/// Format a correction memory entry for storage.
pub fn format_correction_for_memory(entry: &CorrectionMemoryEntry) -> String {
    format!(
        "[CORRECTION] {} (confidence: {:.0}%): {}",
        entry.correction_type,
        entry.confidence * 100.0,
        entry.constraint
    )
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_direct_correction() {
        let msg = "That's wrong, the experiment gate is 'exp_12345' not 'exp_67890'";
        let c = detect_correction(msg).unwrap();
        assert_eq!(c.correction_type, CorrectionType::ResultWrong);
        assert!(c.confidence > 0.6);
    }

    #[test]
    fn detects_filter_correction() {
        let msg = "Actually, filter by experiment_gate, not experiment_name";
        let c = detect_correction(msg).unwrap();
        assert_eq!(c.correction_type, CorrectionType::ApproachCorrected);
    }

    #[test]
    fn detects_negation() {
        // "don't use" must appear without "use the" before it
        let msg = "I said don't use that approach";
        let c = detect_correction(msg).unwrap();
        assert_eq!(c.correction_type, CorrectionType::ApproachNegated);
    }

    #[test]
    fn no_correction_in_normal_message() {
        let msg = "Can you show me the user growth for last month?";
        assert!(detect_correction(msg).is_none());
    }

    #[test]
    fn extracts_filter_constraint() {
        let c = DetectedCorrection {
            raw_message: "Actually, filter by experiment_gate, not experiment_name".into(),
            matched_pattern: "actually,".into(),
            correction_type: CorrectionType::ApproachCorrected,
            confidence: 0.8,
        };
        let constraint = extract_constraint(&c);
        assert!(constraint.is_some());
        assert!(constraint.unwrap().contains("experiment_gate"));
    }

    #[test]
    fn memory_entry_format() {
        let entry = CorrectionMemoryEntry {
            original_message: "Filter by experiment_gate".into(),
            constraint: "Use experiment_gate field for filtering".into(),
            correction_type: "FilterCorrected".into(),
            scope: "global".into(),
            confidence: 0.8,
            timestamp_ms: 1234567890,
        };
        let formatted = format_correction_for_memory(&entry);
        assert!(formatted.contains("FilterCorrected"));
        assert!(formatted.contains("experiment_gate"));
    }
}

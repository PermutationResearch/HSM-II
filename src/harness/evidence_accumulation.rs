//! Per-Worker Evidence Accumulation — each worker returns structured evidence.
//!
//! Every worker call produces evidence that can be cited, verified, and
//! audited. This replaces the "result: String" pattern with structured output.

use serde::{Deserialize, Serialize};

// ── Evidence Types ─────────────────────────────────────────────────────

/// Structured evidence from a worker execution.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkerEvidence {
    /// Worker role that produced this evidence.
    pub worker_role: String,
    /// What the worker did (subtask description).
    pub action: String,
    /// The output/result.
    pub output: String,
    /// Supporting evidence (file paths, line numbers, query results).
    pub supporting: Vec<EvidenceItem>,
    /// Confidence in this evidence (0.0-1.0).
    pub confidence: f64,
    /// Metadata about the execution.
    pub metadata: EvidenceMetadata,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceItem {
    pub kind: EvidenceKind,
    pub content: String,
    pub source: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum EvidenceKind {
    QueryResult,
    CodeSnippet,
    FileReference,
    LogEntry,
    Metric,
    Comparison,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceMetadata {
    pub execution_time_ms: u64,
    pub tools_used: Vec<String>,
    pub files_modified: Vec<String>,
    pub tokens_used: Option<u64>,
}

/// Accumulates evidence from multiple workers.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EvidenceAccumulator {
    /// All evidence from all workers, in execution order.
    pub evidence: Vec<WorkerEvidence>,
    /// Summary of what was done.
    pub summary: String,
    /// Total execution time.
    pub total_time_ms: u64,
}

impl EvidenceAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add evidence from a worker execution.
    pub fn accumulate(&mut self, evidence: WorkerEvidence) {
        self.total_time_ms += evidence.metadata.execution_time_ms;
        self.evidence.push(evidence);
        self.update_summary();
    }

    /// Get evidence for a specific worker role.
    pub fn for_role(&self, role: &str) -> Vec<&WorkerEvidence> {
        self.evidence
            .iter()
            .filter(|e| e.worker_role == role)
            .collect()
    }

    /// Get all supporting evidence items across all workers.
    pub fn all_supporting(&self) -> Vec<&EvidenceItem> {
        self.evidence
            .iter()
            .flat_map(|e| e.supporting.iter())
            .collect()
    }

    /// Render evidence as a prompt block for the LLM.
    pub fn render_for_prompt(&self) -> String {
        let mut parts = Vec::new();
        parts.push("## Evidence Chain".into());

        for (i, ev) in self.evidence.iter().enumerate() {
            parts.push(format!(
                "### Step {}: {} ({})",
                i + 1,
                ev.action,
                ev.worker_role
            ));
            parts.push(format!("Output: {}", super::truncate_utf8(&ev.output, 300)));

            if !ev.supporting.is_empty() {
                parts.push("Supporting:".into());
                for item in &ev.supporting {
                    parts.push(format!(
                        "- [{:?}] {}",
                        item.kind,
                        super::truncate_utf8(&item.content, 100)
                    ));
                }
            }
        }

        if !self.summary.is_empty() {
            parts.push(format!("### Summary\n{}", self.summary));
        }

        parts.join("\n")
    }

    fn update_summary(&mut self) {
        let roles: Vec<&str> = self
            .evidence
            .iter()
            .map(|e| e.worker_role.as_str())
            .collect();
        let unique_roles: Vec<&str> = roles
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        self.summary = format!(
            "Accumulated {} evidence items from {} workers ({}) in {}ms",
            self.evidence.len(),
            unique_roles.len(),
            unique_roles.join(", "),
            self.total_time_ms
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rendered_evidence_truncates_unicode_without_panicking() {
        let mut evidence = EvidenceAccumulator::new();
        evidence.accumulate(WorkerEvidence {
            worker_role: "reviewer".into(),
            action: "inspect".into(),
            output: format!("{}é trailing", "a".repeat(299)),
            supporting: vec![EvidenceItem {
                kind: EvidenceKind::CodeSnippet,
                content: format!("{}é trailing", "a".repeat(99)),
                source: None,
            }],
            confidence: 1.0,
            metadata: EvidenceMetadata {
                execution_time_ms: 0,
                tools_used: vec![],
                files_modified: vec![],
                tokens_used: None,
            },
        });
        assert!(evidence.render_for_prompt().contains("..."));
    }

    #[test]
    fn accumulate_evidence() {
        let mut acc = EvidenceAccumulator::new();
        acc.accumulate(WorkerEvidence {
            worker_role: "planner".into(),
            action: "Analyze requirements".into(),
            output: "Task needs SQL query".into(),
            supporting: vec![],
            confidence: 0.9,
            metadata: EvidenceMetadata {
                execution_time_ms: 100,
                tools_used: vec![],
                files_modified: vec![],
                tokens_used: None,
            },
        });
        assert_eq!(acc.evidence.len(), 1);
        assert!(acc.summary.contains("1 evidence"));
    }

    #[test]
    fn for_role_filters() {
        let mut acc = EvidenceAccumulator::new();
        acc.accumulate(WorkerEvidence {
            worker_role: "planner".into(),
            action: "plan".into(),
            output: "ok".into(),
            supporting: vec![],
            confidence: 0.9,
            metadata: EvidenceMetadata {
                execution_time_ms: 100,
                tools_used: vec![],
                files_modified: vec![],
                tokens_used: None,
            },
        });
        acc.accumulate(WorkerEvidence {
            worker_role: "implementer".into(),
            action: "implement".into(),
            output: "done".into(),
            supporting: vec![],
            confidence: 0.8,
            metadata: EvidenceMetadata {
                execution_time_ms: 200,
                tools_used: vec![],
                files_modified: vec![],
                tokens_used: None,
            },
        });
        assert_eq!(acc.for_role("planner").len(), 1);
        assert_eq!(acc.for_role("implementer").len(), 1);
        assert_eq!(acc.for_role("reviewer").len(), 0);
    }
}

//! Ledger-owned compaction evidence vocabulary.
//!
//! One [`CompactionFailurePair`] records a turn where the full-context run
//! passed the keyword gate but the compacted run failed it, with the snipped
//! spans that carried the missing evidence. The eval runner produces these;
//! `compaction_guidelines` consumes them. The type lives here so the product
//! spine never depends on the optional eval subsystem for its own vocabulary.

use serde::{Deserialize, Serialize};

/// ACON evidence (bead hsm-lcm-frontier-compaction-08o5.4): one turn where
/// the full-context run passed the keyword gate but the compacted run failed
/// it, with exactly which snipped spans carried the evidence the failing
/// response missed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CompactionFailurePair {
    pub task_id: String,
    pub turn_index: usize,
    pub session: u32,
    /// The failing turn's user prompt.
    pub failing_step: String,
    pub expected_keywords: Vec<String>,
    /// Expected keywords absent from the compacted response.
    pub missed_keywords: Vec<String>,
    pub full_score: f64,
    pub compacted_score: f64,
    pub compacted_response: String,
    /// Everything the compacted run's snips dropped for this task+session.
    pub dropped_spans: Vec<String>,
    /// Dropped spans containing a missed keyword — the evidence the failing
    /// step needed. Input to the compaction_guideline surface (08o5.5).
    pub needed_spans: Vec<String>,
}

/// Write the pairs as a pretty-printed JSON artifact.
pub fn write_compaction_failure_pairs(
    path: &std::path::Path,
    pairs: &[CompactionFailurePair],
) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(pairs)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, json)
}

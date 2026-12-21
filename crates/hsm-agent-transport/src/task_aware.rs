//! Task-aware source selection for the opt-in observation-compression pilot.

use std::collections::BTreeSet;

use crate::{
    DeterministicEvidenceReducer, EvidenceReducer, EvidenceReduction, EvidenceReductionContext,
};

/// A local, deterministic pilot. Selection is advisory; the transport verifies
/// every selected line independently. No model calls or generated source text.
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskAwareEvidenceReducer;

/// Deployment opt-in; missing or unrecognized values preserve the baseline.
pub fn task_aware_compression_enabled() -> bool {
    std::env::var("HSM_TASK_AWARE_TOOL_COMPRESSION").as_deref() == Ok("1")
}

#[async_trait::async_trait]
impl EvidenceReducer for TaskAwareEvidenceReducer {
    async fn reduce(
        &self,
        source: &str,
        max_quote_lines: usize,
    ) -> Result<EvidenceReduction, String> {
        DeterministicEvidenceReducer
            .reduce(source, max_quote_lines)
            .await
    }

    async fn reduce_for_task(
        &self,
        source: &str,
        max_quote_lines: usize,
        context: &EvidenceReductionContext,
    ) -> Result<EvidenceReduction, String> {
        let goal = terms(&context.task_goal.chars().take(4096).collect::<String>());
        if goal.is_empty() || source.len() > 4 * 1024 * 1024 {
            return self.reduce(source, max_quote_lines).await;
        }
        let args = terms(
            &context
                .tool_arguments
                .to_string()
                .chars()
                .take(4096)
                .collect::<String>(),
        );
        let lines: Vec<&str> = source.lines().collect();
        let limit = max_quote_lines.clamp(1, 32);
        let mut ranked = Vec::new();
        let mut mandatory = BTreeSet::new();
        for (index, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let words = terms(line);
            let goal_score = words.intersection(&goal).count();
            let arg_score = words.intersection(&args).count();
            let lower = line.trim().to_ascii_lowercase();
            let diagnostic = lower.starts_with("error:")
                || lower.starts_with("error[")
                || lower.starts_with("test result:")
                || lower.contains("assertion failed")
                || lower.starts_with("assertionerror")
                || lower.contains("panicked at");
            let protected = [
                "objective:",
                "constraint:",
                "decision:",
                "governance receipt:",
                "truncation receipt:",
            ]
            .iter()
            .any(|prefix| lower.starts_with(prefix));
            if protected || diagnostic {
                mandatory.insert(index);
            }
            if goal_score > 0 {
                ranked.push((goal_score * 10 + arg_score * 3, index));
            }
        }
        // A keyword match is not proof of relevance. With no usable matches,
        // retain the existing reducer behavior rather than guessing.
        if ranked.is_empty() || mandatory.len() > limit {
            return self.reduce(source, max_quote_lines).await;
        }
        ranked.sort_by_key(|&(score, index)| (std::cmp::Reverse(score), index));
        let mut selected = mandatory;
        // Retain anchors before surrounding context so one early match cannot
        // crowd out a second relevant location.
        for &(_, index) in &ranked {
            if selected.len() == limit {
                break;
            }
            selected.insert(index);
        }
        for &(_, index) in &ranked {
            for neighbor in [
                index.saturating_sub(1),
                index + 1,
                index.saturating_sub(2),
                index + 2,
            ] {
                if selected.len() == limit {
                    break;
                }
                if neighbor < lines.len() && !lines[neighbor].trim().is_empty() {
                    selected.insert(neighbor);
                }
            }
        }
        Ok(EvidenceReduction {
            reducer: "task_aware_exact_line_v1".into(),
            exact_quotes: selected
                .into_iter()
                .map(|index| lines[index].to_owned())
                .collect(),
        })
    }
}

fn terms(text: &str) -> BTreeSet<String> {
    let mut expanded = String::with_capacity(text.len());
    let mut previous_lower = false;
    for ch in text.chars() {
        if previous_lower && ch.is_uppercase() {
            expanded.push(' ');
        }
        expanded.push(ch);
        previous_lower = ch.is_lowercase();
    }
    expanded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| word.len() >= 3)
        .map(str::to_lowercase)
        .filter(|word| {
            !matches!(
                word.as_str(),
                "the"
                    | "and"
                    | "for"
                    | "with"
                    | "this"
                    | "that"
                    | "from"
                    | "into"
                    | "read"
                    | "file"
                    | "source"
                    | "find"
                    | "locate"
                    | "show"
                    | "code"
                    | "let"
                    | "function"
                    | "return"
                    | "const"
                    | "pub"
                    | "use"
                    | "run"
                    | "task"
            )
        })
        .collect()
}

//! Phase 2 — tiered context (L0 summary → L1 detail → L2 raw) with env-driven budgets.

use hsm_agent_context::TokenCounter;
use serde::{Deserialize, Serialize};

/// Which logical stream is being compressed (for budgets and future summarizers).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextStreamKind {
    Chat,
    CouncilTrace,
    MemoryInject,
    SkillIndex,
    TaskTrail,
}

/// Tier selector: what depth to inject into a prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextTier {
    /// Short summaries only (e.g. one line per turn).
    L0Summary,
    /// Normal detail (trimmed messages).
    #[default]
    L1Detail,
    /// Full raw (use sparingly).
    L2Raw,
}

/// Per-stream character budgets (approximate; UTF-8 safe truncation elsewhere).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TierBudget {
    pub max_chars_l0: usize,
    pub max_chars_l1: usize,
    pub max_chars_l2: usize,
}

impl Default for TierBudget {
    fn default() -> Self {
        Self {
            max_chars_l0: 4_000,
            max_chars_l1: 24_000,
            max_chars_l2: 120_000,
        }
    }
}

/// Policy table: one budget row per stream; max tier cap for injection sites.
#[derive(Clone, Debug, Default)]
pub struct TierPolicy {
    pub chat: TierBudget,
    pub max_inject_tier: ContextTier,
    /// Recent chat pairs kept at L1 before older pairs drop to L0.
    pub chat_l1_tail_pairs: usize,
    /// Max chars per older pair user/assistant line at L0.
    pub chat_l0_pair_line_cap: usize,
    /// Collapse middle turns into one placeholder pair (L1/L2 paths only).
    pub collapse_chat_middle: bool,
}

impl TierPolicy {
    pub fn from_env() -> Self {
        let chat = TierBudget {
            max_chars_l0: parse_usize_env("HSM_CTX_CHAT_L0_MAX", 4_000),
            max_chars_l1: parse_usize_env("HSM_CTX_CHAT_L1_MAX", 24_000),
            max_chars_l2: parse_usize_env("HSM_CTX_CHAT_L2_MAX", 120_000),
        };
        let max_inject_tier = match std::env::var("HSM_CTX_MAX_TIER")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default()
            .as_str()
        {
            "l2" | "raw" => ContextTier::L2Raw,
            "l0" | "summary" => ContextTier::L0Summary,
            _ => ContextTier::L1Detail,
        };
        let collapse_chat_middle = std::env::var("HSM_CTX_COLLAPSE_MIDDLE")
            .map(|v| {
                let s = v.trim();
                !(s == "0" || s.eq_ignore_ascii_case("false") || s.eq_ignore_ascii_case("no"))
            })
            .unwrap_or(false);
        Self {
            chat,
            max_inject_tier,
            chat_l1_tail_pairs: parse_usize_env("HSM_CTX_CHAT_L1_TAIL_PAIRS", 8),
            chat_l0_pair_line_cap: parse_usize_env("HSM_CTX_CHAT_L0_LINE_CAP", 240),
            collapse_chat_middle,
        }
    }

    /// Clip chat history for LLM injection according to tier and chat budget.
    pub fn clip_chat_pairs(&self, history: &[(String, String)]) -> Vec<(String, String)> {
        let mut v = match self.max_inject_tier {
            ContextTier::L2Raw => history.to_vec(),
            ContextTier::L1Detail => clip_pairs_char_budget(history, self.chat.max_chars_l1),
            ContextTier::L0Summary => return self.clip_chat_l0(history),
        };
        if self.collapse_chat_middle && v.len() > 5 {
            let tail_keep = self
                .chat_l1_tail_pairs
                .max(1)
                .min(v.len().saturating_sub(2));
            v = collapse_middle_pairs(v, 1, tail_keep);
        }
        v
    }

    /// Apply a sealed token budget after the deployment tier projection. The
    /// contract only narrows this path; it cannot make an env tier expose more
    /// history. When the recent-turn floor itself exceeds the budget, messages
    /// are visibly truncated instead of silently dropping that floor.
    /// `counter` is the token counter for the model the history is sent to.
    pub fn clip_chat_pairs_to_token_budget(
        &self,
        history: &[(String, String)],
        max_tokens: usize,
        min_recent_pairs: usize,
        counter: &dyn TokenCounter,
    ) -> Vec<(String, String)> {
        if history.is_empty() || max_tokens == 0 {
            return Vec::new();
        }
        let projected = self.clip_chat_pairs(history);
        let clipped = clip_pairs_token_budget(&projected, max_tokens, counter);
        let floor = min_recent_pairs.min(projected.len());
        if clipped.len() >= floor {
            return clipped;
        }

        let per_message = max_tokens.checked_div(floor.saturating_mul(2)).unwrap_or(0);
        projected[projected.len() - floor..]
            .iter()
            .map(|(user, assistant)| {
                (
                    truncate_to_tokens(user, per_message, counter),
                    truncate_to_tokens(assistant, per_message, counter),
                )
            })
            .collect()
    }

    fn clip_chat_l0(&self, history: &[(String, String)]) -> Vec<(String, String)> {
        if history.is_empty() {
            return Vec::new();
        }
        let tail = self.chat_l1_tail_pairs.min(history.len());
        let start = history.len() - tail;
        let mut out: Vec<(String, String)> = Vec::new();
        let cap = self.chat_l0_pair_line_cap;
        for (i, (u, a)) in history.iter().enumerate() {
            if i >= start {
                out.push((u.clone(), a.clone()));
            } else {
                out.push((truncate_chars(u, cap), truncate_chars(a, cap)));
            }
        }
        clip_pairs_char_budget(&out, self.chat.max_chars_l0)
    }
}

fn parse_usize_env(key: &str, default: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(default)
}

/// Longest char prefix of `s` that, with a trailing `…`, fits `max_tokens`.
fn truncate_to_tokens(s: &str, max_tokens: usize, counter: &dyn TokenCounter) -> String {
    if counter.count_text(s) <= max_tokens {
        return s.to_string();
    }
    let ends: Vec<usize> = s
        .char_indices()
        .map(|(start, c)| start + c.len_utf8())
        .collect();
    let with_ellipsis = |kept: usize| {
        let end = kept.checked_sub(1).map_or(0, |index| ends[index]);
        format!("{}…", &s[..end])
    };
    // Binary search on the number of chars kept; counts grow with the prefix.
    let (mut low, mut high) = (0usize, ends.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        if counter.count_text(&with_ellipsis(mid)) <= max_tokens {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    with_ellipsis(low)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{t}…")
}

fn collapse_middle_pairs(
    pairs: Vec<(String, String)>,
    head_keep: usize,
    tail_keep: usize,
) -> Vec<(String, String)> {
    if pairs.len() <= head_keep + tail_keep + 1 {
        return pairs;
    }
    let n = pairs.len() - head_keep - tail_keep;
    let mut out: Vec<(String, String)> = pairs.iter().take(head_keep).cloned().collect();
    out.push((format!("… [collapsed {n} chat turn(s)] …"), String::new()));
    out.extend(pairs[pairs.len() - tail_keep..].iter().cloned());
    out
}

fn clip_pairs_char_budget(pairs: &[(String, String)], max_chars: usize) -> Vec<(String, String)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut used = 0usize;
    for (u, a) in pairs.iter().rev() {
        let pair_cost = u.chars().count() + a.chars().count() + 4;
        if used + pair_cost > max_chars && !out.is_empty() {
            break;
        }
        out.push((u.clone(), a.clone()));
        used += pair_cost;
    }
    out.reverse();
    out
}

/// Tokens charged per message pair for role markers.
const PAIR_OVERHEAD_TOKENS: usize = 1;

fn clip_pairs_token_budget(
    pairs: &[(String, String)],
    max_tokens: usize,
    counter: &dyn TokenCounter,
) -> Vec<(String, String)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut used = 0usize;
    for (u, a) in pairs.iter().rev() {
        let pair_cost = counter.count_text(u) + counter.count_text(a) + PAIR_OVERHEAD_TOKENS;
        if used + pair_cost > max_tokens && !out.is_empty() {
            break;
        }
        out.push((u.clone(), a.clone()));
        used += pair_cost;
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l0_truncates_old_pairs() {
        let mut p = TierPolicy::from_env();
        p.chat_l1_tail_pairs = 1;
        p.chat_l0_pair_line_cap = 10;
        p.max_inject_tier = ContextTier::L0Summary;
        let h: Vec<_> = (0..3)
            .map(|i| {
                (
                    format!("user long message {i} xxxxxxxxx"),
                    format!("assistant long reply {i} yyyyyyyyy"),
                )
            })
            .collect();
        let c = p.clip_chat_pairs(&h);
        assert_eq!(c.len(), 3);
        assert!(c[2].0.contains("user long"));
    }

    #[test]
    fn sealed_token_budget_narrows_history_and_preserves_recent_floor() {
        let mut policy = TierPolicy::default();
        policy.max_inject_tier = ContextTier::L2Raw;
        let history: Vec<_> = (0..5)
            .map(|index| {
                (
                    format!("user-{index}-{}", "x".repeat(80)),
                    format!("assistant-{index}-{}", "y".repeat(80)),
                )
            })
            .collect();

        let clipped = policy.clip_chat_pairs_to_token_budget(
            &history,
            20,
            2,
            &hsm_agent_context::ApproxTokenCounter,
        );

        assert_eq!(clipped.len(), 2);
        assert!(clipped[0].0.contains("user-3"));
        assert!(clipped[1].0.contains("user-4"));
        assert!(clipped
            .iter()
            .all(|(user, assistant)| user.ends_with('…') || assistant.ends_with('…')));
    }

    /// One token per whitespace-separated word, like a word-level tokenizer.
    #[derive(Debug)]
    struct WordCounter;

    impl TokenCounter for WordCounter {
        fn count_text(&self, text: &str) -> usize {
            text.split_whitespace().count()
        }
        fn source(&self) -> hsm_agent_context::TokenCountSource {
            hsm_agent_context::TokenCountSource::Tokenizer {
                name: "words".into(),
            }
        }
    }

    #[test]
    fn token_budget_clip_counts_with_the_route_counter() {
        let mut policy = TierPolicy::from_env();
        policy.max_inject_tier = ContextTier::L2Raw;
        policy.collapse_chat_middle = false;
        // Each message is one long word: 21 approximate tokens, 1 word token.
        let history: Vec<_> = (0..5)
            .map(|index| (format!("user{index}{}", "x".repeat(80)), "y".repeat(85)))
            .collect();

        let approx = policy.clip_chat_pairs_to_token_budget(
            &history,
            50,
            1,
            &hsm_agent_context::ApproxTokenCounter,
        );
        let words = policy.clip_chat_pairs_to_token_budget(&history, 50, 1, &WordCounter);

        assert_eq!(
            approx.len(),
            1,
            "43 approximate tokens per pair: one fits in 50"
        );
        assert_eq!(words, history, "3 word tokens per pair: all five fit in 50");
    }

    #[test]
    fn token_truncation_keeps_the_longest_prefix_that_fits() {
        let text = "one two three four five six";
        assert_eq!(truncate_to_tokens(text, 3, &WordCounter), "one two three…");
        assert_eq!(truncate_to_tokens(text, 6, &WordCounter), text);
        // Cuts on char boundaries and counts the ellipsis inside the budget.
        let cjk = "家家家家";
        let out = truncate_to_tokens(cjk, 2, &hsm_agent_context::ApproxTokenCounter);
        assert!(out.ends_with('…'));
        assert!(hsm_agent_context::approx_text_tokens(&out) <= 2, "{out}");
    }
}

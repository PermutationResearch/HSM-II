//! Local heuristic accuracy for LongMemEval (`quick_accuracy` in `hsm-longmemeval`).
//! Looser than substring-only matching so short correct paraphrases (e.g. "GPS issue") score like paper LLM judges.

use regex::Regex;

fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars().flat_map(|c| c.to_lowercase()) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn abstention_match(hypothesis: &str) -> bool {
    let hyp = normalize(hypothesis);
    [
        "do not know",
        "dont know",
        "cannot determine",
        "cant determine",
        "not enough information",
        "insufficient information",
        "not mentioned",
        "unanswerable",
        "unknown",
    ]
    .iter()
    .any(|needle| hyp.contains(needle))
}

/// Extract the concise answer from responses that end with "ANSWER: <text>".
fn extract_answer_line(hypothesis: &str) -> &str {
    for line in hypothesis.lines().rev() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("ANSWER:") {
            let a = rest.trim();
            if !a.is_empty() {
                return a;
            }
        }
    }
    hypothesis
}

/// Split a gold answer that contains multiple acceptable forms.
fn gold_alternatives(answer: &str) -> Vec<String> {
    let mut alts: Vec<String> = answer
        .split('.')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(idx) = s.find('(') {
                s[..idx].trim().to_string()
            } else {
                s.to_string()
            }
        })
        .filter(|s| !s.is_empty())
        .collect();
    alts.push(answer.to_string());
    alts
}

fn significant_token_strings(s: &str) -> Vec<String> {
    normalize(s)
        .split_whitespace()
        .filter(|w| w.len() >= 3 || (!w.is_empty() && w.chars().all(|c| c.is_ascii_digit())))
        .map(std::string::ToString::to_string)
        .collect()
}

fn token_jaccard_hyp_ans(hyp_n: &str, ans_n: &str) -> f64 {
    use std::collections::HashSet;
    let h: HashSet<String> = significant_token_strings(hyp_n).into_iter().collect();
    let a: HashSet<String> = significant_token_strings(ans_n).into_iter().collect();
    if h.is_empty() || a.is_empty() {
        return 0.0;
    }
    let inter = h.intersection(&a).count();
    let uni = h.union(&a).count();
    inter as f64 / uni as f64
}

/// Short correct paraphrases often omit words from the gold span (e.g. "GPS issue" vs "GPS system not functioning correctly").
fn hypothesis_tokens_good_enough(hyp_n: &str, ans_n: &str) -> bool {
    let tokens = significant_token_strings(hyp_n);
    if tokens.is_empty() || tokens.len() > 8 || hyp_n.len() > 56 {
        return false;
    }
    if tokens.iter().all(|t| ans_n.contains(t.as_str())) {
        return true;
    }
    let hits = tokens.iter().filter(|t| ans_n.contains(t.as_str())).count();
    let recall = hits as f64 / tokens.len() as f64;
    if tokens.len() <= 2 {
        return recall >= 0.5;
    }
    recall >= 0.66
}

fn parse_first_integer(text: &str) -> Option<i64> {
    let re = Regex::new(r"-?\d+").ok()?;
    re.find(text).and_then(|m| m.as_str().parse().ok())
}

fn parse_first_time_mm_ss(text: &str) -> Option<(u32, u32)> {
    let re = Regex::new(r"(?i)(\d{1,2})\s*:\s*(\d{2})").ok()?;
    re.captures(text).and_then(|c| {
        let mm: u32 = c.get(1)?.as_str().parse().ok()?;
        let ss: u32 = c.get(2)?.as_str().parse().ok()?;
        Some((mm, ss))
    })
}

/// Relaxed local scoring — closer to LongMemEval LLM-as-judge than raw substring match.
pub fn quick_match(answer: &str, hypothesis: &str, abstention: bool, question_type: &str) -> bool {
    if abstention {
        return abstention_match(hypothesis);
    }
    let hyp_raw = extract_answer_line(hypothesis);
    let hyp = normalize(hyp_raw);
    if hyp.is_empty() {
        return false;
    }

    for alt in gold_alternatives(answer) {
        let ans = normalize(&alt);
        if ans.is_empty() {
            continue;
        }
        if hyp.contains(&ans) || ans.contains(&hyp) {
            return true;
        }

        if ans.chars().all(|c| c.is_ascii_digit()) && !ans.is_empty() && ans.len() <= 8 {
            if let Some(p) = parse_first_integer(&hyp) {
                if let Ok(g) = ans.parse::<i64>() {
                    if g == p {
                        return true;
                    }
                }
            }
        }

        if hypothesis_tokens_good_enough(&hyp, &ans) {
            return true;
        }

        let j_th = if question_type == "single-session-preference" {
            0.18_f64
        } else {
            0.32_f64
        };
        if hyp.len() >= 6 && token_jaccard_hyp_ans(&hyp, &ans) >= j_th {
            return true;
        }

        if question_type == "temporal-reasoning" || question_type == "single-session-user" {
            if let (Some((gm, gs)), Some((pm, ps))) =
                (parse_first_time_mm_ss(&alt), parse_first_time_mm_ss(&hyp))
            {
                let g_sec = gm * 60 + gs;
                let p_sec = pm * 60 + ps;
                if g_sec.abs_diff(p_sec) <= 90 {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::quick_match;

    #[test]
    fn gps_paraphrase_matches_long_gold() {
        let gold = "GPS system not functioning correctly";
        let hyp = "Worked through diagnostics.\n\nANSWER: GPS issue";
        assert!(quick_match(gold, hyp, false, "temporal-reasoning"));
    }

    #[test]
    fn bare_integer_count() {
        assert!(quick_match("3", "ANSWER: 3", false, "knowledge-update"));
        assert!(!quick_match("3", "ANSWER: 2", false, "knowledge-update"));
    }
}

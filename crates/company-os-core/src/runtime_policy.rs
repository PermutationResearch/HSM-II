pub fn operator_worker_timeout_secs() -> u64 {
    std::env::var("HSM_OPERATOR_WORKER_TIMEOUT_SEC")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|&n| (60..=3600).contains(&n))
        .unwrap_or(300)
}

fn verdict_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub fn shipping_verdict_present(text: &str) -> bool {
    for word in ["PASS", "FAIL", "BLOCKED"] {
        let upper = text.to_ascii_uppercase();
        let mut search_from = 0usize;
        while let Some(rel) = upper[search_from..].find(word) {
            let abs = search_from + rel;
            let before_ok = abs == 0
                || upper
                    .get(..abs)
                    .and_then(|s| s.chars().last())
                    .map(|c| !verdict_word_char(c))
                    .unwrap_or(true);
            let after_idx = abs + word.len();
            let after_ok = after_idx >= upper.len()
                || upper
                    .get(after_idx..)
                    .and_then(|s| s.chars().next())
                    .map(|c| !verdict_word_char(c))
                    .unwrap_or(true);
            if before_ok && after_ok {
                return true;
            }
            search_from = abs + 1;
        }
    }
    false
}

pub fn is_production_app_env() -> bool {
    ["production", "prod"].into_iter().any(|v| {
        std::env::var("APP_ENV")
            .ok()
            .map(|s| s.trim().eq_ignore_ascii_case(v))
            .unwrap_or(false)
            || std::env::var("RUST_ENV")
                .ok()
                .map(|s| s.trim().eq_ignore_ascii_case(v))
                .unwrap_or(false)
            || std::env::var("HSM_ENV")
                .ok()
                .map(|s| s.trim().eq_ignore_ascii_case(v))
                .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipping_verdict_requires_a_word_boundary() {
        assert!(shipping_verdict_present("review: pass"));
        assert!(shipping_verdict_present("BLOCKED — missing evidence"));
        assert!(!shipping_verdict_present("compassion is useful"));
        assert!(!shipping_verdict_present("unblocked"));
    }
}

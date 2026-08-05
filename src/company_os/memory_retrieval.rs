//! Retrieval policy: L0/L1 vs full-body surface, fast vs deep paths, context + artifact filters.

use serde::{Deserialize, Serialize};

/// Pre-built artifact taxonomy (Nexus-style), distinct from `kind` (general/broadcast).
pub const ARTIFACT_TYPES: &[&str] = &[
    "general",
    "playbook",
    "kpi",
    "policy_snippet",
    "briefing",
    "runbook",
    "context_map",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalSurface {
    /// Index and rank on `summary_l0` + `summary_l1` (+ title at entry level). Default.
    L0L1,
    /// Include full chunk `text` and entry `body` in FTS / embed source.
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetrievalPath {
    Auto,
    Fast,
    Deep,
}

impl RetrievalSurface {
    pub fn from_param_and_env(param: Option<&str>) -> Self {
        if let Some(p) = param.map(str::trim).filter(|s| !s.is_empty()) {
            return match p.to_ascii_lowercase().as_str() {
                "full" | "body" | "chunk" => Self::Full,
                _ => Self::L0L1,
            };
        }
        if let Ok(s) = std::env::var("HSM_MEMORY_RETRIEVAL_SURFACE") {
            let t = s.trim().to_ascii_lowercase();
            if matches!(t.as_str(), "full" | "body" | "chunk") {
                return Self::Full;
            }
        }
        Self::L0L1
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::L0L1 => "l0_l1",
            Self::Full => "full",
        }
    }
}

impl RetrievalPath {
    pub fn from_param_and_env(param: Option<&str>) -> Self {
        if let Some(p) = param.map(str::trim).filter(|s| !s.is_empty()) {
            return match p.to_ascii_lowercase().as_str() {
                "fast" | "shallow" => Self::Fast,
                "deep" | "hybrid" => Self::Deep,
                _ => Self::Auto,
            };
        }
        if let Ok(s) = std::env::var("HSM_MEMORY_RETRIEVAL_PATH") {
            let t = s.trim().to_ascii_lowercase();
            return match t.as_str() {
                "fast" | "shallow" => Self::Fast,
                "deep" | "hybrid" => Self::Deep,
                _ => Self::Auto,
            };
        }
        Self::Auto
    }

    #[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
    pub fn resolve(self, query: &str) -> ResolvedRetrievalPath {
        match self {
            Self::Fast => ResolvedRetrievalPath::Fast,
            Self::Deep => ResolvedRetrievalPath::Deep,
            Self::Auto => classify_query_depth(query),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
pub enum ResolvedRetrievalPath {
    Fast,
    Deep,
}

/// Heuristic: short, unquoted queries → single-channel fast path.
#[allow(dead_code)] // staged surface: consumed by the in-flight hybrid/adaptive retrieval lane (hsm-adaptive-retrieval-49z2); drop this allow when wired
pub fn classify_query_depth(query: &str) -> ResolvedRetrievalPath {
    let q = query.trim();
    if q.is_empty() {
        return ResolvedRetrievalPath::Fast;
    }
    let word_count = q.split_whitespace().count();
    let has_quotes = q.contains('"') || q.contains('\'');
    let has_operators = q.contains(" AND ")
        || q.contains(" OR ")
        || q.contains(" NOT ")
        || q.contains("&&")
        || q.contains("||");
    let has_question_complexity =
        (q.matches('?').count() > 1) || (q.len() > 120 && word_count > 12);
    if word_count <= 5 && !has_quotes && !has_operators && !has_question_complexity {
        ResolvedRetrievalPath::Fast
    } else {
        ResolvedRetrievalPath::Deep
    }
}

pub fn normalize_artifact_type(raw: Option<&str>) -> Result<String, &'static str> {
    let t = raw.unwrap_or("general").trim().to_ascii_lowercase();
    if ARTIFACT_TYPES.contains(&t.as_str()) {
        Ok(t)
    } else {
        Err(
            "artifact_type must be one of: general, playbook, kpi, policy_snippet, briefing, runbook, context_map",
        )
    }
}

/// Tag convention: `ctx:sales` → context partition `sales`.
pub fn context_key_from_tags(tags: &[String]) -> Option<String> {
    for t in tags {
        let s = t.trim();
        if let Some(rest) = s.strip_prefix("ctx:") {
            let key = rest.trim().to_ascii_lowercase();
            if !key.is_empty()
                && key.len() <= 64
                && key
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Some(key);
            }
        }
    }
    None
}

/// Tag convention: `artifact:playbook` → artifact_type.
pub fn artifact_type_from_tags(tags: &[String]) -> Option<String> {
    for t in tags {
        let s = t.trim();
        if let Some(rest) = s.strip_prefix("artifact:") {
            if let Ok(n) = normalize_artifact_type(Some(rest)) {
                return Some(n);
            }
        }
    }
    None
}

/// Text embedded / indexed for L0/L1 surface (no full body).
pub fn text_for_embedding_l0_l1(
    title: &str,
    summary_l0: Option<&str>,
    summary_l1: Option<&str>,
) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let t = title.trim();
    if !t.is_empty() {
        parts.push(t);
    }
    if let Some(s) = summary_l1
        .as_ref()
        .map(|x| x.trim())
        .filter(|s| !s.is_empty())
    {
        parts.push(s);
    }
    if let Some(s) = summary_l0
        .as_ref()
        .map(|x| x.trim())
        .filter(|s| !s.is_empty())
    {
        parts.push(s);
    }
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_short_query_fast() {
        assert_eq!(
            classify_query_depth("refund policy"),
            ResolvedRetrievalPath::Fast
        );
    }

    #[test]
    fn classify_long_query_deep() {
        assert_eq!(
            classify_query_depth(
                "What is our end-to-end deployment rollback procedure when multiple regions fail during a coordinated release AND customers are affected?"
            ),
            ResolvedRetrievalPath::Deep
        );
    }

    #[test]
    fn context_and_artifact_from_tags() {
        let tags = vec!["ctx:finance".to_string(), "artifact:playbook".to_string()];
        assert_eq!(context_key_from_tags(&tags).as_deref(), Some("finance"));
        assert_eq!(artifact_type_from_tags(&tags).as_deref(), Some("playbook"));
    }

    #[test]
    fn surface_defaults_l0_l1() {
        assert_eq!(
            RetrievalSurface::from_param_and_env(None),
            RetrievalSurface::L0L1
        );
        assert_eq!(
            RetrievalSurface::from_param_and_env(Some("full")),
            RetrievalSurface::Full
        );
    }
}

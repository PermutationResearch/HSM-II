//! Shared environment flag parsing for Company OS feature gates.

pub fn env_truthy(name: &str, default_when_unset: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let t = v.trim().to_ascii_lowercase();
            t == "1" || t == "true" || t == "yes" || t == "on"
        }
        Err(_) => default_when_unset,
    }
}

pub fn env_falsy(name: &str, default_when_unset: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let t = v.trim().to_ascii_lowercase();
            t == "0" || t == "false" || t == "no" || t == "off"
        }
        Err(_) => !default_when_unset,
    }
}

pub fn trace2skill_auto_propose_enabled() -> bool {
    env_truthy("HSM_TRACE2SKILL_AUTO_PROPOSE", false)
}

/// Success-path auto-propose (legacy flag).
pub fn trace2skill_auto_propose_success_enabled() -> bool {
    trace2skill_auto_propose_enabled()
}

/// Failure-path Reflex auto-propose (default on; set `HSM_TRACE2SKILL_REFLEX=0` to disable).
pub fn trace2skill_reflex_failure_enabled() -> bool {
    !env_falsy("HSM_TRACE2SKILL_REFLEX", true)
}

pub fn task_memory_auto_promote_enabled() -> bool {
    !env_falsy("HSM_TASK_MEMORY_AUTO_PROMOTE", true)
}

pub fn runtime_policy_skip_verify() -> bool {
    env_truthy("HSM_RUNTIME_POLICY_SKIP_VERIFY", false)
}

pub fn trace_router_enabled() -> bool {
    env_truthy("HSM_TRACE_ROUTER", false)
}

pub fn trace_router_skip_verify() -> bool {
    env_truthy("HSM_TRACE_ROUTER_SKIP_VERIFY", false)
}

/// Distill PEEK-style context map proposals from successful agent traces (default on).
pub fn peek_context_map_from_trace_enabled() -> bool {
    !env_falsy("HSM_PEEK_CONTEXT_MAP_FROM_TRACE", true)
}

// NOTE: ColGREP / OfficeMD / LiteParse feature gates live next to their
// implementations: `colgrep_bridge::colgrep_enabled()` and
// `document_parse::{officemd_enabled, liteparse_enabled}`. Earlier duplicates
// here were never wired and were removed to avoid two sources of truth.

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

/// Governed code mode is approved as an **embedder/library capability plus a
/// measurement pilot**, not a general worker backend
/// (bead `hsm-nanocodex-mcp-tool-search-ls8`, decision 2026-07-25).
///
/// Three properties encode that decision, and each is enforced here rather
/// than left to a caller's discretion:
///
/// 1. **Opt-in per company.** `HSM_CODE_MODE_COMPANIES` is an explicit
///    allowlist of company ids. There is no "enable everywhere" value, so the
///    pilot cannot widen by flipping one boolean.
/// 2. **macOS only.** `resolveKernelSandbox` fail-closes on non-darwin until
///    the Landlock/seccomp launcher lands (`hsm-executor-kernel-sandbox-http-linux-nk0`).
///    Refusing here as well keeps the platform split out of production
///    behaviour instead of surfacing as a runtime failure on Linux.
/// 3. **Never a default.** Unset means disabled for every company.
///
/// Revisit whether code mode becomes a general worker backend only with
/// measured prompt-size data and Linux coverage.
pub fn code_mode_pilot_companies() -> Vec<String> {
    std::env::var("HSM_CODE_MODE_COMPANIES")
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .unwrap_or_default()
}

/// True only for an explicitly listed company on a platform whose sandbox is
/// enforced. Everything else — unset flag, unlisted company, non-macOS host —
/// is disabled.
pub fn code_mode_pilot_enabled_for(company_id: &str) -> bool {
    code_mode_pilot_decision(
        company_id,
        &code_mode_pilot_companies(),
        cfg!(target_os = "macos"),
    )
}

/// The decision itself, free of process state so it is testable without
/// mutating the environment (a `setenv` race here aborts parallel tests).
fn code_mode_pilot_decision(
    company_id: &str,
    allowlist: &[String],
    sandbox_enforced: bool,
) -> bool {
    if !sandbox_enforced {
        return false;
    }
    let wanted = company_id.trim().to_ascii_lowercase();
    if wanted.is_empty() {
        return false;
    }
    allowlist.iter().any(|id| *id == wanted)
}

#[cfg(test)]
mod code_mode_pilot_tests {
    use super::*;

    fn allowlist(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|e| (*e).to_string()).collect()
    }

    #[test]
    fn the_pilot_is_off_unless_a_company_is_named() {
        // Approved as a measurement pilot, so "no configuration" must mean
        // "nobody", never "everybody".
        assert!(!code_mode_pilot_decision("acme", &[], true));
        assert!(!code_mode_pilot_decision("", &allowlist(&["acme"]), true));
        assert!(!code_mode_pilot_decision(
            "other",
            &allowlist(&["acme"]),
            true
        ));
        assert!(code_mode_pilot_decision(
            "acme",
            &allowlist(&["acme"]),
            true
        ));
        // Company ids compare case- and whitespace-insensitively.
        assert!(code_mode_pilot_decision(
            "  ACME ",
            &allowlist(&["acme"]),
            true
        ));
    }

    #[test]
    fn an_unenforced_sandbox_refuses_even_a_listed_company() {
        // Linux fail-closes until the Landlock/seccomp launcher lands (nk0);
        // the listing must not be able to override that.
        assert!(!code_mode_pilot_decision(
            "acme",
            &allowlist(&["acme"]),
            false
        ));
    }

    #[test]
    fn there_is_no_enable_everywhere_value() {
        // A wildcard would quietly turn the pilot into a general backend,
        // which is exactly what the decision withheld.
        for wildcard in ["*", "all", "true", "1"] {
            assert!(
                !code_mode_pilot_decision("acme", &allowlist(&[wildcard]), true),
                "{wildcard} must not enable an unlisted company"
            );
        }
    }
}

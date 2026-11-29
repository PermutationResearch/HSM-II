//! Central registry of self-declared event payload schema strings.
//!
//! The event-sourcing tables carry real `schema_version` columns, but
//! `run_execution_events`, `task_events`, and the governance receipts are
//! `event_type TEXT + payload JSONB` where each producer embeds its own
//! `"schema": "…"` string — and until this module, nothing registered or
//! validated those strings. That is "omit lines" drifting toward "delete
//! lines from the contract": a producer could rename or retire a schema and
//! no test would notice.
//!
//! The registry is deliberately one-directional. Every string a producer
//! emits must be registered (the scan test below enforces it), but the
//! registry may know strings nothing emits any more — a retired schema stays
//! registered so old ledger rows keep a named contract. Registration is
//! omit-but-don't-delete for the event vocabulary.
//!
//! Enforcement is a warning at the run-event choke point rather than a
//! refusal: these payloads are already committed facts by the time they are
//! appended, and refusing to record a fact because its label is unregistered
//! would trade one contract violation for a worse one (a silent gap in the
//! ledger). The scan test is the fail-closed layer; the runtime warning
//! catches producers the scan does not cover.

use serde_json::Value;

/// Every payload-embedded schema string a Company OS event producer may
/// emit. Sorted; `is_registered` binary-searches it, and the tests refuse an
/// unsorted or duplicated table.
pub const REGISTERED_EVENT_SCHEMAS: &[&str] = &[
    "company_os.agent_run_created.v1",
    "company_os.agent_run_resume.v1",
    "company_os.agent_run_updated.v1",
    "company_os.auto_dispatch_spill_governance.v1",
    "company_os.canonical_skill_context_exposed.v1",
    "company_os.governed_parent_task_created.v1",
    "company_os.grounded_answer_refusal.v1",
    "company_os.native_finalization_refusal.v1",
    "company_os.native_worker_execution_envelope.v1",
    "company_os.native_worker_spill_governance.v1",
    "company_os.recovery_proposal_event.v1",
    "company_os.run_feedback_recorded.v1",
    "company_os.run_fork_branch_dispatch.v1",
    "company_os.run_fork_branch_dispatch_failure.v1",
    "company_os.run_fork_branch_execution.v1",
    "company_os.run_fork_branch_execution_bound.v1",
    "company_os.run_fork_branch_execution_terminal.v1",
    "company_os.subagent_run_bound.v1",
    "company_os.subagent_settlement_refused.v1",
    "company_os.subagent_spawn.v1",
    "company_os.subagent_spawn_dispatch.v1",
    "company_os.subagent_spawn_failed.v1",
    "company_os.subagent_spawn_terminal.v1",
    "hsm.company_os.action_event.v1",
    "hsm.company_os.agent_hook.admission.v1",
    "hsm.company_os.agent_hook.receipt.v1",
    "hsm.company_os.ccir_trip.v1",
    "hsm.company_os.context_accounting.v1",
    "hsm.company_os.escalation.v1",
    "hsm.company_os.evidence_refusal.v1",
    "hsm.company_os.execution_envelope.v1",
    "hsm.company_os.external_adapter.run.v1",
    "hsm.company_os.external_adapter.v1",
    "hsm.company_os.external_adapter.wake.v1",
    "hsm.company_os.handoff_brief.v1",
    "hsm.company_os.host_model_binding.v1",
    "hsm.company_os.human_decision_envelope.v1",
    "hsm.company_os.macos_runtime_integration_selftest.v1",
    "hsm.company_os.outcome_quality_verdict.v1",
    "hsm.company_os.run_capability_grant_issued.v1",
    "hsm.company_os.run_fork_gate_selection.v1",
    "hsm.company_os.run_story.decision_card.v1",
    "hsm.company_os.run_story.runtime_diagnostics.v1",
    "hsm.company_os.run_story.v1",
    "hsm.company_os.run_verification.v1",
    "hsm.company_os.subagent_approval.v1",
    "hsm.company_os.subagent_close.v1",
    "hsm.company_os.task_progress.v1",
    "hsm.company_os.thin_status.v1",
    "hsm.company_os.turn_receipt.v1",
    "hsm.company_os.work_package_api.context_branch.v1",
    "hsm.company_os.work_package_api.daemon_install.v1",
    "hsm.company_os.work_package_api.daemon_wake.v1",
    "hsm.company_os.work_package_api.delegation.v1",
    "hsm.company_os.work_package_api.delegation_expiry_alert_list.v1",
    "hsm.company_os.work_package_api.delegation_expiry_warning_window.v1",
    "hsm.company_os.work_package_api.delegation_expiry_warning_window_list.v1",
    "hsm.company_os.work_package_api.delegation_list.v1",
    "hsm.company_os.work_package_api.halo_promotion.v1",
    "hsm.company_os.work_package_api.halo_report.v1",
    "hsm.company_os.work_package_api.principal_token.v1",
    "hsm.company_os.work_package_api.principal_token_list.v1",
    "hsm.company_os.work_package_api.workflow_trigger.v1",
    "hsm.company_os.worker_usage.v1",
    "hsm.company_os.workflow_approval_governance_receipt.v1",
    "hsm.company_os.workflow_approvals.v1",
    "hsm.company_os.workflow_decision_receipt.v1",
    "hsm.company_os.workflow_definition.v2",
    "hsm.company_os.workflow_frame_admit_next.v1",
    "hsm.company_os.workflow_frame_successor_preparation.v1",
    "hsm.company_os.workflow_frames.v1",
    "hsm.company_os.workspace_baseline_selftest.v1",
    "hsm.executor_execution_evidence.v1",
    "hsm.executor_execution_evidence.v2",
];

/// Whether a schema string is part of the registered vocabulary.
pub fn is_registered(schema: &str) -> bool {
    REGISTERED_EVENT_SCHEMAS.binary_search(&schema).is_ok()
}

/// The payload's top-level embedded schema string, if it declares one that
/// is not registered. `None` means either no self-declared schema (many
/// payloads legitimately have none) or a registered one.
pub fn unregistered_embedded_schema(payload: &Value) -> Option<&str> {
    payload
        .get("schema")
        .and_then(Value::as_str)
        .filter(|schema| !is_registered(schema))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_unique() {
        for window in REGISTERED_EVENT_SCHEMAS.windows(2) {
            assert!(
                window[0] < window[1],
                "registry must stay sorted and duplicate-free: `{}` >= `{}`",
                window[0],
                window[1]
            );
        }
    }

    #[test]
    fn every_entry_is_versioned() {
        for schema in REGISTERED_EVENT_SCHEMAS {
            let (_, version) = schema
                .rsplit_once(".v")
                .unwrap_or_else(|| panic!("`{schema}` has no `.vN` suffix"));
            assert!(
                !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()),
                "`{schema}` has no numeric version suffix"
            );
        }
    }

    #[test]
    fn lookup_and_payload_check_agree() {
        assert!(is_registered("hsm.company_os.action_event.v1"));
        assert!(!is_registered("hsm.company_os.invented.v1"));
        let ok = serde_json::json!({"schema": "company_os.subagent_spawn.v1"});
        assert_eq!(unregistered_embedded_schema(&ok), None);
        let unregistered = serde_json::json!({"schema": "company_os.invented.v9"});
        assert_eq!(
            unregistered_embedded_schema(&unregistered),
            Some("company_os.invented.v9")
        );
        let schemaless = serde_json::json!({"outcome": "success"});
        assert_eq!(unregistered_embedded_schema(&schemaless), None);
    }

    /// The producer files below embed schema strings in event payloads. Every
    /// string they emit must be registered above. The registry may contain
    /// more (retired schemas stay registered; some schemas are defined as
    /// constants in `company-os-core`), but never less.
    #[test]
    fn every_emitted_schema_string_is_registered() {
        const PRODUCER_FILES: &[&str] = &[
            "src/company_os/agent_hooks.rs",
            "src/company_os/agent_runs.rs",
            "src/company_os/execution_log.rs",
            "src/company_os/external_adapter.rs",
            "src/company_os/http_ops.rs",
            "src/company_os/http_worker.rs",
            "src/company_os/macos_runtime/mod.rs",
            "src/company_os/replanner.rs",
            "src/company_os/rlm_repl.rs",
            "src/company_os/run_execution_events.rs",
            "src/company_os/run_fork_execution.rs",
            "src/company_os/run_story.rs",
            "src/company_os/runtime_control_http.rs",
            "src/company_os/subagent_delegation.rs",
            "src/company_os/work_package_api.rs",
            "src/company_os/workflow_frames.rs",
            "src/company_os/workflow_frames/composition.rs",
            "src/company_os/workspace_baseline/mod.rs",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut missing = Vec::new();
        for file in PRODUCER_FILES {
            let source = std::fs::read_to_string(root.join(file))
                .unwrap_or_else(|error| panic!("read {file}: {error}"));
            for schema in extract_schema_strings(&source) {
                if !is_registered(&schema) && !missing.contains(&(file, schema.clone())) {
                    missing.push((file, schema));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "unregistered event schema strings (add them to REGISTERED_EVENT_SCHEMAS): {missing:?}"
        );
    }

    /// Pulls candidate schema strings out of Rust source: `"schema": "…"`
    /// payload literals and `…SCHEMA…: &str = "…"` constants. Only strings
    /// with a numeric `.vN` suffix count — that rule is what keeps test
    /// fixtures like `"schema": "wrong"` out of the contract.
    fn extract_schema_strings(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut push_versioned = |candidate: &str| {
            let versioned = candidate.rsplit_once(".v").is_some_and(|(_, version)| {
                !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit())
            });
            if versioned {
                found.push(candidate.to_string());
            }
        };
        for line in source.lines() {
            if let Some(idx) = line.find("\"schema\"") {
                let rest = &line[idx + "\"schema\"".len()..];
                if let Some(rest) = rest.trim_start().strip_prefix(':') {
                    if let Some(rest) = rest.trim_start().strip_prefix('"') {
                        if let Some(end) = rest.find('"') {
                            push_versioned(&rest[..end]);
                        }
                    }
                }
            }
            if line.contains("SCHEMA") {
                if let Some(idx) = line.find(": &str = \"") {
                    let rest = &line[idx + ": &str = \"".len()..];
                    if let Some(end) = rest.find('"') {
                        push_versioned(&rest[..end]);
                    }
                }
            }
        }
        found
    }
}

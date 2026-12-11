//! Native-worker prompt construction and RuntimePolicy application.
//!
//! Initial execution and Ralph iterations must compile the same protected
//! Constitution against the admission-frozen policy snapshot.

use serde_json::Value;

pub(super) fn protected_worker_prompt(
    context_prefix: &str,
    lane_policy: &str,
    skill_instruction_block: &str,
    exec_identity: &str,
    task: &str,
) -> String {
    let prompt = format!(
        "/agent {context_prefix}{lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{task}"
    );
    super::apply_typed_combinator_controller(&prompt).0
}

pub(super) fn apply_runtime_policy(
    runtime_policy_snapshot: Option<&Value>,
    protected_prompt: &str,
) -> Result<
    crate::company_os::runtime_policy_apply::AppliedRuntimePolicyPrompt,
    crate::company_os::runtime_policy_apply::RuntimePolicyPromptApplyError,
> {
    crate::company_os::runtime_policy_apply::apply_runtime_policy_prompt_to_constitution(
        runtime_policy_snapshot,
        "native_worker",
        protected_prompt,
        crate::company_os::runtime_policy_apply::LIVE_RUNTIME_POLICY_PROMPT_MAX_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::protected_worker_prompt;

    #[test]
    fn empty_context_does_not_change_prompt_bytes() {
        assert_eq!(
            protected_worker_prompt("", "lane", "skill", "identity", "task"),
            "/agent laneskillidentity\n---\n\n## Your task\n\ntask"
        );
    }

    #[test]
    fn context_precedes_the_protected_lane_contract() {
        assert_eq!(
            protected_worker_prompt("context", "lane", "skill", "identity", "task"),
            "/agent contextlaneskillidentity\n---\n\n## Your task\n\ntask"
        );
    }
}

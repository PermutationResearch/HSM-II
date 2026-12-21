use std::sync::Arc;

use hsm_agent_runtime::spawn_agent;
use hsm_agent_tools::{Tool, ToolContext, ToolDefinition, ToolExecution, ToolInput, Tools};
use hsm_agent_transport::{
    EvidenceReducer, EvidenceReductionContext, MemorySpillStore, ObservationProjectionPolicy,
    RecoveryCapability, TaskAwareEvidenceReducer,
};

use super::{executor, ok, tool_call, RecordingToolJournal, ScriptedProvider};

struct SourceRead;

fn source() -> String {
    format!("{}\nfn deadline() {{\n    let deadline = clock.now() + timeout;\n    cancel_at(deadline);\n}}\n{}\nfn retry_budget() {{\n    let attempts = retry_budget.remaining();\n    retry(attempts);\n}}\n{}",
        "// unrelated module documentation\n".repeat(100),
        "// unrelated configuration documentation\n".repeat(100),
        "// unrelated trailing documentation\n".repeat(100))
}

#[async_trait::async_trait]
impl Tool for SourceRead {
    fn name(&self) -> &str {
        "source_read"
    }
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name(),
            "Read source",
            serde_json::json!({"type":"object"}),
        )
    }
    async fn execute(&self, _: ToolInput, _: ToolContext<'_>) -> ToolExecution {
        ToolExecution::text(source())
    }
}

#[tokio::test]
async fn current_goal_selects_middle_source_evidence_and_original_remains_recoverable() {
    let provider = ScriptedProvider::new(vec![
        tool_call("deadline-read", "source_read", "{}"),
        ok("found deadline"),
        tool_call("retry-read", "source_read", "{}"),
        ok("found retry"),
    ]);
    let spill = Arc::new(MemorySpillStore::default());
    let executor = executor(provider.clone(), RecoveryCapability::ReconcileOnly)
        .tools(Tools::builder().tool(SourceRead).build().unwrap())
        .tool_journal(Arc::new(RecordingToolJournal::default()))
        .spill_store(spill.clone(), 2048)
        .observation_projection_policy(ObservationProjectionPolicy::VerifiedEvidenceReceipt {
            max_quote_lines: 8,
        })
        .evidence_reducer(Arc::new(TaskAwareEvidenceReducer));
    let (agent, _events) = spawn_agent(executor).unwrap();
    agent
        .prompt("Locate deadline calculation")
        .await
        .unwrap()
        .result()
        .await
        .unwrap();
    agent
        .prompt("Locate retry_budget calculation")
        .await
        .unwrap()
        .result()
        .await
        .unwrap();
    let seen = provider.seen();
    for (index, call, evidence, other) in [
        (
            1,
            "deadline-read",
            "let deadline = clock.now() + timeout;",
            "let attempts = retry_budget.remaining();",
        ),
        (
            3,
            "retry-read",
            "let attempts = retry_budget.remaining();",
            "let deadline = clock.now() + timeout;",
        ),
    ] {
        let visible = seen[index]
            .2
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(call))
            .unwrap();
        assert!(
            visible.content.contains(evidence),
            "current task evidence must survive: {}",
            visible.content
        );
        assert!(
            !visible.content.contains(other),
            "previous goal must not control the next observation"
        );
        let receipt: serde_json::Value = serde_json::from_str(&visible.content).unwrap();
        assert_eq!(
            spill.get(receipt["locator"].as_str().unwrap()).as_deref(),
            Some(source().as_str())
        );
        assert!(visible.content.len() < 2048);
    }
}

#[tokio::test]
async fn immutable_spill_locators_do_not_make_identical_tool_results_look_like_progress() {
    let provider = ScriptedProvider::new(vec![
        tool_call("read-one", "source_read", "{}"),
        tool_call("read-two", "source_read", "{}"),
        tool_call("read-three", "source_read", "{}"),
        tool_call("read-four", "source_read", "{}"),
        ok("stopped repeating"),
    ]);
    let spill = Arc::new(MemorySpillStore::default());
    let executor = executor(provider.clone(), RecoveryCapability::ReconcileOnly)
        .tools(Tools::builder().tool(SourceRead).build().unwrap())
        .tool_journal(Arc::new(RecordingToolJournal::default()))
        .spill_store(spill.clone(), 2048)
        .observation_projection_policy(ObservationProjectionPolicy::VerifiedEvidenceReceipt {
            max_quote_lines: 8,
        })
        .evidence_reducer(Arc::new(TaskAwareEvidenceReducer));
    let (agent, _events) = spawn_agent(executor).unwrap();
    let outcome = agent
        .prompt("Locate deadline calculation")
        .await
        .unwrap()
        .result()
        .await;
    assert!(
        matches!(outcome, Err(hsm_agent_core::AgentError::Turn(ref message)) if message.contains("tool loop detected"))
    );
    assert_eq!(
        spill.len(),
        3,
        "unique locator metadata must not allow a fourth identical tool effect"
    );
}

#[tokio::test]
async fn hard_diagnostics_that_exactly_fit_the_budget_survive_warning_noise() {
    let warnings = (0..12)
        .map(|n| format!("warning: unrelated unused symbol {n}\n"))
        .collect::<String>();
    let errors = (0..8)
        .map(|n| format!("error: deadline exceeded at phase {n}"))
        .collect::<Vec<_>>();
    let source = format!("{warnings}{}", errors.join("\n"));
    let reduction = TaskAwareEvidenceReducer
        .reduce_for_task(
            &source,
            8,
            &EvidenceReductionContext {
                task_goal: "Investigate deadline failures".into(),
                tool_name: "build".into(),
                tool_arguments: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        reduction.exact_quotes, errors,
        "all mandatory errors fit and must not be displaced by warnings"
    );
}

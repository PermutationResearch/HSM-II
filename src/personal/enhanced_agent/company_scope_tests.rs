use super::EnhancedPersonalAgent;
use crate::personal::task_trail::AppendTurnParams;

async fn record_turn(agent: &EnhancedPersonalAgent) {
    agent
        .task_trail
        .append_turn(AppendTurnParams {
            message_id: "turn-1",
            user_preview: "what does Dupont owe?",
            assistant_preview: "the March invoice",
            skills_used: &[],
            council_used: false,
            tool_step_count: 0,
            tool_prompt_tokens: 0,
            skill_prompt_tokens: 0,
            tool_prompt_exposed_count: 0,
            tool_prompt_hidden_count: 0,
            world_edges: 0,
            world_beliefs: 0,
        })
        .await
        .expect("append turn");
}

const PRIVATE_NOTE: &str = "agent-home note: Dupont still owes the March invoice";
const USER_NOTE: &str = "operator profile: prefers replies in French";
const INSTRUCTION: &str = "Cite the evidence behind every claim.";

async fn agent_with_home_memory(home: &std::path::Path) -> EnhancedPersonalAgent {
    std::fs::write(home.join("MEMORY.md"), PRIVATE_NOTE).expect("seed MEMORY.md");
    std::fs::write(home.join("USER.md"), USER_NOTE).expect("seed USER.md");
    std::fs::write(home.join("AGENTS.md"), INSTRUCTION).expect("seed AGENTS.md");
    EnhancedPersonalAgent::initialize_fresh(home)
        .await
        .expect("construct agent")
}

#[tokio::test]
async fn personal_agent_reads_its_own_home_memory() {
    let home = tempfile::tempdir().expect("agent home");
    let agent = agent_with_home_memory(home.path()).await;

    let addon = agent.persistent_memory_addon();
    assert!(
        addon.contains(PRIVATE_NOTE),
        "seeded MEMORY.md reaches the prompt: {addon}"
    );
    assert!(
        addon.contains(USER_NOTE),
        "seeded USER.md reaches the prompt: {addon}"
    );
    assert!(
        !agent
            .get_relevant_beliefs("human seeking assistance")
            .await
            .expect("belief lookup")
            .is_empty(),
        "the fresh world's seed beliefs are retrievable"
    );
    if agent.task_trail.is_enabled() {
        record_turn(&agent).await;
        assert!(
            home.path().join("memory/task_trail.jsonl").is_file(),
            "a personal turn lands in the agent home trail"
        );
    }
}

#[tokio::test]
async fn company_turn_keeps_agent_home_memory_out_of_its_prompt() {
    let home = tempfile::tempdir().expect("agent home");
    let mut agent = agent_with_home_memory(home.path()).await;
    agent.scope_to_company();

    let addon = agent.persistent_memory_addon();
    assert!(
        !addon.contains(PRIVATE_NOTE),
        "MEMORY.md is agent-private: {addon}"
    );
    assert!(
        !addon.contains(USER_NOTE),
        "USER.md is agent-private: {addon}"
    );
    assert!(
        addon.contains(INSTRUCTION),
        "AGENTS.md instructions still apply"
    );

    agent.reload_instruction_excerpts().await;
    let reloaded = agent.persistent_memory_addon();
    assert!(
        !reloaded.contains(PRIVATE_NOTE) && !reloaded.contains(USER_NOTE),
        "a hot reload must not bring agent-home memory back: {reloaded}"
    );
    assert!(
        agent
            .get_relevant_beliefs("human seeking assistance")
            .await
            .expect("belief lookup")
            .is_empty(),
        "world beliefs from the shared home stay out of company turns"
    );
    assert!(
        agent.ephemeral,
        "a company turn writes nothing back to the shared home"
    );
    assert!(
        !agent.memory_journal_enabled(),
        "no turn journal in the agent home"
    );
    assert!(agent.is_company_scoped());

    record_turn(&agent).await;
    assert!(
        !home.path().join("memory/task_trail.jsonl").exists(),
        "company turns are journaled in Company OS, not the shared agent-home trail"
    );
}

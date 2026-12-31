//! Operator intent classification for execute-worker (Ax-style router: classify before tool loop).

/// Extract the operator message from a worker prompt (`## Your task` / chat tail).
pub fn extract_operator_message(full_prompt: &str) -> String {
    if let Some(idx) = full_prompt.find("## Your task") {
        let tail = &full_prompt[idx + "## Your task".len()..];
        return tail.trim().chars().take(1200).collect();
    }
    if let Some(idx) = full_prompt.find("## Message from") {
        return full_prompt[idx..].chars().take(1200).collect();
    }
    full_prompt
        .chars()
        .rev()
        .take(800)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn explicit_task_creation_request(text: &str) -> bool {
    [
        "create a task",
        "create a high-priority task",
        "create a high priority task",
        "open a ticket",
        "open a task",
        "file a task",
        "file these",
        "file them as tasks",
        "create these tasks",
        "spin up a task",
        "queue a task",
        "create a follow-up task",
        "create any needed follow-up task",
        "yes, create",
        "yes create",
        "go ahead and create",
    ]
    .iter()
    .any(|kw| text.contains(kw))
}

/// Weekly / strategic planning with the operator — propose in prose; do not bulk-file tasks.
pub fn is_operator_collaborative_planning(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() || t.len() > 1200 {
        return false;
    }
    if explicit_task_creation_request(&t) {
        return false;
    }
    t.contains("plan for the week")
        || t.contains("plan the week")
        || t.contains("weekly plan")
        || t.contains("plan for this week")
        || t.contains("plan with me")
        || t.contains("help me plan")
        || t.contains("anything else we can plan")
        || t.contains("what else should we plan")
        || t.contains("what should we focus on")
        || t.contains("priorities for the week")
        || t.contains("priorities this week")
        || t.contains("focus for the week")
        || t.contains("roadmap for the week")
        || (t.contains("plan") && t.contains("week") && t.contains("company"))
        || (t.contains("plan") && t.contains('?') && t.contains("week"))
}

/// Capability / identity questions — answer directly; do not spam company_* tools.
pub fn is_operator_meta_question(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    if t.is_empty() || t.len() > 1200 {
        return false;
    }
    if is_operator_collaborative_planning(&t) {
        return false;
    }
    t.contains("what are you capable")
        || t.contains("what are your capabilit")
        || t.contains("what can you do")
        || t.contains("what do you do")
        || t.contains("who are you")
        || t.contains("your capability")
        || t.contains("your capabilities")
        || (t.contains("capabilit") && t.contains('?'))
        || t.contains("manage the company")
        || t.contains("can you manage")
}

#[derive(Debug, Clone)]
pub struct OpenTaskLine {
    pub title: String,
    pub state: String,
    pub priority: Option<i32>,
}

/// Short, non-tool-heavy execute-worker turns stay on the ReAct agent loop (thin chat).
pub fn is_thin_execute_worker_task(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    if is_operator_meta_question(t) || is_operator_collaborative_planning(t) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if t.len() < 64
        && !lower.contains("bash")
        && !lower.contains("grep")
        && !lower.contains("implement")
        && !lower.contains("fix ")
        && !lower.contains("build")
        && !lower.contains("company_")
    {
        return true;
    }
    false
}

pub fn operator_capability_reply() -> String {
    "I am your Company OS operator agent (execute-worker with tools). You do not need to paste \
     company_id — it is bound automatically from this task.\n\n\
     **What I can do**\n\
     - **Repo / code:** bash, read, grep, list_directory, write, edit, find, git tools\n\
     - **Company graph:** company_list_tasks, company_create_task, company_update_task, \
     company_task_requires_human\n\
     - **Memory:** company_memory_search, company_memory_append\n\
     - **Tool catalog:** company_tool_discover, company_tool_describe, company_tool_call\n\
     - **Skills:** skills_list, skill_md_read\n\n\
     **Optional (server env):** browser automation needs BROWSER_USE_API_KEY — not required for \
     normal Company OS work.\n\n\
     Ask a concrete task (e.g. \"list open tasks\", \"search memory for deployment policy\") and \
     I will call tools and report evidence."
        .to_string()
}

pub fn operator_collaborative_planning_reply(open_tasks: &[OpenTaskLine]) -> String {
    let mut out = String::from(
        "I'll **plan with you first** — I won't bulk-file tasks until you confirm each item.\n\n",
    );

    if open_tasks.is_empty() {
        out.push_str("**Current queue:** no open/in-progress tasks in the snapshot.\n\n");
    } else {
        out.push_str("**Open / in-progress work (from ledger):**\n");
        for line in open_tasks.iter().take(8) {
            let prio = line
                .priority
                .map(|p| format!("p{p}"))
                .unwrap_or_else(|| "p?".to_string());
            out.push_str(&format!("- [{}/{}] {}\n", line.state, prio, line.title));
        }
        if open_tasks.len() > 8 {
            out.push_str(&format!("- … and {} more\n", open_tasks.len() - 8));
        }
        out.push('\n');
    }

    out.push_str(
        "**Draft week themes** (edit freely):\n\
         1. **Operator chat quality** — capability Q + collaborative planning before task filing\n\
         2. **Worker reliability** — company_id injection, meta-harness smoke green\n\
         3. **Fil One / object storage** — bucket set, Phase 1 upload wiring\n\
         4. **Build hygiene** — disk/cargo target cleanup so rebuilds don't fail\n\n\
         Reply with tweaks, or say **\"file items 1–3 as tasks\"** when you want them in the ledger.",
    );
    out
}

pub(crate) fn is_tool_discovery(task_lc: &str) -> bool {
    [
        "tools are available",
        "available tools",
        "available operational tools",
        "operational tools",
        "what tools",
        "which tools",
        "find the available",
        "tool catalog",
        "run a report",
        "run a weekly report",
        "find what",
    ]
    .iter()
    .any(|kw| task_lc.contains(kw))
}

/// Only an unqualified inventory of the attached workspace has a complete
/// two-tool plan. Filters, subpaths and follow-up actions need the agent loop.
pub(crate) fn requests_workspace_inventory(operator: &str) -> bool {
    let request = operator
        .split_once("\n\nTool-first execution:")
        .map_or(operator, |(request, _)| request)
        .trim()
        .trim_end_matches(['?', '.', '!'])
        .to_ascii_lowercase();
    let request = request.strip_prefix("please ").unwrap_or(&request);
    let Some(subject) = [
        "list ",
        "show ",
        "enumerate ",
        "what are ",
        "what's ",
        "whats ",
        "what ",
        "which ",
    ]
    .iter()
    .find_map(|prefix| request.strip_prefix(prefix)) else {
        return false;
    };
    let subject = subject.strip_prefix("me ").unwrap_or(subject);
    let subject = subject.strip_prefix("the ").unwrap_or(subject);
    let Some(scope) = subject.strip_prefix("files") else {
        return false;
    };
    matches!(
        scope,
        "" | " here"
            | " in this workspace"
            | " in the workspace"
            | " in this repository"
            | " in the repository"
            | " in the repo"
            | " in the company workspace"
            | " used by the company"
            | " internally used by the company"
            | " used internally by the company"
    )
}

/// Render only the permitted top-level entries returned by list_directory.
/// An empty workspace is a real result, separate from an execution error.
pub(crate) fn workspace_inventory_reply(entries: &str) -> String {
    if entries.trim().is_empty() {
        return "No visible entries in the workspace root.".to_owned();
    }
    let mut reply = String::from("Workspace root (directories [D], files [F])\n");
    for line in entries.lines() {
        if reply.len() + line.len() > 6000 {
            reply.push_str("\nListing truncated. Ask about a specific folder for more.");
            break;
        }
        reply.push_str("\n    ");
        reply.push_str(line);
    }
    reply
}

// Keep the example read-only when the operator asks for a workspace inventory.
// Ignore policy and tool hints appended to the operator's first paragraph.
pub(crate) fn workspace_listing_example(operator: &str) -> Option<&'static str> {
    let request = operator.split("\n\n").next()?.trim().to_ascii_lowercase();
    let request = request.strip_prefix("please ").unwrap_or(&request);
    let asks_for_inventory = [
        "what ",
        "what's ",
        "whats ",
        "which ",
        "list ",
        "show ",
        "enumerate ",
    ]
    .iter()
    .any(|prefix| request.starts_with(prefix));
    let names_files = request
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| matches!(word, "files" | "directories" | "folders"));
    (asks_for_inventory && names_files).then_some(
        "\nFor a workspace inventory, call the directory tool first. Output only the JSON object:\n\
         {\"tool\":\"list_directory\",\"parameters\":{\"path\":\".\"}}\n\
         Wait for its result and use actual entries in finalize_response.",
    )
}

pub(crate) const COMPANY_TOOL_EXAMPLES: &str = "\n\n## Example interaction (Company OS)\n\
             User: Create a high-priority task for investigating the build failure before Friday\n\
             Assistant: {\"tool\": \"company_create_task\", \"parameters\": {\"title\": \"Investigate build failure\", \"specification\": \"Investigate the production build failure and report root cause.\", \"priority\": 80, \"due_at\": \"2026-05-22T17:00:00Z\"}}\n\
             System: Tool result: {\"ok\": true, \"task_id\": \"abc-123\"}\n\
             Assistant: {\"tool\": \"finalize_response\", \"parameters\": {\"message\": \"Created high-priority task abc-123 for investigating the build failure.\"}}\n\n\
             ## Example 2\n\
             User: Search memory for recent deployment notes\n\
             Assistant: {\"tool\": \"company_memory_search\", \"parameters\": {\"q\": \"deployment notes\", \"mode\": \"shared\"}}\n\
             System: Tool result: {\"results\": [{\"content\": \"Deployed v2.1 on May 14\"}]}\n\
             Assistant: {\"tool\": \"finalize_response\", \"parameters\": {\"message\": \"Found deployment note: Deployed v2.1 on May 14.\"}}\n";

pub(crate) const TOOL_REPAIR: &str = "INVALID RESPONSE. You MUST output ONLY a JSON object to call a tool. No text, no markdown, no explanation.\n\n\
                     Your response must start with { and end with }. Nothing else.\n\n\
                     Pick the most relevant tool for the task. Examples:\n\
                     {\"tool\":\"company_memory_search\",\"parameters\":{\"query\":\"recent work\"}}\n\
                     {\"tool\":\"company_create_task\",\"parameters\":{\"title\":\"My task\",\"priority\":80,\"due_at\":\"2026-05-22T17:00:00Z\"}}\n\
                     {\"tool\":\"company_tool_call\",\"parameters\":{\"tool_key\":\"quality_check\"}}\n\n\
                     Output the JSON now:";

/// Native Company OS requires an executed finalizer. A plain answer after
/// a successful tool call leaves the worker without a completion receipt.
pub(crate) fn after_tool_instruction(company_worker: bool) -> &'static str {
    if company_worker {
        "If more evidence is needed, call the next tool. Otherwise use the actual results to finish. \
         Output only a JSON tool call, replacing the message with your answer:\n\
         {\"tool\":\"finalize_response\",\"parameters\":{\"message\":\"<answer grounded in the tool results>\"}}"
    } else {
        "Continue with the task or provide the final answer."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_simple_root_inventories_have_a_fixed_plan() {
        for request in ["List files", "Please show me the files in this workspace."] {
            assert!(requests_workspace_inventory(request));
        }
        let operator = extract_operator_message("## Your task\n\nWhats the files internally used by the company?\n\nTool-first execution:\nInspect the workspace.");
        assert!(requests_workspace_inventory(&operator));
        for request in [
            "List files in src",
            "List files and delete them",
            "Show files matching *.py",
            "List files\n\nThen summarize them",
            "Which files changed?",
            "What are the profiles?",
        ] {
            assert!(!requests_workspace_inventory(request), "{request}");
        }
    }

    #[test]
    fn inventory_uses_the_registry_result_and_bounds_large_outputs() {
        let rows = "[F]    10 read me.txt\n[D]      0 docs";
        let reply = workspace_inventory_reply(rows);
        assert!(reply.contains("read me.txt") && reply.contains("docs"));
        assert!(workspace_inventory_reply("").contains("No visible entries"));
        assert!(workspace_inventory_reply(&rows.repeat(500)).contains("Listing truncated"));
    }

    #[test]
    fn workspace_inventory_example_does_not_suggest_company_actions() {
        for request in [
            "Which files are in this workspace?",
            "Please list the folders here",
        ] {
            let example = super::workspace_listing_example(request).unwrap();
            let call: serde_json::Value =
                serde_json::from_str(example.lines().nth(2).unwrap()).unwrap();
            assert_eq!(call["tool"], "list_directory");
            assert_eq!(call["parameters"]["path"], ".");
            assert!(!example.contains("company_"));
        }
        for request in [
            "Create a task to move files",
            "List tools\n\nInspect workspace files",
            "What are the profiles?",
        ] {
            assert!(super::workspace_listing_example(request).is_none());
        }
    }

    #[test]
    fn company_worker_continuation_requires_the_real_finalizer() {
        let call: serde_json::Value =
            serde_json::from_str(after_tool_instruction(true).lines().last().unwrap()).unwrap();
        assert_eq!(call["tool"], "finalize_response");
        assert!(call["parameters"]["message"].is_string());
        assert!(!after_tool_instruction(false).contains("finalize_response"));
    }

    #[test]
    fn meta_question_on_short_operator_text() {
        assert!(is_operator_meta_question("so what are your capability ?"));
    }

    #[test]
    fn meta_not_triggered_on_long_unrelated_prompt() {
        let long = "a".repeat(1300);
        assert!(!is_operator_meta_question(&long));
    }

    #[test]
    fn extract_from_your_task_section() {
        let p = "/agent ctx\n---\n\n## Your task\n\nwhat are your capabilities?";
        assert_eq!(
            extract_operator_message(p).trim(),
            "what are your capabilities?"
        );
    }

    #[test]
    fn collaborative_planning_week_question() {
        assert!(is_operator_collaborative_planning(
            "Anything else we can plan for the week for the company?"
        ));
    }

    #[test]
    fn collaborative_planning_not_when_explicit_create() {
        assert!(!is_operator_collaborative_planning(
            "create a task to validate the build system"
        ));
    }

    #[test]
    fn thin_execute_task_short_chitchat() {
        assert!(is_thin_execute_worker_task("thanks!"));
    }

    #[test]
    fn not_thin_when_implementing() {
        assert!(!is_thin_execute_worker_task(
            "implement the rlm repl bridge and run cargo check"
        ));
    }

    #[test]
    fn meta_and_planning_do_not_overlap() {
        assert!(!is_operator_meta_question(
            "what should we focus on this week for the company?"
        ));
        assert!(is_operator_collaborative_planning(
            "what should we focus on this week for the company?"
        ));
    }
}

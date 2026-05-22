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
            out.push_str(&format!(
                "- [{}/{}] {}\n",
                line.state, prio, line.title
            ));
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(extract_operator_message(p).trim(), "what are your capabilities?");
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

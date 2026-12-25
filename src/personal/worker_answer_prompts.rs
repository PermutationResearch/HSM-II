//! What a Company OS worker is told about ending its work: the example
//! calls, the last-turn prompt and the one recheck of a `blocked` answer.

pub(super) const WORKER_EXAMPLES: &str = "\n\n## Example interaction (Company OS)\n\
             User: Create a high-priority task for investigating the build failure\n\
             Assistant: {\"tool\": \"company_create_task\", \"parameters\": {\"title\": \"Investigate build failure\", \"specification\": \"Investigate the production build failure and report root cause.\", \"priority\": 80}}\n\
             System: Tool result: {\"ok\": true, \"task_id\": \"abc-123\"}\n\
             Assistant: {\"tool\": \"finalize_response\", \"parameters\": {\"outcome\": \"completed\", \"message\": \"Created high-priority task abc-123 for investigating the build failure.\"}}\n\n\
             ## Example 2\n\
             User: Search memory for recent deployment notes\n\
             Assistant: {\"tool\": \"company_memory_search\", \"parameters\": {\"q\": \"deployment notes\", \"mode\": \"shared\"}}\n\
             System: Tool result: {\"results\": [{\"content\": \"Deployed v2.1 on May 14\"}]}\n\
             Assistant: {\"tool\": \"finalize_response\", \"parameters\": {\"outcome\": \"completed\", \"message\": \"Found deployment note: Deployed v2.1 on May 14.\"}}\n\n\
             ## Example 3\n\
             User: Report the total of the signed lease\n\
             Assistant: {\"tool\": \"company_memory_search\", \"parameters\": {\"q\": \"signed lease\", \"mode\": \"shared\"}}\n\
             System: Tool result: {\"results\": []}\n\
             Assistant: {\"tool\": \"finalize_response\", \"parameters\": {\"outcome\": \"blocked\", \"message\": \"I found no signed lease in company memory. Please attach the lease or its total.\"}}\n";

/// Small models call a task blocked because a memory search came back empty,
/// even when the task text holds all they need, so they get that text again
/// with this rule before a `blocked` answer stands.
fn blocked_or_do_it(operator_text: &str) -> String {
    format!(
        "read the task once more:\n\n{operator_text}\n\n\
         If that text already holds what you need, or only asks you to write, translate, sort, \
         classify, calculate or judge something it states, empty searches do not matter: do it now \
         and call finalize_response with outcome \"completed\" and the result itself as message.\n\
         If it needs a file, record, device, account or person you could not reach, call \
         finalize_response with outcome \"blocked\" and say what is missing. Do not guess it."
    )
}

pub(super) fn final_turn_prompt(worker_task: Option<&str>) -> String {
    let mut prompt =
        "FINAL RESPONSE TURN. Use the evidence already gathered in this conversation. \
         Do not call any research or workspace tools now. Call finalize_response exactly once \
         with a concise, human-readable answer to the operator's original request. Include \
         the concrete findings, supporting evidence or source references, key risks, and next \
         steps when the request asks for research or a memo. Do not return an internal artifact \
         wrapper or diagnostic JSON."
            .to_string();
    if let Some(task) = worker_task {
        prompt.push_str("\n\nBefore you answer, ");
        prompt.push_str(&blocked_or_do_it(task));
    }
    prompt
}

/// The first `blocked` answer is sent back once; the second one stands. The
/// last turn has no room for that, so its prompt carries the same rule.
pub(super) fn blocked_answer_recheck(
    tool_name: &str,
    params: &serde_json::Value,
    operator_text: &str,
) -> Option<String> {
    if tool_name != "finalize_response"
        || params.get("outcome").and_then(|value| value.as_str())
            != Some(crate::tools::finalize_tool::OUTCOME_BLOCKED)
    {
        return None;
    }
    Some(format!(
        "System: Before this goes to a person, {}",
        blocked_or_do_it(operator_text)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_blocked_final_answer_is_sent_back_with_the_task() {
        let recheck = |tool: &str, outcome: &str| {
            blocked_answer_recheck(
                tool,
                &serde_json::json!({ "outcome": outcome }),
                "Translate 'good morning'.",
            )
        };
        let nudge = recheck("finalize_response", "blocked").expect("sent back");
        assert!(nudge.contains("Translate 'good morning'."), "{nudge}");
        assert!(recheck("finalize_response", "completed").is_none());
        assert!(recheck("read", "blocked").is_none());
    }

    #[test]
    fn the_last_turn_of_a_worker_repeats_the_task() {
        let task = "Translate 'good morning'.";
        assert!(final_turn_prompt(Some(task)).contains(task));
        assert!(!final_turn_prompt(None).contains("blocked"));
    }
}

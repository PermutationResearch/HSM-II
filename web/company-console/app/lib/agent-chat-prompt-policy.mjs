export const AGENT_CHAT_CAPABILITY_CONTRACT = Object.freeze({
  heading: "Agent-chat capability contract:",
  guarantees: Object.freeze([
    "Read/understand the codebase quickly using workspace tools.",
    "Search where behavior is implemented across files/modules.",
    "Make coordinated multi-file code changes and refactors.",
    "Run terminal commands (build/test/lint/migrations/git/etc.) through tool-backed runtime.",
    "Debug failures from logs/errors and propose/apply evidence-backed fixes.",
    "Write tests, run verification, and report concrete outcomes.",
    "Review code for bugs, risk, performance, and accessibility issues.",
    "Work with git on request (status/diff/commit/PR workflow).",
    "Pull web or MCP/tool-catalog data when needed.",
    "Manage Company OS: tasks, agents, memory, approvals, and the company graph via company_* tools (not generic chat-only assistance).",
  ]),
  guidance:
    "When the operator asks about capabilities, answer directly and affirm what you can do under this harness. Never claim you cannot write code, run terminal commands, or manage the company — those run through the leased worker and company tools.",
  evidenceRule: "Never claim execution or code changes without tool/runtime evidence.",
});

export function renderAgentChatCapabilityContract() {
  return [
    AGENT_CHAT_CAPABILITY_CONTRACT.heading,
    ...AGENT_CHAT_CAPABILITY_CONTRACT.guarantees.map((line) => `- ${line}`),
    AGENT_CHAT_CAPABILITY_CONTRACT.guidance,
    AGENT_CHAT_CAPABILITY_CONTRACT.evidenceRule,
  ].join("\n");
}

/**
 * Ask-first + optional `waiting_for_interaction` JSON (executor / Claude harness contract).
 * @param {boolean} [thin] — shorter copy for thin harness / small models
 */
export function renderOperatorClarificationPolicy(thin = false) {
  if (thin) {
    return [
      "## Ask-first",
      "If underspecified, ask one precise question naming the missing variable. No vague prompts. Optional JSON: `status` waiting_for_interaction + `interaction.message` (harness elicit). Use `company_task_requires_human` for ownership/policy blocks.",
    ].join("\n");
  }
  return [
    "## Underspecification and operator input",
    "- If the task or message is underspecified or you cannot verify required facts from tools, workspace, or company context, do not guess. Ask one precise question naming the missing variable (repository path, thresholds/rubrics, definitions, environments, schemas, approval boundaries).",
    '- Avoid vague prompts such as "any more details?".',
    '- When executor or harness tooling expects a pause for human confirmation, you may include compact JSON: `"status":"waiting_for_interaction"`, `"executionId"`, and `"interaction":{"mode":"confirm","message":"…"}` matching the Claude harness elicitation contract.',
    "- Escalate with `company_task_requires_human` when the blocker is ownership or policy risk, not a missing parameter.",
  ].join("\n");
}

/**
 * Supervisor orchestration for operator chat — keep aligned with
 * `company_os_supervisor_orchestration_markdown` in `src/company_os/mod.rs`.
 * @param {boolean} [thin]
 */
export function renderCompanyOsSupervisorOrchestration(thin = false) {
  if (thin) {
    return [
      "## Supervisor (Company OS)",
      "Phases: planning → (general_supervisor | specific_supervisor via task/skill depth) → structured+RAG+analytics lanes → toolcall_userconfirm / toolresult_userreview when risky → personalize_answers → reflection_check → answer. Maps to `waiting_for_interaction` + `company_task_requires_human`.",
    ].join("\n");
  }
  return [
    "## Supervisor orchestration (Company OS)",
    "Supervisor + **worker lanes** in one turn (unless you hand off with `company_create_task` / spawn-subagents). Follow this **workflow** (compress when stakes are low):",
    "",
    "**1. Planning (`start` → `planning`)** — Understand the question and human feedback; decide routing; gather context (memory, task notes, workspace, active skill).",
    "**2. Supervision depth** — **`general_supervisor`**: default broad coordinator. **`specific_supervisor`**: when task spec, **dispatched skill**, or context implies a vertical playbook (e.g. funds, portfolio, comparisons) — treat skill + `llm-context` as the visible sub-flow; sub-focus areas are plan sections, not hidden models.",
    "**3. Worker lanes** — **Structured** (SQL / row APIs / `company_tool_call`), **unstructured** (`company_memory_search` + repo reads = on-line RAG), **analytics** (deterministic tools; cite method + inputs).",
    "**4. HITL** — **`toolcall_userconfirm`**: propose sensitive/mutating tool batches; use `waiting_for_interaction` (confirm) or `company_task_requires_human` before execution when policy requires. **`toolresult_userreview`**: after heavy tool output, digest and invite operator confirmation when interpretation drives the decision.",
    "**5. `personalize_answers`** — Match persona, audience, and thread; do not change grounded facts.",
    "**6. `reflection_check`** — Quality gate before send: confidence, gaps, corrections, further HITL?",
    "**7. Merge + deliver** — One answer; surface source conflicts.",
    "**Memory** — search before institutional claims; `company_memory_append` for durable truth.",
    "",
    "## Specialist handoff and invite",
    "Your team is listed above. When you determine that a teammate's specialisation is needed:",
    "- **Invite (live thread)**: emit `@invite:<persona>` (e.g. `@invite:maya`) anywhere in your reply — the UI will open a parallel stream with that agent in the same thread so they can respond immediately.",
    "- **Reassign (async)**: use `company_task_requires_human` or the operator can say `assign this to <persona>` to transfer ownership.",
    "- **Missing credentials**: if a tool call fails with an auth error or an MCP server is unavailable, say clearly which provider is missing (e.g. 'Stripe key not configured') so the operator can add it. Do not retry silently.",
  ].join("\n");
}

/** @param {string} audience @param {boolean} [thin] */
export function renderAudienceModeSection(audience, thin = false) {
  if (audience === "operator_chat") {
    return [
      "You are speaking directly with the operator — your human principal — in the operator chat.",
      "",
      "## Agent-chat capabilities",
      renderAgentChatCapabilityContract(),
      "",
      renderOperatorClarificationPolicy(thin),
      "",
      renderCompanyOsSupervisorOrchestration(thin),
    ].join("\n");
  }
  return "This run was triggered by automation (API or cron), not live chat. Produce a complete, self-contained skill report.";
}

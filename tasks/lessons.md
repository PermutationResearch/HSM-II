# Lessons Ledger

Track repeated mistakes and the guardrails that prevent them.

## Entry Template

- **Date:**
- **Trigger (user correction or failure):**
- **Root cause:**
- **Preventive rule:**
- **Applied in files/areas:**
- **Verification that rule worked:**

## Active Rules

- Verify before claiming completion: tests/logs/evidence first, summary second.
- For non-trivial tasks, define a checkable plan before implementation.
- If implementation diverges or fails, stop and re-plan instead of pushing through.
- Prefer elegant, minimal changes over patch accumulation.
- For bug reports, execute fix workflow autonomously with concrete runtime evidence.
- For localhost AgentChat worker failures, verify the live provider/model first; if OpenRouter is unavailable and Ollama has an installed chat model, make local dev Ollama-first and prove with `agent-chat-endpoint-check.sh`.

## Latest Entry

- **Date:** 2026-06-12
- **Trigger (user correction or failure):** User kept hitting `Worker LLM unavailable for agentic execution. No non-dispatch tool execution observed.`
- **Root cause:** Local runtime was OpenRouter-first with a cloud `:free` model while the reachable provider was Ollama `qwen2.5:1.5b`; the startup resolver also rejected installed `qwen2.5:*` tags as stale before checking local availability.
- **Preventive rule:** Before debugging worker evidence, first prove provider reachability and model availability; for local dev, accept installed Ollama tags and run the AgentChat endpoint gate after any provider/env change.
- **Applied in files/areas:** `web/company-console/.env.local`, `scripts/company-os-up.sh`, `tasks/todo.md`.
- **Verification that rule worked:** Restarted Company OS with `Chat backend: ollama`, `Local model: qwen2.5:1.5b`; `scripts/agent-chat-endpoint-check.sh` passed with `execution_verified=true` and `worker_evidence=true`.

- **Date:** 2026-04-14
- **Trigger (user correction or failure):** Agent produced confident operational statements (PR creation, assignments, sprint kickoff) without executing repo or GitHub actions.
- **Root cause:** Narrative planning mode overrode execution mode; no hard "evidence before claims" guardrail in always-applied rules.
- **Preventive rule:** Any claimed action must be backed by in-session evidence (tool output, changed files, or explicit blocker). After proposing a plan, execute first concrete steps immediately when permissions allow.
- **Applied in files/areas:** `.cursor/rules/execution-evidence.mdc`, `AGENTS.md` execution discipline.
- **Verification that rule worked:** Rule and policy updates committed in workspace; future sessions will load the always-apply rule before agent execution.

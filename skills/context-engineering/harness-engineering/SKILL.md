---
name: harness-engineering
description: >-
  HSM-II Company OS harness engineering playbook for agent-chat runtime contracts,
  CompletionEvent NDJSON, DONE/final_answer extraction, execution_verified/finalized
  scoring, sacred-loop/meta-harness gates, and Claude/Codex-style event parity.
  Use when hardening rlm_repl, agent-chat stream routes, evaluate_turn, failure taxonomy,
  worker dispatch, or "not like Claude harness" bugs.
license: MIT
compatibility: HSM-II Company OS harness, hsm_console, company-console, scripts/meta-harness.
metadata:
  category: agent-platform
  tags: "company-os,harness,agent-chat,completion-event,done-contract,meta-harness,execution-verified,stream-event"
  related-skills: "company-os-closed-loops,llm-tool-skill-reasoning"
---

# Harness Engineering

Use this as an adapted context-engineering playbook for HSM-II. It guides code and eval work; it is not a replacement runtime.

## When to Use

- The bug is about agent-chat harness behavior: event fidelity, worker finalization, stream shaping, telemetry timeouts, or meta-harness scoring.
- The operator compares Company OS to Claude/Codex harnesses and expects tool start/completion events, final answers, and execution proof.
- Work touches `src/company_os/rlm_repl.rs`, `src/runtime_control.rs`, `web/company-console/app/lib/agent-chat-server.ts`, `web/company-console/app/lib/agent-chat-stream-server.ts`, or `scripts/meta-harness/*.py`.

## Procedure

1. Start from the local contracts:
   - `docs/EVAL_AND_META_HARNESS.md`
   - `docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`
   - `docs/company-os/turn-plan-contract.md`
   - `skills/company-os-closed-loops/SKILL.md`
2. Trace the event path before editing:
   - Worker loop: `rlm_repl` / `hsm_native_worker` / optional Claude runner.
   - Runtime events: `CompletionEvent` (`tool_start`, `tool_completion`, `background_completion`, real `stream_event` only when provider events exist).
   - Console routes: JSON reply and NDJSON stream must expose the same terminal truth.
   - Eval: `evaluate_turn.py` and `failure_taxonomy.py` must score the same contract the UI shows.
3. Enforce the final-answer contract:
   - Worker-facing reasoning can exist internally; operator-facing text must come from the last `DONE:` marker, an explicit `final_answer` event, or a verified worker reply.
   - Routing stubs, companion narration, and raw tool-loop logs do not count as answers.
   - `execution_verified=true` means real worker/tool evidence, not merely "dispatched".
4. Prefer structured events over log scraping:
   - If a signal matters to eval or UI, emit it as NDJSON or `run_execution_events`.
   - Keep `log_tail` as evidence preview, not the only source of truth.
5. Close the eval loop:
   - Update scoring and taxonomy whenever the runtime contract changes.
   - Make failures specific: `TIMEOUT_INFRA`, `TOOL_INACTION`, `CONTEXT_LOSS`, routing stub, or missing final answer.

## Pitfalls

- Installing a skill pack and expecting runtime behavior to change.
- Treating a successful dispatch or non-empty summary as completion.
- Marking `execution_verified` before terminal worker evidence exists.
- Letting companion text masquerade as `stream_event` parity with provider tool streams.
- Fixing the UI while leaving `evaluate_turn.py` to score an older contract.

## Verification

Run the narrowest proof that matches the edit:

- `npm --prefix web/company-console run test:agent-chat`
- `npm --prefix web/company-console run test:stream-shaping`
- `PYTHONPYCACHEPREFIX=/private/tmp/hsm-meta-pyc python3 -m unittest scripts/meta-harness/test_evaluate_turn_worker_boundary.py`
- `bash scripts/cargo-reliable.sh check --lib`
- For live parity: `bash scripts/company-os-harness.sh smoke` or the relevant pack/smoke named by `docs/EVAL_AND_META_HARNESS.md`.

Report commands and outcomes. Do not claim Claude/Codex parity unless event shape, final answer, and eval scoring all agree.

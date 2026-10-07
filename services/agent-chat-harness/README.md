# Agent-chat harness (`services/agent-chat-harness`)

Small HTTP service — **same layout as `services/claude-harness`** (`POST /run`, `GET /sessions/:id/history`, `GET /health`) — but upstream is **Company Console** **`POST /api/agent-chat-reply/stream`** (operator NDJSON), not Claude Code CLI.

**Regression quality** comes from **Next + `hsm_console` + the immutable host binding**. `HSM_AGENT_CHAT_MODEL`/`DEFAULT_LLM_MODEL` are process configuration only and are never treated as authority. See **`docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`** for the stack and smoke thresholds.

## Parity with `services/claude-harness`

| | Claude harness | Agent-chat harness |
|--|----------------|---------------------|
| Default port | `3848` (`HSM_CLAUDE_HARNESS_PORT`) | **`3849`** (`HSM_AGENT_CHAT_HARNESS_PORT`) |
| `POST /run` body | `RunRequest` (`task_id`, `prompt`, …) | **`RunRequest`** / **`AgentChatRunRequest`** (`run_id`, `company_id`, `task_id`, `persona`, `message`, **`host_model_binding`**, …) |
| Response | NDJSON **`CompletionEvent`** (translated from Claude stream-json) | **Passthrough** Console NDJSON (`phase`, `runtime`, `done`, …) |
| Session dir | `~/.hsmii/company-os/claude-harness/sessions` | **`~/.hsmii/company-os/agent-chat-harness/sessions`** |
| Runner API | `runTask()` → async generator of events | **`streamAgentChatRun()`** / **`runTask()`** → Promise when stream completes |

## API

- **`POST /run`** — JSON body: `run_id`, `company_id`, `task_id`, `persona`, `host_model_binding`, and `message` and/or `notes`; optional `web_base_url`, `force_worker_dispatch`, `timeout_ms`. The binding is required and immutable for the run. Use `source: "zeron_selected"` for an attended Zeron picker (provider `subs`/`pi`/`omp`/`local`/`openrouter` etc.); unattended callers must use `source: "company_adopted_fallback"` and the currently adopted Company model.
- **`GET /sessions/:run_id/history`** — last persisted **`SessionHistoryRecord`** (same idea as claude-harness session JSON).
- **`GET /health`** — status + resolved defaults + pointer to reference profile doc path.

## Env

| Variable | Default | Meaning |
|----------|---------|---------|
| `HSM_AGENT_CHAT_HARNESS_PORT` | `3849` | Listen port |
| `HSM_AGENT_CHAT_HARNESS_HOST` | `127.0.0.1` | Bind address |
| `HSM_COMPANY_CONSOLE_URL` / `HSM_AGENT_CHAT_WEB_BASE` / `NEXT_URL` | `http://127.0.0.1:3050` | Next origin |
| `HSM_AGENT_CHAT_HARNESS_SESSION_DIR` | `~/.hsmii/company-os/agent-chat-harness/sessions` | Persisted JSON |
| `HSM_AGENT_CHAT_HARNESS_TIMEOUT_MS` | `600000` | Stream wait cap |

`host_model_binding` has schema `hsm.company_os.host_model_binding.v1` and carries `provider`, `model`, `effective_model`, `source`, `attestation`, and `fallback_policy`. The persisted session includes a `run_receipt` with requested/effective model, provider, source, fallback reason, usage, and cost (nullable when the provider does not report billing).

## Run

```bash
cd services/agent-chat-harness && npm install && npm run dev
```

## Related

- **`docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`** — locked stack for meta-harness + LongMemEval comparisons
- **`services/claude-harness`** — Claude Code CLI harness
- **`scripts/company-os-agent-chat-meta-harness-smoke.sh`** — Python meta-harness smoke (calls Next directly; does not require this service)


## History and worktree cleanup

Default history lives in `~/.hsmii/company-os/agent-chat-harness/sessions`, independently of
the checkout. `/health` reports the absolute resolved location and any legacy
JSON sessions in `.hsmii/agent-chat-harness-sessions`. Access to a session found only in that legacy
location fails with recovery guidance rather than silently starting over.

Stop the harness and copy missing legacy files without overwriting existing
history, then verify through the session endpoint before deleting the worktree.
`HSM_AGENT_CHAT_HARNESS_SESSION_DIR` explicitly overrides the directory; relative overrides still
resolve from startup cwd and retain their deletion risk. Files are private and
snapshot writes use atomic replacement. Malformed or mismatched snapshots fail
visibly and are preserved. No history is automatically migrated or deleted.

See [the storage contract](../../docs/company-os/DURABLE_SESSION_HISTORY.md).

# Agent-chat harness (`services/agent-chat-harness`)

Small HTTP service — **same layout as `services/claude-harness`** (`POST /run`, `GET /sessions/:id/history`, `GET /health`) — but upstream is **Company Console** **`POST /api/agent-chat-reply/stream`** (operator NDJSON), not Claude Code CLI.

**Regression quality** comes from **Next + `hsm_console` + model env**, not from this package: see **`docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`** for the locked env matrix ( **`NEXT_URL`**, **`HSM_URL`**, **`HSM_AGENT_CHAT_*`**, **`HSM_META_HARNESS_FORCE_WORKER`**, temporal flags, smoke thresholds).

## Parity with `services/claude-harness`

| | Claude harness | Agent-chat harness |
|--|----------------|---------------------|
| Default port | `3848` (`HSM_CLAUDE_HARNESS_PORT`) | **`3849`** (`HSM_AGENT_CHAT_HARNESS_PORT`) |
| `POST /run` body | `RunRequest` (`task_id`, `prompt`, …) | **`RunRequest`** / **`AgentChatRunRequest`** (`run_id`, `company_id`, `task_id`, `persona`, `message`, …) |
| Response | NDJSON **`CompletionEvent`** (translated from Claude stream-json) | **Passthrough** Console NDJSON (`phase`, `runtime`, `done`, …) |
| Session dir | `.hsmii/claude-harness-sessions` | **`.hsmii/agent-chat-harness-sessions`** |
| Runner API | `runTask()` → async generator of events | **`streamAgentChatRun()`** / **`runTask()`** → Promise when stream completes |

## API

- **`POST /run`** — JSON body: `run_id`, `company_id`, `task_id`, `persona`, `message` and/or `notes`; optional `web_base_url`, `force_worker_dispatch`, `timeout_ms`.
- **`GET /sessions/:run_id/history`** — last persisted **`SessionHistoryRecord`** (same idea as claude-harness session JSON).
- **`GET /health`** — status + resolved defaults + pointer to reference profile doc path.

## Env

| Variable | Default | Meaning |
|----------|---------|---------|
| `HSM_AGENT_CHAT_HARNESS_PORT` | `3849` | Listen port |
| `HSM_AGENT_CHAT_HARNESS_HOST` | `127.0.0.1` | Bind address |
| `HSM_COMPANY_CONSOLE_URL` / `HSM_AGENT_CHAT_WEB_BASE` / `NEXT_URL` | `http://127.0.0.1:3050` | Next origin |
| `HSM_AGENT_CHAT_HARNESS_SESSION_DIR` | `.hsmii/agent-chat-harness-sessions` | Persisted JSON |
| `HSM_AGENT_CHAT_HARNESS_TIMEOUT_MS` | `600000` | Stream wait cap |

## Run

```bash
cd services/agent-chat-harness && npm install && npm run dev
```

## Related

- **`docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`** — locked stack for meta-harness + LongMemEval comparisons
- **`services/claude-harness`** — Claude Code CLI harness
- **`scripts/company-os-agent-chat-meta-harness-smoke.sh`** — Python meta-harness smoke (calls Next directly; does not require this service)

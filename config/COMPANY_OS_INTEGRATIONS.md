# Company OS external integrations (openai/gpt-oss-120b:free)

Canonical Company OS chat model: **`openai/gpt-oss-120b:free`** via OpenRouter. Optional local Ollama lanes require an explicitly configured installed model.

| Integration | Role | HSM-II action | Env (primary) |
|-------------|------|---------------|---------------|
| **HSM native worker** | HSM-II in-process ReAct worker (`hsm_native_worker`) | **Default** one-command Company OS worker | `HSM_CONSOLE_CODE_AGENT=hsm_native_worker`, `HSM_EXECUTOR=0` |
| **rlm_repl** | Executor REPL + `tools.call` (Codex-class) | Optional console worker for repo-intel + coding | `HSM_CONSOLE_CODE_AGENT=rlm_repl`, `HSM_EXECUTOR=1` |
| **smol_code** | Meta-harness Python code agent | Scored eval / `smoke-code` only — **not** console dispatch | `HSM_META_HARNESS_EXECUTE=smol_code` |
| **OpenCode** | External coding CLI | Escalation when worker times out or no tool evidence | `HSM_OPENCODE_ESCALATION=1` |
| **codegraph** | Pre-indexed code KG | Injected into `repo-intel` prompts (fewer tool rounds) | `HSM_CODEGRAPH_URL` or `HSM_CODEGRAPH_CLI` |
| **graphjin** | Data + code graph ([GraphJin](https://github.com/dosco/graphjin)) | Optional prefix when gateway or snapshot configured | `HSM_GRAPHJIN_URL` / `HSM_GRAPHJIN_SNAPSHOT_PATH` |
| **graphify** | Company + infra KG + skills | Injected for full-company skills (`orchestrate-review`, etc.) | `HSM_GRAPHIFY_URL` |
| **Ax** | Typed DSPy programs ([ax-llm/ax](https://github.com/ax-llm/ax)) | Optional standalone eval/observation sidecar; never Company task authority | `HSM_CLAUDE_HARNESS=1`, `HSM_AX_*` |
| **osiris** | OSINT | Opt-in intel block on `osiris-intel` skill only | `HSM_OSIRIS_ENABLED=1` |

**Unified stack overview:** [`COMPANY_OS_UNIFIED_STACK.md`](./COMPANY_OS_UNIFIED_STACK.md)
**Complete Company OS truth:** [`docs/company-os/COMPLETE_COMPANY_OS.md`](../docs/company-os/COMPLETE_COMPANY_OS.md)

## Architecture

```mermaid
flowchart TB
  Console["Company Console agent-chat"]
  Repl["execute-worker rlm_repl"]
  Rlm["executor REPL + tools.call"]
  Native["execute-worker HSM native worker"]
  Smol["smol_code_turn.py meta-harness only"]
  CG["codegraph"]
  GF["graphify"]
  OC["OpenCode CLI"]
  OpenRouter["OpenRouter openai/gpt-oss-120b:free"]
  Console -->|default| Native
  Console -.->|optional repo-intel/coding lane| Repl
  Repl --> Rlm
  Native --> Rlm
  CG -.->|prefix| Console
  GF -.->|prefix| Console
  Repl --> Ollama
  Native --> Ollama
  Smol --> Rlm
  Smol --> Ollama
  Console -.->|timeout| OC
```

## rlm_repl (optional console lane)

When `HSM_CONSOLE_CODE_AGENT=rlm_repl`:

- **`repo-intel`** and coding-shaped operator turns use **`POST …/execute-worker`** with `backend=rlm_repl` only (no Next-side `smol_code_turn.py`).
- Requires **`HSM_EXECUTOR=1`** and a healthy executor (`HSM_EXECUTOR_URL`, default `http://127.0.0.1:3849`).
- Model steps use **`LlmClient` / gateway → OpenRouter `HSM_AGENT_CHAT_MODEL`** (`openai/gpt-oss-120b:free`) inside the REPL.

Legacy env `HSM_CONSOLE_CODE_AGENT=smol_code` or `code_agent` is mapped to **`rlm_repl`** in the console.

## smol_code (meta-harness only)

Console does **not** spawn `scripts/meta-harness/smol_code_turn.py`. Use for scored harness / GEPA:

```bash
bash scripts/company-os-harness.sh smoke-code
export HSM_META_HARNESS_EXECUTE=smol_code
python3 scripts/meta-harness/smol_code_turn.py --company-id … --persona eng --prompt "…" --out /tmp/turn.ndjson
```

## codegraph → repo-intel

Before a `repo-intel` dispatch, the console calls `scripts/lib/hsm_intel_context.py codegraph` and prepends a **Pre-indexed codebase** block. The REPL worker should cite that evidence instead of walking the full tree.

Configure one of:

- `HSM_CODEGRAPH_URL=http://127.0.0.1:7701` — HTTP `POST /query` with `{"query":"…","root":"…"}`
- `HSM_CODEGRAPH_CLI=codegraph` — CLI: `codegraph query --json …`
- `HSM_CODEGRAPH_SNAPSHOT_PATH=/path/to/snapshot.json` — offline JSON (`risks`, `modules`, `summary`)

Disable: `HSM_CODEGRAPH_ENABLED=0`.

## graphjin (data + code graph, optional)

When `HSM_GRAPHJIN_ENABLED=1`, console and meta-harness prepend a **Data + code graph** block from:

- `HSM_GRAPHJIN_URL` — `POST /company-context` with `{company_id, query}`
- `HSM_GRAPHJIN_GRAPHQL_URL` + `HSM_GRAPHJIN_GRAPHQL_QUERY` — optional GraphQL
- `HSM_GRAPHJIN_SNAPSHOT_PATH` — offline JSON (`summary`, `schema_hints`, `code_refs`)
- `HSM_GRAPHJIN_CLI` — CLI fallback

Skills: `HSM_GRAPHJIN_SKILLS` (default: same as `HSM_GRAPHIFY_SKILLS`). When graphjin returns content and `HSM_GRAPHJIN_SKIP_GRAPHIFY_WHEN_HIT=1`, graphify is skipped for that turn.

Disable: `HSM_GRAPHJIN_ENABLED=0` (default until a gateway is deployed).

## graphify (company-wide)

For skills in `HSM_GRAPHIFY_SKILLS` (default: `orchestrate-review`, `repo-intel`), fetch company + infra context via `HSM_GRAPHIFY_URL` (`POST /company-context`) or `HSM_GRAPHIFY_CLI`.

Disable: `HSM_GRAPHIFY_ENABLED=0`.

## OpenCode escalation

After a worker dispatch fails with **no tool evidence** or **telemetry timeout**, when `HSM_OPENCODE_ESCALATION=1`:

1. Console runs `opencode run '<bounded task>'` in the task workspace (or repo root).
2. Result is appended to the agent run summary; `meta.opencode_escalation=true`.

OpenCode does **not** replace Ollama for scored meta-harness runs.

Requires: `opencode` on `PATH`, auth configured (`opencode auth list`).

## osiris (optional)

Set `HSM_OSIRIS_ENABLED=1` and `HSM_OSIRIS_URL` for OSINT prefix on skill **`osiris-intel`** only. Not used in harness smoke.

## Quick start (OpenRouter free stack)

```bash
bash scripts/ollama-pull-chat-model.sh
set -a && source config/qwen3-ollama.env && set +a
bash scripts/company-os-up.sh
# Optional executor lane: repo-intel / coding → execute-worker rlm_repl
bash scripts/company-os-harness.sh smoke-code   # meta-harness smol_code path
```

## ReferenceAtlas

Set `HSM_REFERENCE_ATLAS_ENABLED=1` and `HSM_REFERENCE_ATLAS_URL=http://127.0.0.1:7474` to let AgentChat and Company OS fetch bounded file context and graph knowledge for each operator turn.

The integration is best-effort and fail-open: when ReferenceAtlas is not running, normal Company OS context still works. The adapter tries `/api/context`, `/context`, `/search`, and `/api/search`, accepts common response shapes such as `files`, `nodes`, `edges`, `results`, and `context`, emits a `reference_atlas_context` stream event, and adds the formatted block to worker prompts as `reference_atlas_context`.

For remote gateways, keep the default localhost restriction unless the gateway is trusted and set `HSM_REFERENCE_ATLAS_ALLOW_REMOTE=1`.

See also: **`config/COMPANY_OS_HARNESS.md`**, **`docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`**.

# Company OS Workspace And AgentChat Launch

This is the shortest path to a working Company OS workspace with AgentChat.

For a customer install, use the published installer. It installs the stack and,
on macOS arm64, the desktop only after its verified release manifest is published:

```bash
curl -fsSL https://raw.githubusercontent.com/HSM-II/company-os-install/main/install.sh | bash
```

The same installer accepts `--upgrade`, `--rollback`, `--uninstall`, and
`--purge`. Uninstall preserves Company OS data; purge explicitly removes it.

For source development, use the friendly launcher:

```bash
cd /path/to/hyper-stigmergic-morphogenesisII
bash scripts/company-os
```

The command starts or reuses the local stack, waits for both the API and AgentChat runtime to become healthy, and opens the Workspace start page.

`scripts/company-os-up.sh` remains the canonical low-level development stack
launcher. `scripts/company-os` is the human-friendly checkout wrapper; its
`install`, `upgrade`, `rollback`, `uninstall`, and `purge` verbs delegate to the
same installer contract used by the published command.

## What Starts

When defaults apply:

| Surface | URL |
|---------|-----|
| Company Console / Workspace | `http://127.0.0.1:3050/workspace/start` |
| Company OS API (`hsm_console`) | `http://127.0.0.1:3847` |
| API health | `http://127.0.0.1:3847/api/company/health` |
| AgentChat runtime health | `http://127.0.0.1:3050/api/agent-chat-runtime` |

Ports can be changed with `HSM_COMPANY_CONSOLE_PORT` and `HSM_CONSOLE_PORT`.

## Prerequisites

| Requirement | Why |
|-------------|-----|
| Rust (`cargo`, stable) | Builds and runs `hsm_console` |
| Node.js + npm | Runs the Next.js Company Console |
| Postgres for Company OS | Docker Desktop by default, or `HSM_COMPANY_OS_DATABASE_URL` for an existing database |
| Model access | Add `OPENROUTER_API_KEY` to `.env`, or configure Ollama with an installed local model |

First launch can take several minutes because Rust and Node dependencies may need to build or install.

## One Command

```bash
bash scripts/company-os
```

Equivalent short alias:

```bash
bash scripts/agentchat
```

Useful flags:

| Command | What it does |
|---------|--------------|
| `bash scripts/company-os --status` | Prints whether API health and AgentChat runtime are healthy |
| `bash scripts/company-os --stop` | Stops repo-owned Company OS listeners |
| `bash scripts/company-os --no-open` | Starts or reuses the stack without opening the browser |
| `bash scripts/company-os --force-restart` | Stops repo-owned stale listeners before launching |
| `bash scripts/company-os --smoke` | Starts or reuses the stack, then runs the live AgentChat smoke |

The launcher refuses to kill non-repo processes that happen to be using the same ports. If that happens, stop that process yourself or choose different ports.

## Normal Product Path

After launch, use `/workspace/start`:

1. Create or select a company.
2. Choose a model lane.
3. Run the proof demo.
4. Use AgentChat from the Workspace.

Use Lab Mode only when you want advanced runtime, harness, and evaluation surfaces.

## Optional Checks

```bash
curl -sfS http://127.0.0.1:3847/api/company/health
curl -sfS http://127.0.0.1:3050/api/agent-chat-runtime
bash scripts/company-os-harness.sh smoke
```

`/api/company/health` answers **503** (body still populated, `probe_ok:false`) when
Postgres is unreachable or a registered supervised worker is stale or stopped, so
`curl -f`, the compose healthcheck, and the fly probe all fail together instead of
reporting a process that cannot reach its ledger as alive. `degraded` supervision
(a worker starting or one failed tick) and a deployment with no optional workers
keep 200.

More context:

- Operator guide: `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`
- Harness guide: `config/COMPANY_OS_HARNESS.md`
- Eval/meta-harness: `docs/EVAL_AND_META_HARNESS.md`
- Product truth map: `config/company-os-truth.json`

## Optional skill selection

AgentChat has an optional, disabled-by-default Open JEV selector for choosing
one trusted Company Skill before a responding turn. Set
`HSM_AGENT_CHAT_SKILL_SELECTION_MODE=recommend` to return recommendations, or
`HSM_AGENT_CHAT_SKILL_SELECTION_MODE=auto_load` to add selected skill guidance
to the prompt. `off` is the default. Configure the local Open JEV provider as
described in [JEV_JUDGE_PROVIDER.md](./JEV_JUDGE_PROVIDER.md).

This selector is advisory: it does not add tools or authority, and if it is
unavailable AgentChat still handles the request normally.

## Block To Paste Into An LLM

```text
Task: Start HSM-II Company OS so Workspace and AgentChat are usable.
Repository: hyper-stigmergic-morphogenesisII. Clone path = REPO_ROOT.

1. cd REPO_ROOT
2. Ensure Docker Desktop is running, or set HSM_COMPANY_OS_DATABASE_URL to a reachable Company OS Postgres URL.
3. Add OPENROUTER_API_KEY to .env, or configure Ollama with an installed local model.
4. Run: bash scripts/company-os
5. Wait for the script to report Company OS AgentChat is ready.
6. Open the Workspace URL the script prints. Defaults:
   - Workspace: http://127.0.0.1:3050/workspace/start
   - API: http://127.0.0.1:3847

Use bash scripts/company-os --status for health checks.
Use bash scripts/company-os --stop to stop repo-owned local listeners.
Do not invent alternate entrypoints; scripts/company-os is the supported human-facing one-liner.
If cargo fails inside a sandbox, rerun the same command in a normal terminal with full permissions.
```

## Small Local Models

Small local models are supported, but measured performance matters. A previous 8-task meta-harness run on `qwen2.5:1.5b` through Ollama finalized 6/8 tasks correctly. The failures were vague planning prompts where the small model produced narrative text instead of structured tool calls; the verifier rejected optimistic completion.

Example local-model launch:

```bash
HSM_LLM_PROVIDER_ORDER=ollama \
DEFAULT_LLM_MODEL=qwen2.5:1.5b \
HSM_AGENT_CHAT_PROVIDER=ollama \
OLLAMA_MODEL=qwen2.5:1.5b \
bash scripts/company-os
```

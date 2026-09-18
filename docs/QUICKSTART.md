# Run your first task in 5 minutes

Get Company OS running locally, open the Workspace, and dispatch one agent task without hand-editing a dozen env vars.

## Prerequisites

- macOS or Linux
- [Docker Desktop](https://www.docker.com/products/docker-desktop/) (or local Postgres)
- Rust toolchain (`rustup`) and Node 20+ for the console UI

## 1. Install And Start

Fresh machine or no checkout:

```bash
curl -fsSL https://raw.githubusercontent.com/PermutationResearch/HSM-II/main/install.sh | bash
```

From an existing repo checkout, use the friendly launcher:

```bash
bash scripts/company-os
```

That command starts or reuses the local Company OS stack, waits for the API and AgentChat runtime, and opens `/workspace/start`.

For a fresh install, the installer:

1. Clones or updates HSM-II when needed
2. Checks Docker, Rust, Node, npm, and curl
3. Normalizes the local Company OS `.env` for Docker Postgres on **55432**
4. Starts the same stack underneath the friendly launcher

`scripts/company-os-up.sh` is still the canonical low-level stack script. Use it when you are debugging startup internals; use `bash scripts/company-os` when you just want AgentChat usable.

If no model key is present, startup can fall back to UI/API-only degraded mode. Add `OPENROUTER_API_KEY` to `.env`, or run `bash install.sh --ollama <installed-model>`, for worker chat.

## 2. Open the console

The launcher opens `http://127.0.0.1:3050/workspace/start`.

Useful commands:

```bash
bash scripts/company-os --status
bash scripts/company-os --stop
bash scripts/company-os --smoke
bash scripts/company-os-market-readiness.sh
```

`company-os-market-readiness.sh` writes one report under `runs/market-readiness/<timestamp>/report.md`. It checks live status, TypeScript, console tests, Rust library compile, red-squigglies, AgentChat endpoint behavior, and a mobile browser smoke.

## 3. Add a model (no `.env` surgery)

1. Go to **Models** in the sidebar (`/workspace/models`).
2. Paste an API key for OpenRouter, OpenAI, or Anthropic (stored in `company_credentials`).
3. Click **Test connection** — you should see `ok: true`.

Runtime provider order still respects `HSM_LLM_PROVIDER_ORDER` when set; credentials unlock BYO keys per workspace.

## 4. Create and run a task

1. **Issues** → create a task with a short specification.
2. Assign **owner_persona** to an agent (e.g. `eng-lead`).
3. From the task or operator chat, dispatch **execute-worker** — the governed
   worker path is how all Company work runs. Optionally, register a
   presence-only daemon so the machine shows up on the Runtime Dashboard
   (daemons register identity and heartbeat only; they do not check out or
   execute tasks — the `remote_daemon` execution backend is retired and the
   controller refuses it with `410 remote_daemon_execution_retired`):

```bash
export HSM_API_BASE=http://127.0.0.1:3847
export HSM_COMPANY_ID=<your-company-uuid>
export HSM_DAEMON_DEVICE_ID=<stable-device-id>
export HSM_DAEMON_AGENT_REF=eng-lead
export HSM_COMPANY_API_BEARER_TOKEN=<transport-token-from-bootstrap>
export HSM_DAEMON_CREDENTIAL="$(cargo run --quiet --bin hsm_daemon_credential -- \
  mint "$HSM_COMPANY_ID" "$HSM_DAEMON_DEVICE_ID" "$HSM_DAEMON_AGENT_REF")"
cargo run --bin hsm_daemon
```

The daemon credential is a show-once secret bound to exactly the three identity
fields passed to `mint`. Store it in your secret manager before closing the
terminal. The Company API bearer remains a separate transport credential; using
either token in the other's header fails with `401`.

4. Watch **Trace** (`/workspace/trace`) for the durable execution log (`seq`, catch-up, fork).

## 5. Check spend

Open **Costs** (`/workspace/costs`) for recorded LLM spend, 7-day burn, projected monthly, and cost-per-task.

## Troubleshooting

| Symptom | Fix |
|--------|-----|
| `401` on API calls | Set `Authorization: Bearer <HSM_COMPANY_API_BEARER_TOKEN>` |
| Daemon register `401` | Export the transport bearer and an identity-bound `HSM_DAEMON_CREDENTIAL`; mint/rotate it with `hsm_daemon_credential` and ensure company/device/agent match |
| No LLM response | Add a key on **Models** or start Ollama (`ollama serve`) |
| Postgres connection failed | `bash scripts/company_os_postgres.sh up` and check `.env` URL |

## What’s next

- Full stack: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
- Sales proof pack: `docs/company-os/AGENTCHAT_SALES_PROOF_PACK.md`
- Execution substrate (fork, controller): `docs/company-os/execution-controller.md`
- Roadmap: `docs/ROADMAP_TO_MARKET.md`

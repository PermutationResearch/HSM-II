# Run your first task in 5 minutes

Get Company OS running locally, create a workspace, and dispatch one agent task — without hand-editing a dozen env vars.

## Prerequisites

- macOS or Linux
- [Docker Desktop](https://www.docker.com/products/docker-desktop/) (or local Postgres)
- Rust toolchain (`rustup`) and Node 20+ for the console UI

## 1. Bootstrap (one command)

From the repo root:

```bash
bash scripts/bootstrap.sh
```

This script:

1. Starts Postgres via `scripts/company_os_postgres.sh` (port **55432**)
2. Writes `HSM_COMPANY_OS_DATABASE_URL`, `HSM_COMPANY_API_BEARER_TOKEN`, and `HSM_DAEMON_AUTH_TOKEN` into `.env`
3. Builds and starts `hsm_console` on **http://127.0.0.1:3847**
4. Creates a company (`slug=demo`) and prints `company_id` + console URL

Keep the printed **API token** — the console and `curl` examples need it.

## 2. Open the console

In a second terminal:

```bash
bash scripts/company-os-up.sh
```

Or only the UI:

```bash
cd web/company-console && npm install && npm run dev
```

Open the URL from bootstrap (usually `http://127.0.0.1:3050/workspace?company=<uuid>`).

## 3. Add a model (no `.env` surgery)

1. Go to **Models** in the sidebar (`/workspace/models`).
2. Paste an API key for OpenRouter, OpenAI, or Anthropic (stored in `company_credentials`).
3. Click **Test connection** — you should see `ok: true`.

Runtime provider order still respects `HSM_LLM_PROVIDER_ORDER` when set; credentials unlock BYO keys per workspace.

## 4. Create and run a task

1. **Issues** → create a task with a short specification.
2. Assign **owner_persona** to an agent (e.g. `eng-lead`).
3. From the task or operator chat, dispatch **execute-worker**, or checkout the task and run:

```bash
export HSM_API_BASE=http://127.0.0.1:3847
export HSM_COMPANY_ID=<your-company-uuid>
export HSM_DAEMON_AGENT_REF=eng-lead
export HSM_DAEMON_AUTH_TOKEN=<daemon-token-from-bootstrap>
cargo run --bin hsm_daemon
```

4. Watch **Trace** (`/workspace/trace`) for the durable execution log (`seq`, catch-up, fork).

## 5. Check spend

Open **Costs** (`/workspace/costs`) for recorded LLM spend, 7-day burn, projected monthly, and cost-per-task.

## Troubleshooting

| Symptom | Fix |
|--------|-----|
| `401` on API calls | Set `Authorization: Bearer <HSM_COMPANY_API_BEARER_TOKEN>` |
| Daemon register `401` | Export `HSM_DAEMON_AUTH_TOKEN` (same as bootstrap output) |
| No LLM response | Add a key on **Models** or start Ollama (`ollama serve`) |
| Postgres connection failed | `bash scripts/company_os_postgres.sh up` and check `.env` URL |

## What’s next

- Full stack: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
- Execution substrate (fork, controller): `docs/company-os/execution-controller.md`
- Roadmap: `docs/ROADMAP_TO_MARKET.md`

# Company OS workspace + agent-chat — launch guide

This is the **shortest path** to a working **workspace UI + operator agent-chat** (Next routes calling `hsm_console` + worker execution). The repo already ships a single orchestration script.

For a broader **Paperclip-style** narrative (what HSM-II is, how Company OS maps to a control plane, how agent-chat executes work), see **`HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`** in this folder.

For the consolidated source of truth (core vs optional vs gap), see **`COMPLETE_COMPANY_OS.md`** and **`config/company-os-truth.json`**.

---

## Prerequisites (once per machine)

| Requirement | Why |
|-------------|-----|
| **Rust** (`cargo`, stable) | Builds and runs `hsm_console` |
| **Node.js + npm** | Runs `web/company-console` (Next.js) |
| **Postgres for Company OS** | One of: **Docker Desktop** (default), **reachable `HSM_COMPANY_OS_DATABASE_URL`**, or local bootstrap — see `scripts/company-os-up.sh` header |
| **Ollama + local chat model** | Default agent-chat path is local: run `bash scripts/ollama-pull-chat-model.sh` once, or set `OLLAMA_MODEL` / `HSM_AGENT_CHAT_MODEL` to an installed model |
| **Repo-root `.env`** | Optional for the default local path. Add `OPENROUTER_API_KEY` / `HSM_OPENROUTER_API_KEY` only when opting into `HSM_AGENT_CHAT_PROVIDER=openrouter` |

First launch can take several minutes (`cargo build`, `npm install`).

Default startup is intentionally self-contained:

- `HSM_AGENT_CHAT_PROVIDER=ollama`
- `HSM_EXECUTE_WORKER_BACKEND=native_hermes` (`native_hermes` is the historical backend token for the HSM-II native ReAct worker; it does **not** require an external Hermes runtime)
- `HSM_CLAUDE_HARNESS=0`
- `HSM_EXECUTOR=0`
- `HSM_OPENCODE_ESCALATION=0`

On localhost, the Company Console starts with **Power Mode visible and enabled**. Its top-right
control exposes the safe advanced product surfaces: snapshots, promotion experiments, GEPA,
dynamic plans, trace routing, ColGREP, and runtime mesh status. Execution-changing lanes such as
RLM REPL, Ralph refinement, browser snapshots, and cloud/provider services remain explicitly
opt-in and show their configured/off/missing-provider state in **Workspace → Runtime**.

---

## One command (from repository root)

```bash
cd /path/to/hyper-stigmergic-morphogenesisII
bash scripts/company-os-up.sh
```

Leave it running. **Ctrl+C** stops Next and `hsm_console`; the Docker Postgres container is **left up** by design (data kept). To tear down DB: `bash scripts/company_os_postgres.sh down` (if you use that compose flow).

### URLs when defaults apply

| Service | URL |
|---------|-----|
| **Company console (workspace + agent-chat UI)** | http://127.0.0.1:3050 |
| **Company OS HTTP API (`hsm_console`)** | http://127.0.0.1:3847 |

Ports: `HSM_COMPANY_CONSOLE_PORT` / `HSM_CONSOLE_PORT` override defaults **3050** / **3847**.

After the console opens, use the top-right **Power** control to inspect or narrow the advanced
surface set. Missing optional services degrade to status badges and setup hints; they do not block
the Postgres + native worker spine.

---

## Optional checks

- API health: `curl -sfS http://127.0.0.1:3847/api/company/health`
- **Harness smoke (stack + eval, recommended):** `bash scripts/company-os-harness.sh smoke` — see **`config/COMPANY_OS_HARNESS.md`**.
- Meta-harness only (stack already up): `bash scripts/company-os-agent-chat-meta-harness-smoke.sh`, or `python3 scripts/meta-harness/meta_harness.py --paper-smoke`.
  In restricted sandboxes, harness data may land under **`<repo>/.meta-harness/`** or set **`HSM_META_HARNESS_DATA_DIR`**.

More eval context: **`docs/EVAL_AND_META_HARNESS.md`** (Company OS Python meta-harness section).

---

## Block to paste into an LLM (operator: bring up stack)

Use this when you want the model to **know the canonical steps** without guessing ports or scripts.

```
Task: Start HSM-II Company OS so the workspace and operator agent-chat work.

Repository: hyper-stigmergic-morphogenesisII (clone path = REPO_ROOT).

Do this in order:
1) cd REPO_ROOT
2) Ensure Postgres: either Docker Desktop is running (script starts compose), OR set HSM_COMPANY_OS_DATABASE_URL to a reachable Company OS Postgres URL and HSM_COMPANY_OS_SKIP_DOCKER=1 before step 3.
3) Ensure Ollama has a local chat model: bash scripts/ollama-pull-chat-model.sh
4) Run: bash scripts/company-os-up.sh
5) Wait until the script reports hsm_console healthy and Next dev listening.
6) Tell the user to open http://127.0.0.1:3050 (workspace + chat). API is http://127.0.0.1:3847 unless ports were overridden.

Do not invent alternate entrypoints; this script is the supported one-liner. Do not require Hermes, Claude, OpenCode, or OpenRouter unless the operator explicitly opts into those sidecars/providers. If cargo fails inside a sandbox, rerun the same command in a normal terminal with full permissions.
```

Adjust **`REPO_ROOT`** to the user’s actual clone path when pasting.

## Demo: small local models in agent-chat

**Small local models — measured, not claimed.**

Latest 8-task meta-harness run on `qwen2.5:1.5b` (Ollama, fully air-gapped):

| Metric | Value |
|--------|------:|
| Tasks finalized correctly | **6 / 8** (75%) |
| Mean task score | 0.812 |
| Mean tool calls / successful task | 5.8 |
| Mean latency / task | 82 s |

Both failures (`eng_repo_intel`, `coord_priorities`) had the same root cause: the
1.5B model produced narrative text instead of structured tool calls on
open-ended planning prompts. The separate-verifier gate caught both with HTTP 409
("refusing optimistic completion") — exactly the governance behavior we want.

**Honest positioning:** "75% of tasks finalize correctly on a 1.5B local model
with zero cloud spend; the remaining 25% — vague planning prompts — route to a
frontier model. Hybrid routing, not '1.5B is magic'."

To reproduce:

1. Start stack with Ollama: `HSM_LLM_PROVIDER_ORDER=ollama DEFAULT_LLM_MODEL=qwen2.5:1.5b HSM_AGENT_CHAT_PROVIDER=ollama OLLAMA_MODEL=qwen2.5:1.5b bash scripts/company-os-up.sh`
2. Open agent-chat — the **Small-model mode** strip shows worker model + parameter size (`GET /api/agent-chat-runtime`).
3. Full 8-task eval: `python scripts/meta-harness/meta_harness.py --tasks 8 --company-id <uuid>` (~15 min on a M-series Mac).
4. Quick smoke (3 tasks): `bash scripts/company-os-harness.sh smoke`.

The UI strip reads the same worker model as `hsm_console` (`OLLAMA_MODEL` on the API process).

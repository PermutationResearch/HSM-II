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
| **OpenRouter API key** | Default agent-chat uses a free OpenRouter model. Export `OPENROUTER_API_KEY`, or explicitly select Ollama with an installed local model. |
| **Repo-root `.env`** | Recommended place for `OPENROUTER_API_KEY`. It is gitignored. |

First launch can take several minutes (`cargo build`, `npm ci`).

Default startup is intentionally product-first:

- Company Console on `http://127.0.0.1:3050`
- Company OS API on `http://127.0.0.1:3847`
- Postgres-backed workspace state
- OpenRouter worker chat when `OPENROUTER_API_KEY` is present
- Ollama worker chat when you choose an installed local model
- UI/API-only inspection mode when no model is configured

On localhost, the Company Console starts with beginner surfaces first. The top-right **Lab Mode**
control exposes advanced surfaces for snapshots, promotion experiments, GEPA, dynamic plans, trace
routing, ColGREP, and runtime mesh status. Execution-changing lab lanes remain explicitly opt-in
and show their configured/off/missing-provider state in **Workspace → System health**.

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

After the console opens, use **Start** (`/workspace/start`) for the product path: create a company,
choose a model, and run the proof demo. Use the top-right **Lab Mode** control only when you want
advanced runtime and evaluation surfaces. Missing optional services degrade to status badges and
setup hints; they do not block the Postgres + worker spine.

For UI/API-only inspection without a provider credential, explicitly set
`HSM_COMPANY_OS_ALLOW_DEGRADED=1`. Startup otherwise fails early instead of presenting a
healthy-looking console whose worker cannot execute.

---

## Optional checks

- API health: `curl -sfS http://127.0.0.1:3847/api/company/health`
- **Harness smoke (stack + eval, recommended):** `bash scripts/company-os-harness.sh smoke` — see **`config/COMPANY_OS_HARNESS.md`**.
- Meta-harness only (stack already up): `bash scripts/company-os-agent-chat-meta-harness-smoke.sh`, or `python3 scripts/meta-harness/meta_harness.py --paper-smoke`.
  In restricted sandboxes, harness data may land under **`<repo>/.meta-harness/`** or set **`HSM_META_HARNESS_DATA_DIR`**.

More eval context: **`docs/EVAL_AND_META_HARNESS.md`** (Company OS Python meta-harness section).

For UI verification in Codex, use the in-app browser harness contract in
**`docs/company-os/BROWSER_HARNESS.md`** (`agent.browsers.get("iab")`, snapshot-first locator
discipline, and the `/workspace/start` golden-path smoke).

---

## Block to paste into an LLM (operator: bring up stack)

Use this when you want the model to **know the canonical steps** without guessing ports or scripts.

```
Task: Start HSM-II Company OS so the workspace and operator agent-chat work.

Repository: hyper-stigmergic-morphogenesisII (clone path = REPO_ROOT).

Do this in order:
1) cd REPO_ROOT
2) Ensure Postgres: either Docker Desktop is running (script starts compose), OR set HSM_COMPANY_OS_DATABASE_URL to a reachable Company OS Postgres URL and HSM_COMPANY_OS_SKIP_DOCKER=1 before step 3.
3) Export OPENROUTER_API_KEY, or explicitly configure Ollama with an installed local model.
4) Run: bash scripts/company-os-up.sh
5) Wait until the script reports hsm_console healthy and Next dev listening.
6) Tell the user to open http://127.0.0.1:3050 (workspace + chat). API is http://127.0.0.1:3847 unless ports were overridden.

Do not invent alternate entrypoints; this script is the supported one-liner. Do not require Hermes, Claude, OpenCode, or optional sidecars. If cargo fails inside a sandbox, rerun the same command in a normal terminal with full permissions.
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

# Company OS workspace + agent-chat — launch guide

This is the **shortest path** to a working **workspace UI + operator agent-chat** (Next routes calling `hsm_console` + worker execution). The repo already ships a single orchestration script.

For a broader **Paperclip-style** narrative (what HSM-II is, how Company OS maps to a control plane, how agent-chat executes work), see **`HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`** in this folder.

---

## Prerequisites (once per machine)

| Requirement | Why |
|-------------|-----|
| **Rust** (`cargo`, stable) | Builds and runs `hsm_console` |
| **Node.js + npm** | Runs `web/company-console` (Next.js) |
| **Postgres for Company OS** | One of: **Docker Desktop** (default), **reachable `HSM_COMPANY_OS_DATABASE_URL`**, or local bootstrap — see `scripts/company-os-up.sh` header |
| **Repo-root `.env`** | At minimum **`OPENROUTER_API_KEY`** or **`HSM_OPENROUTER_API_KEY`** for the default OpenRouter agent-chat path (script loads `.env`). For Ollama-only, see env vars in `scripts/company-os-up.sh` (`HSM_AGENT_CHAT_PROVIDER=ollama`, etc.) |

First launch can take several minutes (`cargo build`, `npm install`).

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

---

## Optional checks

- API health: `curl -sfS http://127.0.0.1:3847/api/company/health`
- Python meta-harness (needs Next + API up):
  `bash scripts/company-os-agent-chat-meta-harness-smoke.sh` (default **3** tasks), or
  `python3 scripts/meta-harness/meta_harness.py --tasks 3`, or `--single-turn` for one task only.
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
3) Ensure REPO_ROOT/.env exists with OPENROUTER_API_KEY=... (or HSM_OPENROUTER_API_KEY) unless the user chose Ollama; then follow scripts/company-os-up.sh header for HSM_AGENT_CHAT_PROVIDER=ollama.
4) Run: bash scripts/company-os-up.sh
5) Wait until the script reports hsm_console healthy and Next dev listening.
6) Tell the user to open http://127.0.0.1:3050 (workspace + chat). API is http://127.0.0.1:3847 unless ports were overridden.

Do not invent alternate entrypoints; this script is the supported one-liner. If cargo fails inside a sandbox, rerun the same command in a normal terminal with full permissions.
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
4. Quick smoke (3 tasks, ~5 min): `bash scripts/company-os-agent-chat-meta-harness-smoke.sh`.

The UI strip reads the same worker model as `hsm_console` (`OLLAMA_MODEL` on the API process).


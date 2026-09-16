# Legacy `personal_agent` runtime

**Status:** research and development reference only. This is **not an
onboarding path**, it is not part of the supported product runtime
(`hsm_console` + Company Console + PostgreSQL), and nothing below is covered by
the Company OS release gate. Product onboarding lives in
[QUICKSTART.md](QUICKSTART.md); this page preserves the older README
instructions so they stay findable without competing with it.

Moved out of `README.md` on 2026-09-15 during the platform-grade review
(`docs/company-os/PLATFORM_GRADE_REVIEW_2026-09-15.md`, finding PGR-010).

---

## Quick Start

### Prerequisites

- **Rust** — `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`
- **PostgreSQL** — for Company OS (the personal agent runs without it)
- An LLM: **Ollama** (local/free), **Anthropic Claude**, or **OpenAI GPT-4**

### Option A: Local with Ollama (no API key needed)

```bash
ollama pull llama3.2

git clone https://github.com/PermutationResearch/HSM-II.git
cd HSM-II
cargo run --bin personal_agent -- bootstrap
cargo run --bin personal_agent -- start
```

### Option B: Claude

```bash
git clone https://github.com/PermutationResearch/HSM-II.git
cd HSM-II
cargo run --bin personal_agent -- bootstrap
export ANTHROPIC_API_KEY="sk-ant-..."
cargo run --bin personal_agent -- start
```

### Option C: GPT-4 / OpenAI-compatible

```bash
git clone https://github.com/PermutationResearch/HSM-II.git
cd HSM-II
cargo run --bin personal_agent -- bootstrap
export OPENAI_API_KEY="sk-..."
cargo run --bin personal_agent -- start
```

The agent listens on **port 3000** (REST API) and **port 3847** (Company OS console API) by default.

---

## Company OS Console

The console API is embedded in `personal_agent`. Set `NEXT_PUBLIC_API_BASE=http://127.0.0.1:3847` to connect the web console.

**Core endpoints:**

| Endpoint | What it returns |
|----------|----------------|
| `GET /api/company/companies` | All companies with status |
| `GET /api/company/companies/:id/ops/overview` | Full ops snapshot: goals, tasks, budgets, heartbeats, spend, audit, governance |
| `POST /api/company/companies/:id/import-pack` | Load a company pack (triggers auto-fetch from upstream) |
| `GET /api/company/companies/:id/tasks` | Task list with lifecycle state |
| `POST /api/company/companies/:id/tasks/:tid/checkout` | Assign DRI and lock task for execution |

The `/ops/overview` endpoint is also the **context recovery surface** — when an agent loses session state, it re-enters by calling this endpoint before doing anything else. Context lives in Postgres, not in agent memory.

---

## Using Telegram (optional)

Telegram is one way to send signals into the loop — not the main interface.

1. Get a bot token from [@BotFather](https://t.me/BotFather)
2. Start the agent with the token:

```bash
TELEGRAM_TOKEN="your-token" cargo run --bin personal_agent -- start --telegram --daemon
```

Useful bot commands once running:

| Command | Effect |
|---------|--------|
| `/ralph <task>` | Code generation with worker-reviewer loop |
| `/rlm <text>` | Process large documents |
| `/model list` | Show available LLM models |
| `/tool list` | List all 60+ available tools |

---

## LLM Providers & Failover

| Provider | Models | Key variable |
|----------|--------|-------------|
| **Ollama** | Any local model (Llama, Mistral, Qwen…) | `OLLAMA_HOST`, `OLLAMA_PORT` |
| **Anthropic** | Claude 3.5 Sonnet, Claude 3 Opus | `ANTHROPIC_API_KEY` |
| **OpenAI** | GPT-4o, GPT-4o-mini | `OPENAI_API_KEY` |
| **OpenRouter** | Qwen3 Coder (free tier) | `OPENROUTER_API_KEY` |
| **Any compatible** | Groq, Together, Mistral… | `OPENAI_BASE_URL` |

If one provider fails, the system automatically tries the next. No single point of failure.


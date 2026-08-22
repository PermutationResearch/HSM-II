# Company OS unified stack (OpenRouter free)

One local profile wires **GraphJin-style data+code intel**, **graphify/codegraph KGs**, **Ax typed programs**, and **Company OS tools** — all on **`openai/gpt-oss-120b:free`** via OpenRouter.

Canonical model: **OpenRouter `openai/gpt-oss-120b:free`**
Canonical harness: **`bash scripts/company-os-harness.sh smoke`**
Integrations detail: **`config/COMPANY_OS_INTEGRATIONS.md`**

---

## Stack map (HSM-II ↔ OpenNeko)

| Layer | OpenNeko | HSM-II (this repo) |
|-------|----------|-------------------|
| **Chat / worker** | Local LLM | **OpenRouter `openai/gpt-oss-120b:free`** — rlm_repl worker, thin harness; smol_code meta-harness only |
| **Data graph** | GraphJin | Optional **`HSM_GRAPHJIN_*`** + company **`graphify`** |
| **Code graph** | GraphJin CodeSQL | **`codegraph`** prefix on `repo-intel` |
| **AI programs** | Ax | **`claude-harness` `POST /run-ax`** (`HSM_AX_MODEL=openai/gpt-oss-120b:free`) |
| **Ledger / tools** | Connectors + rules | **Postgres Company OS** + `company_*` / `rlm-tools` |
| **Escalation** | Auto-actions | **OpenCode** when worker lacks evidence |

```mermaid
flowchart TB
  Op["Operator / meta-harness"]
  Next["Company Console"]
  Intel["hsm_intel_context.py\n codegraph · graphjin · graphify"]
  Worker["hsm_native_worker or rlm_repl"]
  OpenRouter["OpenRouter openai/gpt-oss-120b:free"]
  Tools["hsm_console rlm-tools + company_*"]
  Ax["claude-harness /run-ax"]
  GJ["GraphJin gateway optional"]
  Op --> Next
  Next --> Intel
  Intel --> GJ
  Intel --> Worker
  Worker --> OpenRouter
  Worker --> Tools
  Next -.-> Ax
  Ax --> OpenRouter
```

---

## Run (one command)

```bash
bash scripts/company-os-harness.sh smoke
```

This starts **hsm_console + Next**, runs the native ReAct worker on OpenRouter **`openai/gpt-oss-120b:free`**, and requires the persisted artifact grade to pass.

Console-only (no meta-harness):

```bash
bash scripts/company-os-up.sh
curl -s http://127.0.0.1:3050/api/agent-chat-runtime | jq .
```

Expect `unifiedStack` like: `openai/gpt-oss-120b:free · rlm_repl · intel: codegraph+graphify · Ax /run-ax`.

---

## Intel layers

All layers assemble via **`scripts/lib/hsm_intel_context.py prefix`** (console rlm_repl + meta-harness smol_code).

| Env | Default | Role |
|-----|---------|------|
| `HSM_CODEGRAPH_*` | on | Repo KG / snapshot before `repo-intel` |
| `HSM_GRAPHJIN_ENABLED` | `0` | GraphJin gateway when deployed |
| `HSM_GRAPHJIN_URL` | — | `POST …/company-context` |
| `HSM_GRAPHJIN_SNAPSHOT_PATH` | — | Offline JSON (`summary`, `schema_hints`, `code_refs`) |
| `HSM_GRAPHIFY_*` | on | Company + infra KG (skipped when graphjin hits, if `HSM_GRAPHJIN_SKIP_GRAPHIFY_WHEN_HIT=1`) |
| `HSM_OSIRIS_*` | off | OSINT on `osiris-intel` only |

Enable GraphJin when a gateway is running:

```bash
export HSM_GRAPHJIN_ENABLED=1
export HSM_GRAPHJIN_URL=http://127.0.0.1:7703
```

---

## Ax on the same model

```bash
export HSM_CLAUDE_HARNESS=1          # set in qwen3-ollama.env
export HSM_AX_PROVIDER=openrouter
export HSM_AX_MODEL=openai/gpt-oss-120b:free
curl -s http://127.0.0.1:3848/health
```

Typed demo turn (not meta-harness KPI):

```bash
bash scripts/company-os-meta-harness-ax.sh
```

Scored path remains **meta-harness smol_code** (console → execute-worker rlm_repl) with `company_*` tools — see **`config/COMPANY_OS_HARNESS.md`**.

---

## GraphJin vision alignment

[GraphJin VISION](https://github.com/dosco/graphjin/blob/master/VISION.md) describes a governed **data + code** graph. HSM-II implements that pattern as:

- **Ledger** — canonical Company OS Postgres graph
- **Intel prefixes** — graphjin / graphify / codegraph injected before worker dispatch
- **Tools** — evidence-gated mutations via `company_*`
- **Ax** — typed signatures + GEPA on the optional sidecar

When GraphJin is not deployed, **graphify + codegraph** still provide KG-style context on **`openai/gpt-oss-120b:free`**.

# Power Mode — Company OS console

One-click **Power Mode** in the Next.js workspace console unlocks safe advanced surfaces without turning on costly provider lanes by default.

## Quick start

1. Start Company OS: `bash scripts/company-os-up.sh` (from repo root).
2. Open the workspace console (typically `http://localhost:3000/workspace/dashboard`).
3. Toggle **Power** in the top-right header (defaults **on** on `localhost`, **off** elsewhere).
4. Use the **Power Mode** section under **Tools** in the sidebar:
   - **Snapshots** — list, capture, replay
   - **Promotions** — experiment list, promote / rollback
   - **GEPA** — optimizer bridge (graceful when service missing)
   - **Dyn plans** — workflow plan builder + run-as-task
   - **Settings** — per-feature toggles and Ralph iterations

## What Power Mode does (console)

| When enabled | Behavior |
|--------------|----------|
| Nav + pages | Shows Power surfaces in sidebar and `/workspace/settings` |
| Cookie `hsm_power_mode` | Worker dispatch reads Ralph iterations + RLM REPL backend preference |
| localStorage | Persists feature map across sessions |
| Banner | Reminds that OpenRouter / Ax / SGLang still need explicit env |

Power Mode does **not** set server env vars. It makes existing APIs visible and nudges worker dispatch via cookie.

## Safe defaults (recommended)

These work with zero extra env when Postgres + `hsm_console` are up:

| Piece | Default with Power Mode |
|-------|-------------------------|
| Snapshots | Always on (API + UI) |
| Trace router | On in UI; basic routing without trained model |
| Promotion experiments | UI over existing registry |
| Dynamic workflow plans | Plan builder + memory + task spawn |
| RLM REPL | Cookie prefers `rlm_repl` backend when feature enabled |
| Ralph loop | Visible; default 2 iterations on localhost when enabled |

## Graceful degradation

| Service | If missing |
|---------|------------|
| `HSM_GEPA_SERVICE_URL` | GEPA page shows setup banner; offline script: `scripts/meta-harness/gepa_task_prompt_optimizer.py` |
| `HSM_BROWSER_SHIM_URL` | Browser snapshots feature shows runtime lane `off` on **Runtime** page |
| OpenRouter / chat backend | Operator chat still works with Ollama when configured |
| Migrations | Snapshot/promotion pages 404 or error until `20260603120000__snapshot_service_and_promotion_registry.sql` applied |

## Explicitly opt-in (never auto-enabled by Power Mode)

Keep these behind env / operator choice — cost, provider, or sacred-loop risk:

- `OPENROUTER_API_KEY` / BaseLayer / Claude-Ax / Nemotron SGLang lanes
- `HSM_ASUPERSYNC_RUNTIME=1` (experimental coding-worker cancellation/drain adapter with Company OS-owned append-only lifecycle replay; requires an `asupersync-runtime` feature build and does not change the default runtime)
- In-process PyO3 GEPA (HTTP service is the default boundary)
- Any lane that can spend arbitrary tokens or money

## Full power stack (single reference)

After Power Mode UI, for **maximum** capability apply migrations and optional services:

```bash
# Core
bash scripts/company-os-up.sh

# Sacred loop proof (Postgres required)
bash scripts/company-os-sacred-loops.sh

# Agent-chat harness smoke
bash scripts/company-os-harness.sh smoke

# Optional lanes (explicit)
export HSM_GEPA_SERVICE_URL=http://127.0.0.1:8765   # GEPA HTTP service
export HSM_BROWSER_SHIM_URL=http://127.0.0.1:...    # browser snapshots
export HSM_CLAUDE_HARNESS_URL=http://127.0.0.1:3848 # Ax gate
# OpenRouter / Ollama — see config/OLLAMA_AGENT_CHAT.md
```

Truth manifest (capabilities vs wiring): `config/company-os-truth.json`
Canonical product path: `docs/company-os/CANONICAL_PRODUCT_PATH.md`
Rustler / BEAM decision (console is control plane): `docs/company-os/rustler-nif-surface-and-beam-decision.md`

## Implementation map

| Console | Backend |
|---------|---------|
| `app/lib/power-mode.ts` | localStorage + nav gating |
| `app/context/PowerModeContext.tsx` | React state + cookie sync |
| `app/components/console/PowerModeControl.tsx` | Header toggle + banner |
| `app/lib/power-features-client.ts` | Fetch wrappers |
| `app/lib/power-mode-server.ts` | Cookie parse + harness merge |
| `/workspace/snapshots` | `snapshot_service` routes |
| `/workspace/promotion` | `promotion_registry` routes |
| `/workspace/gepa` | `gepa_service` route |
| `/workspace/dynamic-plans` | memory `workflow_plan` + task create |

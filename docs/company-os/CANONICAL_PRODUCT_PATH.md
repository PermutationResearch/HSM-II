# Canonical Company OS product path

This document labels the **supported product spine** vs legacy/research surfaces (Phase 6).

## Canonical path (use for production work)

| Layer | Path |
|-------|------|
| Customer desktop | `external/company-os-desktop/apps/gpuix/` (GPUiX; release program in progress) |
| HTTP API | `src/bin/hsm_console.rs` → `src/company_os/` |
| Database | `migrations/` (Postgres via `HSM_COMPANY_OS_DATABASE_URL`) |
| Internal/admin web UI | `web/company-console/` |
| One-command up | `bash scripts/company-os-up.sh` |
| Sacred loop tests | `bash scripts/company-os-sacred-loops.sh` |
| Eval → runtime promotion | `scripts/meta-harness/company_os_promote_runtime_policy.py` |

## Closed loops (proof targets)

1. **Agent-chat task** — task row + worker execution (`agent-chat-e2e.test.mjs` live suite)
2. **Memory roundtrip** — `memory_arbitrator` write → search/llm-context with provenance
3. **Eval policy activation** — delta → verify → review → activate → worker policy JSON applied
4. **Trace skill promotion** — three matching successful tasks → exact rerun →
   attributable regression eval → verifier approval → `company_skills` (see
   [HITL and skill-promotion moat contract](HITL_AND_SKILL_PROMOTION_MOAT_CONTRACT.md))
5. **DB insight → task** — db-preview promote → scheduled checks → anomaly → task + governance

## Legacy / research (do not treat as product defaults)

| Surface | Label |
|---------|--------|
| `src/main.rs` (TUI mega-binary) | Legacy runtime |
| `web_interface/viz/` (HSM-II Studio) | **Retired UI** — inert notice only; do not add product capabilities |
| `src/bin/hypergraphd.rs` | Legacy/internal diagnostics API only; no supported operator UI |
| Top-level `web/` (non company-console) | Legacy dashboard |
| `best_config.json` without RuntimePolicyDelta | Eval artifact only — see `docs/EVAL_AND_META_HARNESS.md` |
| `HSM_COMPANY_OS_HARNESS_POLICY_PATH` file policy | **Fallback only** — agent-chat prefers `runtime_policy_versions` via `/runtime-policy/active`; file path for local/dev when DB policy is unset |
| Eval harness refiner steps marked “not implemented” | Research — `docs/company-os/continual-harness-implementation-plan.md` |
| Binary upload in company-console | Not implemented — `AgentWorkspacePanel.tsx` |
| `web/company-console-desktop/` | Non-canonical Electron development shell; never a customer fallback |
| `external/company-os-desktop/crates/ui/` | Raw-GPUI migration donor; retire after GPUiX parity |

The desktop decision and fail-closed release inventory live in
[ADR 0001](adr/0001-canonical-self-serve-desktop.md) and
[`supported-capabilities.json`](supported-capabilities.json). A capability is
not release-supported merely because it exists in the web Console or old
raw-GPUI shell.

## Operator checklist

```bash
# Proof suite (Postgres required)
bash scripts/company-os-sacred-loops.sh

# Promote eval winner to governance inbox
python3 scripts/meta-harness/company_os_promote_runtime_policy.py \
  --company-id "$HSM_COMPANY_ID" \
  --best-config runs/run_*/best_config.json \
  --post
```

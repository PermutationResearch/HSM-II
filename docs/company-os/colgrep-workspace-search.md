# ColGREP workspace code search

[ColGREP](https://github.com/lightonai/next-plaid/tree/main/colgrep) adds **local** semantic + hybrid code search (tree-sitter units, ColBERT MaxSim, FTS5 trigram RRF). Company OS integrates it as an **optional** bridge over each company's `hsmii_home` — we do not ship the ColBERT index inside HSM-II.

## When to use what

| Need | Tool / path |
|------|-------------|
| Meaning-based code location ("where is retry logic?") | `workspace_colgrep` |
| Exact substring / regex in files | `grep` |
| Uploaded PDFs, playbooks, notebook sources | `company_memory_search` |
| SQL / schema | `company_schema_search` |

## Enable

1. Install ColGREP (macOS): `brew install lightonai/tap/colgrep`
2. In `.env` or `config/qwen3-ollama.env`:

```bash
HSM_COLGREP_ENABLED=1
# HSM_COLGREP_BIN=colgrep   # optional override
```

3. Restart `hsm_console` and agent-chat stack (`bash scripts/company-os-up.sh`).

## First-time index

```bash
# Company id from console or API
export COMPANY_ID=<uuid>
export HSM_CONSOLE_URL=http://127.0.0.1:3847

curl -sS -X POST "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"action":"init"}' | jq .
```

Or: `bash scripts/colgrep-company-workspace.sh init "$COMPANY_ID"`

`init` can take several minutes on large repos (runs `colgrep init -y` inside `hsmii_home`).

## Search (HTTP)

```bash
curl -sS -X POST "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"query":"runtime policy activation","k":10,"include":"*.rs"}' | jq .
```

Regex + semantic hybrid:

```bash
curl -sS -X POST ... -d '{"pattern":"async fn","query":"error handling","include":"*.rs"}'
```

## Agent tool

- **Name:** `workspace_colgrep`
- **Actions:** `search` (default), `init`, `status`
- Registered in the global tool registry and `company_tools_batch`.

Skill playbook: `skills/colgrep-company-os/SKILL.md`.

## Status

```bash
curl -sS "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" | jq .
# { "enabled": true, "available": true, "bin": "colgrep" }
```

## Privacy

ColGREP runs **on the machine hosting `hsm_console`**. Code stays local to that host (see upstream [PRIVACY.md](https://github.com/lightonai/next-plaid/blob/main/colgrep/PRIVACY.md)). Do not enable on shared hosts without reviewing index storage under `~/Library/Application Support/colgrep/indices/` (macOS).

## Not in this integration (upstream only)

- One-shot `colgrep --install-claude-code` hooks (use Hermes/skill instead)
- Built-in LateOn model download on first run (handled by colgrep binary)
- Full 25-language AST pipeline reimplemented in Rust (delegated to colgrep)

Future: wire top hits into `context_map` proposals or trace-router features.

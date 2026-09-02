---
name: colgrep-company-os
description: >-
  Semantic and hybrid workspace search over the company workspace (hsmii_home) via zvec-grep
  or ColGREP selected by Company OS.
  Use when the operator or task needs "where is X implemented", cross-file behavior by meaning,
  or ranked code units — not for exact literals (use grep) or ingested PDFs (use company_memory_search).
---

# Workspace search — Company OS

## Preconditions

1. Company has `hsmii_home` set.
2. `GET /api/company/companies/{company_id}/workspace/colgrep` reports
   `available: true`.
3. With the default `HSM_WORKSPACE_SEARCH_BACKEND=auto`, install `zg` on the
   `hsm_console` host:

   ```bash
   npm install --global @zvec/zvec-grep@0.2.1
   ```

   Node.js 22+ and a local `ZVEC_GREP_EMBEDDING` model are required for a new
   zvec index. Set `HSM_ZVEC_GREP_ENABLED=0` and enable ColGREP instead if the
   legacy backend is preferred.

The status response identifies `configured_backend`, `selected_backend`,
`backends`, and `selection_error` in addition to the historical fields.

## Workflow

### 1. Index (once per repo or after large pulls)

```
workspace_colgrep(action="init")
```

Or HTTP `POST …/workspace/colgrep` with `{"action":"init"}`.

### 2. Search

```
workspace_colgrep(
  query="memory arbitrator write path",
  k=12,
  include="src/**/*.rs"
)
```

For semantic-only zvec retrieval:

```
workspace_colgrep(query="where are refusal receipts recorded?", semantic_only=true, k=8)
```

`path` scopes to an existing relative subdirectory. zvec maps `include` and
`path` to bounded globs. `pattern` and `code_only` are ColGREP-only and are
rejected explicitly when zvec is selected; select
`HSM_WORKSPACE_SEARCH_BACKEND=colgrep` when those fields are required.

### 3. Read cited files

Use `read` / `grep` on paths returned in JSON `results[].unit.file`. zvec also
keeps the complete agent-Markdown response in `raw_output` for evidence and
format-drift diagnosis.

## Tool choice

| Question | Tool |
|----------|------|
| "Find auth middleware" (meaning) | `workspace_colgrep` |
| Exact string `HSM_PEEK_CONTEXT_MAP` | `grep` |
| PDF / notebook source | `company_memory_search` |
| Postgres table columns | `company_schema_search` |

## Errors

- `no workspace search backend is available` → install `zg`, or enable and install ColGREP.
- `zvec-grep is disabled` → set `HSM_ZVEC_GREP_ENABLED=1`, then restart console.
- `zvec-grep binary not found` → install the pinned CLI on the console host or set `HSM_ZVEC_GREP_BIN`.
- `ColGREP is disabled` → set `HSM_COLGREP_ENABLED=1` when that backend is selected.
- `colgrep binary not found` → install the ColGREP CLI on the console host.
- `hsmii_home is not a directory` → fix company record home path.

## Reference

`docs/company-os/colgrep-workspace-search.md`

---
name: colgrep-company-os
description: >-
  Semantic and hybrid code search over the company workspace (hsmii_home) via ColGREP.
  Use when the operator or task needs "where is X implemented", cross-file behavior by meaning,
  or ranked code units — not for exact literals (use grep) or ingested PDFs (use company_memory_search).
  Requires HSM_COLGREP_ENABLED=1 and colgrep on the console host.
---

# ColGREP — Company OS workspace search

## Preconditions

1. `HSM_COLGREP_ENABLED=1` on `hsm_console`
2. `colgrep` on PATH (`brew install lightonai/tap/colgrep`)
3. Company has `hsmii_home` set

Check: `GET /api/company/companies/{company_id}/workspace/colgrep` → `available: true`.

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

Optional regex narrow:

```
workspace_colgrep(
  pattern="MemoryWriteRequest",
  query="context map promotion",
  include="*.rs"
)
```

### 3. Read cited files

Use `read` / `grep` on paths returned in JSON `results[].unit.file` (or stdout paths).

## Tool choice

| Question | Tool |
|----------|------|
| "Find auth middleware" (meaning) | `workspace_colgrep` |
| Exact string `HSM_PEEK_CONTEXT_MAP` | `grep` |
| PDF / notebook source | `company_memory_search` |
| Postgres table columns | `company_schema_search` |

## Errors

- `ColGREP is disabled` → env not set; tell operator to enable and restart console.
- `colgrep binary not found` → install CLI on console host.
- `hsmii_home is not a directory` → fix company record home path.

## Reference

`docs/company-os/colgrep-workspace-search.md`

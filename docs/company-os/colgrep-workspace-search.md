# Company OS workspace search

The existing `workspace_colgrep` tool and
`/api/company/companies/{company_id}/workspace/colgrep` route are a stable
Company OS workspace-search surface. The route now selects a local backend at
runtime:

| Setting | Behaviour |
| --- | --- |
| `HSM_WORKSPACE_SEARCH_BACKEND=auto` (default) | Use `zg` when available, otherwise an available ColGREP installation. |
| `HSM_WORKSPACE_SEARCH_BACKEND=zvec-grep` | Require `zg`; never fall back. `zg` and `zvec` are accepted aliases. |
| `HSM_WORKSPACE_SEARCH_BACKEND=colgrep` | Require the legacy ColGREP backend; never fall back. |

Both backends run on the host that runs `hsm_console`, against the resolved
company `hsmii_home`. Company OS still owns tenant resolution, path validation,
transport authentication, and tool admission. The adapter writes no Company OS
database rows.

## Recommended backend: zvec-grep

`zg` is the CLI from [zvec-grep](https://github.com/zvec-ai/zvec-grep). It
combines indexed lexical and semantic retrieval and can search code,
documentation, and structured text locally.

Requirements:

1. Node.js 22 or newer.
2. A pinned zvec-grep CLI on the `hsm_console` host:

   ```bash
   npm install --global @zvec/zvec-grep@0.2.1
   ```

3. A local embedding model configured before the first index. For example:

   ```bash
   export ZVEC_GREP_EMBEDDING=local/potion-code-16m-v2
   ```

Configure the Company OS process in `.env` or the service environment:

```bash
HSM_WORKSPACE_SEARCH_BACKEND=auto
# zvec-grep is enabled by default; set to 0 to keep auto on ColGREP.
HSM_ZVEC_GREP_ENABLED=1
# HSM_ZVEC_GREP_BIN=zg
# Query/status default to 30s; index default is 300s.
# HSM_ZVEC_GREP_TIMEOUT_SECS=300
```

The first `init` creates or updates a `.zvec-grep` index under that company
workspace. Indexing is explicit; workspace file uploads and writes do not
automatically rebuild it. Search uses `--refresh off`, so results can be
stale after a workspace change until the operator runs `init` again.

Check the selected backend:

```bash
curl -sS "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" | jq .
```

The response retains `enabled`, `available`, and `bin`, and also reports
`configured_backend`, `selected_backend`, `backend`, per-backend status, and a
`selection_error` when `auto` has no usable backend.

## Index and search

Set the company and console URL first:

```bash
export COMPANY_ID=<uuid>
export HSM_CONSOLE_URL=http://127.0.0.1:3847
```

Build or update the index:

```bash
curl -sS -X POST \
  "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"action":"init"}' | jq .
```

The repository helper remains available:

```bash
bash scripts/colgrep-company-workspace.sh init "$COMPANY_ID"
```

Run a semantic/hybrid search:

```bash
curl -sS -X POST \
  "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/colgrep" \
  -H 'Content-Type: application/json' \
  -d '{"query":"runtime policy activation","k":10,"include":"src/**/*.rs"}' | jq .
```

For semantic-only zvec retrieval:

```json
{"query":"where are refused dispatches recorded?","semantic_only":true,"k":8}
```

`path` is a relative subdirectory under `hsmii_home`; `include` is translated
to a zvec glob within that scope. Both are checked before the subprocess is
started. Arguments are passed directly to the executable and never through a
shell.

## Request and response compatibility

The action and request envelope remain unchanged:

| Field | zvec-grep | ColGREP |
| --- | --- | --- |
| `query`, `k`, `include`, `path` | Supported | Supported |
| `semantic_only` | Maps to `zg query --vector` | Supported by ColGREP |
| `pattern` | Rejected explicitly; zvec has no indexed regex pre-filter | Supported |
| `code_only` | Rejected explicitly; use a code glob or select ColGREP | Supported |
| `action=init/status/search` | Supported | Supported |

zvec's agent-Markdown output is normalized into the existing `results` field.
Each recognized hit contains `unit.file`, `unit.range`, `rank`,
`matched_by`, an optional score, a normalized `range` object, and the raw hit
block. The complete bounded zvec response is retained in `raw_output`; if the
upstream format is not recognized, `results` is `null` and `parser_warning`
explains why instead of fabricating an empty result set.

The zvec adapter uses a 30-second search/status deadline and a 300-second
index deadline by default. `HSM_ZVEC_GREP_TIMEOUT_SECS` is bounded and applies
to both modes when set. Output is capped at 4 MiB per stream, and explicit
index initializations for one workspace are serialized in this console process
so an index cannot be rebuilt concurrently by two requests.

## Legacy ColGREP fallback

Install and explicitly enable ColGREP when it is preferred or when zvec is not
available:

```bash
brew install lightonai/tap/colgrep
HSM_WORKSPACE_SEARCH_BACKEND=colgrep
HSM_COLGREP_ENABLED=1
# HSM_COLGREP_BIN=colgrep
```

ColGREP keeps its existing JSON search contract and its existing `pattern` and
`code_only` options. An explicitly selected backend never falls back after a
command failure; corrupt indexes, timeouts, and incompatible versions remain
visible to the operator.

## Agent tool choice

The registered tool name is still `workspace_colgrep` for compatibility. Use
it for meaning-based questions such as “where is retry policy enforced?” and
then read the cited files. Use ordinary `grep`/`rg` for exact literals or
exhaustive occurrence counts. Use `company_memory_search` for documents that
were ingested into Company OS memory rather than the workspace index.

## Privacy and freshness

zvec-grep is local-first, but its embedding configuration can be changed by
the operator. Do not grant remote embedding or place credentials in a Company
OS request. Review `ZVEC_GREP_EMBEDDING`, provider configuration, and zvec's
workspace authorization before enabling it on a shared host. The workspace
index is external filesystem state under `.zvec-grep`; no index metadata is
stored in the Company OS database.

Common failures are actionable:

- `no workspace search backend is available`: install `zg`, or enable and
  install ColGREP.
- `zvec-grep binary not found`: install Node.js 22+ and the pinned npm package
  on the `hsm_console` host, or set `HSM_ZVEC_GREP_BIN`.
- `zvec-grep ... index is not ready`: run the explicit `init` action and check
  `status`.
- `path escapes workspace`: use a relative existing directory beneath the
  company's `hsmii_home`.

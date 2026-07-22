# External Research And OCR Adapters

Company OS treats high-recall web search and local OCR as governed adapter tools.
They do not replace the default cheap/local lanes; they add proof-grade receipts
when a task needs provenance, cost telemetry, or offline document extraction.

## Wideband

Tool: `company_wideband_search`

Use for:

- market, competitor, funding, news, and claim-verification research
- source provenance across multiple search providers
- cost-aware search with per-query budgets
- Scenario Lab external signals
- research receipts that can be saved into Company Memory

Policy:

- Classified as `network_request` in `ToolRegistry`.
- Caller must sanitize company-private context before sending a query.
- Keep `company_web_search` / SearXNG as the default low-cost lane.

Install/runtime:

```bash
npm install -g wideband
```

Set `HSM_WIDEBAND_BIN` when the binary is not on `PATH`.

## Franken OCR

Tool: `company_ocr_extract`

Use for:

- PDFs, scans, screenshots, forms, invoices, receipts, contracts, and charts
- structured JSON OCR with page/span evidence
- local/offline document processing after model pull
- optional Company Memory ingestion
- optional review-task creation for extracted documents

Policy:

- Classified as `code_execution` in `ToolRegistry`.
- Sandbox-preferred for untrusted files.
- Local paths are restricted to repo/temp roots unless `allow_external_path=true`
  or `HSM_COMPANY_OS_ALLOW_EXTERNAL_FILE_PATHS=1` is set.

Install/runtime:

```bash
curl -fsSL https://raw.githubusercontent.com/Dicklesworthstone/franken_ocr/main/install.sh | bash
focr pull
focr robot selftest
```

Set `HSM_FOCR_BIN` when the binary is not on `PATH`.

## Receipt Flow

```text
AgentChat / worker
-> tool retrieval
-> policy + reputation + budget gate
-> adapter CLI
-> bounded stdout/stderr
-> proof receipt metadata
-> optional memory/task persistence
```

Both adapters are intentionally explicit. Missing binaries produce structured
errors with install hints; Company OS should not pretend external tools ran when
they are not installed.

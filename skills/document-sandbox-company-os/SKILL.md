---
name: document-sandbox-company-os
description: Extract and analyze PDFs, scans, and office docs via Company OS executor sandbox or connector bridge (Docling, pymupdf, marker OCR). Use when tasks need document ingest, OCR, or structured text from files without loading raw binaries into the LLM context.
---

# Document sandbox (Company OS)

Run document extraction **behind the executor or connector layer** — never paste multi‑MB PDFs into chat.

## When to use

- Task attachments are PDF, DOCX, PPTX, or scanned images
- Operator asks to “read this contract / deck / scan”
- Memory ingest needs `normalized_text` for `company_memory_entries`

## Execution paths (pick one)

| Path | When | Entry |
|------|------|--------|
| **Executor sandbox** | Local `HSM_EXECUTOR_URL` (default `:3849` or `:4788`) | Worker `backend=rlm_repl` or harness with `read_file` + sandbox script |
| **Connector: document_sandbox** | Persisted company connector row | `POST .../connectors/executor/sync` then tool namespace `document_sandbox` |
| **Hermes OCR skill** | One-off CLI in daemon workspace | `.claude/skills/hermes-main/productivity/ocr-and-documents/SKILL.md` |

## Recommended pipeline

1. **Upload** — `workspace_files` or task attachment path (relative to company `hsmii_home`).
2. **Classify** — text PDF → pymupdf; scan/equations → marker-pdf / Docling (GPU box via mesh executor if available).
3. **Normalize** — plain text + page boundaries → `MemoryWriteRequest` via `memory_arbitrator::write_memory` (`artifact_type`: `briefing` or `general`, tags: `document`, `ctx:<partition>`).
4. **Do not** raw-INSERT into `company_memory_entries`; use arbitrator only.

## Docling (optional GPU node)

On the **executor** machine (mesh role `executor`, `metadata.capabilities.gpu=true`):

```bash
# Example — adjust for your venv
pip install docling
docling --output markdown /path/to/file.pdf
```

Register the GPU daemon with:

```json
{
  "mesh_role": "executor",
  "capabilities": { "gpu": true, "docling": true }
}
```

in `metadata` on `POST .../runtime/daemons/register`.

## Env

| Variable | Purpose |
|----------|---------|
| `HSM_EXECUTOR_URL` | Sandbox host for RLM/TS tools |
| `HSM_DOCUMENT_SANDBOX=1` | Gate document tools in worker (when wired) |
| `HSM_MESH_EXECUTOR_AGENT_REF` | Default `owner_persona` for heavy OCR dispatch |

## Governance

- Treat extracted text as **company data** — same retention and promotion gates as other memory.
- PII-heavy docs: use `requires_human` on the source task before promoting to playbook/KPI artifact types.

## Related docs

- `config/COMPANY_OS_INTEGRATIONS.md`
- `docs/company-os/execution-controller.md`
- Hermes: `ocr-and-documents` skill (marker / pymupdf decision tree)

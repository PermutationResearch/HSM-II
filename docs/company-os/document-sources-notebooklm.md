# Document sources (NotebookLM-style context)

Company OS already stores **ingested documents** as chunked, embedded memory entries. Agents retrieve them with **`company_memory_search`** (hybrid L0/L1). This is the closest analogue to NotebookLM “sources” in HSM-II.

## What works today

| Layer | Status |
|-------|--------|
| **Backend** | `POST …/memory/ingest/{file,web,audio,image}` in `memory_engine.rs` — chunks, embeddings, `company_memory_artifacts` |
| **Retrieval** | `company_memory_search` tool + agent-chat memory injection |
| **Context repo** | `context_repo.rs` — publish notes from `hsmii_home` into memory |
| **Workspace files** | `workspace_files.rs` — read/write text under company workspace |
| **Agent ingest** | `company_memory_ingest_file`, `company_memory_ingest_web`, `company_memory_list_artifacts` |
| **Console UI** | **Agent workspace** drag-and-drop upload + “Index as chat source” (`WorkspaceDocumentUpload.tsx`); Intelligence panel ingest APIs |

## Operator workflow (no NotebookLM account)

1. Start Company OS: `bash scripts/company-os-up.sh` (or harness smoke).
2. Place files under the company **`hsmii_home`** workspace (or use Intelligence → ingest with a path).
3. Ingest:
   - **File:** agent tool `company_memory_ingest_file` with `path` relative to workspace, or `POST /api/company/companies/{id}/memory/ingest/file`.
   - **URL:** `company_memory_ingest_web` or `…/memory/ingest/web`.
4. Chat: agent uses `company_memory_search` with your question; relevant chunks appear in context.

### PDF and scanned documents

1. **Text PDFs** — `pdftotext` (Poppler).
2. **Scanned / image PDFs** — automatic **OCR** when native text is sparse: `pdftoppm` → `tesseract` (up to `HSM_PDF_OCR_MAX_PAGES`, default 30).
3. **Manual override** — pass `extracted_text` on ingest if OCR is unavailable or quality is poor.

Install on macOS:

```bash
brew install poppler tesseract
```

Env (optional): `HSM_PDF_OCR=1`, `HSM_PDF_OCR_LANG=eng`, `HSM_PDF_OCR_MIN_NATIVE_CHARS=80`, `HSM_PDF_OCR_MAX_PAGES=30`.

## Agent examples

```json
{ "tool": "company_memory_ingest_file", "params": { "task_id": "…", "path": "docs/q2-plan.md", "title": "Q2 plan" } }
```

```json
{ "tool": "company_memory_ingest_web", "params": { "company_id": "…", "url": "https://example.com/spec" } }
```

```json
{ "tool": "company_memory_search", "params": { "task_id": "…", "query": "pricing assumptions", "limit": 8 } }
```

## Console upload (shipped)

1. Open an agent workspace → **Manage mode**.
2. Use **Upload files** or drag-and-drop onto the drop zone.
3. Leave **Index as chat source** checked to queue `memory/ingest/file` after save.
4. PDFs: `brew install poppler tesseract` — text PDFs via `pdftotext`; scanned PDFs OCR automatically.

API: `POST …/workspace/upload?dir=agents/{name}/docs&auto_index=1` (multipart field `file`).

## Chat citations (shipped)

When the worker runs `company_memory_search`, the operator chat rail shows **Sources (N)** chips under that tool row (`MemorySourceCitations` in `WorkspaceRightRail.tsx`).

## Remaining gaps vs full NotebookLM

- **Inline answer citations** — chips appear on tool rows, not yet footnoted in the assistant markdown body.
- **OCR quality** — handwriting and low-DPI scans may still need pasted `extracted_text` or a dedicated OCR service.
- **Live proof** — requires migrated DB, running `hsm_console`, and Ollama/embeddings for ingest jobs to complete.

## Related

- `docs/company-os/CANONICAL_PRODUCT_PATH.md` — product gaps list
- `docs/company-os/world-model-and-intelligence.md` — memory pool semantics
- Skill: `company-os-closed-loops` — sacred loops and harness smoke

---
name: document-parsing-company-os
description: >-
  Parse company workspace documents for memory ingest using OfficeMD (office files)
  and LiteParse (PDF/images). Required on the hsm_console host for non-plaintext uploads.
  Use company_memory_ingest_file or workspace document-parse preview after parsers are installed.
---

# Document parsing — Company OS (required)

## Host requirements

`hsm_console` must have on PATH:

| CLI | Formats |
|-----|---------|
| `officemd` | `.docx`, `.xlsx`, `.pptx`, `.csv`, … |
| `lit` (liteparse) | `.pdf`, `.png`, `.jpg`, … |

Preflight: `bash scripts/install-document-parsers.sh`

Check: `GET …/workspace/document-parse` → both `available: true`.

## Workflow

1. Upload to workspace or `company_memory_ingest_file(path=…)`.
2. Ingest queue runs OfficeMD/LiteParse automatically.
3. `company_memory_search` for retrieval in chat.

## PDF

`HSM_PDF_PARSE_BACKEND=auto` (default): LiteParse when `lit` exists, else Poppler/OCR.

## Errors

- `officemd is required … not found` → install OfficeMD on console host.
- `lit/liteparse is required` → `pip install liteparse`.

Disable only for debugging: `HSM_OFFICEMD_ENABLED=0` / `HSM_LITEPARSE_ENABLED=0`.

## Reference

`docs/company-os/document-parsing.md`

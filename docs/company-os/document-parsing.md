# Document parsing (OfficeMD + LiteParse)

Company OS **requires** these parsers for non-plaintext workspace uploads (ingest + preview):

| Parser | Formats | Install |
|--------|---------|---------|
| [OfficeMD](https://github.com/ThomAub/officemd) | DOCX, XLSX, PPTX, CSV, ODF, RTF | `uv tool install officemd` or [Homebrew](https://github.com/ThomAub/officemd#install) |
| [LiteParse](https://github.com/run-llama/liteparse) | PDF, images (layout + OCR) | `pip install liteparse` or `cargo install liteparse` (CLI: `lit`) |
| Legacy (built-in fallback) | PDF only if `lit` missing | Poppler + Tesseract (`brew install poppler tesseract`) |

Parsers are **on by default**. Set `HSM_OFFICEMD_ENABLED=0` or `HSM_LITEPARSE_ENABLED=0` only to disable.

## Stack preflight

```bash
bash scripts/install-document-parsers.sh
```

Installs or verifies `officemd` and `lit` on the host that runs `hsm_console`.

## Configuration (optional overrides)

```bash
# HSM_OFFICEMD_BIN=officemd
# HSM_LITEPARSE_BIN=lit
# HSM_LITEPARSE_MAX_PAGES=120
# HSM_LITEPARSE_OCR=1          # set 0 to disable OCR in lit

# PDF routing: auto | liteparse | legacy
HSM_PDF_PARSE_BACKEND=auto     # auto: lit when on PATH, else pdf_text (Poppler/OCR)
```

Restart `hsm_console` after changing env.

## Ingest path

Upload or `company_memory_ingest_file`:

- `.docx` / `.xlsx` / `.pptx` / `.csv` → **OfficeMD** (fails ingest if `officemd` missing)
- `.pdf` → **LiteParse** when `lit` on PATH; else **legacy** `pdf_text.rs`
- `.png` / `.jpg` → **LiteParse** (required)

Plain `.md`, `.txt`, `.html` use built-in readers.

## Preview (HTTP)

```bash
curl -sS -X POST "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/document-parse?path=notebook/report.docx" | jq .

curl -sS "$HSM_CONSOLE_URL/api/company/companies/$COMPANY_ID/workspace/document-parse" | jq .
```

## Smoke

```bash
bash scripts/document-parse-smoke.sh
```

Skill: `skills/document-parsing-company-os/SKILL.md`

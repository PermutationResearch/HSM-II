# Company document branding and invoicing

Company OS has one resolved document profile per company. It is the source of
truth for branded letters, invoices, reimbursement lines, and invoice-related
agent work.

## Resolution

Every company starts with an adapted copy of the platform default:

`config/company-os-document-brand-profile.v1.json`

The baseline is the Gestion Velora system used for the SDC Enticy invoices:
bilingual French/English labels, CAD, Letter portrait layout, the Gestion
Velora wordmark and contact block, GST 5%, QST 9.975%, Net 30, 2% monthly late
fees, $60/hour after-hours work with a three-hour minimum, and explicit
reimbursement lines. Company OS keeps those structural rules while replacing
the identity with the company's known name and supplied branding. If company
identity is unavailable, the unadapted platform profile remains the fallback.

## Passport setup choice

When a new company is created, Passport asks the operator to choose one
starting point:

1. Use the adapted Gestion Velora baseline (recommended). Company OS keeps the
   invoice structure and replaces the identity with the company's supplied
   display name, optional legal name, invoice name, billing contact, and
   website.
2. Share an existing invoice or template. The file is uploaded through the
   existing Passport evidence endpoint and remains non-authoritative reference
   evidence while it is reviewed.
3. Describe a preferred format. The notes are stored as a pending request for
   an authorized profile change.

The first option is ready immediately. The second and third options do not
silently change the active profile; an authorized person must approve a
complete governed profile override before the requested format becomes active.

If a company supplies another approved invoice format, store a complete adapted
profile as a governed company override. The override is stored under
`company_profiles.metadata.document_brand_profile`; unrelated company metadata
is preserved. The active profile is returned by:

`GET /api/company/companies/{company_id}/document-profile`

The same resolved profile is injected into
`GET /api/company/tasks/{task_id}/llm-context` as `document_profile` and as the
`document_profile` context section. Agents therefore see the active format
without relying on a chat instruction or a local file guess.

## CLI

Read the active profile:

```bash
company-os company profile show
company-os company invoice-format show
```

Create a company override from a JSON file. The file must use the versioned
`company_os.document_brand_profile.v1` schema and contain `brand` and
`invoice_format` objects:

```bash
company-os company profile set --file PROFILE.json --dry-run
company-os company profile set --file PROFILE.json --confirm
```

For an invoice-only adaptation, the CLI preserves the current brand and accepts
either a full profile, an object containing `invoice_format`, or a standalone
`company_os.invoice_format.v1` object:

```bash
company-os company invoice-format set --file INVOICE_FORMAT.json --dry-run
company-os company invoice-format set --file INVOICE_FORMAT.json --confirm
```

`--dry-run` performs the read and validation path, then returns the planned
governed `PUT` without writing. Mutations still require the existing Company OS
principal, policy scope, confirmation, governance receipt, and independent
readback controls.

The CLI accepts the endpoint response itself as an input file, so an operator
can run `company profile show > PROFILE.json`, edit it, and submit it again.
Do not put credentials, tokens, passwords, or other secrets in a document
profile; the server rejects those field names.

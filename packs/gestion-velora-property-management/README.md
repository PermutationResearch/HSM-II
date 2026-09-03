# Gestion Velora Company OS pack

This is the first reference implementation of the universal Company OS pack
format. It is intentionally redacted and secret-free. It describes how
Gestion Velora documents, meetings, invoices, communications, and operating
workflows are adapted to Company OS.

The existing company profile remains the source for the official Velora
branding and invoice rules:

`config/company-os-document-brand-profile.v1.json`

The reference files in this pack point to those established profiles and
describe how they are selected. They do not copy customer, building, banking,
connector, or credential data.

## Validate and preview

```bash
bash scripts/company-os pack validate packs/gestion-velora-property-management
bash scripts/company-os pack preview packs/gestion-velora-property-management \
  --task prepare_board_minutes \
  --scope company.profile \
  --scope company.document_profiles
bash scripts/company-os pack test packs/gestion-velora-property-management
bash scripts/company-os pack export packs/gestion-velora-property-management \
  --redact --out /tmp/gestion-velora-pack-export.json
```

`preview` is diagnostic-only. It compiles a context bundle but does not load
private memory, issue a token, send a document, or execute a connector.

## Authority boundary

The manifest declares requirements and approvals. Company OS supplies the
authenticated company, principal, role, connector bindings, exact data-scope
grants, policy digests, and context budget. The model can propose an action;
the existing Company OS effect/approval gateway decides whether it can run and
the canonical ledger records the evidence.

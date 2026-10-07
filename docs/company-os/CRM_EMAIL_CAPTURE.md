# CRM email capture

Company OS owns the CRM. Accounts are `company_customers`; deals are
`company_external_records` of kind `deal`. The connected mailbox fills the CRM
with suggestions, and people confirm them in the Console at `/workspace/crm`.

## Policy

- **Capture writes without approval, as unconfirmed suggestions.** A capture
  records what already happened in email. It has no effect outside the company,
  carries the message ids as evidence, and never counts toward the pipeline
  until a person accepts it.
- **Approval stays strict for actions that reach anyone outside the company.**
  Replies, proposals with prices, commitments, and won/lost decisions keep the
  full approval path. Capture never marks a deal won or lost; a returned
  contract is suggested as `contract_returned`.
- **One writer per record.** The capture worker writes only
  `source_system = "email-capture"` records. People write only
  `source_system = "crm"` records. The worker can never overwrite a human
  decision.

## Authority

People use the CRM from the Console signed in on an authorized device. Nobody
issues or pastes a principal token for that: the Console exchanges the device
session for a short-lived `human_membership` credential
(`human-access/principal-exchange`) and sends it on every call.

| Surface | Company agent | Owner or admin (device) | Member | Viewer |
|---|---|---|---|---|
| Read accounts (`GET /customers`) and requests (`GET /customer-requests`) | yes | yes | yes | yes |
| Read deals (`GET /external-records?kind=deal`) | yes | yes | no | no |
| Read orders, invoices, tickets (`GET /intelligence/business-data/entities/{orders,invoices,tickets}`) | yes | yes | no | no |
| Create or edit accounts (`POST /customers`) | yes, with `company_os:customers` | yes | no | no |
| Accept, edit, or dismiss deals (`PUT /external-records/deal/:ref`) | yes, with `company_os:tasks` | yes | no | no |

Owners and admins hold root authority, so they need no delegation. Every
other external-record kind, unfiltered external-record listings, and the other
business-data entity lists stay agent-only reads. A member's or viewer's
refused write returns 403 (`human_owner_or_admin_required` or
`viewer_read_only`) and records a `company_mutation_refused` governance event.

## Records

Both records for a prospect share one `external_ref`: `party:<prospect email>`.

| | Capture record | Review record |
|---|---|---|
| `source_system` | `email-capture` | `crm` |
| Writer | `services/crm-email-capture` | Console CRM (accept, edit, dismiss) |
| `source_version` | `last message ms × 100 + ruleset revision` | previous review version + 1 |
| `status` | `captured` | `open`, `won`, `lost`, or `dismissed` |
| Key payload | `stage`, `stage_reason`, `next_action`, `units`, `amount_cents` (12 × quoted monthly fee), `capture.events[]`, `evidence[]` (message id, conversation id, web link) | `stage`, `next_action`, `acknowledged_capture_version`, `capture_ref` |

A capture payload is a pure function of the mailbox. Time-based hints such as
"N days without a reply" are computed by the reader from `capture.last_at`,
because the same `source_version` with a different payload is a 409.

Stages, in order: `lead`, `in_discussion`, `proposal_sent`, `contract_sent`,
`contract_returned`. A capture's stage only moves forward.

## Review rules

A capture is suggested in the CRM when:

- no review record exists for that prospect (**new deal**), or
- its stage is past the reviewed stage (**stage change**), or
- the prospect was dismissed and has since moved past the dismissed stage.

New mail that does not change the stage updates the capture quietly; its emails
still appear as account activity. Won and lost deals are never reopened by
capture.

Accepting links the deal to an existing account with the same email or name,
or creates a `prospect` account through the governed `POST /customers` route,
then writes the review record through `PUT /external-records/deal/:ref`. Both
routes check authority and record receipts.

## Running capture

```bash
node services/crm-email-capture/bin/crm-email-capture.mjs \
  --mailops-db "$HOME/Library/Application Support/GestionVeloraMailOps/var/mailops.db" \
  --own-address info@example.com --since 2026-06-01
```

That is a dry run. To write captures, add `--apply`, `--expect-company <part
of the company name>`, and either `--tenant-env
~/.hsmii/company-os-tenants/<company-id>.env` (company id and principal token
from the local tenant file) or `--company-id <uuid>` with `--token-file` or
`HSM_CRM_CAPTURE_TOKEN`. That principal token is sent as
`x-hsm-principal-token` and needs `company_os:tasks`. The API bearer is sent as
`Authorization: Bearer`, from `--api-bearer-file`,
`HSM_COMPANY_API_BEARER_TOKEN`, or `~/.hsmii/company-os-api.bearer`. Before writing, the
CLI looks the company up and refuses unless its slug or name contains
`--expect-company`. The API URL must be loopback unless `--allow-remote` is
passed. Re-running is safe: versions already in Company OS are skipped.

### Capture identity

The capture worker is headless, so it writes as its own **company-agent**
identity, never with a person's Console session. Set capture up once per
company, as an owner or admin in the Console:

1. **Agents:** add an active agent named `crm-email-capture` (no adapter).
2. **Governance → Principal tokens:** issue a token for `crm-email-capture` and
   save the one-time value to a private file (`chmod 600`).
3. **Governance → Delegations:** grant `company_os:tasks` from the owner to
   `crm-email-capture`.

Then run capture with `--company-id <uuid> --token-file <that file>`.

The first source adapter reads a MailOps SQLite database read-only. Other
mailboxes (Graph, Gmail, IMAP) need an adapter that produces the same message
shape (`src/rules.mjs`, `CaptureMessage`).

## Known limits

- Rules are tuned for condo and property-management sales in French and
  English. Other businesses need their own rules.
- Prospect identity is one email address. A prospect writing from two
  addresses yields two suggestions; dismiss one.
- Orders, invoices, and tickets on the CRM page are the latest 100 of each.

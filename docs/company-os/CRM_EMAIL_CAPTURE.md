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

That is a dry run. To write captures, add `--apply --expect-company <part of
the company name>`. `--expect-company` must match exactly one company this Mac
is signed in to; `--company-id <uuid>` pins it instead. Before writing, the CLI
looks the company up again and refuses unless its slug or name contains
`--expect-company`. The API URL must be loopback unless `--allow-remote` is
passed. The API bearer is sent as `Authorization: Bearer`, from
`--api-bearer-file`, `HSM_COMPANY_API_BEARER_TOKEN`, or
`~/.hsmii/company-os-api.bearer`. Re-running is safe: versions already in
Company OS are skipped.

### Capture identity

Capture is headless, so it writes as its own company agent, never with a
person's Console session, and nobody issues or pastes a token for it. The one
prerequisite is that an owner or admin has signed in to the Console on this
Mac, which registers the Mac's device key (macOS Keychain item
`com.hsmii.company-os.device-identity`) and authorizes the device for the
company.

Each `--apply` run signs one request with that device key:
`POST /api/company/companies/:id/human-access/crm-capture-agent-exchange`.
Company OS re-checks the owner or admin membership and the device
authorization, then:

- finds or creates this device authorization's own `crm-email-capture-*`
  worker (role `worker`, adapter `crm-email-capture`), separate from any
  desktop worker;
- keeps one non-redelegable `company_os:tasks` delegation from that person to
  the worker (`grant_source = human_crm_capture_agent`, tasks only, enforced by
  a database CHECK);
- returns an access token of at most 60 minutes and records a
  `human_crm_capture_agent_exchanged` governance event.

Nothing is stored on disk; the next run exchanges again. A member or viewer is
refused (`human_crm_capture_agent_exchange_refused`). Revoking the device, the
device authorization, or the membership deactivates the worker and revokes its
token and delegation.

Break-glass only: `--token-file`, `--tenant-env`, or `HSM_CRM_CAPTURE_TOKEN`
supply a principal token directly. That path exists for recovery and is not
part of setup.

The first source adapter reads a MailOps SQLite database read-only. Other
mailboxes (Graph, Gmail, IMAP) need an adapter that produces the same message
shape (`src/rules.mjs`, `CaptureMessage`).

## Known limits

- Rules are tuned for condo and property-management sales in French and
  English. Other businesses need their own rules.
- Prospect identity is one email address. A prospect writing from two
  addresses yields two suggestions; dismiss one.
- Orders, invoices, and tickets on the CRM page are the latest 100 of each.

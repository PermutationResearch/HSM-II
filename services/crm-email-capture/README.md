# crm-email-capture

Turns a synced mailbox into suggested CRM deals in Company OS. Contract and
review policy: [docs/company-os/CRM_EMAIL_CAPTURE.md](../../docs/company-os/CRM_EMAIL_CAPTURE.md).

```bash
# Dry run: prints suggestions, writes nothing.
node bin/crm-email-capture.mjs --mailops-db <path> --own-address info@example.com --since 2026-06-01

# Write suggestions to Company OS as this Mac's capture worker. An owner or
# admin must have signed in to the Console on this Mac; no token is involved.
# Refuses unless exactly one signed-in company's slug or name contains --expect-company.
node bin/crm-email-capture.mjs --mailops-db <path> --own-address info@example.com \
  --apply --expect-company example

npm test
```

- `src/rules.mjs`: deterministic sales-event rules, each with a stated reason.
- `src/capture.mjs`: groups messages by prospect and builds capture records.
- `src/mailops-source.mjs`: read-only MailOps SQLite adapter.
- `src/company-os-client.mjs`: lists and writes `external-records` deals.
- `src/device-enrollment.mjs`: signs the capture worker exchange with the Console's device key.

No dependencies; needs Node 22.13+ for `node:sqlite`.

# OpenClaw 2.0 compatibility

Company OS is compatible with OpenClaw v2026.8.1 (the release described by
OpenClaw as “OpenClaw 2.0”) through the governed vendor-CLI adapter. For email,
Company OS remains the control plane and OpenClaw is only one selectable worker:

- Company OS owns company identity, task state, admission, receipts, and
  outbound side effects.
- Connected Outlook/Microsoft Graph, Gmail, and IMAP/SMTP providers only
  transport/authenticate email; Company OS owns email task identity, triage,
  drafts, approvals, outbox state, and receipts.
- The worker can be the native Company OS worker, OpenClaw, or a custom CLI
  run by `hsm_daemon`; OpenClaw is never required.
- Company OS invokes the documented headless interface,
  `openclaw agent exec --message-file - --json`, and projects its final text
  into the Company OS task note.
- OpenClaw’s Gateway/session SQLite is not imported as a second Company OS
  ledger. A Company OS task remains the source of truth for work status.

The adapter is discoverable as `vendor_cli:openclaw` and accepts the aliases
`openclaw`, `openclaw_2`, and `openclaw_2.0`. Configure the existing local
daemon with `HSM_DAEMON_CLI=openclaw`; the daemon still checks out the task,
marks it `in_progress`, runs the CLI, records the result, and settles the task.

## Connected email management

After a connector account is connected, inspect the Company OS-owned contract:

```text
GET /api/company/companies/<company-uuid>/email/management
```

Select the worker for a connector with a governed connector principal:

```text
PUT /api/company/companies/<company-uuid>/email/management/<connector-key>
{
  "worker_backend": "native|openclaw|daemon_cli",
  "worker_cli": "my-company-daemon",
  "worker_persona": "email-operator",
  "inbound_enabled": true,
  "outbound_enabled": false
}
```

`worker_cli` is required only for `daemon_cli`. OpenClaw normalizes to
`vendor_cli:openclaw`; a custom daemon normalizes to `remote_daemon`. The
projection advertises read, triage, summarize, task creation, draft replies,
follow-ups, labels, archive, delete, and send, while send/archive/delete remain
approval-gated.

## Inbound email before work begins

The optional `hsm_inbox_ingest` binary turns unread IMAP messages into Company
OS gateway events. The ordering is intentional:

```text
IMAP unread message
  -> authenticated Company OS gateway ingress
  -> connected-state check + worker resolution
  -> task + gateway thread + event + governance receipt + operator queue item
  -> mark IMAP message read
  -> daemon checkout / in_progress
  -> OpenClaw agent exec
```

If Company OS rejects the message, it remains unread for retry. If the process
restarts after gateway acceptance, the existing gateway idempotency key reuses
the task/event and the message can safely be marked read. Newly created tasks
may carry the configured worker persona so a native worker or daemon can claim
them immediately; the authenticated Company OS principal and
`company_os:tasks` scope remain the authority for the mutation. A producer that
supplies `connectorKey` is refused unless that connector is connected and inbound
management is enabled.

Example one-shot run:

```bash
HSM_API_BASE=http://127.0.0.1:3847 \
HSM_COMPANY_ID=<company-uuid> \
HSM_COMPANY_OS_PRINCIPAL_TOKEN=<company-task-token> \
HSM_IMAP_SERVER=outlook.office365.com \
HSM_IMAP_USER=you@example.com \
HSM_IMAP_PASSWORD=<app-password> \
cargo run --features email-imap --bin hsm_inbox_ingest -- --once \
  --connector-key outlook-mail
```

To use a custom daemon instead, configure the connector with `daemon_cli` and
the daemon executable name, then run `hsm_daemon` with the matching
`HSM_DAEMON_AGENT_REF`. `HSM_DAEMON_CLI` remains the local execution choice;
Company OS still owns checkout, task state, and receipts.

Use a secret manager or protected environment for credentials. Do not put
IMAP passwords, OpenClaw auth files, or API tokens in task text, metadata,
argv, or committed configuration.

## Upstream contract studied

- [OpenClaw v2026.8.1 / OpenClaw 2.0 release notes](https://docs.openclaw.ai/releases/2026.8.1)
- [OpenClaw `agent` CLI reference](https://docs.openclaw.ai/cli/agent)
- [OpenClaw Gateway architecture](https://docs.openclaw.ai/concepts/architecture)

The release notes were fetched on 2026-08-31. The release highlights durable
accepted-message recovery, explicit channel health, a session/transcript move
to SQLite, and the `agent exec` JSON envelope. Those are treated as upstream
behavioral contracts, not as permission to duplicate OpenClaw persistence in
Company OS.

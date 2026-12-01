# Agent instances

An agent instance is a long-lived company agent with an address, an alarm, a
log you can read, and a git workspace you can edit. It is a thin layer over
parts Company OS already governs; nothing here starts a run directly or
transmits email.

Code: `src/company_os/agent_instance/`. Migration:
`migrations/20261016160000__agent_instance_shape.sql`.

| Piece | Built on |
|---|---|
| Addressed `send(to, body)` | durable agent channel (direct channels) and the tool-call approval ledger |
| Alarm / wake | `company_agent_wakes`; a due wake becomes an open task the agent owns, run by the frontier dispatcher |
| EVENT / JOURNAL views | projections over channel messages, wakes, `agent_runs`, `run_execution_events`, the email outbox |
| Git workspace + `schedule.yaml` | the company's `hsmii_home`; governed workspace writes commit under the writer's name |
| Email out | approval ledger, then `company_outbound_email`, drained by the external MailOps worker |

## Addresses

| Address | Delivery | Wakes |
|---|---|---|
| `instance:<agent>` / `agent:<agent>` | direct channel with that active agent | the agent, plus its `on: message` rules |
| `run:<uuid>` | direct channel with the agent bound to that run | same |
| `mcp:<principal>` | direct channel with an outside principal holding an active principal token | nothing; the harness reads it |
| `email:<address>` | approval request, then an outbox row | nothing |

A bare name is refused. Every refusal (unknown or self address, unknown
contact, missing token) rolls back and is receipted as
`agent_instance.send_refused` with a `reason_code`.

A wake never copies a message body: it names the message, so moderation and
delayed delivery keep governing what the woken run can read.

### Email

1. The sender must be authenticated with a principal token, and the address
   must be the email of an `active` or `prospect` row in `company_customers`.
2. The first send records a `tool_call` approval request
   (`effect_class=communication_effect`, owner or admin decides; the requester
   cannot approve itself) and returns HTTP 428 `approval_required`.
3. After a person approves, repeating the identical send (same requester,
   recipient, subject, body) consumes the grant and inserts a `queued` outbox
   row with receipt `agent_instance.email_queued` (`transmitted: false`).
   An identical send within 24 hours returns the existing row.
4. Company OS never transmits. See the outbox contract below.

## Routes

All under `/api/company/companies/:company_id/instance/`. Mutating routes are
handler-owned: canonical lock, admission revalidation, DML and receipt in one
tenant transaction.

| Method | Path | Scope | Purpose |
|---|---|---|---|
| POST | `send` | `company_os:tasks` | `{to, body, subject?, idempotency_key}` |
| POST | `alarm` | `company_os:tasks` | `{reason, at? \| delay_secs?, idempotency_key?, agent?}`; `agent` (someone else's alarm) needs a human owner/admin |
| GET | `agents/:agent/events` | agent read | what reached the agent, newest first; `limit`, `before` |
| GET | `agents/:agent/journal` | agent read | what the agent did, newest first |
| GET | `outbox?status=queued` | agent read | outbox rows (with bodies) for the mail worker |
| POST | `outbox/:id/claim` | `company_os:connectors` | `{lease_secs?}` (30-3600, default 300) |
| POST | `outbox/:id/sent` | `company_os:connectors` | `{provider_message_id}`; only the claimant |
| POST | `outbox/:id/failed` | `company_os:connectors` | `{failure, retry}`; `retry=true` re-queues |
| POST | `workspace/git` | `company_os:workspace_files` | human owner/admin: make `hsmii_home` a git repository |
| GET | `workspace/schedule` | agent read | last compile verdict and the compiled rules |

Model tools: `company_instance_send`, `company_instance_alarm`,
`company_instance_events`, `company_instance_journal`. MCP (harness) tools:
`company_os_instance_send` (confirm required), `company_os_instance_events`,
`company_os_instance_journal`; `company_os_steer` already covers steering.

## Outbox contract (MailOps)

1. `GET outbox?status=queued`.
2. `POST outbox/:id/claim`. A 409 means another worker holds a live claim or
   the row is settled. An expired claim returns to the queue.
3. Send through the mail connector.
4. `POST outbox/:id/sent` with the provider's message id, or
   `POST outbox/:id/failed` with `retry` true/false.

Only the claimant can settle a claim, and only MailOps writes `sent`. Without a
worker, rows stay `queued` and visible on the agent's journal.

## Git workspace

`POST workspace/git` runs `git init` in `hsmii_home` (once), commits what is
there, and sets `receive.denyCurrentBranch=updateInstead`, so:

```bash
git clone /path/to/hsmii_home company
```

A push updates the workspace in place when its working tree is clean.

After that, each governed workspace write, upload, delete, trash or mkdir commits
exactly that path, authored by the writer. Other uncommitted edits are left
alone, so they are never attributed to that writer. The write's receipt carries
`git.commit` or `git.error`. A failed commit never fails the write, and the next
write to the path picks the change up.

## `schedule.yaml`

Read from the committed `HEAD` only, at the workspace root, within a minute of
a new commit or push.

```yaml
version: 1
rules:
  - id: morning-digest            # a-z 0-9 - _, unique
    agent: specter                # an active agent of this company
    at: "0 9 * * 1-5"             # 5/6/7-field cron in UTC, or an RFC 3339 instant (one-shot)
    prompt: Send the morning digest to email:adam@example.com.
  - id: answer-mail
    agent: specter
    on: message                   # the only event today
    prompt: Triage the new message and reply if it needs an answer.
```

- A file that does not validate (bad YAML, unknown field, unknown agent,
  duplicate id, both or neither of `at:`/`on:`) is rejected whole. The previous
  rules stay in force, and the rejection is receipted as
  `agent_instance.schedule_rejected`.
- Missed cron occurrences during downtime collapse into one fire.
- A one-shot fires once and retires.
- Re-committing a rule with the same trigger keeps its firing history, so it
  never re-fires. Changing the trigger restarts the rule.
- Removing a rule deactivates it. Deleting the file deactivates every rule.

## Not built

- Inbound email does not reach an instance yet: `on:` supports only `message`.
  Routing ingested mail to an agent is the next step.
- The git remote is local only (clone by path). Network clone/push (smart HTTP
  or SSH) is not served.
- Skills in `skills/` are not executed from the workspace.

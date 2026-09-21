# Read-only context projection v1

`GET /api/company/companies/{company_id}/tasks/{task_id}/context-projection.md`
returns a bounded Markdown review artifact generated from a single authenticated,
read-only Postgres tenant snapshot.

It exists to test the useful ergonomics of a small, inspectable context packet
without creating a second company brain.

## Authority contract

Postgres remains authoritative for company context, tasks, memory, governance,
and model-context receipts. The Markdown response contains a schema marker,
source snapshot digest, source IDs, and timestamps so a reviewer can identify
the canonical snapshot it represents.

The projection is outbound only:

- no endpoint accepts it as input;
- the runtime does not read it when composing model context;
- the server does not write it to disk, run Git, create commits, or push; and
- editing or committing a saved copy cannot update task, memory, policy, or
  action authority.

The endpoint requires a company read principal and uses a database read-only
tenant transaction. It includes company context, the selected task, current
shared-memory summaries, a bounded non-terminal task board, and metadata for
the latest recorded model-context receipt. It excludes agent-private memory and
does not export full shared-memory bodies. Text is secret-redacted and sections
have byte caps.

## Optional Git review workflow

An authorized operator may save the response under a dedicated review directory
in a checked-out repository, inspect the diff, and commit it using their normal
Git workflow. That commit is an operator-held review artifact, not a Company OS
write.

When the canonical task or memory changes, regenerate the projection from the
endpoint; do not edit the saved Markdown and attempt to import it. Any intended
change must use the normal Company OS task, memory, or governance interface.

## Why this is separate from handoff packets

`/api/company/tasks/{task_id}/context-packets` persists a deliberately supplied
handoff packet and its governance receipt. This route is different: it is a
generated view of current canonical rows. Neither route grants Markdown runtime
authority, but the projection route is intentionally GET-only so it is safe to
use as a Git diff experiment.

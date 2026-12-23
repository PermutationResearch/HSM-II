# Papercut across Company OS and Zeron

Papercut records dead ends, broken tools, flaky commands, and recurring
operational friction while agents continue their current work. Company OS uses
its existing company-scoped ledger; Zeron agents receive the same MCP tools
through the admitted provider broker. Existing Company OS features and the
local Papercut extension, slash command, CLI, and logs remain intact.

| Capability | Shared MCP tool |
| --- | --- |
| Capture summary, safe context/workaround, category, severity, and optional run/task/step/tool-call links | `company_os_papercut` |
| Inspect recurrence, severity, source links, and filtered inbox pages | `company_os_list_papercuts` |
| Read append-only occurrence history with pagination | `company_os_list_papercut_occurrences` |
| Resolve after verifying a fix, retaining evidence | `company_os_resolve_papercut` |
| Promote into one governed remediation task | `company_os_promote_papercut` |

These tools call the existing Papercut HTTP routes. The server authenticates
the actor, isolates companies, redacts evidence, deduplicates open observations,
preserves occurrences, and retains the existing resolution and task-promotion
behavior. Papercuts do not silently become curated company memory or automatic
repairs. A successful capture is evidence of recording, not proof of a fix.

Default signed provider grants include inbox/history reads and capture.
Read-only child roles receive only the reads. Capture remains a governed
mutation within the ordinary run risk ceiling; strict clients require operator
confirmation and bound clients require an existing human-decided workflow
approval. Resolution and task promotion require separately admitted mutation
authority and are outside the default provider grant. Explicit tool scopes must
include a tool before an agent can call it. Remote MCP defaults remain read-only;
expose these tools deliberately through host configuration.

Operators can inspect the existing Console inbox at `/workspace/papercuts`.
The native Zeron UI does not yet provide a dedicated Papercut inbox. This change
adds shared agent access, not a new native screen. Local fallback records stay
in their authorized Markdown log; they are not silently imported into Company OS.

## Failed runs file their own papercuts

A run that ends badly records why in `agent_runs.meta.failure`
(`hsm.agent_run_failure.v1`: `code`, optional `detail`, and `reported_by` `host`
or `server`). Only the server writes that object; a client meta patch that
names `failure` is stripped.

- A host settling a run through `PATCH .../agent-runs/:run_id` may send
  `"failure": {"code": "acp.stop_refusal", "detail": "..."}` with `error` or
  `cancelled`. The code must match `[a-z][a-z0-9_.-]{0,63}`; the detail is
  redacted and cut to 500 characters.
- An `error` with no `failure` is recorded as `host_reason_unreported`, so a
  host that fails silently is itself counted.
- A `cancelled` run without a `failure` is an operator's plain cancel and
  records nothing.
- The leaseless and expired-grant reconcilers record their own codes
  (`run_liveness_evidence_missing`, `desktop_terminal_settlement_missing`,
  `terminal_settlement_missing`, and the `*_capability_grant_missing` codes).

The failure is recorded only on the transition into the terminal status, so
an idempotent retry neither erases a reported reason nor counts twice. After
the run commits, one occurrence is appended to the papercut
`<external_system> run ended <status>: <code>` (`broken-tool`/`medium` for
`error`, `dead-end`/`low` for `cancelled`), linked to the run and attributed to
the host or reconciler that settled it. Repeats of the same lane, status and
code aggregate into one recurring papercut; the latest detail becomes its
context. Recording is best effort after commit: a ledger error is logged and
never undoes the settlement.

## Verification

```bash
cargo test -p company-os-core --test run_failure
npm --prefix services/company-os-mcp-server run build
node --test services/company-os-mcp-server/dist/papercut-tools.test.js
bash scripts/cargo-reliable.sh test -p company-os-run-capability --lib
bash scripts/company-os-provider-broker.test.sh
node --test tools/omp-extensions/tests/papercut.test.mjs
```

# OMP as a Company OS driver

Company OS owns company identity, run admission, policy, approvals, and the
ledger. OMP supplies the terminal interface and provider harness. An OMP MCP
profile is a connection convenience; it is not a Company OS run grant.

## Connect a manual OMP profile

Start the Company OS host, then authorize the current CLI session on an approved
device:

```bash
companyos login --company COMPANY_ID
companyos connect omp
```

`connect omp` verifies the selected company through the host, starts the CLI
bound MCP server for a live `company_os_health` and `company_os_get_company`
call, refreshes `~/.omp/agent/mcp.json`, and runs `omp plugin doctor`. The
profile contains a local executable path and no bearer, principal token, or
refresh token. The MCP server refreshes the CLI session on each call. If the
session expires, is revoked, or changes company, it refuses further calls.

This profile exposes only selected read tools. It cannot create or mutate
Company OS state. `--agent-dir PATH` targets another OMP agent directory. A
failed host, CLI, or MCP probe leaves the profile untouched. A doctor failure
reports an error after writing the profile.

## Governed work

`companyos chat` attaches a terminal prompt to Zeron's governed OMP ACP engine.
Zeron admits the run through the Company OS host and the broker launches OMP
with a private, grant limited MCP profile and native action guard. This command
is a terminal projection of the engine; it does not yet launch OMP's own TUI.
The user-facing reply must not be treated as evidence of a host turn receipt.

Each governed MCP callback sends its signed run grant to the host's
`capability-actions/authorize` route before the tool handler runs and settles
the exact action afterward. The host checks the live run, tenant, principal,
tool ceiling, expiry, and grant issuance. It records allowed, denied, approval,
and settlement events in the governance ledger. The local JSONL audit remains
a summary input for Zeron's turn receipt, not the authority for the tool call.
A manual `omp` session through `companyos connect omp` remains read only and
does not create an accountable run.

Live installed OMP evidence on 2026-10-03: a `company_os_health` call in run
`7da722ac-a140-4ae5-8fce-289dec605369` has host authorization and settlement
receipts in `governance/events`. A later attempt to create a task through native
shell in run `fca8efc0-d366-4422-a5b3-101db9126ca6` was denied before the
shell effect and produced pending approval request
`a2b31fff-3383-4217-beb0-5f07b1bbe7be`. A subsequent host task-list read
returned 63 tasks and no `Approval gate probe` task. These prove the host action boundary;
they do not prove model-step receipts or turn receipt parity. The read run's
`execution-events` stream was empty, and Zeron reported HTTP 401 during its
settlement. The terminal client must not advertise a complete governed receipt
until a fresh installed run returns one from the host.

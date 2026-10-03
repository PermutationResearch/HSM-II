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

For an accountable run, the Company OS host admits the run and issues a signed
capability grant. The provider broker verifies it and launches `omp acp` with a
private, grant limited MCP profile and native action guard. The host records
turn outcomes and native action receipts; consequential native actions remain
subject to human approval.

The current MCP audit is local JSONL with run ID and tool name. The desktop
runtime includes deduplicated MCP tool names and token totals in a host turn
receipt. Ordinary MCP API requests do not yet carry the signed run grant to
the host, and individual model steps do not each have a host receipt. A manual
`omp` session does not create an accountable run receipt.

The release proof still requires an installed OMP session with a live MCP call,
an attributed host run/receipt, and a consequential action refused before human
approval. `omp plugin doctor` alone does not provide that proof.

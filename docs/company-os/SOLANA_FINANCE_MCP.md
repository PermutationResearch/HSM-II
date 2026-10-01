# Solana financial evidence via MCP

Company OS can register `scripts/solana-readonly-mcp.mjs` as an optional local
stdio MCP server. It exposes three read-only tools: public SOL/USDC/USDT wallet
balances, recent transaction signatures, and transaction status with SOL balance
changes. It holds no private keys and has no transfer, swap, or signing tool.

## Register in Company OS

In the Company's MCP registry, add a server with these fields:

| Field | Value |
| --- | --- |
| Key | `solana_readonly` |
| Label | `Solana public ledger` |
| Category | `finance` |
| Transport | `stdio` |
| Command | `node` |
| Args | Absolute path to `scripts/solana-readonly-mcp.mjs` in this checkout |
| Auth mode | `none` |
| Protocol version | `2025-06-18` |
| Optional environment reference | `SOLANA_RPC_URL` |

A company cannot launch a stdio server the host operator has not listed.
Before registering, the operator adds the exact command line to
`HSM_MCP_STDIO_ALLOWED` in the Company OS runtime environment, as a JSON array
of argv arrays, then restarts the runtime:

```bash
HSM_MCP_STDIO_ALLOWED='[["node","/absolute/path/to/scripts/solana-readonly-mcp.mjs"]]'
```

The match is exact, argument for argument. Any other command or argument is
refused with `mcp_stdio_launch_not_allowlisted`.

The registry records a connector descriptor digest and starts the connector
untrusted. Review that exact digest and have a principal other than the one
that registered it trust the connector. Then connect, discover its tools, and promote
each desired tool as `read_only`. The tool names are
`solana_wallet_balances`, `solana_recent_signatures`, and
`solana_transaction`. The registry's normal admission and receipt path then
controls calls. Do not promote a future tool by prefix or assume a changed
source has the same effect class.
The descriptor digest covers the command and path, not the bytes at that path;
pin the deployed checkout or copy the script to an immutable installation and
review source updates before replacing it.

The default RPC is `https://api.mainnet-beta.solana.com`. For reliable
production reads, add `SOLANA_RPC_URL` to `env_refs` and set the value in the
Company OS runtime environment under the company's namespace:
`COMPANY_<company id, 32 uppercase hex digits without hyphens>_SOLANA_RPC_URL`.
The server process still receives it as `SOLANA_RPC_URL`. One runtime
environment serves every company, so a company's references resolve only
inside its own namespace. The registry stores only the variable name. The RPC provider sees queried public
addresses; choose one consistent with the company's data policy.

## Evidence boundary

These reads show public chain state at a reported slot or transaction. They do
not prove wallet ownership, invoice identity, bank settlement, fiat conversion,
or that a payment belongs to the company. Reconciliation should link a known
company wallet, an invoice or obligation, chain evidence, and the accounting or
bank system's authoritative record. Price feeds are deliberately excluded.
Public Solana RPC may rate limit or lack older transaction history.

The user-supplied [Stablecorp MCP](https://mystablecorp.xyz/api/mcp) was probed
on 2026-09-24 with MCP `initialize` and `tools/list`. It advertised public FAQ,
knowledge topics, and a formation intake form. It did not advertise wallet,
bank, transaction, or reconciliation reads, so it is not a finance data source
for this workflow. `start_formation_intake` stores contact and company details
with Stablecorp and should be treated as an effectful tool if separately added.

For invoice and bank reconciliation, prioritize an approved accounting or bank
source over a public chain source. The existing Company OS catalog includes
Stripe, but a Stripe billing event alone does not prove bank settlement.

## Verification

`node --test scripts/solana-readonly-mcp.test.mjs` exercises MCP discovery,
public reads, bounded output, and invalid-input refusal against a fake RPC.
Live RPC connectivity is a separate environment check after registration.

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
| Optional environment reference | `COMPANY_<company UUID without hyphens, uppercase>_MCP_SOLANA_RPC_URL` |

The registry records a connector descriptor digest and starts the connector
untrusted. Review that exact digest, trust the connector, connect, discover its tools, and promote
each desired tool as `read_only`. The tool names are
`solana_wallet_balances`, `solana_recent_signatures`, and
`solana_transaction`. The registry's normal admission and receipt path then
controls calls. Do not promote a future tool by prefix or assume a changed
source has the same effect class.
The descriptor digest covers the command and path, not the bytes at that path;
pin the deployed checkout or copy the script to an immutable installation and
review source updates before replacing it.

The default RPC is `https://api.mainnet-beta.solana.com`. For reliable
production reads, set `COMPANY_<company UUID without hyphens, uppercase>_MCP_SOLANA_RPC_URL`
to an approved RPC endpoint in the Company OS runtime environment and add that
exact variable name to `env_refs`. The registry stores only the variable name.
The RPC provider sees queried public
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

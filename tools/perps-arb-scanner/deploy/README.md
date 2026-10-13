# Deploying Arb Radar (one public endpoint)

One domain serves everything: the dashboard (`/`), REST (`/v1/*`, including the Robinhood Chain data under `/v1/chain/*`), MCP for agents (`/mcp`) and the OpenAPI spec (`/v1/openapi.json`). One API key, or one stake-for-access key, covers it all.

```
internet ──TLS──> Caddy :443 ──> radar :8787  (Arb Radar gateway: auth, API, MCP, dashboard)
                                   └─ 127.0.0.1:8123  chain (Robinhood Chain data service, private)
```

The chain service shares the gateway's network namespace and listens on loopback only, so it is never reachable from outside.

## What you need first (accounts and payment are yours to set up)

1. **A server.** Any Linux VM with Docker (4 vCPU / 8 GB RAM / 80 GB disk is comfortable; the Rust build is the heaviest step).
2. **A domain.** Point an A/AAAA record (for example `radar.example.com`) at the server. Caddy obtains the TLS certificate automatically on first start.
3. **A paid Solana RPC.** Helius, Triton One or QuickNode. The public endpoint rate-limits simulations and account reads within seconds (measured: about 80% of dry-run simulations refused). A Yellowstone gRPC endpoint is optional and enables event-driven scans.
4. **Robinhood Chain RPC.** The official endpoint works for reads; a dedicated node (or a paid provider, once available) is faster.

## Steps

```sh
cd tools/perps-arb-scanner/deploy
cp env.example .env                     # DOMAIN, SOLANA_RPC_URL, ROBINHOOD_RPC_URL ...
cp secrets/api-keys.toml.example secrets/api-keys.toml
docker compose build
# One key per client: the token prints once (give it to the client), and the
# [[keys]] entry it prints (a hash only) goes into secrets/api-keys.toml.
docker compose run --rm --no-deps radar api-key --id first-client --scopes read,stream,mcp
# Optional paper simulator client: REST reads plus paper-event writes only.
docker compose run --rm --no-deps radar api-key --id paper-sim --scopes read,paper
docker compose up -d
```

Then open `https://<DOMAIN>/`, paste the key, and connect agents:

```sh
claude mcp add --transport http arb-radar https://<DOMAIN>/mcp --header "Authorization: Bearer <key>"
```

## Notes

- **Source of truth.** Build from a committed checkout. Both halves are tracked: `tools/perps-arb-scanner` (gateway) and `web/market-desk` (chain service). The ignored `website-clones/robinhoodtrenches-clone` is a legacy local copy; never build from it.
- **Stake-for-access.** After the access token and `AccessStaking` are deployed, uncomment `[access]` in `config.toml`. Wallets can then sign in from the dashboard's Connect tab.
- **Data.** The gateway's WAL (`/app/data/wal`) and the chain service's capture (`chain-runtime` volume) grow over time. Size the disk for the retention you want; this record is the track record institutions will ask for.
- **Lanes.** `LANES` in `.env` selects what runs. `solana-atomic` needs the paid Solana RPC to be useful.
- **Paper records.** Candidate snapshots and reported simulated fills/funding persist under `/app/data/signals/paper-trades.jsonl`. Backpack↔Meteora is spot/spot, so funding is marked not applicable. No paper event submits an order.
- **Never in the image or repo:** `.env` and `secrets/api-keys.toml` (both git-ignored).

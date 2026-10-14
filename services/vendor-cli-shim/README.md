# vendor-cli-shim

Adapts a vendor coding CLI to the Company OS typed worker frame protocol, so it
runs as a governed child session instead of an unsupervised subprocess.

Spawned by the host (`src/company_os/coding_worker_runtime.rs`) as the
allowlisted executable of the `vendor_cli` containment tier. Not run by hand.

See [docs/company-os/VENDOR_CLI_LANE.md](../../docs/company-os/VENDOR_CLI_LANE.md)
for the tier's containment model, provider status, and configuration.

## What it does

1. Reads the run manifest from stdin; answers the handshake with the run token.
2. Points the CLI at the **executor's MCP server** as its only tool source, with
   its native file mutators refused.
3. Spawns the vendor CLI.
4. Translates the CLI's native event stream into `WorkerFrame`s on stdout.
5. Emits exactly one `terminal`.

The host manifest may include the immutable `host_model_binding` snapshot. The
shim validates and carries it into the provider launch; Claude Code and Codex
receive the bound effective model through their provider-supported `--model`
flag. A missing or contradictory binding is a host admission error, not a
permission to select a local default.

## The shim is not in the tool path

```text
vendor CLI --MCP/stdio--> executor MCP --HTTP--> executor (governed registry)
     |
     | native stream
     v
   shim --NDJSON frames--> host
```

Tool calls go straight from the CLI to the executor — the same governed registry
the retired Claude harness drove. The shim translates a stream and owns no
capability of its own, which is why it stays this small.

**stdout belongs to the frame protocol.** A stray `console.log` corrupts the
stream — use `diagnostic()` from `frames.ts`, which writes to stderr.

## Adding a provider

Implement `ProviderAdapter` (`src/types.ts`) and register it in `ADAPTERS`
(`src/index.ts`). An adapter owns exactly three things — writing its CLI's
config, building its argv, and translating its stream — so it cannot bypass
governed re-entry.

Where the deny mechanism lives differs per CLI, and both shapes are supported:

- **argv-based** (Claude Code: `--disallowedTools`) — `buildArgv` passes it and
  **throws** when `disallowedNativeTools` is empty.
- **config-based** (Gemini: `excludeTools` in `settings.json`) — `prepare`
  writes it and **throws** when the list is empty. Config that lives in the home
  directory goes under `launch.home`, the run's disposable HOME inside the
  clone — never the operator's real config.

Two invariants either way:

- Refusing native mutators is non-optional. Launching without it lets the CLI
  write directly to the clone while the run still looks governed.
- `translate` must never emit `tool_request`. Requests come from the MCP bridge
  only; emitting one from the stream would execute the tool twice.

Also flip `VendorProvider::is_enabled` on the host — it gates admission, and both
halves must agree.

## Development

```bash
npm install && npm run typecheck && npm test
```

Tests are deterministic: no network, no vendor CLI, no database.

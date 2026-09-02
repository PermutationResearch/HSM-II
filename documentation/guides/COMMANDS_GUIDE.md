# HSM-II command guide

The simulation-era HSM-II Studio and its `open-viz.command` /
`open-hypergraphd.command` launch path were retired on 2026-08-31.
The compatibility launchers now open the Company Console graph when the
canonical stack is already running; they do not start the legacy Studio.

## Supported Company OS commands

| Goal | Command |
| --- | --- |
| Start the canonical stack | `bash scripts/company-os-up.sh` |
| Open the Console in development | `npm --prefix web/company-console run dev` |
| Verify Console behavior | `npm --prefix web/company-console test` |
| Verify the Rust core | `bash scripts/cargo-reliable.sh check --lib` |
| Run sacred-loop proofs | `bash scripts/company-os-sacred-loops.sh` |

Company Console is served at `http://127.0.0.1:3050`. Its supported graph,
council, context, runtime, quality, and run-receipt views replace the old
Studio tabs.

## Legacy simulator diagnostics

`hyper-stigmergy` and `hypergraphd` remain default-off compatibility binaries
behind the `legacy-roodb` feature. Their JSON/WebSocket endpoints are internal
diagnostic seams, not a supported product UI or operator workflow. See
[`docs/company-os/STUDIO_RETIREMENT.md`](../../docs/company-os/STUDIO_RETIREMENT.md).

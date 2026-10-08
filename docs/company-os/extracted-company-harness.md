# Extracted Company harness (retired)

The `driver=company` path of `services/claude-harness` `POST /run` is retired.
It proxied Rust `execute-worker` and re-derived a second completion lifecycle
from the worker's event stream, alongside the Rust runtime that already owns
admission, execution, settlement, and receipts.

| Need | Path |
|------|------|
| Company task execution | Rust `execute-worker` → `rlm_repl` or `hsm_native_worker` (`RuntimeSession`) |
| Governed Claude Code task | `vendor_cli:claude_code` lane via [`services/vendor-cli-shim`](../../services/vendor-cli-shim/README.md) |
| Claude Code protocol/eval runs | `services/claude-harness` `POST /run` (driver omitted, `claude`, or `claude_cli`) |
| Ax typed turns and AxGEPA | `services/claude-harness` `POST /run-ax`, `POST /optimize-ax` |

`/run` refuses `driver=company` with HTTP 410, including when it comes from a
stale `HSM_HARNESS_DRIVER=company`. The Rust controlled-execute endpoint
likewise rejects `backend=claude_harness` and `backend=ax_harness` with HTTP
410. `HSM_HARNESS_DRIVER` and `HSM_OPERATOR_EXTRACTED_HARNESS` are no longer
exported by `scripts/company-os-up.sh` or `config/qwen3-ollama.env`.

The harness sidecar still starts only with `HSM_CLAUDE_HARNESS=1`; the default
Company OS profile leaves it off.

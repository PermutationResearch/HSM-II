# Apple Container Sandbox

Company OS can use Apple Container as the local sandbox provider on macOS:

```bash
brew install container
brew install lazycontainer
export HSM_SANDBOX_PROVIDER=apple_container
```

This enables the `company_sandbox_exec` tool and tells ToolRegistry policy that risky execution should not run directly on the host.

## What It Is For

- Run risky tools in isolated Linux containers.
- Give agents temporary workspaces instead of host filesystem access.
- Make eval/harness runs reproducible with OCI images.
- Run external adapters locally without Docker Desktop.
- Give ToolRegistry a real “execute this in sandbox” backend.
- Apply policy/reputation: a low reputation agent gets container-only execution instead of host tools.
- Make Mac-local development closer to production by using OCI images.

## Runtime Behavior

When `HSM_SANDBOX_PROVIDER=apple_container` is set:

1. `company_sandbox_exec` runs `container run` with an OCI image.
2. The run receives a mounted temporary `/workspace`.
3. Only caller-supplied `env` values, filtered through `env_allowlist`, reach the container. Host environment variables are never read.
4. Output is capped by `max_output_bytes`.
5. Execution is capped by `timeout_ms`.
6. Network is off (`--network none --no-dns`). A caller can request network only after the operator sets `HSM_APPLE_CONTAINER_NETWORK=allow`; otherwise a `"network": true` request is refused. The operator decides egress, never the model.
7. ToolRegistry blocks direct risky or low reputation host execution and points the caller to `company_sandbox_exec`.

The provider is intentionally explicit. If Apple Container is not selected, `company_sandbox_exec` returns an error instead of falling back to host execution.

## Example

```json
{
  "image": "alpine:latest",
  "argv": ["sh", "-lc", "pwd && ls -la"],
  "env": { "SAFE_FLAG": "1", "SECRET": "not forwarded unless allowlisted" },
  "env_allowlist": ["SAFE_FLAG"],
  "timeout_ms": 30000,
  "max_output_bytes": 65536,
  "network": false,
  "task_id": "task_123",
  "agent_id": "code-engineer"
}
```

## Workspace UI

The runtime workspace includes an Apple Container sandbox panel showing:

- active sandboxes
- image
- task id
- agent
- logs
- exit status
- install commands
- selected provider state

The panel calls `container list --format json` and `container logs <id>` when the CLI is installed. If the CLI is missing, it shows the install commands and keeps the rest of the runtime UI usable.

## Boundary

Apple Container runs Linux containers on macOS. It is a strong fit for code, tool, data, adapter, and harness execution. It is not a macOS GUI automation sandbox and should not be used as the only isolation layer for screen-driving tools.

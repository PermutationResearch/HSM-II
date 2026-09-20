# Run APEX-Agents through the Codex SDK subscription

> **Archival reference.** This adapter documentation is retained for historical comparison and is not evidence of the current sandbox, credential, or release posture.

The `HarborCodexSdk` adapter runs a Codex thread through the official
`@openai/codex-sdk` package inside each Harbor task container. It refuses to
copy host Codex or API credentials into benchmark containers. Dispatch instead
requires a task-scoped `HARBOR_CODEX_EPHEMERAL_API_KEY`, runs workspace-write
with approval requests enabled, and disables sandbox network access.

Download the public dataset once:

```bash
harbor dataset download mercor/apex-agents-1-1@latest --cache
```

Then smoke-test one cached task from the repository root:

```bash
PYTHONPATH="$PWD" harbor run \
  -p "$HOME/.cache/harbor/tasks/packages/mercor/<task>/<digest>" \
  --agent scripts.harbor_codex_sdk:HarborCodexSdk \
  --model gpt-5.6-terra \
  --agent-env HARBOR_CODEX_EPHEMERAL_API_KEY="$HARBOR_CODEX_EPHEMERAL_API_KEY" \
  --n-concurrent 1 \
  --jobs-dir runs/apex-sdk \
  --job-name apex-sdk-smoke \
  --yes
```

The adapter installs matching `@openai/codex` and `@openai/codex-sdk` 0.155.0,
streams SDK events to `codex-sdk.jsonl`, and converts them to Harbor's ATIF
trajectory. It disables web search and retains the native stream as
`trajectory.native.json`.

The APEX world images are currently AMD64. On an ARM Colima VM, the world can
fail during QEMU-based MCP startup before the agent container starts; use an
x86_64 Docker host for a valid scored run if that occurs.

# APEX-Agents 1.1 × Company OS lab lane

This is an **opt-in external-adapter evaluation lane** for Mercor's
[`apex_loop_truncated_tools_agent`](https://github.com/Mercor-Intelligence/apex_loop_truncated_tools_agent).
It runs the APEX task and Harbor grader in the task sandbox, with a pinned
Company OS Codex adapter as the candidate and the unmodified APEX agent as the
reference comparison. Company OS owns the run lifecycle and evidence receipt.

It is not a production worker backend and it makes no release-support claim.

## What one run proves

```text
Company OS external-adapter run
  -> runner claim
  -> Harbor runs the Company OS adapter in the APEX task world
  -> world MCP preflight + native trajectory + ATIF trajectory + verifier result
  -> Company OS progress and terminal evidence receipt
```

The runner reports `success` only when every gate holds:

1. Harbor exits successfully.
2. The selected trial has a numeric verifier reward exactly equal to `1`.
3. Both `trajectory.native.json` (the complete Codex JSON event stream) and ATIF
   `trajectory.json` exist and parse.
4. The ATIF trajectory records a real `tool_search` call and at least one
   `mcp__world__…` call.
5. No public `web_search`, `codex_apps`, or other non-world MCP call appears.
6. The adapter's setup preflight proves `[mcp_servers.world]` and
   `url = "http://world:8000/mcp"` landed in Codex's config and `codex mcp list`
   reports the server.
7. The task, model, adapter revision, and APEX delivery revision are recorded
   in the manifest.

The raw trajectory files stay in the local output bundle. Company OS receives
their paths, sizes, SHA-256 digests, the manifest digest, and the grader outcome
as non-secret evidence. APEX's model-facing output remains subject to its
canonical 200-line / 32 KiB truncation; the native trajectory is retained so the
audit trail is not truncated with it.

This lane does **not** prove native-worker performance, product release
readiness, or a customer workflow. It measures long-horizon tool use against a
real task world, while also proving that the Company OS adapter actually
registered and used that world instead of silently falling back to local files,
public search, or personal connectors. Native Company OS tests remain the lane
for memory, task ledger, policy, DRI routing, and reliability claims.

## Prerequisites

- Docker Desktop or Colima running (QEMU-backed Colima is supported, but world
  startup can need a longer timeout).
- Harbor installed (`uv tool install harbor`).
- A local clone of the APEX agent delivery and its task delivery / Harbor Hub
  task path. Pass the APEX repository root (the directory containing
  `apex_loop_truncated_tools_agent/`) as `--apex-root`.
- On macOS with Colima, keep the task delivery under a host path mounted into
  the VM (for example `/Users/<you>/.cache/harbor/tasks`). A path under
  `/private/tmp` is not mounted by the default profile and can make Docker
  report the task's file-mounted MCP config as “not a directory”.
- `OPENAI_BASE_URL` pointing at the Company OS host model proxy, plus either a
  private `CODEX_AUTH_JSON_PATH` or a separately managed model API key. The
  runner never puts API key material in command arguments.
- A running Company OS API plus valid `HSM_COMPANY_API_BEARER_TOKEN` and
  `HSM_COMPANY_PRINCIPAL_TOKEN`. These stay in the environment or a private
  bearer file; they are never command arguments.

The reference delivery currently identifies itself as APEX-Agents 1.1 and
defaults to 100 steps and a 10,800-second agent timeout. Record the delivery
revision printed in `apex_loop_truncated_tools_agent/manifest.json` alongside
the model and task id for every comparison.

## Run one lab trial

First create a Company OS external-adapter wake with `mode: "noop"` through the
Console or `POST /api/company/companies/:company_id/external-adapter/wake`.
`noop` deliberately creates the governed run without requiring a separate
always-on webhook receiver. Save the returned `run.id`.

Use a stable `externalRunId` when creating that wake. The APEX runner will claim
the returned run id, report progress, and complete the exact same run.

```bash
export OPENAI_BASE_URL="http://host.lima.internal:17322/v1"
export CODEX_AUTH_JSON_PATH="/Users/you/.codex/auth.json"

node scripts/apex-external-runner.mjs \
  --company-id "$COMPANY_ID" \
  --run-id "$RUN_ID" \
  --runner-id "apex-lab-local-01" \
  --apex-root /absolute/path/to/apex-repository \
  --task /absolute/path/to/apex-agents-v1.1/tasks/128-jr-1-f7f95d92 \
  --model gpt-5.6-luna \
  --out runs/apex/128-jr-1-f7f95d92-luna
```

The runner's default agent is
`scripts.company_os_harbor_codex:CompanyOSHostCodex`. It pins Codex `0.155.0`,
disables account apps and public web search, defers MCP discovery behind
`tool_search`, and fails before the model turn if the world server is absent.

The output directory contains:

- `jobs/<job-name>/…` — Harbor's full task logs and trajectories.
- `mcp-preflight.txt` inside the trial agent log — bounded Codex MCP
  registration evidence (also hashed in the manifest bundle).
- `harbor.log` — complete Harbor stdout and stderr.
- `apex-company-os-manifest.json` — run configuration, APEX source revision,
  canonical limits, outcome, and artifact digests.
- `company-os-evidence.json` — bounded evidence supplied to the Company OS
  progress and completion callbacks.

If the task fails, the runner still writes both JSON evidence files and sends a
terminal `error` callback. It never converts a failed reward into success.

## Compare against the reference baseline

Run the unmodified APEX reference agent with the same task-world delivery and
model. This is the capability baseline; the Company OS run is the candidate.
The reference run deliberately has no Company OS callbacks and no adapter
preflight gates.

```bash
PYTHONPATH=/absolute/path/to/apex-repository \
harbor run \
  -p /absolute/path/to/apex-agents-v1.1/tasks/128-jr-1-f7f95d92 \
  -a apex_loop_truncated_tools_agent:ApexLoopTruncatedToolsAgent \
  -m gpt-5.6-luna \
  --job-name apex-reference-128-jr-1-f7f95d92 \
  --n-concurrent 1
```

Compare reward, agent completion time, tool trajectory, model/provider, APEX
source revision, and task-world revision. Compare the Company OS candidate only
after its preflight and trajectory gates pass. Do not compare a result across a
changed model, adapter revision, or changed task delivery as though it were an
agent regression.

## Operating rules

- Start with one task and one model. Repeat it before expanding the task set.
- Keep the reference agent unmodified for the baseline. Any prompt or loop
  change is a separate candidate with its own source digest.
- Treat a missing world MCP call, missing `tool_search`, a failed preflight, a
  personal connector call, or a non-numeric reward as an invalid measurement,
  not a zero-quality model score.
- Treat output bundles as local evidence. Promote nothing to runtime policy
  automatically from this lane.
- Use a bridged wake only after a runner receiver is deployed and its timeout is
  raised above the APEX task budget. The default bridged maximum lifetime is
  shorter than APEX's canonical 10,800-second timeout.

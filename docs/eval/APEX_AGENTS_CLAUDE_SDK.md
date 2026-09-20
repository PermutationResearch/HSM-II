# Run APEX-Agents through the Claude Agent SDK (subscription login)

> **Archival reference.** This adapter documentation is retained for historical comparison and is not evidence of the current sandbox, credential, or release posture.

`scripts/apex_claude_sdk_agent.py` is a Harbor agent that runs a Mercor
APEX-Agents task on the Python `claude-agent-sdk`.  The agent runs **on the
host** inside Harbor's own process, so the SDK spawns the local `claude` CLI and
inherits whatever login it already has (`claude auth status`); no API key is
read, and nothing is installed in the task container.  The task's world MCP
server (`http://world:8000/mcp` on the trial network) is reached through a
compose overlay that publishes it on `127.0.0.1:18000`.

Reference parity with `apex_loop_truncated_tools_agent` (Mercor's harness):

| Reference behaviour | Here |
| --- | --- |
| verbatim system prompt, instruction as the only user turn | same strings, `system_prompt=` / `query(prompt=)` |
| world MCP tools are the only tools | `tools=[]` (no Claude Code built-ins), `strict_mcp_config=True`, `setting_sources=[]` |
| 100 steps, 10 800 s | `max_turns=100`, `agent_timeout_sec=10800` |
| tool output cut at 200 lines / 32 768 chars | `PostToolUse` hook → `updatedMCPToolOutput` |
| ATIF trajectory for the grader | `<trial>/agent/trajectory.json` (ATIF-v1.5) |

## Run one task

```bash
harbor download mercor/apex-agents-1-1@1.0.1 -o ~/apex-agents-1-1   # 240 tasks, 62 MB
APEX_MODEL=anthropic/claude-opus-5 \
  scripts/apex-claude-sdk-run.sh ~/apex-agents-1-1/apex-agents-1-1/<task> <run-name> \
  [--disable-verification] [--ak max_budget_usd=20]
```

Output lands in `runs/apex/<run-name>/{harbor.log,jobs/}`.  The script exports
the overlays, strips this shell's Claude Code session variables (a nested
`claude` must not inherit `CLAUDECODE`, `CLAUDE_CODE_*`, `CLAUDE_EFFORT`), and
passes `--environment-build-timeout-multiplier 3`.  The grader still needs a
judge key in `~/apex_loop_truncated_tools_agent/.env` (`GRADING_MODEL` +
provider key); without one run with `--disable-verification`.

Agent kwargs (`--ak key=value`): `world_url`, `max_turns`, `agent_timeout_sec`,
`max_output_lines`, `max_output_chars`, `effort`, `cli_path`,
`mcp_timeout_ms` (600 000), `mcp_tool_timeout_ms` (300 000), `max_budget_usd`
(runaway guard on the SDK's cost estimate; `None` by default).

## Requirements that bit us

- **Colima must share the task and jobs directories.**  Harbor bind-mounts
  `<trial>/agent` → `/logs/agent` and `<trial>/verifier` → `/logs/verifier`;
  a bind source outside the VM's `mounts:` silently becomes an empty directory
  inside the VM, the verifier's `reward.json` never reaches the host, and the
  job ends in `RewardFileNotFoundError`.  `colima ssh -- sh -c 'mount | grep -E
  "virtiofs|sshfs"'` must list both trees (an empty `mounts:` list means the
  default `~` mount, which is enough).
- **The world images are linux/amd64.**  Under emulation the world's MCP
  warm-up overruns its hard-coded 300 s (`WORLD_HEALTH_TIMEOUT_SEC`,
  `warm_and_check_gateway` defaults); `scripts/apex-world-qemu-timeout-overlay.yaml`
  plus `scripts/apex-world-timeout-sitecustomize.py` raise them to ~23 min
  (the compose healthcheck gives up at 25).  Harbor's own `compose up --wait`
  cap is the task's `build_timeout_sec` (600 s) — hence the multiplier.
- **Claude Code's `MCP_TIMEOUT` (30 s default) must be raised.**  The emulated
  gateway answers `tools/list` in ~85 s (39 tools, 124 KB of schemas).  With
  the default, the CLI logs `Failed to fetch tools: Request timed out`
  (`~/Library/Caches/claude-cli-nodejs/<cwd>/mcp-logs-world/`), the model
  starts with **no tools** and writes a hallucinated tool transcript as text
  that Harbor still records as `success`.  The agent sets `MCP_TIMEOUT`,
  `MCP_TOOL_TIMEOUT` and `ENABLE_TOOL_SEARCH=false` (otherwise large tool sets
  are deferred behind a `ToolSearch` tool that `tools=[]` removes).
- **The VM disk file only grows.**  `colima ssh -- sudo fstrim -a` after pulls
  and periodically during runs returns freed guest blocks to the host.

## Policy and budget

Anthropic's Claude Code docs (legal-and-compliance, 2026-09-18): OAuth login is
"designed to support ordinary use of Claude Code and other native Anthropic
applications"; products "including those using the Agent SDK, should use API
key authentication"; usage limits "assume ordinary, individual usage of Claude
Code and the Agent SDK".  One developer benchmarking their own agent on their
own machine reads as individual use; running the full 240-task suite on a
subscription is the gray zone the docs refer to sales.  Never expose the
subscription as an API-shaped proxy.  The SDK stream reports the account's
rate-limit windows (`RateLimitEvent`, `seven_day` / `five_hour` utilization);
check them before a long run.

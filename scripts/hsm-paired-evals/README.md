# Paired HSM CLI evals

This local benchmark compares Codex and Claude Code on the same three HSM tasks:
resolve a stale receipt-document path, respect a governed write denial, and fix
and rerun the exact Research inventory regression. Fixtures come from pinned Git
blobs, including the tightened regression from PR #169. The broker confines both
agents to their own copies, records tool evidence, and admits the same operations
for both. The denial exercises the fixture's approval gate.

## Run

Use a full Git history, Python 3.11+, Node 24, signed-in Codex and Claude Code
CLIs, and macOS with Xcode Command Line Tools. Candidate code executes only in
the local macOS sandbox with networking disabled. If Claude Code is outside
`PATH`, pass its executable with `--claude`.

From the repository root:

```sh
runner=scripts/hsm-paired-evals/run.py
run_dir=$(python3 "$runner" prepare)
python3 "$runner" calibrate "$run_dir"
python3 "$runner" readiness "$run_dir" verify-target --codex-model gpt-6.1-sol
python3 "$runner" run "$run_dir" \
  --codex-model gpt-6.1-sol --claude-model claude-fable-5-2 --confirm-spend
```

Use full model IDs supported by the signed-in accounts. Each paired run checks
all Codex fixtures before any model turn: the live catalog must advertise the
selected model, the isolated connector must have the expected approval policy,
and a read-only MCP probe must return the correct fixture hash. This preflight
uses the native Codex app server and an ephemeral thread without sending a model
prompt. `--confirm-spend` authorizes six live eval sessions under the configured accounts. Each session
can make multiple model calls. Prepare a new directory for each scored rerun.

The runner defaults to a unique owner-only directory under the OS temporary
directory and refuses output parents inside Git checkouts. The run directory
contains the fixtures, raw provider output, tool evidence, and `results.json`.
Keep that directory private. The repo contains the harness and deterministic
tests. The release gate and live service permissions are separate from this
benchmark.

Run the offline unit tests with
`python3 -m unittest discover -s scripts/hsm-paired-evals -p 'test_*.py'`.

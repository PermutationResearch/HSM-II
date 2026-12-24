# Company OS OMP extensions

This package contains the additive extensions enabled for the Oh My Pi harness
in Company OS Desktop. It intentionally does not replace the governed Company
OS harness or modify the original Pi profile.

Included:

- `unified-edit.ts`, based on `mitsuhiko/agent-stuff` commit
  `13bc8f87970bec8830aab0f1c0487d35aa7c0917`. Unified edit carries a small
  OMP 17.3 compatibility shim for unified-patch generation and per-file
  mutation serialization; its parsing and edit behavior remain upstream, and its
  renderers target OMP 19.2's rows API. The former `btw.ts` side channel is
  retired: omp's built-in `/btw` covers it.
- `sandbox/index.ts`, pinned from `earendil-works/pi` commit
  `d3ab2af969d64997338253c9151190aa1bc33580`. It uses sandbox-runtime 0.0.84,
  the same version as `tools/srt`. After a version change, run
  `bun install --frozen-lockfile` here, then `bun run test:sandbox`, which
  includes a run against the real sandbox.
- `papercut.ts` plus `bin/papercut`, which append operational friction to
  `${PI_CODING_AGENT_DIR:-~/.omp/agent}/papercuts.md`. Set `HSM_PAPERCUT_FILE`
  to select an explicit writable log for both surfaces. The CLI also accepts
  `--file PATH`; `--help` prints usage without writing an observation.
- `git-guard.ts`, which blocks git commands that destroy an unrecoverable
  shared working tree (`git checkout -- <path>`, `git checkout .`,
  `git restore`, `git reset --hard`, `git clean -f`). Claude Code and Codex
  already refuse these via `.codex/hooks/trauma_guard.py` reading
  `.cass/traumas.jsonl`; omp does not read those hooks, so this applies the same
  rule here. `git stash` is deliberately allowed — it is recoverable.

The full Mitsupi package is not enabled because OMP 17.3.5 rejects two
unrelated legacy extensions in that bundle. The isolated current sources above
use the supported extension API and are validated as one local plugin.

Install or refresh:

```sh
omp plugin install ./tools/omp-extensions
```

Ponytail's explicit default is installed from `config/ponytail.json` to
`~/.config/ponytail/config.json`.

Subagent delegation for the omp harness comes from the upstream
[`pi-subagents`](https://github.com/nicobailon/pi-subagents) plugin, installed
pinned rather than vendored here:

```sh
omp plugin install npm:pi-subagents@0.51.0
```

It peer-depends on the `@earendil-works/pi-*` packages omp bundles
(`pi-ai >= 0.80.0`; omp 17.3.5 ships 0.84.2) and passes `omp plugin doctor`
validation. The governed Company OS equivalent is tracked separately in beads.

## Papercut capture in a workspace sandbox

The global default and its existing history stay in place. When that directory
is outside the sandbox's writable roots, select the repository log explicitly:

```sh
tools/omp-extensions/bin/papercut --file tasks/papercuts.md "command failed; safe evidence"
# For the extension and subsequent CLI calls:
export HSM_PAPERCUT_FILE="$PWD/tasks/papercuts.md"
```

Neither option moves, replaces, or truncates earlier observations. Use `--`
before a summary beginning with a dash. Run the capture regressions with
`node --test tools/omp-extensions/tests/papercut.test.mjs` (Node 24).

## pi-fff (fuzzy file finding), adjudicated 2026-08-27

`pi-fff@0.1.12` (ShpetimA/pi-fff, community extension over `@ff-labs/fff-node`;
NOT the same package as `@ff-labs/pi-fff` by the fff.nvim author) is installed
and enabled in the harness lock. Three facts about it matter for governance:

1. **It overrides built-in tool names.** With default features it registers
   tools named `grep` and `read`, replacing the built-ins, and its read
   override fuzzy-resolves the model's approximate path AFTER the `tool_call`
   admission event — so the admitted intent and the executed path can diverge.
2. **It drags upstream pi into the process.** Its peer-deps pull a full
   `@mariozechner/pi-coding-agent@0.73.1` into the plugins tree, and it imports
   runtime values from it (`createGrepTool`, `createReadTool`, `getAgentDir`,
   `CustomEditor`) — so even its fallback grep/read execute upstream's tools,
   not omp's fork's.
3. **It runs native code in-process** (`@ff-labs/fff-node` via ffi-rs, prebuilt
   `fff-bin-darwin-arm64`) with a background repo indexer. Read-only by design.

Standing decision: run it **additive only**. The built-in overrides are
disabled via the feature-state file `~/.omp/agent/extensions/pi-fff.json`:

```json
{ "enabledFeatures": ["autocomplete", "agentTools", "statusUI"] }
```

Governed built-in grep/read stay canonical; the additive `find_files` /
`fff_multi_grep` tools and `@`-autocomplete keep the frecency/fuzzy value and
pass the same admission gate as every other tool (pinned by the
"gates pi-fff extension tools" case in `tests/company-os-governance.test.ts`).
Deleting that feature-state file silently re-enables the overrides on the next
`/reload` — do not remove it without revisiting this section. Any upgrade
(including a move to `@ff-labs/pi-fff`) must be pinned, re-audited for the
three facts above, and must keep the overrides off.

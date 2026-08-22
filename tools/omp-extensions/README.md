# Company OS OMP extensions

This package contains the additive extensions enabled for the Oh My Pi harness
in Company OS Desktop. It intentionally does not replace the governed Company
OS harness or modify the original Pi profile.

Included:

- `unified-edit.ts` and `btw.ts`, based on `mitsuhiko/agent-stuff` commit
  `13bc8f87970bec8830aab0f1c0487d35aa7c0917`. Unified edit carries a small
  OMP 17.3 compatibility shim for unified-patch generation and per-file
  mutation serialization; its parsing and edit behavior remain upstream.
- `sandbox/index.ts`, pinned from `earendil-works/pi` commit
  `d3ab2af969d64997338253c9151190aa1bc33580`.
- `papercut.ts` plus `bin/papercut`, which append operational friction to
  `${PI_CODING_AGENT_DIR:-~/.omp/agent}/papercuts.md`.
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

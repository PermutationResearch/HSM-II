# Blood TLA+

A native Blood CLI and tool pack for Blood Agent and Blood Chat. Blood handles
the tool protocol, model runs, diagnostics, JSON reports and trace viewer.
The standard TLA+ Java tools supply SANY and TLC. There is no Claude, npm or
network dependency at runtime.

## Try it

In a fresh Blood chat, try this prompt.

> Use blood-tla to model two workers claiming one job. Check that at most one
> worker runs it. Show the failing sequence when both can claim after a stale
> read. Then add an atomic claim and check the same invariant again.

The included model is a teaching example. It makes no claim about the
implementation of either app. Both workers can observe a free job. With
`Atomic = FALSE`, both can act on that observation. With `Atomic = TRUE`,
a claim checks availability again in the same atomic action that sets ownership.

```sh
cd "$HOME/.local/share/blood-tla/examples"
blood-tla check Claim.tla
blood-tla check Claim.tla Broken.cfg --json > /tmp/claim-result.json
# Exit 1 is expected for Broken.cfg. Run the next command separately.
blood-tla replay /tmp/claim-result.json
blood-tla replay /tmp/claim-result.json --html > /tmp/claim.html
```

The fixed configuration visits eight distinct states. The broken one reaches
two owners in five states, including the initial state. Replay shows variable
changes and action locations. The HTML output is a standalone document.

## Commands

| CLI                  | Blood chat tool | Result                                     |
| -------------------- | --------------- | ------------------------------------------ |
| `parse Model.tla`    | `tla__parse`    | Syntax, semantics and level checking       |
| `symbols Model.tla`  | `tla__symbols`  | SANY module table, including imports       |
| `smoke Model.tla`    | `tla__smoke`    | Sample up to 50 traces to depth 20         |
| `explore Model.tla`  | `tla__explore`  | One sample trace to depth 20               |
| `check Model.tla`    | `tla__check`    | Finite-state check and any counterexample  |
| `replay result.json` | `tla__replay`   | Recorded state changes without running TLC |

Prefix commands with `blood-tla`. Pass a different .cfg path after the .tla path
to override the same-stem configuration. The first five commands support
`--json`. Exit 0 means the requested operation succeeded, 1 means a violation
and 2 means invalid input or a run failure. Only `checked` denotes a completed
finite model check. Sampling uses seed 1. A successful model check says
nothing about behavior outside the model, its assumptions or its bounds.

Blood loads these six tools from pack.json. Each call uses the agent's normal
command sandbox. The installed pack does not register an MCP server. Other
hosts can run `blood-tla mcp` for JSON-RPC over stdio. For model
tools, provide the full module as `spec` and any TLC configuration as `config`.
Replay accepts the `trace` object from a check. The optional MCP server advertises
the short names such as `check` and `replay`. Use `blood-agent pack off blood-tla`
to disable the pack and `blood-agent pack on blood-tla` to enable it.

## Limits

- One self-contained root module with standard library imports. Local sibling
  modules, custom Java overrides and community module packages are not bundled.
- Use trusted models. Standalone MCP servers run with user permissions. A private
  temporary working directory keeps outputs separate but is not a sandbox.
- One worker, 384 MiB Java heap, 60 seconds for check, 10 seconds for other
  engine runs. Diagnostics are abbreviated after 24,000 bytes. A structured
  trace is included when TLC writes a JSON counterexample up to 200,000 bytes.
  For loops or stuttering, consult TLC's textual diagnostic as well.
- The viewer presents recorded states. It does not evaluate TLA+ animation
  operators or generate an SVG animation.

## Build and test

Use Blood 0.0.23, Java and a recent trusted [tla2tools.jar](https://github.com/tlaplus/tlaplus/releases)
that supports SANY `-error-codes`, TLC `-dumpTrace json` and `-noGenerateSpecTE`.
Tested on macOS arm64 with Java 27 and TLC build 309e489. Node is used for
installation and tests only.

```sh
export TLA2TOOLS_JAR=/absolute/path/to/tla2tools.jar
blood build -o blood-tla
node --test cli.test.mjs
node install.mjs
node --test chat.test.mjs
```

Installation checks the example and creates a new CLI under `~/.local/bin`,
the engine and examples under `~/.local/share/blood-tla`, and an Agent pack in
`~/.config/agent/packs/blood-tla` (or the selected Agent configuration root).
It refuses an existing installation. Set `BLOOD_TLA_JAVA` to override Java.
The chat test copies the installed pack into a temporary profile and connects
the guarded agent to a loopback model double. The checker used in the test is real.

Inspired by [TLA+ AI Tools](https://github.com/photoszzt/tlaplus-ai-tools).
The source package excludes the Java toolchain and third-party plugin code.

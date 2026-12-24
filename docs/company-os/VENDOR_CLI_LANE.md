# Vendor coding-CLI lane

Runs a vendor coding agent (Claude Code, Codex, Gemini, OpenCode) as a governed Company OS
child session, sharing the whole governed spine with the hardened
`coding_worker` lane and differing only in containment.

Backend selector: `vendor_cli:<provider>` (e.g. `vendor_cli:claude_code`). A bare
`vendor_cli` has no provider and is refused — there is no default provider and no
fallback backend.

## Why a second tier exists

The hardened `coding_worker` lane
([`coding_worker_runtime.rs`](../../src/company_os/coding_worker_runtime.rs)) runs
its worker under a Seatbelt profile that is `(deny default)` with `(deny network*)`
and `process-exec` restricted to a **single literal executable**. That is the
correct boundary for an arbitrary operator-supplied worker binary, whose every
effect is supposed to return to the host as a tool frame.

A vendor CLI cannot run there at all: it must reach its provider API, and it must
launch itself and its own subprocesses. So it gets a separate tier
(`Containment::VendorCli`) rather than the hardened tier being loosened.

|                     | `coding_worker`       | `vendor_cli`                                              |
| ------------------- | --------------------- | --------------------------------------------------------- |
| Network             | denied                | **allowed (coarse)**                                      |
| `process-exec`      | one literal path      | shim + vendor binary + MCP runner                         |
| Filesystem writes   | `/dev/null` only      | `/dev/null` + a scratch tree outside the clone            |
| Workspace clone     | n/a                   | **read-only to the CLI**                                  |
| Parent workspace    | read-only             | read-only                                                 |
| Tool execution      | governed re-entry     | executor MCP (out of process)                             |
| Provider credential | none (run token only) | vault key, staged subscription or anonymous OpenCode Free |

The clone being read-only is what makes this tier work without trusting the
vendor CLI: it can study the code but cannot modify it, so every mutation has to
travel the governed path.

## Where governance actually lives

The vendor CLI never executes a Company OS tool itself. It is launched with the
**executor's MCP server** as its only tool source — the same governed registry
the retired Claude harness drove in production — and with its native file
mutators refused.

```text
vendor CLI --MCP/stdio--> executor MCP --HTTP--> executor (governed registry)
     |
     | native stream
     v
   shim --NDJSON frames--> host (ordering, single terminal, settlement)
```

The shim is **not in the tool path**. It translates the CLI's native stream into
typed frames and owns no capability of its own.

Containment comes from three independent controls, none of which need the CLI to
cooperate:

1. **The executor** governs what tools can do — the same choke point every other
   Company OS tool call goes through.
2. **The Seatbelt profile** confines reads to the workspace, clone, and executor
   package, and writes to disposable scratch only. This is the main thing the tier buys: a
   vendor CLI cannot read `~/.ssh` or unrelated repositories.
3. **The native-mutator deny list** keeps file edits on the governed path. If a
   CLI could still call its own `Write`, it would mutate the clone directly, so
   provider enablement is gated on this (below).

### What this lane does NOT get

Being explicit, because an earlier design did route vendor tool calls through
host frames and it is not worth pretending otherwise: vendor tool traffic does
**not** pass through `AdapterSession`, so it gets no `RunAuthority` capability
scoping, no per-tool kill switch, and no reconnect idempotency on tool calls.
Those still apply to the hardened `coding_worker` lane.

What the vendor lane does share: admission and kill switches at run start,
the typed frame protocol for streaming and terminal discipline, process-group
cancellation, and terminal settlement.

That trade was deliberate. Routing tool calls through host frames cost a Unix
socket bridge and a second process — four hops for one tool call — to duplicate
governance the executor already performs.

## Provider status

A provider runs only when `VendorProvider::is_enabled` is true, which requires two
things verified against the real CLI: it accepts a custom MCP server as its tool
source, **and** it can refuse its own native file mutators.

The enablement requirement is **one thing**: the CLI must accept our MCP server
as a tool source, so governed tools are reachable. It is deliberately _not_
"the CLI can disable its native mutators" — see below.

| Provider        | MCP source                       | Native-mutator deny          | Steerable |
| --------------- | -------------------------------- | ---------------------------- | --------- |
| `claude_code`   | `--mcp-config`                   | `--disallowedTools`          | yes       |
| `gemini`        | `mcpServers` in `settings.json`  | `excludeTools`               | no        |
| `codex`         | `mcp_servers` in `config.toml`   | none exists                  | no        |
| `opencode` (v2) | `mcp.servers` in `opencode.json` | `permissions` and `policies` | no        |

Every registered provider is enabled; an unverifiable one is not added in the
first place, so there is no disabled-but-present state to reason about.

Gemini and Codex have no flag pointing at a config file, so theirs are written
into the run's disposable `HOME` — never the operator's real configuration.

### OpenRouter is not in this lane

`vendor_cli:openrouter` is refused with a pointer to the backend that already
does it. Driving an OpenRouter model directly is what **`rlm_repl`** does — it
enters the company LLM scope through `model_gateway.rs` and runs a governed tool
loop. An `openrouter_inline` provider here would be a second implementation of a
working one, so it was removed rather than built.

Use `backend: "rlm_repl"` for OpenRouter models; use `vendor_cli:<provider>` when
you specifically want a vendor CLI's own agent loop.

### Native-mutator deny lists are defence in depth, not the boundary

An earlier version of this lane gated enablement on a CLI's willingness to
refuse its own `Write`/`apply_patch`/shell tools. That was the wrong control: it
made containment depend on the vendor's cooperation, and it blocked Codex, which
exposes no such setting at all.

The boundary is the sandbox. **The clone is read-only to the CLI.** A native
write fails with `EPERM` whether or not the CLI honours any flag. Governed
writes still land in that same clone because they are performed by the
**executor service in its own process**, outside this sandbox entirely.

Deny lists are still configured where they exist, because a model that knows a
tool is unavailable stops trying to use it — that is an efficiency win, not a
containment one. An empty deny list (Codex) therefore costs turns, not safety.
Tool names are still never guessed: an unmatched entry is inert, but a wrong one
would imply a refusal that was never configured.

### Codex runs with its own sandbox switched off

Codex sandboxes itself with Seatbelt on macOS, and Seatbelt cannot nest — a
nested attempt fails to launch inside the lane's profile. Its generated
`config.toml` therefore sets `sandbox_mode = "danger-full-access"`.

That reads alarmingly and is not: it means only "Codex adds no boundary of its
own." The enforcing boundary is the lane's profile, which is strictly tighter
than anything Codex would apply to itself — the workspace and clone are
read-only, the only writable tree is a scratch directory outside the clone, and
reads outside the workspace are denied.

## Configuration

### DeepSeek Flash Free through OpenCode

Use the [OpenCode v2 CLI](https://opencode.ai/docs/cli/) with the exact model
`opencode/deepseek-v4.1-flash-free`. OpenCode controls the release behind
this alias and the available quota. The CLI sends prompts to OpenCode.
The [free offer](https://opencode.ai/docs/console/models/) can change. The
launcher prefers `opencode-v2` on PATH, then `opencode`. Set
`HSM_VENDOR_CLI_OPENCODE_BIN` to an absolute executable path to override it.
Check that the executable itself reports v2. The npm launcher may depend on
a Node installation outside the worker's restricted PATH.

For a standalone HSM request from the repository root, run

```bash
export HSM_VENDOR_CLI_OPENCODE_BIN="${HSM_VENDOR_CLI_OPENCODE_BIN:-$(command -v opencode-v2 || command -v opencode)}"
"$HSM_VENDOR_CLI_OPENCODE_BIN" --version
printf '%s\n' 'What is 137 times 29?' | \
  HSM_LLM_PROVIDER_ORDER=opencode \
  bash scripts/cargo-reliable.sh run --example opencode_free
```

For Company OS, build the shim and enable the extra worker option at startup.

```bash
npm --prefix services/vendor-cli-shim ci
npm --prefix services/vendor-cli-shim run build
HSM_OPENCODE_FREE=1 bash scripts/company-os-up.sh
```

The flag starts the executor and adds the CLI to the provider order. It leaves
the chat default, adopted model and default worker unchanged. The launcher
stops if no provider order is set at that point, since `opencode` alone would
replace the default chain. The `claude` execution backend does not set one on its own, so export
`HSM_LLM_PROVIDER_ORDER` yourself there. Company workers
require the exact free model in the approved run binding. For unattended
work, adopt it through the usual company model parity process first.
Existing executor, budget and credential-boundary rules still apply.

- Use `backend: "rlm_repl"` for HSM's own agent loop. The shared
  `LlmClient` sends one JSON conversation on stdin per request, denies CLI
  tools, and verifies the exported session's model and zero cost before
  returning text. Streaming callers receive a buffered answer. The request
  deadline uses `HSM_LLM_HTTP_TIMEOUT_SECS`.
- Use `backend: "vendor_cli:opencode"` for OpenCode's coding loop with the
  governed executor MCP server. Its v2 configuration grants only
  `executor_execute`. The CLI runs from its disposable home so it does
  not load project configuration from the workspace.

To sign in for host-managed inference, create a dedicated OpenCode profile
outside the workspace. Run the following once as the console operator and
approve the browser login. The same command renews a disconnected account.

```bash
(
  umask 077
  profile="$HOME/.hsmii/opencode-v2"
  mkdir -p "$profile" && cd "$profile" || exit 1
  env -i HOME="$profile" PATH=/usr/bin:/bin \
    "$HSM_VENDOR_CLI_OPENCODE_BIN" auth login opencode --standalone
)
```

With `HSM_OPENCODE_FREE=1`, the launcher detects that directory. For a
standalone client or a custom profile, set `HSM_OPENCODE_DATA_HOME` to the
absolute path of the profile's `.local/share` directory. The host CLI checks
for an OpenCode account before submitting the prompt. OpenCode retains login
state and session history in that data directory. Configuration, working
directory and temporary files remain isolated per turn. The sandboxed vendor
coding loop has no access to the host login. Free limits can still apply
after sign-in.

For RLM tool calls, set `HSM_RLM_PRINCIPAL_DIR` on the console to a private
absolute directory outside all agent workspaces. Place the assigned worker's
short-lived company principal token at
`<directory>/<company-uuid>/<company-agent-uuid>.token` with mode `0600`.
Issue it through the company's principal-token flow and grant the worker
the tools scope if the company requires delegation. The console checks the
active company and agent identity and rejects owner and admin credentials.
Only the trusted executor's execution-scoped Company OS source receives the
credential. OpenCode runs with an isolated environment. The transport bearer
and bridge token alone leave the tool callback unauthenticated.

Check Console and API authentication without invoking a model with
`bash scripts/agent-chat-endpoint-check.sh --auth-only`. This checks the
operator and company sessions. Worker callbacks use the separate credential
above. A Company OS worker also needs its normal credential encryption key
and browser lease provider even for a directory listing.

Both paths use `--standalone` for the catalog, run and session export.
The free route pins the model, supplies a fixed title, and requires a successful
session with the matching model and zero cost. A `provider.free-limit` error
stops the run. If OpenCode supplies `retryAfterMs`, the worker reports the
delay in seconds, rounded up. A retry is a new dispatch. There is no paid
fallback. OpenRouter-backed OpenCode workers still require the vault key.

### Codex subscription

The supported local Codex subscription path is:

```bash
HSM_EXECUTION_BACKEND=codex bash scripts/company-os-up.sh
```

The launcher selects `vendor_cli:codex`, starts the executor, and runs the live
preflight before admitting the API. Diagnose the same path without starting the
stack with:

```bash
bash scripts/company-os doctor --execution-path codex --offline
```

Omit `--offline` when the executor is already running. The online doctor checks
its health endpoint as well as the static command, auth, and MCP configuration.

### Recommendations from task details

Set `HSM_DECISION_CODEX_MODEL` in the launcher’s `.env` to enable
**Recommend with Codex** for an open Decision Episode attached to a task. For
example, use `HSM_DECISION_CODEX_MODEL=gpt-6.1-terra` when that model is
available on the configured Codex subscription. A device-authorized company owner or admin submits it. The
native Codex CLI sends the task title and specification, decision question,
objective, alternatives, and expected outcomes to the configured Codex provider.
It also searches current shared memory for the task title and decision question.
Only tag an entry `codex-share` if its contents can be sent to Codex. Eligible
entries apply company-wide or are bound to the exact task. The request receipt
records the ID, version, and digest of each prepared excerpt. The inference
receipt records the same references after Codex responds.

The recommendation records the requested model, the model reported by Codex
when available, the Codex thread, and the inference receipt. The receipt
includes digests of the decision input and the exact assistant output. The
checkpoint field is null when Codex does not attest the weight checkpoint.

An owner or admin verifying downstream memory use must confirm the specific
recommendation by including its `governance:<inference receipt ID>` in the
decision intervention. Resolve the decision and settle the task through its
normal path. When recording a mature, observed outcome, supply
`memory_retrieval_use` with `inference_receipt_id`, `terminal_receipt_id`,
`memory_id`, and `version`. The server checks the accepted recommendation,
the original inference receipt, and the task's current terminal receipt.
The Flywheel calibration report with `choice_class=memory_retrieval` counts
these verified uses by memory version and task result.
Before the next Codex call, current verified uses from the last 30 days break
ties between equally relevant rules of the same scope. The signal applies to
the exact memory ID, version, and content. A reopened source task drops its
signal until a new outcome is verified against its current terminal receipt.

| Variable                         | Purpose                                                                                                             |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| `HSM_VENDOR_CLI_SHIM_CMD`        | Absolute Node.js executable used to launch the shim program.                                                        |
| `HSM_VENDOR_CLI_EXEC_ALLOWLIST`  | Colon-separated; must contain the shim.                                                                             |
| `HSM_VENDOR_CLI_ARGS`            | Exactly one absolute shim program path on the supported Codex path.                                                 |
| `HSM_VENDOR_CLI_ENV`             | Extra env names to pass through (credential-shaped names still refused).                                            |
| `HSM_VENDOR_CLI_TTL_MS`          | Run-authority TTL, clamped to the safe band.                                                                        |
| `HSM_VENDOR_CLI_VERSION`         | Version dimension for kill switches.                                                                                |
| `HSM_VENDOR_CLI_CLAUDE_CODE_BIN` | Claude Code binary. No `PATH` search.                                                                               |
| `HSM_VENDOR_CLI_GEMINI_BIN`      | Gemini binary. No `PATH` search.                                                                                    |
| `HSM_VENDOR_CLI_OPENCODE_BIN`    | Absolute OpenCode executable. The opt-in launcher resolves it from `PATH` unless already set.                       |
| `HSM_VENDOR_CLI_CODEX_BIN`       | Native Codex binary. The launcher resolves npm's JavaScript entry wrapper to this executable before sandboxing.     |
| `HSM_VENDOR_CLI_CODEX_AUTH_FILE` | Explicit private Codex subscription `auth.json`; copied into disposable run state.                                  |
| `HSM_EXECUTOR_MCP_COMMAND`       | Runner for the executor MCP server (pinned `tsx`/`node`).                                                           |
| `HSM_EXECUTOR_MCP_SCRIPT`        | Executor MCP entry point. Its nearest package root is made readable for module resolution.                          |
| `HSM_EXECUTOR_URL`               | Executor HTTP service.                                                                                              |
| `HSM_EXECUTOR_CONTROL_TOKEN`     | Host-only bearer used to register and revoke a short-lived run capability; it is not injected into the vendor lane. |

The host registers a capability bound to the run, company, and canonical clone
root before launch. The vendor MCP config receives only that run capability.
The executor accepts it for code-only `/execute` calls with a fixed workspace
root and timeout; lifecycle routes still require the host control bearer.

The executor MCP paths are required and never guessed from `PATH` or a relative
path — the lane also has to name them in its sandbox profile, so a wrong guess
would either fail opaquely or widen containment.

These names are **disjoint** from the `HSM_CODING_WORKER_*` set on purpose:
configuring one tier must never make the other runnable by accident.

### Credentials

For routes that require a provider API key, it comes from the governed `company_credentials` vault,
company-scoped and decrypted through the same path `model_gateway.rs` uses for
BYO OpenRouter keys. It is injected under exactly one known env name per provider
(`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`).

Generic credential-shaped env passthrough stays refused, including on this tier.
There is no fallback to a process-env key: a company without a connected
credential is refused, not silently satisfied by an ambient one.

The CLI gets a disposable `HOME` in a separate scratch tree, since it writes its
own config and cache and the real home is denied by the profile. Scratch is
destroyed after the attempt; the read-only clone remains as the reviewable run
artifact.

### Kill switches

Each provider registers as its own adapter, so one can be stopped without
touching the others:

```bash
HSM_WORKER_KILL_ADAPTERS=vendor_cli:codex
```

Note this does not match the bare `vendor_cli` family — stopping all of them means
listing each provider, or using the company/global scope.

## Live steer

Inject guidance into a run that is already executing:

```http
POST /api/company/companies/:company_id/runs/:run_id/steer
{ "text": "stop refactoring, just fix the failing test" }
```

For a more explicit steering brief, the legacy `text` field can be combined
with additive `focus`, `constraints`, and `done_when` fields:

```json
{
  "text": "Continue from the current checkpoint",
  "focus": "Repair the failing migration test",
  "constraints": ["Do not change the public API"],
  "done_when": ["The focused test passes and the result is recorded"]
}
```

The fields are individually bounded and the rendered brief remains inside the
existing 16 KiB steer limit. They shape operator guidance only: they do not
grant tool authority, change task state, or replace the durable `run_nudge`
path used by parent/system producers.

Steering makes an autonomous agent act on new instructions, so it is authorized
like moderation, not like a read: an authenticated **operator principal token**
is required, and a claimed actor alone is refused. Delivery mints a redacted
`run_steer_delivered` receipt on the run's task.

### Delivery is verified, never assumed

The call succeeds only if a live run actually accepted the text. Each failure is
distinct, because "your guidance was ignored" and "that run finished" call for
different operator responses:

| Response | Meaning                                                                  |
| -------- | ------------------------------------------------------------------------ |
| `404`    | No such run for this company.                                            |
| `409`    | The run is not `running`, or its session is shutting down.               |
| `501`    | The run is live, but **this provider's CLI cannot take a mid-run turn**. |
| `429`    | The run has not drained its steer queue (bounded at 16).                 |
| `400`    | Empty, or over 16 KiB.                                                   |

The `501` case is the one worth understanding. `claude_code` is launched with
`--input-format stream-json`, which keeps stdin open for further user turns.
`gemini` uses one-shot `--prompt` and has stopped reading input by the time
guidance arrives, so it is refused rather than delivered-and-discarded — the
failure mode that would otherwise leave an operator believing an agent had been
redirected while it carried on with the original task.

`VendorProvider::supports_steer` on the host and `promptOnStdin` in the shim
adapter are two halves of the same fact and a test pins them together.

### Why it rides stdin

A contained worker has no inbound network path — the lane's sandbox denies it —
so the only channel into a running worker is the stdio its run loop already
owns. A steer becomes a `WorkerFrame::Steer` on the host's own outbound
sequence, the same space tool results use, so injecting guidance can never
manufacture a gap in the worker's inbound numbering.

Registration is RAII, so a panicking or cancelled run cannot leave a dead run
advertised as steerable.

## Accepted risks

These are why this is a separate, documented trust tier and not a relaxation of
the hardened one.

- **Egress is coarse.** Seatbelt cannot filter by hostname, so `(allow network*)`
  lets a vendor CLI reach any host. Narrowing it requires pinning the CLI to a
  local proxy, which this tier does not yet do.
- **The exec allowlist is advisory here.** The shim is a Node process and an
  interpreter can exec arbitrary binaries, so `process-exec` is defence in depth
  rather than a boundary. The single-literal guarantee exists only in the
  hardened lane.
- **macOS only.** Other platforms fail closed; there is no unsandboxed
  compatibility path.

# Local project knowledge

Blood Web serves the same selected page as HTML to a browser and as Markdown
to Blood Agent and OMP. Each session reads a snapshot of one Git project.
The operator picks the content, reviews it and starts the server. The server
has no write, task, model, approval or webhook endpoint.

## Start

Use Node 24, a trusted [Blood Web v0.2.0 release](https://github.com/slashml/blood-web/releases/tag/v0.2.0)
and the current Blood tools. Verify the release archive against the
[upstream checksums](https://github.com/slashml/blood-web/blob/5ff64915840608cb10664a480b2d526cf90c66b4/install.sh).
No compiler or dependency download runs when the server starts.

From the trusted port checkout, install the helper next to the tools in a
directory you control. The installer pins the current Node executable so
the helper also works with the agent's minimal PATH. Run it again if Node moves.
Alternatively set `BLOOD_INSTALL_KNOWLEDGE=1` when using the full tools installer.

```sh
bin="$HOME/.local/bin"
node tools/knowledge/install.mjs "$bin"
export BLOOD_WEB_BIN="$bin/blood-web"
"$bin/blood-knowledge" serve --root "$PWD" \
  --docs-root "$PWD/docs-site/public" --doc /guide/operator-handbook
```

The installer also puts opt-in [OMP composer hooks](omp/README.md) under
`$bin/.blood-knowledge/omp`. For a Tern session, pass the installed
`project-prefix.js` to OMP as a trusted extension with the reviewed project
configuration. For Blood's OMP engine, use the installed `blood-omp` there as
`OMP_BIN`. It pins Node even in a minimal PATH. Installation changes no
account settings. To pin a passage in Blood Chat, enter
`/knowledge pin /guide/operator-handbook` and review it before sending.

The docs example requires a previously synced HSM-II public folder. Use
absolute physical paths. The docs folder can come from another trusted checkout.
To include project data, add only the options you need to the same command.
The example names below stand for your reviewed inputs.

| Option                                                     | Page and included fields                                                                                                                                                                                              |
| ---------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--doc /guide/operator-handbook`                           | The canonical export from `route-to-llm.json`. Markdown bytes are preserved. The HSM home page `--doc /` becomes `/handbook`.                                                                                         |
| `--skill-report /absolute/report.json --skill retry-write` | `/skills/retry-write` shows the selected generations, digests, status, confidence when available, counterexample counts and recommended actions from an existing HSM-II `ci-repair-learning.mjs --skills` JSON array. |
| `--issue fx-123`                                           | `/flywheel/fx-123` shows the exact issue ID, status, priority and a filtered title from the source ledger.                                                                                                            |
| `--checkout orbit`                                         | `/checkout` identifies a managed OVNFS workspace, checks its source and allows the reader to work in that copy.                                                                                                       |
| `--watch fixture/port`                                     | `/roboomp` checks the existing watched clone against the selected source via isolated `issues project` inspection.                                                                                                    |
| `--bin-dir /absolute/bin`                                  | Choose the trusted directory containing `code-agent`, `flywheel`, `checkout` and `issues` when running the helper directly from source.                                                                               |

Repeat `--doc`, `--skill` or `--issue` for additional pages. Checkout and watch
pages also list launch input categories when detected. Inspect those files
before starting an agent. A report does not approve a repository, a skill or
an MCP server.

## Read

Keep the server running. Open the printed URL in a browser or set
`BLOOD_KNOWLEDGE_URL` to that full URL in your trusted agent session.
Use the printed URL verbatim, including the random path. In the source
project or the selected copy, try these commands.

```sh
code-agent knowledge
code-agent knowledge /guide/operator-handbook
blood-knowledge read --route /guide/operator-handbook
```

In a Blood Agent or ported OMP chat, use `/knowledge` for the index and `/knowledge /guide/operator-handbook`
for a page. These are local reads. The agent does not submit the page to a
provider. Blood Agent uses its native reader by default. Leave
`BLOOD_KNOWLEDGE_BIN` unset in Agent sessions unless you specifically want
the old helper path. An override must point to a trusted absolute executable.
Isolated agent jobs reject the command. RoboOMP inspection never forwards
the snapshot into unattended work.

The root lists selected routes. The same list is available at `llms.txt` under
the printed URL. Send exactly `Accept: text/markdown` for the Markdown
representation of a page. HTML supports headings and fenced code, escapes
raw markup and loads no remote assets. The launcher deletes staging after
the server loads it. Press Ctrl+C and restart to refresh or revoke a link.

## Shared snapshots and refresh

A single launcher serves the source project and selected OVNFS copy. Reuse the
same private URL within that project. For a reproducible run leave the default
snapshot pinned. For trusted inputs being actively edited, add
`--watch-changes` to `serve`. Each read checks the selected files and project
records. Edits become visible without rotating the URL. The live listener
keeps at most 4 MiB of response bodies in least-recently-used order, separately
from its source data and Blood Web's loaded snapshot. HTML and Markdown use
distinct entries. Blood Web loads the initial folder once and keeps it resident
behind a private URL. On a change, the live listener updates the affected
routes and manifest in memory. It renders changed HTML on demand with the
same renderer used at startup. Unchanged and reverted pages can use the
original Blood Web process. No edit creates a staging folder or restarts
the server. Invalid or revoked inputs stop reads until corrected. Stop the
launcher to revoke the session URL and release the initial snapshot.

## Send a passage and record feedback

Review the page first. The following commands run in the chat editor.

```text
/knowledge /flywheel/fx-123
/knowledge ask /flywheel/fx-123 What would verify the upload recovery?
/knowledge feedback useful
```

Only `ask` sends selected content to the current model. It ranks paragraphs
by distinct matching question words, uses source order for ties and clips on
UTF-8 boundaries. A short page can fit in full. Set `BLOOD_KNOWLEDGE_BYTES`
to 64–8192 before starting Agent to choose the excerpt limit (default 2048).
The label, JSON quoting, question and other prompt sections are additional.
These are bytes. Provider token counts come from actual reported usage.

With the built-in model adapter the passage is attached to the first request,
outside saved message history. Answers can quote it. External engines such as
OMP receive the passage as part of their prompt and can keep their own history.
Only use reviewed pages and authorized providers. Isolated bot jobs stay
disabled. There is no automatic forwarding to RoboOMP.

After an ask, use `/knowledge feedback` to see the local session log path.
Rate the last ask once with `useful` or `miss`. In a shell, join a session's
counters and ratings to the current Flywheel issue using its source Git root.

```sh
blood-knowledge feedback --root "$PWD" --issue fx-123 --log /absolute/session/knowledge.jsonl
```

The log records a project digest, route, turn ID, lookup time, sizes, provider
usage deltas and request outcome. External engines may lack usage counters.
A missing count appears as zero. The report reads Flywheel gate history and
current requirements separately. A useful rating or completed turn cannot
close an issue or certify a repair.

## Inference caching

For the built-in OpenAI Chat and Responses adapters, set
`BLOOD_INFERENCE_CACHE=1` before starting Agent to send a stable
`prompt_cache_key` scoped to the session, directory, account, provider,
model, system prefix and tools. Explicit overrides take precedence. The
provider decides whether to reuse a prefix. Full requests still run, including
tools, and no response replay or warm-up inference is added. The local tests
simulate provider counters. They do not measure provider costs.

### Sharing a passage across workers

In each trusted worker shell, use the same selected project snapshot and
set these variables before launching Blood Agent.

```sh
export BLOOD_INFERENCE_CACHE=project
export BLOOD_KNOWLEDGE_FOCUS='upload recovery'
```

The optional focus replaces the question for paragraph ranking on long
pages. Omit it for normal question-based selection. The byte cap, masking
and explicit request still apply. For example, in two separate chats use
`/knowledge ask /flywheel/fx-123 Design a recovery test` and
`/knowledge ask /flywheel/fx-123 Review the prerequisites`.

The local adapter places the quoted reference in a user message after the
system message, before the conversation, on the first model request only.
Signed histories and picture-based system prompts keep the original order.
The project mode shares a routing hint across equivalent selected references
on supported OpenAI adapters. It includes the project, account, endpoint,
model, system prompt and tools. Changes to those inputs or the selected
text split the hint. Ordinary turns get no project hint. No one worker
receives another worker's history or approvals.

OMP gets the quoted passage before the task in its prompt and manages
its own provider routing. Only fresh OMP sessions enter the comparison.
Providers can require a minimum prefix length or choose different backends.
Do not send extra content just to increase the cache hit rate.

Use `/knowledge feedback` to find each session's log. From the source
project root, select the logs explicitly.

```sh
blood-knowledge reuse --root "$PWD" --route /flywheel/fx-123 \
  --log /absolute/worker-one/knowledge.jsonl --log /absolute/worker-two/knowledge.jsonl
```

Each group represents matching Agent-side reference and configuration
digests. The report counts the first eligible ask per group per log.
It excludes later tool calls, failed turns and unavailable usage from the
token ratio. OMP input includes fresh input, cache reads and cache writes.
Built-in adapters count cached input within total prompt tokens and can
report zero reads when a provider omits that detail. A group with no
measurable usage gets a null ratio. A cache read may include tool or
system text. It does not establish that another worker caused the hit.
Use controlled cold and warm requests to estimate actual savings.

## Scope

The URL is a local capability. Anyone who can read it can request the selected
pages directly. The reader checks the project path and content digest.
Those checks do not authenticate browser requests. Keep the URL out of logs,
untrusted shells and public messages. Use only trusted binaries and hosts.
Review the content of every selected document and issue title before use.
Filtering common credential patterns cannot identify all sensitive prose.
Never use the project directory itself as the Blood Web serving directory.
HSM reports are summaries of supplied evidence. They grant no trust or
permissions and make no changes to promotion or retirement decisions.

## Test

Run from the port root with previously built binaries and independent temporary
fixtures. The end-to-end test requires a PTY and loopback networking.

```sh
export KNOWLEDGE_BIN_DIR="$HOME/.local/bin"
export AGENT_BIN="$KNOWLEDGE_BIN_DIR/code-agent"
export BLOOD_WEB_BIN="$KNOWLEDGE_BIN_DIR/blood-web"
node --test --test-concurrency=1 tools/knowledge/*.test.mjs tools/agent/{knowledge,project,native-reader,inference-cache}.test.mjs
node --test --test-name-pattern="knowledge link" tools/agent/start-mcp.test.mjs
```

To profile lookups, run the integration test with the same variables.

```sh
KNOWLEDGE_BENCH=1 node --test tools/knowledge/integration.test.mjs
```

This measures a small synthetic issue, checks every response and reports median
and p95 latency after two warmups. The warm reader reuses the Node process.
The helper CLI starts Node, while Agent reads natively. All three paths check the workspace
and digest against the running server. Blood Web keeps the selected snapshot
in memory. Restart pinned snapshots for changes. The client has no persistent copy or
embedding index. The timings exclude UI rendering and provider inference.

For a paired comparison with a previously built Agent, run the following.
Without a baseline binary it compares the current native and helper paths.

```sh
BASELINE_AGENT_BIN=/absolute/previous/code-agent node tools/knowledge/benchmark.mjs
```

This uses a temporary project with 16 generated guides, alternates CLI order,
verifies every returned page and times updates in live mode. macOS includes
the maximum resident set reported by `/usr/bin/time -l` for the CLI invocation.
The metric does not sum all processes.

## Optional live provider measurement

Only run this if you intend to bill a pair of synthetic requests to an
existing OMP provider. This separate benchmark never runs in the test suite.
Use the same trusted binary paths as above and point `OMP_BIN` at your normal
signed-in OMP launcher. Choose an exact provider/model supported by OMP bench.

```sh
OMP_BIN=/absolute/path/to/omp node tools/knowledge/omp-cache-benchmark.mjs --live-omp provider/model
```

The fixture starts an isolated local guide, edits it, verifies the exact 8192
generated bytes through the native agent, stops the local server and gives
that synthetic prefix to OMP bench. No user document, existing conversation or
project checkout is used. The launcher uses its normal account authentication.
Each response is limited to 16 output tokens. The log contains counters and
timings, with no response bodies or credentials. The comparison requires a
cold first request, a changed suffix and no whole-response cache hit. A warm
request with no read evidence does not verify savings. The installed OMP
19.8.15 benchmark cannot isolate cache pairs for Codex WebSocket sessions.

These are provider cold/warm measurements. They do not toggle Blood's
OpenAI-specific routing hint. Report cached input separately from latency and
treat OMP cost fields as estimates.

## HSM-II Rust workers

The [headless Rust transport](../../crates/hsm-agent-cli/PROJECT_PREFIX.md)
supports a reviewed project reference. Use the native reader for the selected
route, review the result, and pass the bounded excerpt explicitly. The
transport never imports a repository automatically.

The local comparison requires trusted absolute paths for `HSM_AGENT_BIN`,
`AGENT_BIN` and `BLOOD_WEB_BIN`. Optionally set `HSM_BEFORE_BIN` to an older
Rust binary. Without it, the same binary handles both orderings.

```sh
node tools/knowledge/transport-benchmark.mjs --offline
```

The separate billable mode takes `--live-omp provider/model`, an absolute
`OMP_BIN` launcher and optionally `OMP_ACCOUNT_HOME` for the guarded OMP
process only. It runs eight independent OMP bench pairs with up to 16
output tokens each. The local listener checks all eight Rust request bodies
against synthetic data before any provider call. Only the verified user
text goes to OMP. The provider receives OMP's own envelope and cache keys.
Use the first request per worker for the comparison and keep the second
request as calibration. A whole-response replay invalidates the sample.

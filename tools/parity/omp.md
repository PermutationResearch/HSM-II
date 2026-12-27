# omp 19.8.11 against Blood `code-agent`: feature checklist (2026-12-27)

Our port: `tools/agent` (file:line below is relative to it).
omp sources: `omp --help`, `omp <cmd> --help`, and the docs inside the binary (`omp read omp://<doc>`; written here as the doc name).
This checklist tracks 187 features on `fix/blood-port-consolidated`. A "yes" means the code exists and has a test where available. The tests may use stand-ins. No paid model was used.

## Linux verification

On 2026-12-27, disposable E2B guests built the agent, checkout and code-index with Blood 0.0.23. They used Git 2.53.0 and Node 24.22.1. Test processes ran with loopback networking only after public dependency setup.

- All 68 Blood tests passed.
- All 84 focused terminal, Git, SSH, update and diagnostics cases passed, including the ANSI shimmer, IME cursor and compact composer tests.
- All 22 crew tests passed, including concurrent merges and terminal interaction. All 6 marketplace and 7 pack tests passed against local Git and HTTP fixtures.
- The initial run passed four login and five registry tests. The latest E2B rerun passed 68 Blood and 39 focused Node tests including OAuth. Login tests use stand-ins. Registry tests exercise local folders, Git, HTTP, configuration precedence and an explicit Skillshare client handoff. The latter checks argument boundaries and failure status without contacting the service.
- All 33 extension and 28 chat tests passed, including the isolated PATH test and a Claude terminal fixture that interrupts and resumes a streamed response. The same fixture suite tests deltas, completed messages and result-only replies.
- All 30 desktop tests passed on Linux with Xvfb, AT-SPI, GTK and Chromium. After changing the launcher to propagate errors, all 8 desktop-more tests passed again. The Wayland and macOS tests use stand-ins.
- All 12 DAP tests passed using GDB, LLDB, debugpy, Delve, js-debug and rdbg. Linux launches use private temporary directories, so the JavaScript adapter and its files were installed under `/usr/local/lib`.
- The goal footer, steering and OMP defaults tests passed with the built `checkout` for writer isolation. The defaults test waits for an answer before sending Ctrl-D because the band composer has no second prompt.
- An earlier Linux run used Git 2.43, lacked the desktop stack and recorded 979 passes, 46 failures and 21 skips in 105 Node files. The E2B results above cover focused suites. They do not certify a rerun of all 105 files.

Size indicates how much code remains. S covers a change in one file, M a module and L a subsystem. Outside lists a required account or external service.

## Tools

| Feature                       | What it does (omp name; source)                                                             | In Blood | Evidence                                                                          | Size | Outside                                               |
| ----------------------------- | ------------------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------------------------- | ---- | ----------------------------------------------------- |
| Shell commands                | `bash` tool (tools/bash.md)                                                                 | yes      | tools.blood:44-52; confine.blood:122                                              | -    | no                                                    |
| Persistent shell state        | `bash` runs in a session shell with builtins (tools/bash.md)                                | yes      | jobs.blood; README "Tools"                                                        | -    | no                                                    |
| Background jobs               | long command returns a job id; `wait`, `/jobs` (tools/bash.md, tools/wait.md, agent-hub.md) | yes      | jobs.blood, `/jobs`                                                               | -    | no                                                    |
| Supervised services           | `bash` with `name`, managed by `omp ps` (`ps --help`)                                       | yes      | jobs.blood; `agent ps`; README "Tools"                                            | -    | no                                                    |
| Interactive PTY               | `bash` PTY mode, `--no-pty` (tools/bash.md)                                                 | yes      | jobs.blood (`terminal`); flags.test.mjs `--no-pty`                                | -    | no                                                    |
| Read text files               | `read` with line ranges (tools/read.md)                                                     | yes      | tools.blood:53-67                                                                 | -    | no                                                    |
| Read directories and archives | `read` on folders, zip/tar (tools/read.md)                                                  | yes      | reads.blood:29-35                                                                 | -    | no                                                    |
| Read images                   | `read` returns images to the model (tools/read.md)                                          | yes      | reads.blood; `chat.pictures`                                                      | -    | no                                                    |
| Read PDF and office documents | `read` converts documents (tools/read.md)                                                   | yes      | reads.blood:29 (textutil, PDFKit)                                                 | -    | no                                                    |
| Read SQLite                   | `read db.sqlite:table:row`; `write` rows (tools/read.md, `read --help`)                     | yes      | reads.blood; README: `write` of `data.db:people` adds or changes a row            | -    | no                                                    |
| Read URLs                     | `read https://…` (tools/read.md)                                                            | yes      | web.blood, with `--web`                                                           | -    | no                                                    |
| Internal URIs                 | `issue://`, `pr://`, `memory://`, `skill://`, `omp://` (`read --help`)                      | yes      | web.blood, recall.blood, digest.blood; memories.test.mjs, small-commands.test.mjs | -    | no                                                    |
| Create or overwrite files     | `write` (tools/write.md)                                                                    | yes      | tools.blood:80-84                                                                 | -    | no                                                    |
| Exact and fuzzy edit          | `edit`, fuzzy anchors (tools/edit.md, settings.md)                                          | yes      | fitting.blood                                                                     | -    | no                                                    |
| Other edit formats            | `edit.mode`: apply_patch, hashline, patch, sloppy, magic (settings.md)                      | yes      | extras.blood, hashline.blood, sloppy.blood, magicedit.blood                       | -    | no                                                    |
| Merge-conflict resolution     | `conflict://N/ours` via `write` (tools/read.md)                                             | yes      | extras.blood (`conflicts`)                                                        | -    | no                                                    |
| Regex search                  | `grep` (tools/grep.md)                                                                      | yes      | tools.blood:89-98                                                                 | -    | no                                                    |
| Glob                          | `glob` (tools/glob.md)                                                                      | yes      | extras.blood (`glob`)                                                             | -    | no                                                    |
| Semantic code search          | `find`, `omp find` (tools/find.md)                                                          | yes      | tools.blood:85-88 (`code_search`)                                                 | -    | no                                                    |
| AST search and rewrite        | `ast_grep`, `ast_edit` (tools/ast-grep.md, ast-edit.md)                                     | yes      | shape.blood (`code_shape`)                                                        | -    | no                                                    |
| LSP navigation and rename     | `lsp`: definition, references, hover, symbols, rename, code actions (tools/lsp.md)          | yes      | lang.blood (`lsp`); tried with clangd only                                        | -    | no                                                    |
| Diagnostics after edit        | LSP diagnostics on write; `--no-lsp` (settings.md)                                          | yes      | lang.blood, faults.blood                                                          | -    | no                                                    |
| Format on write               | `lsp.formatOnWrite` (settings.md)                                                           | yes      | `chat.tidy`                                                                       | -    | no                                                    |
| Debugger                      | `debug` over DAP (tools/debug.md)                                                           | yes      | debug.test.mjs passed all 12 cases with six debuggers in E2B                      | -    | no                                                    |
| Persistent Python/JS cells    | `eval`, `omp setup python` (tools/eval.md, python-repl.md)                                  | yes      | jobs.blood (`eval`)                                                               | -    | no                                                    |
| Browser control               | `browser` in eval; `omp browser-relay` (tools/browser.md)                                   | yes      | browser.blood, browser_relay.blood, browser*.test.mjs                             | -    | no                                                    |
| Desktop control               | `computer` in eval, `/computer` (computer-use.md)                                           | yes      | desktop*.test.mjs passed all 30 in E2B. Real Linux X11, other platforms simulated | -    | no                                                    |
| Web search                    | `web_search`, many providers; `omp search` (tools/web_search.md)                            | yes      | web.blood (`web_search`)                                                          | -    | search vendor keys (some keyless fallbacks, `--help`) |
| Todo list                     | `todo`, `/todo`, on-screen HUD (tools/todo.md)                                              | yes      | `todo`, `/todo`                                                                   | -    | no                                                    |
| Ask the user                  | `ask` form mid-task (tools/ask.md)                                                          | yes      | people.blood                                                                      | -    | no                                                    |
| GitHub tool                   | `github`: PRs, search, run watch (tools/github.md)                                          | yes      | forge.blood (`run_watch`); forge.test.mjs                                         | -    | GitHub                                                |
| GitLab tool                   | `gitlab` (tools/gitlab.md)                                                                  | yes      | sites.blood (looks only)                                                          | -    | GitLab                                                |
| Image generation              | `generate_image` (tools/generate_image.md)                                                  | yes      | make.blood; tested against a stand-in                                             | -    | paid image API                                        |
| Speech file generation        | `tts` tool, `omp say` (tools/tts.md)                                                        | yes      | make.blood (`make_speech`)                                                        | -    | cloud voices optional                                 |
| Security scan                 | `security_scan` (tools/security_scan.md)                                                    | yes      | scan.blood, scan_tool.blood; scan.test.mjs 8/0/0                                  | -    | Codex Security cloud optional                         |
| Binary analysis               | `dsm` in eval: IDA, Ghidra, Binary Ninja (tools/dsm.md)                                     | partly   | Real Ghidra. licensed-adapters.mjs needs licensed IDA and Binary Ninja.           | L    | licensed tools                                        |
| Checkpoint and rewind         | `checkpoint`, `rewind` prune exploration from context (tools/checkpoint.md)                 | yes      | turning.blood; tools-omp.test.mjs                                                 | -    | no                                                    |
| Context notebook              | `context_notes`, `new_context` (tools/context-notes.md)                                     | yes      | notes, think_window.blood (new_context)                                           | -    | no                                                    |
| Report a broken tool          | `omp grievances` (`grievances --help`)                                                      | yes      | tools.blood:99-102,188 (`papercut`)                                               | -    | no                                                    |
| Choose tools                  | `--tools`, `--no-tools` (`--help`)                                                          | yes      | `--tools`, `chat.tools`                                                           | -    | no                                                    |
| Long output kept in a file    | truncated with artifact (blob-artifact-architecture.md)                                     | yes      | tools.blood:163-168                                                               | -    | no                                                    |

## Modes

| Feature                 | What it does                                                                        | In Blood | Evidence                                                        | Size | Outside |
| ----------------------- | ----------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------- | ---- | ------- |
| Interactive chat        | `omp` (`--help`)                                                                    | yes      | chat.blood:35-160                                               | -    | no      |
| Initial message         | `omp "…"` starts a chat with a prompt (cli-reference.md)                            | yes      | `agent chat --say`                                              | -    | no      |
| Headless one-shot       | `-p/--print` (cli-reference.md)                                                     | yes      | chat.blood:38,138; main.blood:10 (`run`), 94 (`ask`)            | -    | no      |
| JSON event output       | `--mode json` (cli-reference.md)                                                    | yes      | wire.blood (`--json`)                                           | -    | no      |
| Structured output       | `--output-schema` (`--help`)                                                        | yes      | `agent ask --schema`                                            | -    | no      |
| RPC server and SDK      | `--mode rpc/rpc-ui`, TS/Python clients (rpc.md, sdk.md)                             | yes      | rpc.blood, client/, rpc.test.mjs 19/0/0, sdk.test.mjs 2/0/0     | -    | no      |
| ACP server (editor use) | `omp acp` (`acp --help`)                                                            | yes      | wire.blood (`--acp`); not tried in a real editor                | -    | no      |
| Plan mode               | read-only planning, `/plan` (rpc.md, `--help`)                                      | yes      | chat.blood:228-237; confine.blood:79                            | -    | no      |
| Plan review screen      | `/plan-review`: annotate, approve the plan (slash-command-internals.md)             | yes      | rounds.blood, orders.blood; views.test.mjs, extensions.test.mjs | -    | no      |
| Separate planning model | `--plan`, `--plan-yolo`, `--plan-yolo-into` (`--help`)                              | yes      | start_plan.blood; start-words.test.mjs, flags.test.mjs          | -    | no      |
| Goal mode               | `/goal`, `--goal`: keep working to an objective (cli-reference.md)                  | yes      | `/goal`                                                         | -    | no      |
| Loop mode               | `/loop` resends a prompt after each turn (rpc.md)                                   | yes      | `/loop`                                                         | -    | no      |
| Scheduled prompts       | `/schedule` (session.md)                                                            | yes      | `agent schedule`; README; `/every` while a chat is open         | -    | no      |
| Vibe mode               | director of persistent workers, `/vibe` (vibe-mode.md)                              | yes      | chat.blood, `/vibe`                                             | -    | no      |
| Autoresearch mode       | optimisation loop, `/autoresearch` (autoresearch.md)                                | yes      | `/research`; crew.test.mjs on Git 2.53.0                        | -    | no      |
| Prewalk                 | hand off to a cheaper model at first edit, `--prewalk` (prewalk.md)                 | yes      | `chat.edit_model`                                               | -    | no      |
| Advisor                 | second model reviews each turn and injects notes, `--advisor` (advisor-watchdog.md) | yes      | `/advisor`                                                      | -    | no      |
| Magic keywords          | `ultrathink`, `orchestrate`… (magic-keywords.md)                                    | yes      | chat.blood (`ultrathink`, `orchestrate`)                        | -    | no      |
| Time limit              | `--max-time` (`--help`)                                                             | yes      | start_table.blood; flags.test.mjs; chat `--minutes`             | -    | no      |
| Cost limit              | `--max-cost`, `--warn-cost` (`--help`)                                              | yes      | start-limits.test.mjs 6/0/0; `--budget`, `--warn`               | -    | no      |

## Subagents

| Feature                        | What it does                                                           | In Blood | Evidence                                                               | Size | Outside |
| ------------------------------ | ---------------------------------------------------------------------- | -------- | ---------------------------------------------------------------------- | ---- | ------- |
| Parallel subagents             | `task` with `tasks[]` (tools/task.md)                                  | yes      | crew.blood                                                             | -    | no      |
| Subagents that write, isolated | `isolated` patch mode (tools/task.md)                                  | yes      | crew.blood, through `checkout`                                         | -    | no      |
| Custom and bundled agent types | `.omp/agents/*.md`, `omp agents unpack` (task-agent-discovery.md)      | yes      | crew.blood, `agent kinds`                                              | -    | no      |
| Model per subagent             | `^model` mention, `task.agentModelOverrides` (task-agent-discovery.md) | yes      | crew.blood (`crew.KIND`)                                               | -    | no      |
| Watch and steer agents         | Agent Hub `Alt+A` (agent-hub.md)                                       | yes      | crew.blood and `/crew` passed all 22 E2B tests, including mouse input. | -    | no      |

## Sessions

| Feature                        | What it does                                                  | In Blood | Evidence                                                               | Size | Outside                             |
| ------------------------------ | ------------------------------------------------------------- | -------- | ---------------------------------------------------------------------- | ---- | ----------------------------------- |
| Saved sessions                 | JSONL per session (session.md)                                | yes      | chat.blood:109; past.blood:31                                          | -    | no                                  |
| Continue last                  | `-c/--continue` (`--help`)                                    | yes      | past.blood:66-73 (`--resume last`)                                     | -    | no                                  |
| Resume by id                   | `-r`, `/resume` (`--help`)                                    | yes      | chat.blood:196; past.blood:66                                          | -    | no                                  |
| Session picker                 | searchable list, pin, delete (keybindings.md)                 | yes      | orders.blood `pick_chat`; flags.test.mjs bare `--resume`               | -    | no                                  |
| Recover interrupted work       | `--restore` reruns the cut turn and subagents (`--help`)      | yes      | saved.blood `restore`; saved.test.mjs                                  | -    | no                                  |
| Fork session                   | `--fork`, `/fork` (`--help`)                                  | yes      | `--fork`, `/fork`                                                      | -    | no                                  |
| Rewind / branch from a message | `/branch`, double Esc (session-tree-plan.md)                  | yes      | compact.blood `/back`                                                  | -    | no                                  |
| Session tree                   | `/tree` jump between branches, labels (tree.md)               | yes      | tree.blood, orders.blood `/tree`, `/label`; session-tree.test.mjs      | -    | no                                  |
| Manual compaction              | `/compact` (compaction.md)                                    | yes      | compact.blood                                                          | -    | no                                  |
| Automatic compaction           | summarise when context fills (compaction.md)                  | yes      | compact.blood                                                          | -    | no                                  |
| Handoff                        | `/handoff` to a fresh session with a brief (compaction.md)    | yes      | `/handoff`                                                             | -    | no                                  |
| Clear / new                    | `/new`, `/clear` (session-operations-…md)                     | yes      | chat.blood:207-214 (`/new`)                                            | -    | no                                  |
| Export                         | `/export`, `--export` to HTML (session-operations-…md)        | yes      | orders.blood                                                           | -    | no                                  |
| Copy or dump transcript        | `/copy`, `/dump` to clipboard (session-operations-…md)        | yes      | `/copy`                                                                | -    | no                                  |
| Share link                     | `/share`, `omp share` encrypted link or gist (`share --help`) | yes      | start_share.blood; share.test.mjs 14/0/0, share-link.test.mjs          | -    | vendor share server or GitHub       |
| Live collaboration             | `/collab`, `omp join`, web client (collab.md)                 | yes      | room.blood; share.test.mjs; own relay, no public vendor relay          | -    | vendor relay                        |
| Streaming and recording        | `omp stream`, `/record`, `play`, `clip` (stream.md)           | yes      | play.blood, relay.blood; saved.test.mjs, play.test.mjs                 | -    | stencil account (record/play local) |
| Import other agents' sessions  | `--from-claude`, `--from-codex`, `--from-agy` (`--help`)      | yes      | saved.blood, agy.blood; saved.test.mjs, flags.test.mjs                 | -    | no                                  |
| Move or pack sessions          | `omp mv`, `omp session pack/unpack` (`mv`, `session --help`)  | yes      | saved.blood, start_cmds.blood; saved.test.mjs, small-commands.test.mjs | -    | no                                  |
| Ephemeral session              | `--no-session`, `--session-dir` (`--help`)                    | yes      | main.blood `fleeting`                                                  | -    | no                                  |
| Session titles                 | generated titles, `/rename` (session.md)                      | yes      | saved.blood `name_it`; saved.test.mjs, flags.test.mjs `--smol`         | -    | no                                  |
| Storage cleanup                | `omp gc` (`gc --help`)                                        | yes      | start_gc.blood; small-commands.test.mjs, start-settings.test.mjs       | -    | no                                  |
| Anonymised bug copy            | `omp anonymize` (`anonymize --help`)                          | yes      | saved.blood; start-words.test.mjs                                      | -    | no                                  |

## Models and providers

| Feature                             | What it does                                                                      | In Blood | Evidence                                                                          | Size | Outside             |
| ----------------------------------- | --------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------------------------- | ---- | ------------------- |
| Pick a model                        | `--model` with fuzzy match (`--help`)                                             | yes      | live.blood, places.blood                                                          | -    | no                  |
| Switch model in chat                | `/model`, `/switch` (models.md)                                                   | yes      | chat.blood:215-222                                                                | -    | no                  |
| List models                         | `omp models` (`models --help`)                                                    | yes      | `agent models`                                                                    | -    | no                  |
| Many native provider APIs           | Anthropic, OpenAI Responses, Gemini, Bedrock… (providers.md, models.md)           | yes      | tongues.blood; tongues.test.mjs 25/0/0 including Bedrock and Vertex               | -    | provider accounts   |
| Local models                        | Ollama, llama.cpp, LM Studio auto-found (providers.md)                            | yes      | places.blood                                                                      | -    | no                  |
| Custom providers file               | `models.yml`: base URL, headers, key commands (models.md)                         | yes      | places.blood (`providers`)                                                        | -    | no                  |
| Subscription OAuth login            | `omp login`, `/login`, `/logout` (`login --help`)                                 | partly   | Discovery, dynamic or registered public clients, scopes, PKCE, issuer checks and refresh. Proprietary subscriptions require vendor clients and accounts. | L    | vendor subscription |
| Key storage                         | encrypted store, `.env`, `omp secrets`, `token` (providers.md)                    | yes      | places.blood (`agent key`)                                                        | -    | no                  |
| Several accounts, balancing, broker | `auth-broker`, `auth-gateway`, `dry-balance` (help)                               | yes      | accounts.test.mjs, broker.test.mjs, gateway.test.mjs, README “dry-balance”        | -    | provider accounts   |
| Role models                         | smol/slow/plan roles, `--smol`, `--slow`, Ctrl+P cycle (`--help`, keybindings.md) | yes      | roles.blood; flags.test.mjs `--smol`, `--plan`, `--models`                        | -    | no                  |
| Model presets                       | `--preset`, `/modelpreset` (models.md)                                            | yes      | places.blood (`models`), profiles                                                 | -    | no                  |
| Thinking level                      | `--thinking`, Shift+Tab, `/effort` (`--help`)                                     | yes      | chat.blood:223-227; main.blood:122 (chat only)                                    | -    | no                  |
| Sampling and service tier           | `/sampling`, `--service-tier`, `/fast`, `/slow` (settings.md)                     | yes      | orders.blood `/sampling`, `/fast`, `/slow`, `/ultrafast`; flags.test.mjs          | -    | some tiers paid     |
| Retry with backoff                  | `retry.*`, `/retry`, F5 (non-compaction-retry-policy.md)                          | yes      | `/retry`; places.blood                                                            | -    | no                  |
| Fallback model chains               | `retry.fallbackChains` (settings.md)                                              | yes      | `chat.fallback`                                                                   | -    | no                  |
| Larger context opt-in               | `/extended-context`, context promotion (models.md)                                | yes      | think.test.mjs `/extended-context`                                                | -    | premium pricing     |
| Token and cost display              | status line and footer (keybindings.md, settings.md)                              | yes      | spending.blood, `/usage`, `/context`                                              | -    | no                  |
| Plan usage limits                   | `omp usage`, `/usage`, saved resets (`usage --help`)                              | yes      | usage.blood, usage_more.blood; start.test.mjs                                     | -    | provider accounts   |
| Usage statistics dashboard          | `omp stats` (`stats --help`)                                                      | yes      | `agent stats --serve`; stats.test.mjs 8/0/0                                       | -    | no                  |
| Model benchmarks                    | `bench`, `if-bench`, `wm-bench`, `size-bench` (help)                              | yes      | stats.test.mjs covers if-bench and wm-bench; size-bench in main.blood             | -    | model spend         |
| Tokenizer count                     | `omp toks` (`toks --help`)                                                        | yes      | `agent count` (the server counts)                                                 | -    | no                  |

## MCP, LSP, extensions, skills, context

| Feature                 | What it does                                                                                                    | In Blood | Evidence                                                                 | Size | Outside              |
| ----------------------- | --------------------------------------------------------------------------------------------------------------- | -------- | ------------------------------------------------------------------------ | ---- | -------------------- |
| MCP over stdio          | `mcp.json` servers (mcp-config.md)                                                                              | yes      | servers.blood                                                            | -    | no                   |
| MCP over HTTP/SSE       | `type: http/sse` (mcp-config.md)                                                                                | yes      | peer.blood                                                               | -    | no                   |
| MCP OAuth               | `auth`/`oauth` fields (mcp-config.md)                                                                           | yes      | signin.blood; tested against a stand-in                                  | -    | server's account     |
| MCP config discovery    | reads project Claude/Codex/OpenCode files, `.mcp.json` (mcp-config.md)                                          | yes      | start_mcp.blood; start-mcp.test.mjs 12/0/0                               | -    | no                   |
| MCP management          | `/mcp add/list/test/enable`, `--only-mcp` (mcp-config.md)                                                       | yes      | `agent mcp`, `/mcp`                                                      | -    | no                   |
| Shared MCP daemon       | servers hosted once for all sessions (mcp-config.md)                                                            | yes      | start-mcp.test.mjs `mcp.shared`                                          | -    | no                   |
| Skills from project     | `SKILL.md`, `/skill:name` (skills.md)                                                                           | yes      | past.blood:118-130; chat.blood:238-241                                   | -    | no                   |
| User and plugin skills  | home-folder, plugin and `--skill` sources, globs (skills.md, `--help`)                                          | yes      | knows.blood, plugs.blood                                                 | -    | no                   |
| Skill registry          | `omp skill install/publish/search` (`skill --help`)                                                             | yes      | Skillshare search, verified installs and token-authenticated publication with --scope. Tested with loopback metadata, tarballs and upload receipts. Account administration still uses omp. | -    | skills.omp.sh        |
| Managed skills          | `manage_skill` (tools/manage_skill.md)                                                                          | yes      | toolmore.blood; tools-omp.test.mjs                                       | -    | no                   |
| Project context file    | `AGENTS.md` in the prompt (context-files.md)                                                                    | yes      | chat.blood:20-21; run.blood:44-45 (root only)                            | -    | no                   |
| Other context files     | `CLAUDE.md`, nested, user-level, `@` imports, sticky `RULES.md` (context-files.md)                              | yes      | knows.blood                                                              | -    | no                   |
| Rules and stream rules  | rules; TTSR interrupts on pattern, `/omfg`, `omp ttsr` (ttsr-injection-lifecycle.md)                            | yes      | guard.blood (`watch`), local engine only                                 | -    | no                   |
| Custom slash commands   | `.omp/.claude/.opencode/commands/*.md` (slash-command-internals.md)                                             | yes      | knows.blood                                                              | -    | no                   |
| `/init`                 | write an AGENTS.md (slash-command-internals.md)                                                                 | yes      | `/init`                                                                  | -    | no                   |
| Hooks                   | `--hook`, block or rewrite tool calls (hooks.md)                                                                | yes      | plugs.blood                                                              | -    | no                   |
| Extensions              | TS modules: tools, commands, UI, providers, `-e` (extensions.md)                                                | yes      | extensions.test.mjs passed all 33 cases, including missing runtimes      | -    | no                   |
| Custom tools            | TS tool modules (custom-tools.md)                                                                               | yes      | plugs.blood (`tools`)                                                    | -    | no                   |
| Plugins and marketplace | `omp plugin`, `/marketplace` (marketplace.md)                                                                   | yes      | market.test.mjs and packs.test.mjs passed all 13 tests in E2B            | -    | third-party catalogs |
| System prompt override  | `--system-prompt`, `SYSTEM.md`, `APPEND_SYSTEM.md`, templates, `render-system` (system-prompt-customization.md) | yes      | template.blood; flags.test.mjs, start-cmds.test.mjs                      | -    | no                   |

## Memory

| Feature                       | What it does                                                    | In Blood | Evidence                                                        | Size | Outside          |
| ----------------------------- | --------------------------------------------------------------- | -------- | --------------------------------------------------------------- | ---- | ---------------- |
| Automatic project memory      | summaries from past sessions, `/memory` (memory.md)             | yes      | digest.blood, memory.blood; memories.test.mjs 25/0/0            | -    | no               |
| Memory tools                  | `retain`, `recall`, `reflect`, `memory_edit` (tools/retain.md…) | yes      | recall.blood (`reflect`); memories.test.mjs                     | -    | no               |
| Learned lessons               | `learn` tool (tools/learn.md)                                   | yes      | `/learn`                                                        | -    | no               |
| Remote / alternative backends | Hindsight, Mnemopi, Sharpshooter (memory.md)                    | yes      | hindsight.blood, bank.blood, decisions.blood; memories.test.mjs | -    | Hindsight server |

## Safety and permissions

| Feature                       | What it does                                                             | In Blood | Evidence                                               | Size | Outside |
| ----------------------------- | ------------------------------------------------------------------------ | -------- | ------------------------------------------------------ | ---- | ------- |
| Ask before a tool runs        | `--approval-mode always-ask/write/yolo`, Approve/Deny (approval-mode.md) | yes      | people.blood                                           | -    | no      |
| Remembered approvals          | `always-ask-cached`, `/forget-approvals` (approval-mode.md)              | yes      | people.blood, `/forget`                                | -    | no      |
| Per-tool and command policies | `tools.approval`, `bash.patterns`, interceptors (settings.md)            | yes      | `allow`, `ask`, `deny`                                 | -    | no      |
| Restricted folders            | `tools.restrictedFolders` (approval-mode.md)                             | yes      | policy.blood; tools-omp.test.mjs, knobs-tools.test.mjs | -    | no      |
| Secret obfuscation            | redact keys before sending to the model (secrets.md)                     | yes      | hide.blood; a net, not a wall                          | -    | no      |

## UI

| Feature                              | What it does                                                                | In Blood | Evidence                                                                     | Size | Outside                 |
| ------------------------------------ | --------------------------------------------------------------------------- | -------- | ---------------------------------------------------------------------------- | ---- | ----------------------- |
| Streaming answers                    | live text (provider-streaming-internals.md)                                 | yes      | chat.test.mjs passed 28 cases, including live interruption and resume in E2B | -    | no                      |
| Markdown rendering                   | headings, lists, tables, code (theme.md)                                    | yes      | paint.blood `coloured`; markdown-look.test.mjs passed all 6 cases            | -    | no                      |
| Tool cards and diffs                 | per-tool renderers, expand with Ctrl+O, `/diff` view (keybindings.md)       | yes      | view.blood, screen_full.blood Ctrl-O; screen-full.test.mjs                   | -    | no                      |
| Thinking display                     | show/hide blocks, Ctrl+T, `--hide-thinking` (keybindings.md)                | yes      | `/thoughts`                                                                  | -    | no                      |
| Status line                          | model, path, git, context, spend (settings.md)                              | yes      | screen_status.blood; screen-rows.test.mjs passed all 25 cases                | -    | no                      |
| Interrupt a turn                     | Esc (rpc.md)                                                                | yes      | line.blood:144; chat.blood:306 (Ctrl-C)                                      | -    | no                      |
| Steer while it works                 | Enter sends a steer; follow-up queue, dequeue (settings.md, keybindings.md) | yes      | screen_edit.blood (unqueued), aside.test.mjs, rpc.test.mjs                   | -    | no                      |
| Side question                        | `/btw`, `/tan` (slash-command-internals.md, extensions.md)                  | yes      | `/btw`                                                                       | -    | no                      |
| Line editing                         | cursor, word and line kill keys (keybindings.md)                            | yes      | line.blood:139-161                                                           | -    | no                      |
| Multi-line and paste                 | Shift+Enter, bracketed paste (keybindings.md)                               | yes      | line.blood:121-129,143                                                       | -    | no                      |
| Paste images                         | Ctrl+V, image attach (keybindings.md)                                       | yes      | `/paste`, Ctrl-V                                                             | -    | no                      |
| Attach files                         | `@file` (cli-reference.md)                                                  | yes      | chat.blood `attached`                                                        | -    | no                      |
| Completion                           | paths, commands, fuzzy popup (slash-command-internals.md)                   | yes      | keys.blood; composer tests on this host had TUI failures                     | -    | no                      |
| Prompt history                       | Up/Down across sessions, Ctrl+R search (keybindings.md)                     | yes      | README Ctrl-R; line.blood                                                    | -    | no                      |
| External editor                      | Ctrl+G (keybindings.md)                                                     | yes      | `/editor`, Ctrl-G                                                            | -    | no                      |
| Vim mode                             | `tui.vimMode` (keybindings.md)                                              | yes      | vim.blood, turn-marks.test.mjs                                               | -    | no                      |
| Custom keybindings                   | `keybindings.yml`, `/hotkeys` (keybindings.md)                              | yes      | screen_keys.blood, README “keybindings.yml”                                  | -    | no                      |
| Mouse, fullscreen transcript, search | `tui.screen: fullscreen`, Alt+/ (keybindings.md)                            | yes      | screen-full.test.mjs 13/0/0, pinned-helper tests passed in crew.test.mjs     | -    | no                      |
| Themes                               | JSON themes, `/theme`, colour-blind (theme.md)                              | yes      | themes.blood, theme_files.blood; theme-files.test.mjs 3/0/0                  | -    | no                      |
| Terminal title and notifications     | notifications when done (cli-reference.md, settings.md)                     | yes      | run.blood:178-197; chat.blood:312                                            | -    | no                      |
| Word prediction and spelling         | ghost text, `omp predict`, `tiny-models` (help)                             | yes      | words.blood; words.test.mjs 6/0/0                                            | -    | no                      |
| Voice dictation and live voice       | push-to-talk, `/live` (keybindings.md, extensions.md)                       | yes      | voice.blood, spoken.blood; voice.test.mjs 25 passed, 3 skipped               | -    | cloud voice for `/live` |
| Git UI                               | `omp git` staging and diff viewer (`git --help`)                            | yes      | git_ui.blood; git-ui.test.mjs 8/0/0                                          | -    | no                      |
| Settings panel                       | `/settings` (settings.md)                                                   | yes      | panel.blood; panel.test.mjs 5/0/0                                            | -    | no                      |

## Commands, config and utilities

| Feature                        | What it does                                                   | In Blood | Evidence                                                                                                     | Size | Outside            |
| ------------------------------ | -------------------------------------------------------------- | -------- | ------------------------------------------------------------------------------------------------------------ | ---- | ------------------ |
| Config file and `omp config`   | global, project and overlay settings, `--config` (settings.md) | yes      | knows.blood, `agent config`                                                                                  | -    | no                 |
| Profiles                       | `--profile`, `--alias` (`--help`)                              | yes      | `--profile`                                                                                                  | -    | no                 |
| Extra workspace folders        | `--add-dir`, `/add-dir` (`--help`)                             | yes      | `--add`, `/add`                                                                                              | -    | no                 |
| Set working folder             | `--cwd` (`--help`)                                             | yes      | main.blood:16,112                                                                                            | -    | no                 |
| Change folder in chat          | `/move` (context-files.md)                                     | yes      | `/move`                                                                                                      | -    | no                 |
| Run a command yourself         | `!cmd` (environment-variables.md)                              | yes      | chat.blood:142,262-273                                                                                       | -    | no                 |
| Help                           | `/help`, `--help` (`--help`)                                   | yes      | chat.blood:181-186; main.blood:3                                                                             | -    | no                 |
| Quit                           | `/quit`, `/exit` (collab.md)                                   | yes      | chat.blood:180                                                                                               | -    | no                 |
| Restart / fresh provider state | `/restart`, `/fresh` (session-operations-…md)                  | yes      | `/restart`                                                                                                   | -    | no                 |
| Pause all agents               | `/pause` (slash-command-internals.md)                          | yes      | crew.blood `/pause`                                                                                          | -    | no                 |
| Context viewer                 | `/context` token breakdown (slash-command-internals.md)        | yes      | `/context`                                                                                                   | -    | no                 |
| Review command                 | `/review` via reviewer agent (slash-command-internals.md)      | yes      | main.blood:51; review.blood:83 (CLI, not in chat)                                                            | -    | no                 |
| Annotate diff or text          | `/annotate` (slash-command-internals.md)                       | yes      | orders.blood; saved.test.mjs                                                                                 | -    | no                 |
| Commit message and changelog   | `omp commit` (`commit --help`)                                 | yes      | start_commit.blood; flags.test.mjs changelog                                                                 | -    | no                 |
| Fix all diagnostics            | `omp cleanse` (`cleanse --help`)                               | yes      | start_cleanse.blood; start-cleanse.test.mjs passed in E2B                                                    | -    | no                 |
| Compress prompt files          | `omp compress` (`compress --help`)                             | yes      | flags.test.mjs compress                                                                                      | -    | no                 |
| Worktrees                      | `omp worktree`, `/wt` (`worktree --help`)                      | yes      | start_cmds.blood; places-git.test.mjs on Git 2.53.0                                                          | -    | no                 |
| SSH hosts                      | `omp ssh` (`ssh --help`)                                       | yes      | hosts.blood; everyday.test.mjs SSH fixture passed in E2B                                                     | -    | no                 |
| Built-in shells                | `omp sh/bash/zsh/shell` (help)                                 | yes      | start_cmds.blood; small-commands.test.mjs                                                                    | -    | no                 |
| Shell completions              | `omp completions` (`completions --help`)                       | yes      | main.blood; start_table.blood                                                                                | -    | no                 |
| Self update                    | `omp update` (`update --help`)                                 | yes      | start_update.blood; start-update.test.mjs passed all 7 cases                                                 | -    | release host       |
| First-run setup                | `omp setup` (`setup --help`)                                   | yes      | setup_steps.blood                                                                                            | -    | no                 |
| Self debug and profiling       | `omp debug`, `/debug` (`debug --help`)                         | yes      | start_perf.blood; `agent debug`                                                                              | -    | no                 |
| Dev and test commands          | `omp grep/read/gallery/render/spot/images` (help)              | yes      | start_cmds.blood, gallery.blood, spot.blood. spot.test.mjs 2/0/0. gallery.test.mjs passed both label formats | -    | spot needs stencil |

## Ours that omp does not have (for context, not to port)

Check-driven `run` with a diff to review (run.blood:201), GitHub `issue`/`post` with a typed yes (issue.blood:232), check on Linux at E2B (away.blood:18), a review verdict as an exit code (review.blood:83), an OS sandbox around every tool (confine.blood:78-134), the confined tools served over MCP (serve.blood:9).

## Not covered

Rows come from help texts and a skim of the docs (headings and first lines for most; a few read further). The full settings list (`omp config list`) was not run, so minor settings are missing. omp has no single documented slash-command list; commands here are the ones named in its docs.

## Counts after this pass

| Status | 2026-12-24 | 2026-12-26 | 2026-12-27 |
| ------ | ---------: | ---------: | ---------: |
| yes    |        114 |        179 |        185 |
| partly |         39 |          8 |          2 |
| no     |         34 |          0 |          0 |
| total  |        187 |        187 |        187 |

The radare2 and Ghidra tests ran with real installations. The licensed
adapters have an opt-in smoke test that compiles a small local fixture. The
automated Linux tests used stand-ins for IDA and Binary Ninja. OAuth tests
exercise discovery, browser callbacks, refresh, logout and redirect refusal
with a local issuer. Skillshare fixtures use local metadata and archives.
The publication test verifies a scoped upload, SHA-512, deterministic
packing, redirect refusal and separation of official and mirror tokens.
Account administration uses the installed omp client. Live subscriptions
and publication have not been exercised.

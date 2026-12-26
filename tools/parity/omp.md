# omp 19.8.11 against Blood `code-agent`: feature checklist (2026-12-24)

Our port: `tools/agent` (file:line below is relative to it).
omp sources: `omp --help`, `omp <cmd> --help`, and the docs inside the binary (`omp read omp://<doc>`; written here as the doc name).
Brought up to date by hand on 2026-12-24 for `feat/agent-more` at af10c4d14. "yes" means the code is there; most rows have a test in `tools/agent`, against stand-in servers. No row was tried with a paid model. Rows for browser control, desktop control, queued messages, clients, model accounts, the context window, the debugger tools and the terminal have been checked against the integrated Blood sources. These rows describe implementation, not a pass on every platform.
Size: S = about a day's change in one file, M = a new module, L = a subsystem. These are judgements, not estimates of time.
"Outside" = needs a paid account or vendor service we do not control.

## Tools

| Feature                       | What it does (omp name; source)                                                             | In Blood | Evidence                                                                    | Size | Outside                                               |
| ----------------------------- | ------------------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------------------- | ---- | ----------------------------------------------------- |
| Shell commands                | `bash` tool (tools/bash.md)                                                                 | yes      | tools.blood:44-52; confine.blood:122                                        | -    | no                                                    |
| Persistent shell state        | `bash` runs in a session shell with builtins (tools/bash.md)                                | yes      | jobs.blood; README "Tools"                                                  | -    | no                                                    |
| Background jobs               | long command returns a job id; `wait`, `/jobs` (tools/bash.md, tools/wait.md, agent-hub.md) | yes      | jobs.blood, `/jobs`                                                         | -    | no                                                    |
| Supervised services           | `bash` with `name`, managed by `omp ps` (`ps --help`)                                       | partly   | jobs.blood: named jobs end with the chat; none outlives it                  | L    | no                                                    |
| Interactive PTY               | `bash` PTY mode, `--no-pty` (tools/bash.md)                                                 | no       |                                                                             | L    | no                                                    |
| Read text files               | `read` with line ranges (tools/read.md)                                                     | yes      | tools.blood:53-67                                                           | -    | no                                                    |
| Read directories and archives | `read` on folders, zip/tar (tools/read.md)                                                  | yes      | reads.blood:29-35                                                           | -    | no                                                    |
| Read images                   | `read` returns images to the model (tools/read.md)                                          | yes      | reads.blood; `chat.pictures`                                                | -    | no                                                    |
| Read PDF and office documents | `read` converts documents (tools/read.md)                                                   | yes      | reads.blood:29 (textutil, PDFKit)                                           | -    | no                                                    |
| Read SQLite                   | `read db.sqlite:table:row`; `write` rows (tools/read.md, `read --help`)                     | partly   | reads.blood:134 (reads only; rows are written through bash)                 | M    | no                                                    |
| Read URLs                     | `read https://…` (tools/read.md)                                                            | yes      | web.blood, with `--web`                                                     | -    | no                                                    |
| Internal URIs                 | `issue://`, `pr://`, `memory://`, `skill://`, `omp://` (`read --help`)                      | partly   | web.blood:67 (`issue://`, `pr://`, `skill://`; no `memory://`)              | M    | no                                                    |
| Create or overwrite files     | `write` (tools/write.md)                                                                    | yes      | tools.blood:80-84                                                           | -    | no                                                    |
| Exact and fuzzy edit          | `edit`, fuzzy anchors (tools/edit.md, settings.md)                                          | yes      | fitting.blood                                                               | -    | no                                                    |
| Other edit formats            | `edit.mode`: apply_patch, hashline, patch, sloppy, magic (settings.md)                      | partly   | extras.blood (`apply_patch`; no hashline or sloppy)                         | M    | no                                                    |
| Merge-conflict resolution     | `conflict://N/ours` via `write` (tools/read.md)                                             | yes      | extras.blood (`conflicts`)                                                  | -    | no                                                    |
| Regex search                  | `grep` (tools/grep.md)                                                                      | yes      | tools.blood:89-98                                                           | -    | no                                                    |
| Glob                          | `glob` (tools/glob.md)                                                                      | yes      | extras.blood (`glob`)                                                       | -    | no                                                    |
| Semantic code search          | `find`, `omp find` (tools/find.md)                                                          | yes      | tools.blood:85-88 (`code_search`)                                           | -    | no                                                    |
| AST search and rewrite        | `ast_grep`, `ast_edit` (tools/ast-grep.md, ast-edit.md)                                     | yes      | shape.blood (`code_shape`)                                                  | -    | no                                                    |
| LSP navigation and rename     | `lsp`: definition, references, hover, symbols, rename, code actions (tools/lsp.md)          | yes      | lang.blood (`lsp`); tried with clangd only                                  | -    | no                                                    |
| Diagnostics after edit        | LSP diagnostics on write; `--no-lsp` (settings.md)                                          | yes      | lang.blood, faults.blood                                                    | -    | no                                                    |
| Format on write               | `lsp.formatOnWrite` (settings.md)                                                           | yes      | `chat.tidy`                                                                 | -    | no                                                    |
| Debugger                      | `debug` over DAP (tools/debug.md)                                                           | partly   | debug.blood; tested against a stand-in, as macOS developer mode is off here | L    | no                                                    |
| Persistent Python/JS cells    | `eval`, `omp setup python` (tools/eval.md, python-repl.md)                                  | yes      | jobs.blood (`eval`)                                                         | -    | no                                                    |
| Browser control               | `browser` in eval; `omp browser-relay` (tools/browser.md)                                   | yes      | browser.blood, browser_relay.blood, browser*.test.mjs                       | -    | no                                                    |
| Desktop control               | `computer` in eval, `/computer` (computer-use.md)                                           | partly   | desktop.blood, desktop*.test.mjs (X11), README “Desktop”                    | L    | no                                                    |
| Web search                    | `web_search`, many providers; `omp search` (tools/web_search.md)                            | yes      | web.blood (`web_search`)                                                    | -    | search vendor keys (some keyless fallbacks, `--help`) |
| Todo list                     | `todo`, `/todo`, on-screen HUD (tools/todo.md)                                              | yes      | `todo`, `/todo`                                                             | -    | no                                                    |
| Ask the user                  | `ask` form mid-task (tools/ask.md)                                                          | yes      | people.blood                                                                | -    | no                                                    |
| GitHub tool                   | `github`: PRs, search, run watch (tools/github.md)                                          | partly   | sites.blood, issue.blood (no run watch)                                     | M    | GitHub                                                |
| GitLab tool                   | `gitlab` (tools/gitlab.md)                                                                  | yes      | sites.blood (looks only)                                                    | -    | GitLab                                                |
| Image generation              | `generate_image` (tools/generate_image.md)                                                  | yes      | make.blood; tested against a stand-in                                       | -    | paid image API                                        |
| Speech file generation        | `tts` tool, `omp say` (tools/tts.md)                                                        | yes      | make.blood (`make_speech`)                                                  | -    | cloud voices optional                                 |
| Security scan                 | `security_scan` (tools/security_scan.md)                                                    | no       |                                                                             | L    | Codex Security cloud optional                         |
| Binary analysis               | `dsm` in eval: IDA, Ghidra, Binary Ninja (tools/dsm.md)                                     | partly   | dsm.blood, dsm_db.blood, dsm.test.mjs (see README for backends)             | L    | licensed tools                                        |
| Checkpoint and rewind         | `checkpoint`, `rewind` prune exploration from context (tools/checkpoint.md)                 | no       |                                                                             | M    | no                                                    |
| Context notebook              | `context_notes`, `new_context` (tools/context-notes.md)                                     | yes      | notes, think_window.blood (new_context)                                     | -    | no                                                    |
| Report a broken tool          | `omp grievances` (`grievances --help`)                                                      | yes      | tools.blood:99-102,188 (`papercut`)                                         | -    | no                                                    |
| Choose tools                  | `--tools`, `--no-tools` (`--help`)                                                          | yes      | `--tools`, `chat.tools`                                                     | -    | no                                                    |
| Long output kept in a file    | truncated with artifact (blob-artifact-architecture.md)                                     | yes      | tools.blood:163-168                                                         | -    | no                                                    |

## Modes

| Feature                 | What it does                                                                        | In Blood | Evidence                                                              | Size | Outside |
| ----------------------- | ----------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------------- | ---- | ------- |
| Interactive chat        | `omp` (`--help`)                                                                    | yes      | chat.blood:35-160                                                     | -    | no      |
| Initial message         | `omp "…"` starts a chat with a prompt (cli-reference.md)                            | yes      | `agent chat --say`                                                    | -    | no      |
| Headless one-shot       | `-p/--print` (cli-reference.md)                                                     | yes      | chat.blood:38,138; main.blood:10 (`run`), 94 (`ask`)                  | -    | no      |
| JSON event output       | `--mode json` (cli-reference.md)                                                    | yes      | wire.blood (`--json`)                                                 | -    | no      |
| Structured output       | `--output-schema` (`--help`)                                                        | yes      | `agent ask --schema`                                                  | -    | no      |
| RPC server and SDK      | `--mode rpc/rpc-ui`, TS/Python clients (rpc.md, sdk.md)                             | partly   | rpc.blood, client/agent_client.{ts,py}, client/sdk, rpc.test.mjs      | L    | no      |
| ACP server (editor use) | `omp acp` (`acp --help`)                                                            | yes      | wire.blood (`--acp`); not tried in a real editor                      | -    | no      |
| Plan mode               | read-only planning, `/plan` (rpc.md, `--help`)                                      | yes      | chat.blood:228-237; confine.blood:79                                  | -    | no      |
| Plan review screen      | `/plan-review`: annotate, approve the plan (slash-command-internals.md)             | no       |                                                                       | M    | no      |
| Separate planning model | `--plan`, `--plan-yolo`, `--plan-yolo-into` (`--help`)                              | partly   | `chat.planner`, committed; `/plan-go` is not committed yet            | S    | no      |
| Goal mode               | `/goal`, `--goal`: keep working to an objective (cli-reference.md)                  | yes      | `/goal`                                                               | -    | no      |
| Loop mode               | `/loop` resends a prompt after each turn (rpc.md)                                   | yes      | `/loop`                                                               | -    | no      |
| Scheduled prompts       | `/schedule` (session.md)                                                            | partly   | `/every`, only while the chat is open                                 | S    | no      |
| Vibe mode               | director of persistent workers, `/vibe` (vibe-mode.md)                              | yes      | chat.blood, `/vibe`                                                   | -    | no      |
| Autoresearch mode       | optimisation loop, `/autoresearch` (autoresearch.md)                                | no       |                                                                       | L    | no      |
| Prewalk                 | hand off to a cheaper model at first edit, `--prewalk` (prewalk.md)                 | yes      | `chat.edit_model`                                                     | -    | no      |
| Advisor                 | second model reviews each turn and injects notes, `--advisor` (advisor-watchdog.md) | yes      | `/advisor`                                                            | -    | no      |
| Magic keywords          | `ultrathink`, `orchestrate`… (magic-keywords.md)                                    | yes      | chat.blood (`ultrathink`, `orchestrate`)                              | -    | no      |
| Time limit              | `--max-time` (`--help`)                                                             | partly   | main.blood:21 (`run/review/ask`, not chat)                            | S    | no      |
| Cost limit              | `--max-cost`, `--warn-cost` (`--help`)                                              | partly   | main.blood:20,126; chat.blood:320 (none for local engine; no warning) | S    | no      |

## Subagents

| Feature                        | What it does                                                           | In Blood | Evidence                                       | Size | Outside |
| ------------------------------ | ---------------------------------------------------------------------- | -------- | ---------------------------------------------- | ---- | ------- |
| Parallel subagents             | `task` with `tasks[]` (tools/task.md)                                  | yes      | crew.blood                                     | -    | no      |
| Subagents that write, isolated | `isolated` patch mode (tools/task.md)                                  | yes      | crew.blood, through `checkout`                 | -    | no      |
| Custom and bundled agent types | `.omp/agents/*.md`, `omp agents unpack` (task-agent-discovery.md)      | yes      | crew.blood, `agent kinds`                      | -    | no      |
| Model per subagent             | `^model` mention, `task.agentModelOverrides` (task-agent-discovery.md) | yes      | crew.blood (`crew.KIND`)                       | -    | no      |
| Watch and steer agents         | Agent Hub `Alt+A` (agent-hub.md)                                       | partly   | crew.blood, `/crew` (commands, no live screen) | L    | no      |

## Sessions

| Feature                        | What it does                                                  | In Blood | Evidence                                                          | Size | Outside                             |
| ------------------------------ | ------------------------------------------------------------- | -------- | ----------------------------------------------------------------- | ---- | ----------------------------------- |
| Saved sessions                 | JSONL per session (session.md)                                | yes      | chat.blood:109; past.blood:31                                     | -    | no                                  |
| Continue last                  | `-c/--continue` (`--help`)                                    | yes      | past.blood:66-73 (`--resume last`)                                | -    | no                                  |
| Resume by id                   | `-r`, `/resume` (`--help`)                                    | yes      | chat.blood:196; past.blood:66                                     | -    | no                                  |
| Session picker                 | searchable list, pin, delete (keybindings.md)                 | partly   | orders.blood `/chats`, `/pin`, `/delete` (numbered, not a picker) | M    | no                                  |
| Recover interrupted work       | `--restore` reruns the cut turn and subagents (`--help`)      | partly   | run.blood:155-169 (`resume` for runs only)                        | M    | no                                  |
| Fork session                   | `--fork`, `/fork` (`--help`)                                  | yes      | `--fork`, `/fork`                                                 | -    | no                                  |
| Rewind / branch from a message | `/branch`, double Esc (session-tree-plan.md)                  | yes      | compact.blood `/back`                                             | -    | no                                  |
| Session tree                   | `/tree` jump between branches, labels (tree.md)               | partly   | compact.blood `/tree` (shows; go there with `/resume`)            | L    | no                                  |
| Manual compaction              | `/compact` (compaction.md)                                    | yes      | compact.blood                                                     | -    | no                                  |
| Automatic compaction           | summarise when context fills (compaction.md)                  | yes      | compact.blood                                                     | -    | no                                  |
| Handoff                        | `/handoff` to a fresh session with a brief (compaction.md)    | yes      | `/handoff`                                                        | -    | no                                  |
| Clear / new                    | `/new`, `/clear` (session-operations-…md)                     | yes      | chat.blood:207-214 (`/new`)                                       | -    | no                                  |
| Export                         | `/export`, `--export` to HTML (session-operations-…md)        | yes      | orders.blood                                                      | -    | no                                  |
| Copy or dump transcript        | `/copy`, `/dump` to clipboard (session-operations-…md)        | yes      | `/copy`                                                           | -    | no                                  |
| Share link                     | `/share`, `omp share` encrypted link or gist (`share --help`) | no       |                                                                   | M    | vendor share server or GitHub       |
| Live collaboration             | `/collab`, `omp join`, web client (collab.md)                 | no       |                                                                   | L    | vendor relay                        |
| Streaming and recording        | `omp stream`, `/record`, `play`, `clip` (stream.md)           | no       |                                                                   | L    | stencil account (record/play local) |
| Import other agents' sessions  | `--from-claude`, `--from-codex`, `--from-agy` (`--help`)      | no       |                                                                   | M    | no                                  |
| Move or pack sessions          | `omp mv`, `omp session pack/unpack` (`mv`, `session --help`)  | no       |                                                                   | S    | no                                  |
| Ephemeral session              | `--no-session`, `--session-dir` (`--help`)                    | yes      | main.blood `fleeting`                                             | -    | no                                  |
| Session titles                 | generated titles, `/rename` (session.md)                      | partly   | `/title`; titles by the model are not committed yet               | S    | no                                  |
| Storage cleanup                | `omp gc` (`gc --help`)                                        | no       |                                                                   | S    | no                                  |
| Anonymised bug copy            | `omp anonymize` (`anonymize --help`)                          | no       |                                                                   | S    | no                                  |

## Models and providers

| Feature                             | What it does                                                                      | In Blood | Evidence                                                                                           | Size | Outside             |
| ----------------------------------- | --------------------------------------------------------------------------------- | -------- | -------------------------------------------------------------------------------------------------- | ---- | ------------------- |
| Pick a model                        | `--model` with fuzzy match (`--help`)                                             | yes      | live.blood, places.blood                                                                           | -    | no                  |
| Switch model in chat                | `/model`, `/switch` (models.md)                                                   | yes      | chat.blood:215-222                                                                                 | -    | no                  |
| List models                         | `omp models` (`models --help`)                                                    | yes      | `agent models`                                                                                     | -    | no                  |
| Many native provider APIs           | Anthropic, OpenAI Responses, Gemini, Bedrock… (providers.md, models.md)           | partly   | tongues.blood (Anthropic, Responses, Gemini, chat; no Bedrock or Vertex); tested against stand-ins | L    | provider accounts   |
| Local models                        | Ollama, llama.cpp, LM Studio auto-found (providers.md)                            | yes      | places.blood                                                                                       | -    | no                  |
| Custom providers file               | `models.yml`: base URL, headers, key commands (models.md)                         | yes      | places.blood (`providers`)                                                                         | -    | no                  |
| Subscription OAuth login            | `omp login`, `/login`, `/logout` (`login --help`)                                 | partly   | through claude/codex CLIs, model.blood:38-54,145                                                   | L    | vendor subscription |
| Key storage                         | encrypted store, `.env`, `omp secrets`, `token` (providers.md)                    | yes      | places.blood (`agent key`)                                                                         | -    | no                  |
| Several accounts, balancing, broker | `auth-broker`, `auth-gateway`, `dry-balance` (help)                               | yes      | accounts.test.mjs, broker.test.mjs, gateway.test.mjs, README “dry-balance”                         | -    | provider accounts   |
| Role models                         | smol/slow/plan roles, `--smol`, `--slow`, Ctrl+P cycle (`--help`, keybindings.md) | partly   | `models`, `planner`, `edit_model` (no cycling key)                                                 | M    | no                  |
| Model presets                       | `--preset`, `/modelpreset` (models.md)                                            | yes      | places.blood (`models`), profiles                                                                  | -    | no                  |
| Thinking level                      | `--thinking`, Shift+Tab, `/effort` (`--help`)                                     | yes      | chat.blood:223-227; main.blood:122 (chat only)                                                     | -    | no                  |
| Sampling and service tier           | `/sampling`, `--service-tier`, `/fast`, `/slow` (settings.md)                     | partly   | `chat.request` (no commands)                                                                       | S    | some tiers paid     |
| Retry with backoff                  | `retry.*`, `/retry`, F5 (non-compaction-retry-policy.md)                          | yes      | `/retry`; places.blood                                                                             | -    | no                  |
| Fallback model chains               | `retry.fallbackChains` (settings.md)                                              | yes      | `chat.fallback`                                                                                    | -    | no                  |
| Larger context opt-in               | `/extended-context`, context promotion (models.md)                                | no       |                                                                                                    | S    | premium pricing     |
| Token and cost display              | status line and footer (keybindings.md, settings.md)                              | yes      | spending.blood, `/usage`, `/context`                                                               | -    | no                  |
| Plan usage limits                   | `omp usage`, `/usage`, saved resets (`usage --help`)                              | no       |                                                                                                    | M    | provider accounts   |
| Usage statistics dashboard          | `omp stats` (`stats --help`)                                                      | partly   | `agent stats` (a table, no dashboard)                                                              | M    | no                  |
| Model benchmarks                    | `bench`, `if-bench`, `wm-bench`, `size-bench` (help)                              | partly   | `agent bench` (speed and cost only)                                                                | M    | model spend         |
| Tokenizer count                     | `omp toks` (`toks --help`)                                                        | yes      | `agent count` (the server counts)                                                                  | -    | no                  |

## MCP, LSP, extensions, skills, context

| Feature                 | What it does                                                                                                    | In Blood | Evidence                                                         | Size | Outside              |
| ----------------------- | --------------------------------------------------------------------------------------------------------------- | -------- | ---------------------------------------------------------------- | ---- | -------------------- |
| MCP over stdio          | `mcp.json` servers (mcp-config.md)                                                                              | yes      | servers.blood                                                    | -    | no                   |
| MCP over HTTP/SSE       | `type: http/sse` (mcp-config.md)                                                                                | yes      | peer.blood                                                       | -    | no                   |
| MCP OAuth               | `auth`/`oauth` fields (mcp-config.md)                                                                           | yes      | signin.blood; tested against a stand-in                          | -    | server's account     |
| MCP config discovery    | reads project Claude/Codex/OpenCode files, `.mcp.json` (mcp-config.md)                                          | no       |                                                                  | S    | no                   |
| MCP management          | `/mcp add/list/test/enable`, `--only-mcp` (mcp-config.md)                                                       | yes      | `agent mcp`, `/mcp`                                              | -    | no                   |
| Shared MCP daemon       | servers hosted once for all sessions (mcp-config.md)                                                            | no       | outside.blood:13 (per turn)                                      | L    | no                   |
| Skills from project     | `SKILL.md`, `/skill:name` (skills.md)                                                                           | yes      | past.blood:118-130; chat.blood:238-241                           | -    | no                   |
| User and plugin skills  | home-folder, plugin and `--skill` sources, globs (skills.md, `--help`)                                          | yes      | knows.blood, plugs.blood                                         | -    | no                   |
| Skill registry          | `omp skill install/publish/search` (`skill --help`)                                                             | no       |                                                                  | M    | skills.omp.sh        |
| Managed skills          | `manage_skill` (tools/manage_skill.md)                                                                          | no       |                                                                  | S    | no                   |
| Project context file    | `AGENTS.md` in the prompt (context-files.md)                                                                    | yes      | chat.blood:20-21; run.blood:44-45 (root only)                    | -    | no                   |
| Other context files     | `CLAUDE.md`, nested, user-level, `@` imports, sticky `RULES.md` (context-files.md)                              | yes      | knows.blood                                                      | -    | no                   |
| Rules and stream rules  | rules; TTSR interrupts on pattern, `/omfg`, `omp ttsr` (ttsr-injection-lifecycle.md)                            | yes      | guard.blood (`watch`), local engine only                         | -    | no                   |
| Custom slash commands   | `.omp/.claude/.opencode/commands/*.md` (slash-command-internals.md)                                             | yes      | knows.blood                                                      | -    | no                   |
| `/init`                 | write an AGENTS.md (slash-command-internals.md)                                                                 | yes      | `/init`                                                          | -    | no                   |
| Hooks                   | `--hook`, block or rewrite tool calls (hooks.md)                                                                | yes      | plugs.blood                                                      | -    | no                   |
| Extensions              | TS modules: tools, commands, UI, providers, `-e` (extensions.md)                                                | partly   | plugs.blood (tools, commands, hooks; no UI or providers in code) | L    | no                   |
| Custom tools            | TS tool modules (custom-tools.md)                                                                               | yes      | plugs.blood (`tools`)                                            | -    | no                   |
| Plugins and marketplace | `omp plugin`, `/marketplace` (marketplace.md)                                                                   | partly   | `agent pack` (Git address or folder; no marketplace)             | L    | third-party catalogs |
| System prompt override  | `--system-prompt`, `SYSTEM.md`, `APPEND_SYSTEM.md`, templates, `render-system` (system-prompt-customization.md) | partly   | `SYSTEM.md`, `--system` (no templates or `render-system`)        | S    | no                   |

## Memory

| Feature                       | What it does                                                    | In Blood | Evidence                                                | Size | Outside          |
| ----------------------------- | --------------------------------------------------------------- | -------- | ------------------------------------------------------- | ---- | ---------------- |
| Automatic project memory      | summaries from past sessions, `/memory` (memory.md)             | partly   | memory.blood (kept on request, not summed up by itself) | L    | no               |
| Memory tools                  | `retain`, `recall`, `reflect`, `memory_edit` (tools/retain.md…) | partly   | memory.blood (no `reflect`)                             | M    | no               |
| Learned lessons               | `learn` tool (tools/learn.md)                                   | yes      | `/learn`                                                | -    | no               |
| Remote / alternative backends | Hindsight, Mnemopi, Sharpshooter (memory.md)                    | no       |                                                         | L    | Hindsight server |

## Safety and permissions

| Feature                       | What it does                                                             | In Blood | Evidence                               | Size | Outside |
| ----------------------------- | ------------------------------------------------------------------------ | -------- | -------------------------------------- | ---- | ------- |
| Ask before a tool runs        | `--approval-mode always-ask/write/yolo`, Approve/Deny (approval-mode.md) | yes      | people.blood                           | -    | no      |
| Remembered approvals          | `always-ask-cached`, `/forget-approvals` (approval-mode.md)              | yes      | people.blood, `/forget`                | -    | no      |
| Per-tool and command policies | `tools.approval`, `bash.patterns`, interceptors (settings.md)            | yes      | `allow`, `ask`, `deny`                 | -    | no      |
| Restricted folders            | `tools.restrictedFolders` (approval-mode.md)                             | partly   | confine.blood:88-103 (fixed deny list) | S    | no      |
| Secret obfuscation            | redact keys before sending to the model (secrets.md)                     | yes      | hide.blood; a net, not a wall          | -    | no      |

## UI

| Feature                              | What it does                                                                | In Blood | Evidence                                                   | Size | Outside                 |
| ------------------------------------ | --------------------------------------------------------------------------- | -------- | ---------------------------------------------------------- | ---- | ----------------------- |
| Streaming answers                    | live text (provider-streaming-internals.md)                                 | partly   | live.blood:171-228,236 (codex/omp only at end)             | S    | no                      |
| Markdown rendering                   | headings, lists, tables, code (theme.md)                                    | partly   | paint.blood:32-204 (no syntax highlighting)                | M    | no                      |
| Tool cards and diffs                 | per-tool renderers, expand with Ctrl+O, `/diff` view (keybindings.md)       | partly   | view.blood:122-157 (short previews, no expand)             | M    | no                      |
| Thinking display                     | show/hide blocks, Ctrl+T, `--hide-thinking` (keybindings.md)                | yes      | `/thoughts`                                                | -    | no                      |
| Status line                          | model, path, git, context, spend (settings.md)                              | no       | chat.blood:127 start line, 312 footer                      | M    | no                      |
| Interrupt a turn                     | Esc (rpc.md)                                                                | yes      | line.blood:144; chat.blood:306 (Ctrl-C)                    | -    | no                      |
| Steer while it works                 | Enter sends a steer; follow-up queue, dequeue (settings.md, keybindings.md) | yes      | screen_edit.blood (unqueued), aside.test.mjs, rpc.test.mjs | -    | no                      |
| Side question                        | `/btw`, `/tan` (slash-command-internals.md, extensions.md)                  | yes      | `/btw`                                                     | -    | no                      |
| Line editing                         | cursor, word and line kill keys (keybindings.md)                            | yes      | line.blood:139-161                                         | -    | no                      |
| Multi-line and paste                 | Shift+Enter, bracketed paste (keybindings.md)                               | yes      | line.blood:121-129,143                                     | -    | no                      |
| Paste images                         | Ctrl+V, image attach (keybindings.md)                                       | yes      | `/paste`, Ctrl-V                                           | -    | no                      |
| Attach files                         | `@file` (cli-reference.md)                                                  | yes      | chat.blood `attached`                                      | -    | no                      |
| Completion                           | paths, commands, fuzzy popup (slash-command-internals.md)                   | partly   | keys.blood:71-104 (Tab common prefix)                      | M    | no                      |
| Prompt history                       | Up/Down across sessions, Ctrl+R search (keybindings.md)                     | partly   | chat.blood:128-135 (this chat only; no search)             | S    | no                      |
| External editor                      | Ctrl+G (keybindings.md)                                                     | yes      | `/editor`, Ctrl-G                                          | -    | no                      |
| Vim mode                             | `tui.vimMode` (keybindings.md)                                              | yes      | vim.blood, turn-marks.test.mjs                             | -    | no                      |
| Custom keybindings                   | `keybindings.yml`, `/hotkeys` (keybindings.md)                              | yes      | screen_keys.blood, README “keybindings.yml”                | -    | no                      |
| Mouse, fullscreen transcript, search | `tui.screen: fullscreen`, Alt+/ (keybindings.md)                            | partly   | screen*.blood, screen-full.test.mjs, screen-keys.test.mjs  | M    | no                      |
| Themes                               | JSON themes, `/theme`, colour-blind (theme.md)                              | no       | README "Not carried over"                                  | M    | no                      |
| Terminal title and notifications     | notifications when done (cli-reference.md, settings.md)                     | yes      | run.blood:178-197; chat.blood:312                          | -    | no                      |
| Word prediction and spelling         | ghost text, `omp predict`, `tiny-models` (help)                             | no       |                                                            | L    | no                      |
| Voice dictation and live voice       | push-to-talk, `/live` (keybindings.md, extensions.md)                       | no       |                                                            | L    | cloud voice for `/live` |
| Git UI                               | `omp git` staging and diff viewer (`git --help`)                            | no       |                                                            | L    | no                      |
| Settings panel                       | `/settings` (settings.md)                                                   | no       |                                                            | M    | no                      |

## Commands, config and utilities

| Feature                        | What it does                                                   | In Blood | Evidence                                          | Size | Outside            |
| ------------------------------ | -------------------------------------------------------------- | -------- | ------------------------------------------------- | ---- | ------------------ |
| Config file and `omp config`   | global, project and overlay settings, `--config` (settings.md) | yes      | knows.blood, `agent config`                       | -    | no                 |
| Profiles                       | `--profile`, `--alias` (`--help`)                              | yes      | `--profile`                                       | -    | no                 |
| Extra workspace folders        | `--add-dir`, `/add-dir` (`--help`)                             | yes      | `--add`, `/add`                                   | -    | no                 |
| Set working folder             | `--cwd` (`--help`)                                             | yes      | main.blood:16,112                                 | -    | no                 |
| Change folder in chat          | `/move` (context-files.md)                                     | yes      | `/move`                                           | -    | no                 |
| Run a command yourself         | `!cmd` (environment-variables.md)                              | yes      | chat.blood:142,262-273                            | -    | no                 |
| Help                           | `/help`, `--help` (`--help`)                                   | yes      | chat.blood:181-186; main.blood:3                  | -    | no                 |
| Quit                           | `/quit`, `/exit` (collab.md)                                   | yes      | chat.blood:180                                    | -    | no                 |
| Restart / fresh provider state | `/restart`, `/fresh` (session-operations-…md)                  | yes      | `/restart`                                        | -    | no                 |
| Pause all agents               | `/pause` (slash-command-internals.md)                          | yes      | crew.blood `/pause`                               | -    | no                 |
| Context viewer                 | `/context` token breakdown (slash-command-internals.md)        | yes      | `/context`                                        | -    | no                 |
| Review command                 | `/review` via reviewer agent (slash-command-internals.md)      | yes      | main.blood:51; review.blood:83 (CLI, not in chat) | -    | no                 |
| Annotate diff or text          | `/annotate` (slash-command-internals.md)                       | no       |                                                   | M    | no                 |
| Commit message and changelog   | `omp commit` (`commit --help`)                                 | partly   | `/commit` (no changelog)                          | S    | no                 |
| Fix all diagnostics            | `omp cleanse` (`cleanse --help`)                               | no       |                                                   | M    | no                 |
| Compress prompt files          | `omp compress` (`compress --help`)                             | no       |                                                   | S    | no                 |
| Worktrees                      | `omp worktree`, `/wt` (`worktree --help`)                      | partly   | run.blood:131-140 (uses our `checkout`)           | S    | no                 |
| SSH hosts                      | `omp ssh` (`ssh --help`)                                       | no       |                                                   | M    | no                 |
| Built-in shells                | `omp sh/bash/zsh/shell` (help)                                 | no       |                                                   | M    | no                 |
| Shell completions              | `omp completions` (`completions --help`)                       | no       |                                                   | S    | no                 |
| Self update                    | `omp update` (`update --help`)                                 | no       | built with `blood build` (README)                 | S    | release host       |
| First-run setup                | `omp setup` (`setup --help`)                                   | no       |                                                   | S    | no                 |
| Self debug and profiling       | `omp debug`, `/debug` (`debug --help`)                         | partly   | run.blood:296 (action log only)                   | M    | no                 |
| Dev and test commands          | `omp grep/read/gallery/render/spot/images` (help)              | no       |                                                   | S    | spot needs stencil |

## Ours that omp does not have (for context, not to port)

Check-driven `run` with a diff to review (run.blood:201), GitHub `issue`/`post` with a typed yes (issue.blood:232), check on Linux at E2B (away.blood:18), a review verdict as an exit code (review.blood:83), an OS sandbox around every tool (confine.blood:78-134), the confined tools served over MCP (serve.blood:9).

## Not covered

Rows come from help texts and a skim of the docs (headings and first lines for most; a few read further). The full settings list (`omp config list`) was not run, so minor settings are missing. omp has no single documented slash-command list; commands here are the ones named in its docs.

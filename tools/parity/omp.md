# omp 19.8.11 against Blood `code-agent`: feature checklist (2026-12-24)

Our port: `tools/agent` (file:line below is relative to it).
omp sources: `omp --help`, `omp <cmd> --help`, and the docs inside the binary (`omp read omp://<doc>`; written here as the doc name).
Read from source and docs only; nothing was run against a model, so "yes" means the code is there, not that it was tested.
Size: S = about a day's change in one file, M = a new module, L = a subsystem. These are judgements, not estimates of time.
"Outside" = needs a paid account or vendor service we do not control.

## Tools

| Feature                       | What it does (omp name; source)                                                             | In Blood | Evidence                                                 | Size | Outside                                               |
| ----------------------------- | ------------------------------------------------------------------------------------------- | -------- | -------------------------------------------------------- | ---- | ----------------------------------------------------- |
| Shell commands                | `bash` tool (tools/bash.md)                                                                 | yes      | tools.blood:44-52; confine.blood:122                     | -    | no                                                    |
| Persistent shell state        | `bash` runs in a session shell with builtins (tools/bash.md)                                | no       |                                                          | M    | no                                                    |
| Background jobs               | long command returns a job id; `wait`, `/jobs` (tools/bash.md, tools/wait.md, agent-hub.md) | no       |                                                          | M    | no                                                    |
| Supervised services           | `bash` with `name`, managed by `omp ps` (`ps --help`)                                       | no       |                                                          | L    | no                                                    |
| Interactive PTY               | `bash` PTY mode, `--no-pty` (tools/bash.md)                                                 | no       |                                                          | L    | no                                                    |
| Read text files               | `read` with line ranges (tools/read.md)                                                     | yes      | tools.blood:53-67                                        | -    | no                                                    |
| Read directories and archives | `read` on folders, zip/tar (tools/read.md)                                                  | partly   | chat.blood:290 (`@dir` lists; else bash)                 | S    | no                                                    |
| Read images                   | `read` returns images to the model (tools/read.md)                                          | no       | outside.blood:128 (non-text dropped)                     | M    | no                                                    |
| Read PDF and office documents | `read` converts documents (tools/read.md)                                                   | no       |                                                          | M    | no                                                    |
| Read SQLite                   | `read db.sqlite:table:row`; `write` rows (tools/read.md, `read --help`)                     | no       |                                                          | M    | no                                                    |
| Read URLs                     | `read https://…` (tools/read.md)                                                            | partly   | bash+curl only with `--network all`, confine.blood:80-83 | M    | no                                                    |
| Internal URIs                 | `issue://`, `pr://`, `memory://`, `skill://`, `omp://` (`read --help`)                      | no       |                                                          | M    | no                                                    |
| Create or overwrite files     | `write` (tools/write.md)                                                                    | yes      | tools.blood:80-84                                        | -    | no                                                    |
| Exact and fuzzy edit          | `edit`, fuzzy anchors (tools/edit.md, settings.md)                                          | partly   | tools.blood:68-79,140 (exact only, with a hint)          | M    | no                                                    |
| Other edit formats            | `edit.mode`: apply_patch, hashline, patch, sloppy, magic (settings.md)                      | no       | README "Not carried over"                                | M    | no                                                    |
| Merge-conflict resolution     | `conflict://N/ours` via `write` (tools/read.md)                                             | no       |                                                          | M    | no                                                    |
| Regex search                  | `grep` (tools/grep.md)                                                                      | yes      | tools.blood:89-98                                        | -    | no                                                    |
| Glob                          | `glob` (tools/glob.md)                                                                      | partly   | through bash, tools.blood:44                             | S    | no                                                    |
| Semantic code search          | `find`, `omp find` (tools/find.md)                                                          | yes      | tools.blood:85-88 (`code_search`)                        | -    | no                                                    |
| AST search and rewrite        | `ast_grep`, `ast_edit` (tools/ast-grep.md, ast-edit.md)                                     | no       |                                                          | L    | no                                                    |
| LSP navigation and rename     | `lsp`: definition, references, hover, symbols, rename, code actions (tools/lsp.md)          | no       | README "Not carried over"                                | L    | no                                                    |
| Diagnostics after edit        | LSP diagnostics on write; `--no-lsp` (settings.md)                                          | partly   | faults.blood:5-38 (per-file checker)                     | M    | no                                                    |
| Format on write               | `lsp.formatOnWrite` (settings.md)                                                           | no       |                                                          | S    | no                                                    |
| Debugger                      | `debug` over DAP (tools/debug.md)                                                           | no       |                                                          | L    | no                                                    |
| Persistent Python/JS cells    | `eval`, `omp setup python` (tools/eval.md, python-repl.md)                                  | no       | README "Not carried over"                                | L    | no                                                    |
| Browser control               | `browser` in eval; `omp browser-relay` (tools/browser.md)                                   | no       |                                                          | L    | no                                                    |
| Desktop control               | `computer` in eval, `/computer` (computer-use.md)                                           | no       |                                                          | L    | no                                                    |
| Web search                    | `web_search`, many providers; `omp search` (tools/web_search.md)                            | no       | disabled for codex, model.blood:150                      | M    | search vendor keys (some keyless fallbacks, `--help`) |
| Todo list                     | `todo`, `/todo`, on-screen HUD (tools/todo.md)                                              | no       |                                                          | S    | no                                                    |
| Ask the user                  | `ask` form mid-task (tools/ask.md)                                                          | no       | run.blood:46 tells the model nobody answers              | M    | no                                                    |
| GitHub tool                   | `github`: PRs, search, run watch (tools/github.md)                                          | partly   | `issue`/`post` only, issue.blood:111,232                 | M    | GitHub                                                |
| GitLab tool                   | `gitlab` (tools/gitlab.md)                                                                  | no       |                                                          | M    | GitLab                                                |
| Image generation              | `generate_image` (tools/generate_image.md)                                                  | no       |                                                          | M    | paid image API                                        |
| Speech file generation        | `tts` tool, `omp say` (tools/tts.md)                                                        | no       |                                                          | M    | cloud voices optional                                 |
| Security scan                 | `security_scan` (tools/security_scan.md)                                                    | no       |                                                          | L    | Codex Security cloud optional                         |
| Binary analysis               | `dsm` in eval: IDA, Ghidra, Binary Ninja (tools/dsm.md)                                     | no       |                                                          | L    | licensed tools                                        |
| Checkpoint and rewind         | `checkpoint`, `rewind` prune exploration from context (tools/checkpoint.md)                 | no       |                                                          | M    | no                                                    |
| Context notebook              | `context_notes`, `new_context` (tools/context-notes.md)                                     | no       |                                                          | M    | no                                                    |
| Report a broken tool          | `omp grievances` (`grievances --help`)                                                      | yes      | tools.blood:99-102,188 (`papercut`)                      | -    | no                                                    |
| Choose tools                  | `--tools`, `--no-tools` (`--help`)                                                          | no       | fixed list, tools.blood:6                                | S    | no                                                    |
| Long output kept in a file    | truncated with artifact (blob-artifact-architecture.md)                                     | yes      | tools.blood:163-168                                      | -    | no                                                    |

## Modes

| Feature                 | What it does                                                                        | In Blood | Evidence                                                              | Size | Outside |
| ----------------------- | ----------------------------------------------------------------------------------- | -------- | --------------------------------------------------------------------- | ---- | ------- |
| Interactive chat        | `omp` (`--help`)                                                                    | yes      | chat.blood:35-160                                                     | -    | no      |
| Initial message         | `omp "…"` starts a chat with a prompt (cli-reference.md)                            | no       | main.blood:110-131 has no message                                     | S    | no      |
| Headless one-shot       | `-p/--print` (cli-reference.md)                                                     | yes      | chat.blood:38,138; main.blood:10 (`run`), 94 (`ask`)                  | -    | no      |
| JSON event output       | `--mode json` (cli-reference.md)                                                    | partly   | main.blood:63,105 (`--json` result only)                              | M    | no      |
| Structured output       | `--output-schema` (`--help`)                                                        | no       | issue.blood:89 is internal                                            | M    | no      |
| RPC server and SDK      | `--mode rpc/rpc-ui`, TS/Python clients (rpc.md, sdk.md)                             | no       |                                                                       | L    | no      |
| ACP server (editor use) | `omp acp` (`acp --help`)                                                            | no       |                                                                       | L    | no      |
| Plan mode               | read-only planning, `/plan` (rpc.md, `--help`)                                      | yes      | chat.blood:228-237; confine.blood:79                                  | -    | no      |
| Plan review screen      | `/plan-review`: annotate, approve the plan (slash-command-internals.md)             | no       |                                                                       | M    | no      |
| Separate planning model | `--plan`, `--plan-yolo`, `--plan-yolo-into` (`--help`)                              | no       |                                                                       | S    | no      |
| Goal mode               | `/goal`, `--goal`: keep working to an objective (cli-reference.md)                  | partly   | run.blood:241-287 (check-driven `run`, not in chat)                   | M    | no      |
| Loop mode               | `/loop` resends a prompt after each turn (rpc.md)                                   | no       |                                                                       | S    | no      |
| Scheduled prompts       | `/schedule` (session.md)                                                            | no       |                                                                       | S    | no      |
| Vibe mode               | director of persistent workers, `/vibe` (vibe-mode.md)                              | no       |                                                                       | L    | no      |
| Autoresearch mode       | optimisation loop, `/autoresearch` (autoresearch.md)                                | no       |                                                                       | L    | no      |
| Prewalk                 | hand off to a cheaper model at first edit, `--prewalk` (prewalk.md)                 | no       |                                                                       | M    | no      |
| Advisor                 | second model reviews each turn and injects notes, `--advisor` (advisor-watchdog.md) | partly   | run.blood:106-115,259-278 (`--second`, once check passes)             | M    | no      |
| Magic keywords          | `ultrathink`, `orchestrate`… (magic-keywords.md)                                    | no       |                                                                       | S    | no      |
| Time limit              | `--max-time` (`--help`)                                                             | partly   | main.blood:21 (`run/review/ask`, not chat)                            | S    | no      |
| Cost limit              | `--max-cost`, `--warn-cost` (`--help`)                                              | partly   | main.blood:20,126; chat.blood:320 (none for local engine; no warning) | S    | no      |

## Subagents

| Feature                        | What it does                                                           | In Blood | Evidence                                      | Size | Outside |
| ------------------------------ | ---------------------------------------------------------------------- | -------- | --------------------------------------------- | ---- | ------- |
| Parallel subagents             | `task` with `tasks[]` (tools/task.md)                                  | partly   | helpers.blood:84-112 (`--helpers`, read-only) | M    | no      |
| Subagents that write, isolated | `isolated` patch mode (tools/task.md)                                  | no       | README "Not carried over"                     | L    | no      |
| Custom and bundled agent types | `.omp/agents/*.md`, `omp agents unpack` (task-agent-discovery.md)      | no       |                                               | M    | no      |
| Model per subagent             | `^model` mention, `task.agentModelOverrides` (task-agent-discovery.md) | partly   | chat.blood:112 (helpers use the chat's model) | S    | no      |
| Watch and steer agents         | Agent Hub `Alt+A` (agent-hub.md)                                       | no       |                                               | L    | no      |

## Sessions

| Feature                        | What it does                                                  | In Blood | Evidence                                                    | Size | Outside                             |
| ------------------------------ | ------------------------------------------------------------- | -------- | ----------------------------------------------------------- | ---- | ----------------------------------- |
| Saved sessions                 | JSONL per session (session.md)                                | yes      | chat.blood:109; past.blood:31                               | -    | no                                  |
| Continue last                  | `-c/--continue` (`--help`)                                    | yes      | past.blood:66-73 (`--resume last`)                          | -    | no                                  |
| Resume by id                   | `-r`, `/resume` (`--help`)                                    | yes      | chat.blood:196; past.blood:66                               | -    | no                                  |
| Session picker                 | searchable list, pin, delete (keybindings.md)                 | partly   | chat.blood:187-195 (20 newest, numbered)                    | M    | no                                  |
| Recover interrupted work       | `--restore` reruns the cut turn and subagents (`--help`)      | partly   | run.blood:155-169 (`resume` for runs only)                  | M    | no                                  |
| Fork session                   | `--fork`, `/fork` (`--help`)                                  | partly   | past.blood:76-90 (Claude and local only; no CLI flag)       | S    | no                                  |
| Rewind / branch from a message | `/branch`, double Esc (session-tree-plan.md)                  | no       |                                                             | M    | no                                  |
| Session tree                   | `/tree` jump between branches, labels (tree.md)               | no       |                                                             | L    | no                                  |
| Manual compaction              | `/compact` (compaction.md)                                    | no       |                                                             | M    | no                                  |
| Automatic compaction           | summarise when context fills (compaction.md)                  | partly   | model.blood:306-319 (drops old tool output, no summary)     | M    | no                                  |
| Handoff                        | `/handoff` to a fresh session with a brief (compaction.md)    | no       |                                                             | M    | no                                  |
| Clear / new                    | `/new`, `/clear` (session-operations-…md)                     | yes      | chat.blood:207-214 (`/new`)                                 | -    | no                                  |
| Export                         | `/export`, `--export` to HTML (session-operations-…md)        | partly   | chat.blood:201-206 (Markdown, questions and final answers)  | S    | no                                  |
| Copy or dump transcript        | `/copy`, `/dump` to clipboard (session-operations-…md)        | no       |                                                             | S    | no                                  |
| Share link                     | `/share`, `omp share` encrypted link or gist (`share --help`) | no       |                                                             | M    | vendor share server or GitHub       |
| Live collaboration             | `/collab`, `omp join`, web client (collab.md)                 | no       |                                                             | L    | vendor relay                        |
| Streaming and recording        | `omp stream`, `/record`, `play`, `clip` (stream.md)           | no       |                                                             | L    | stencil account (record/play local) |
| Import other agents' sessions  | `--from-claude`, `--from-codex`, `--from-agy` (`--help`)      | no       |                                                             | M    | no                                  |
| Move or pack sessions          | `omp mv`, `omp session pack/unpack` (`mv`, `session --help`)  | no       |                                                             | S    | no                                  |
| Ephemeral session              | `--no-session`, `--session-dir` (`--help`)                    | partly   | run.blood:90-93 (`AGENT_STATE` moves it; no ephemeral flag) | S    | no                                  |
| Session titles                 | generated titles, `/rename` (session.md)                      | no       | chat.blood:192 shows first question                         | S    | no                                  |
| Storage cleanup                | `omp gc` (`gc --help`)                                        | no       |                                                             | S    | no                                  |
| Anonymised bug copy            | `omp anonymize` (`anonymize --help`)                          | no       |                                                             | S    | no                                  |

## Models and providers

| Feature                             | What it does                                                                      | In Blood | Evidence                                                                            | Size | Outside             |
| ----------------------------------- | --------------------------------------------------------------------------------- | -------- | ----------------------------------------------------------------------------------- | ---- | ------------------- |
| Pick a model                        | `--model` with fuzzy match (`--help`)                                             | partly   | main.blood:26,120 (exact name passed through)                                       | S    | no                  |
| Switch model in chat                | `/model`, `/switch` (models.md)                                                   | yes      | chat.blood:215-222                                                                  | -    | no                  |
| List models                         | `omp models` (`models --help`)                                                    | partly   | live.blood:30-38 (server's list, in chat only)                                      | S    | no                  |
| Many native provider APIs           | Anthropic, OpenAI Responses, Gemini, Bedrock… (providers.md, models.md)           | partly   | model.blood:245-347 (OpenAI chat-completions); Claude/Codex via their CLIs, 110,144 | L    | provider accounts   |
| Local models                        | Ollama, llama.cpp, LM Studio auto-found (providers.md)                            | partly   | main.blood:28 (`--url`, no discovery)                                               | S    | no                  |
| Custom providers file               | `models.yml`: base URL, headers, key commands (models.md)                         | partly   | main.blood:124 (`--url` + key env only)                                             | M    | no                  |
| Subscription OAuth login            | `omp login`, `/login`, `/logout` (`login --help`)                                 | partly   | through claude/codex CLIs, model.blood:38-54,145                                    | L    | vendor subscription |
| Key storage                         | encrypted store, `.env`, `omp secrets`, `token` (providers.md)                    | partly   | live.blood:5-22 (env or login keychain)                                             | S    | no                  |
| Several accounts, balancing, broker | `auth-broker`, `auth-gateway`, `dry-balance` (help)                               | no       |                                                                                     | L    | provider accounts   |
| Role models                         | smol/slow/plan roles, `--smol`, `--slow`, Ctrl+P cycle (`--help`, keybindings.md) | no       |                                                                                     | M    | no                  |
| Model presets                       | `--preset`, `/modelpreset` (models.md)                                            | no       |                                                                                     | S    | no                  |
| Thinking level                      | `--thinking`, Shift+Tab, `/effort` (`--help`)                                     | yes      | chat.blood:223-227; main.blood:122 (chat only)                                      | -    | no                  |
| Sampling and service tier           | `/sampling`, `--service-tier`, `/fast`, `/slow` (settings.md)                     | no       |                                                                                     | S    | some tiers paid     |
| Retry with backoff                  | `retry.*`, `/retry`, F5 (non-compaction-retry-policy.md)                          | partly   | live.blood:175; model.blood:337 (curl `--retry 4`; no `/retry`)                     | S    | no                  |
| Fallback model chains               | `retry.fallbackChains` (settings.md)                                              | no       |                                                                                     | M    | no                  |
| Larger context opt-in               | `/extended-context`, context promotion (models.md)                                | no       |                                                                                     | S    | premium pricing     |
| Token and cost display              | status line and footer (keybindings.md, settings.md)                              | partly   | chat.blood:312,331; live.blood:106 (per turn, no context %)                         | S    | no                  |
| Plan usage limits                   | `omp usage`, `/usage`, saved resets (`usage --help`)                              | no       |                                                                                     | M    | provider accounts   |
| Usage statistics dashboard          | `omp stats` (`stats --help`)                                                      | no       |                                                                                     | M    | no                  |
| Model benchmarks                    | `bench`, `if-bench`, `wm-bench`, `size-bench` (help)                              | no       |                                                                                     | M    | model spend         |
| Tokenizer count                     | `omp toks` (`toks --help`)                                                        | no       |                                                                                     | S    | no                  |

## MCP, LSP, extensions, skills, context

| Feature                 | What it does                                                                                                    | In Blood | Evidence                                            | Size | Outside              |
| ----------------------- | --------------------------------------------------------------------------------------------------------------- | -------- | --------------------------------------------------- | ---- | -------------------- |
| MCP over stdio          | `mcp.json` servers (mcp-config.md)                                                                              | partly   | outside.blood:42-80 (only with `--mcp FILE`)        | S    | no                   |
| MCP over HTTP/SSE       | `type: http/sse` (mcp-config.md)                                                                                | no       | outside.blood:50                                    | M    | no                   |
| MCP OAuth               | `auth`/`oauth` fields (mcp-config.md)                                                                           | no       |                                                     | M    | server's account     |
| MCP config discovery    | reads project Claude/Codex/OpenCode files, `.mcp.json` (mcp-config.md)                                          | no       |                                                     | S    | no                   |
| MCP management          | `/mcp add/list/test/enable`, `--only-mcp` (mcp-config.md)                                                       | no       |                                                     | M    | no                   |
| Shared MCP daemon       | servers hosted once for all sessions (mcp-config.md)                                                            | no       | outside.blood:13 (per turn)                         | L    | no                   |
| Skills from project     | `SKILL.md`, `/skill:name` (skills.md)                                                                           | yes      | past.blood:118-130; chat.blood:238-241              | -    | no                   |
| User and plugin skills  | home-folder, plugin and `--skill` sources, globs (skills.md, `--help`)                                          | no       | past.blood:120 (three project folders)              | S    | no                   |
| Skill registry          | `omp skill install/publish/search` (`skill --help`)                                                             | no       |                                                     | M    | skills.omp.sh        |
| Managed skills          | `manage_skill` (tools/manage_skill.md)                                                                          | no       |                                                     | S    | no                   |
| Project context file    | `AGENTS.md` in the prompt (context-files.md)                                                                    | yes      | chat.blood:20-21; run.blood:44-45 (root only)       | -    | no                   |
| Other context files     | `CLAUDE.md`, nested, user-level, `@` imports, sticky `RULES.md` (context-files.md)                              | no       | chat.blood:20 reads one file                        | S    | no                   |
| Rules and stream rules  | rules; TTSR interrupts on pattern, `/omfg`, `omp ttsr` (ttsr-injection-lifecycle.md)                            | no       |                                                     | L    | no                   |
| Custom slash commands   | `.omp/.claude/.opencode/commands/*.md` (slash-command-internals.md)                                             | no       |                                                     | S    | no                   |
| `/init`                 | write an AGENTS.md (slash-command-internals.md)                                                                 | no       |                                                     | S    | no                   |
| Hooks                   | `--hook`, block or rewrite tool calls (hooks.md)                                                                | partly   | guard.blood:25-70 (one Company OS hook, allow/deny) | M    | no                   |
| Extensions              | TS modules: tools, commands, UI, providers, `-e` (extensions.md)                                                | no       |                                                     | L    | no                   |
| Custom tools            | TS tool modules (custom-tools.md)                                                                               | partly   | MCP servers instead, outside.blood:122              | M    | no                   |
| Plugins and marketplace | `omp plugin`, `/marketplace` (marketplace.md)                                                                   | no       |                                                     | L    | third-party catalogs |
| System prompt override  | `--system-prompt`, `SYSTEM.md`, `APPEND_SYSTEM.md`, templates, `render-system` (system-prompt-customization.md) | no       | fixed text, chat.blood:26                           | S    | no                   |

## Memory

| Feature                       | What it does                                                    | In Blood | Evidence | Size | Outside          |
| ----------------------------- | --------------------------------------------------------------- | -------- | -------- | ---- | ---------------- |
| Automatic project memory      | summaries from past sessions, `/memory` (memory.md)             | no       |          | L    | no               |
| Memory tools                  | `retain`, `recall`, `reflect`, `memory_edit` (tools/retain.md…) | no       |          | M    | no               |
| Learned lessons               | `learn` tool (tools/learn.md)                                   | no       |          | S    | no               |
| Remote / alternative backends | Hindsight, Mnemopi, Sharpshooter (memory.md)                    | no       |          | L    | Hindsight server |

## Safety and permissions

| Feature                       | What it does                                                             | In Blood | Evidence                                                 | Size | Outside |
| ----------------------------- | ------------------------------------------------------------------------ | -------- | -------------------------------------------------------- | ---- | ------- |
| Ask before a tool runs        | `--approval-mode always-ask/write/yolo`, Approve/Deny (approval-mode.md) | no       | README "Not carried over"                                | M    | no      |
| Remembered approvals          | `always-ask-cached`, `/forget-approvals` (approval-mode.md)              | no       |                                                          | M    | no      |
| Per-tool and command policies | `tools.approval`, `bash.patterns`, interceptors (settings.md)            | partly   | guard.blood:5-13 (fixed Git block)                       | S    | no      |
| Restricted folders            | `tools.restrictedFolders` (approval-mode.md)                             | partly   | confine.blood:88-103 (fixed deny list)                   | S    | no      |
| Secret obfuscation            | redact keys before sending to the model (secrets.md)                     | partly   | confine.blood:102,128-131 (prevents reads; no redaction) | M    | no      |

## UI

| Feature                              | What it does                                                                | In Blood | Evidence                                                     | Size | Outside                 |
| ------------------------------------ | --------------------------------------------------------------------------- | -------- | ------------------------------------------------------------ | ---- | ----------------------- |
| Streaming answers                    | live text (provider-streaming-internals.md)                                 | partly   | live.blood:171-228,236 (codex/omp only at end)               | S    | no                      |
| Markdown rendering                   | headings, lists, tables, code (theme.md)                                    | partly   | paint.blood:32-204 (no syntax highlighting)                  | M    | no                      |
| Tool cards and diffs                 | per-tool renderers, expand with Ctrl+O, `/diff` view (keybindings.md)       | partly   | view.blood:122-157 (short previews, no expand)               | M    | no                      |
| Thinking display                     | show/hide blocks, Ctrl+T, `--hide-thinking` (keybindings.md)                | partly   | view.blood:65-100 (one-line preview)                         | S    | no                      |
| Status line                          | model, path, git, context, spend (settings.md)                              | no       | chat.blood:127 start line, 312 footer                        | M    | no                      |
| Interrupt a turn                     | Esc (rpc.md)                                                                | yes      | line.blood:144; chat.blood:306 (Ctrl-C)                      | -    | no                      |
| Steer while it works                 | Enter sends a steer; follow-up queue, dequeue (settings.md, keybindings.md) | partly   | chat.blood:185 (typed text waits for next prompt)            | M    | no                      |
| Side question                        | `/btw`, `/tan` (slash-command-internals.md, extensions.md)                  | no       |                                                              | M    | no                      |
| Line editing                         | cursor, word and line kill keys (keybindings.md)                            | yes      | line.blood:139-161                                           | -    | no                      |
| Multi-line and paste                 | Shift+Enter, bracketed paste (keybindings.md)                               | yes      | line.blood:121-129,143                                       | -    | no                      |
| Paste images                         | Ctrl+V, image attach (keybindings.md)                                       | no       |                                                              | M    | no                      |
| Attach files                         | `@file` (cli-reference.md)                                                  | partly   | chat.blood:275-298 (text and folders; no images, not on CLI) | S    | no                      |
| Completion                           | paths, commands, fuzzy popup (slash-command-internals.md)                   | partly   | keys.blood:71-104 (Tab common prefix)                        | M    | no                      |
| Prompt history                       | Up/Down across sessions, Ctrl+R search (keybindings.md)                     | partly   | chat.blood:128-135 (this chat only; no search)               | S    | no                      |
| External editor                      | Ctrl+G (keybindings.md)                                                     | no       |                                                              | S    | no                      |
| Vim mode                             | `tui.vimMode` (keybindings.md)                                              | no       |                                                              | L    | no                      |
| Custom keybindings                   | `keybindings.yml`, `/hotkeys` (keybindings.md)                              | no       |                                                              | M    | no                      |
| Mouse, fullscreen transcript, search | `tui.screen: fullscreen`, Alt+/ (keybindings.md)                            | no       |                                                              | L    | no                      |
| Themes                               | JSON themes, `/theme`, colour-blind (theme.md)                              | no       | README "Not carried over"                                    | M    | no                      |
| Terminal title and notifications     | notifications when done (cli-reference.md, settings.md)                     | yes      | run.blood:178-197; chat.blood:312                            | -    | no                      |
| Word prediction and spelling         | ghost text, `omp predict`, `tiny-models` (help)                             | no       |                                                              | L    | no                      |
| Voice dictation and live voice       | push-to-talk, `/live` (keybindings.md, extensions.md)                       | no       |                                                              | L    | cloud voice for `/live` |
| Git UI                               | `omp git` staging and diff viewer (`git --help`)                            | no       |                                                              | L    | no                      |
| Settings panel                       | `/settings` (settings.md)                                                   | no       |                                                              | M    | no                      |

## Commands, config and utilities

| Feature                        | What it does                                                   | In Blood | Evidence                                          | Size | Outside            |
| ------------------------------ | -------------------------------------------------------------- | -------- | ------------------------------------------------- | ---- | ------------------ |
| Config file and `omp config`   | global, project and overlay settings, `--config` (settings.md) | no       | flags only, main.blood:7-151                      | M    | no                 |
| Profiles                       | `--profile`, `--alias` (`--help`)                              | no       |                                                   | S    | no                 |
| Extra workspace folders        | `--add-dir`, `/add-dir` (`--help`)                             | no       | one ROOT, confine.blood:104                       | S    | no                 |
| Set working folder             | `--cwd` (`--help`)                                             | yes      | main.blood:16,112                                 | -    | no                 |
| Change folder in chat          | `/move` (context-files.md)                                     | no       |                                                   | S    | no                 |
| Run a command yourself         | `!cmd` (environment-variables.md)                              | yes      | chat.blood:142,262-273                            | -    | no                 |
| Help                           | `/help`, `--help` (`--help`)                                   | yes      | chat.blood:181-186; main.blood:3                  | -    | no                 |
| Quit                           | `/quit`, `/exit` (collab.md)                                   | yes      | chat.blood:180                                    | -    | no                 |
| Restart / fresh provider state | `/restart`, `/fresh` (session-operations-…md)                  | no       |                                                   | S    | no                 |
| Pause all agents               | `/pause` (slash-command-internals.md)                          | no       |                                                   | M    | no                 |
| Context viewer                 | `/context` token breakdown (slash-command-internals.md)        | no       |                                                   | S    | no                 |
| Review command                 | `/review` via reviewer agent (slash-command-internals.md)      | yes      | main.blood:51; review.blood:83 (CLI, not in chat) | -    | no                 |
| Annotate diff or text          | `/annotate` (slash-command-internals.md)                       | no       |                                                   | M    | no                 |
| Commit message and changelog   | `omp commit` (`commit --help`)                                 | no       |                                                   | S    | no                 |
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

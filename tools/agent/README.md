# agent

Does one coding task in a private copy of a folder, checks the result itself,
and leaves a diff for you to review. Or talks with you while it works in the
folder itself, as omp does.

    agent run --check "npm test" "Fix the date parser"
    agent chat
    agent review --base main

It needs [`checkout`](../checkout) and [`code-index`](../code-index) on the
`PATH`. It takes the place of `scripts/agent-stack.sh`, `oc persist` and our omp
extensions for this kind of work.

    blood build -o agent

Cursor also has a program named `agent`, so ours is installed as `code-agent`.

### Change the running Blood Chat display

In an interactive Blood Chat pane, try “Show me the current chat style and
themes” or “Use Spine, fold completed work and show three lines of thinking.”
The `terminal_settings` tool reads the running profile. Changes take effect
across that profile and persist. A successful change returns the values read
back and an `undo` object the agent can pass back to the same tool.

- Call with `{}` to inspect supported display settings and installed themes.
- Call with `{"patch":{"chat_style":"spine","fold_finished_work":true,"thought_lines":3}}`
  to change several fields. The tool checks the full request first, then
  sends one `ctl configure` request. The terminal edits the TOML in memory,
  checks it, saves it once and reloads the profile. The agent reads back
  the values and includes a recovery patch if verification fails.
- Plan mode allows inspection only. Unattended tasks and isolated projects
  have no access. The tool cannot run shell commands or change permissions.

Use `terminal_control` for windows and tabs. Pass `{"words":["help"]}` to
discover terminal syntax, or `{"words":["settings","catalog"]}` for the list
of settings. The tool accepts a subset of the CLI. Use `settings get KEY` to read one
value or `configure KEY VALUE` for an advanced scalar. Each workspace action or
pane read requires your confirmation, including `{"words":["split","right"]}`.
The agent sends arguments directly to the attached terminal. The OMP auto
policy keeps both tools when they were available to the chat.

Use `terminal_lua` for an approved script in this chat's window. Start with
`return help()`. Globals, functions and captured values survive until this
profile closes, the worker stops or it has been idle for 15 minutes. Use
`return cx:configure({Appearance={pane_gap=10}})` for a live change with
an undo patch. The script runs outside the Agent sandbox. Review the whole
request before approving it, including any calls to files, processes or
installed plugins. Approval is per request.

Use `canvas_read`, `canvas_edit`, `canvas_shot` and `canvas_history` with
an absolute board path. For example, pass this to `canvas_edit` to create
a board or add a label to an existing one.

```json
{
  "file": "/tmp/demo.canvas",
  "open": true,
  "ops": [{ "op": "add", "shape": { "kind": "text", "x": 60, "y": 80, "text": "Starting point" } }]
}
```

Each batch adds one entry to the board's shared undo history. Use
`{"file":"/tmp/demo.canvas","action":"undo"}` with `canvas_history`.
A failed edit leaves the file untouched. A refresh error after an edit
means the file was saved and the viewer needs to be reopened.

Use `bterm ctl tsp 1 state input` to inspect the draft. The command
`bterm ctl tsp 1 edit input 0 0 "Draft text"` inserts text in pane 1.
Offsets count UTF-16 units in the original unwrapped draft. The Agent
handles structured edits, selections, undo and redo in its editor. Submission
is separate. The send operation requires an empty, ready composer.

Use `TERN_TSP=0 code-agent chat` to keep the conversation in terminal text
for that session. For the integration tests, set `BTERM` to the absolute
path of Blood Chat's `bterm` binary, `BINDIR` to its containing directory
and `AGENT_BIN` to the Agent binary. Run
`node --test terminal-settings.test.mjs live-workspace.test.mjs launch.test.mjs`.
The tests use disposable profiles, sockets and settings.

### Managed macOS launchers

The OMP/Blood privacy launcher applies its network sandbox before starting
the agent. macOS refuses a second sandbox in its children. For this launcher,
plain text reads, writes and edits use a fixed file handler inside the existing
sandbox. It checks the guard's policy marker and opens files relative to the
workspace directory, refusing parent traversal, links, special files, closed
paths and sensitive files. Read-only sessions stay read-only. The handler
uses the system Python in isolated mode and accepts at most 8 MiB per read.

### Managed shell and startup

The optional native launcher starts the existing TLS relay concurrently with
the agent. It applies the installed guard's network profile to the agent
before executing it. A different guard digest or a changed agent image
delegates startup to the original Python guard. The native launcher does
not load Python or TLS libraries in the agent process.

A managed shell request goes to a private socket in the launcher's session.
The relay verifies the kernel marker and the caller's process ancestry.
The command runs as a separate process with one Seatbelt profile, using the
normal Blood file rules, the workspace, scratch directory, closed paths and
plan-mode limits. The launcher supplies the profile. Requests cannot supply
policy text. Managed commands also deny network access (including loopback),
DNS service access, changes to .env files and access to the guard directory.
Additional writable roots, cache allowances and custom shell environment
variables are unavailable in this mode. Missing sessions fail closed.
The direct text-file handler remains independent of shell commands and
does not run formatters or converters.

Codex receives the session directory through the agent MCP server's
environment allowlist. Its native shell remains disabled and its filesystem
stays read-only. Use the agent's bash tool for workspace commands.

Build the optional companion from this directory on macOS 26 with Xcode.
It requires the existing, supported OMP/Blood guard installation.

    python3 managed-mac/build.py "$HOME/.local/share/omp-blood-privacy/guard.py" /path/to/staging

Deploy the resulting launch, shop.py and shop.sb together beside guard.py
in the private guard directory. The managed wrappers invoke launch with
blood-agent or code-agent followed by the original arguments. Refresh the
matching engine image with the original guard before switching wrappers.
Keep guard.py, the policy marker, the run directory and the original TLS
relay intact. This companion does not change other OMP applications.

For a standalone Blood preview with one pinned `originals/omp-*` image,
install `managed-mac/preview-omp.sh` as `bin/omp` (mode 700) and place
`managed-mac/blood-omp.yml` beside it. The preview's `omp-blood-privacy`
directory sits next to `bin`. A shell tab can inherit the preview's
`OMP_BIN` while starting the installed agent. Keep the same pinned OMP
image in both guards so the installed guard can launch it in that tab.
The wrapper keeps MCP servers in the guarded chat process tree. A shared
daemon would start tools outside the chat's sandbox and relay session.
The overlay applies only to guarded print runs and leaves OMP's saved
settings alone.

    node --test managed-mac/preview-omp.test.mjs

Run the boundary tests with a guarded launcher.

    AGENT_BIN="$(command -v blood-agent)" node --test guarded-files.integration.mjs

## How a run works

1. Opens a checkout of the folder.
2. Runs the check once, so that the model starts from what fails now. If it
   passes already, says so: such a check cannot show that the task is done.
   A run that then changes nothing is sent back once, and fails if it still
   changes nothing.
3. Gives a model the task and seven tools: `bash`, `read`, `edit`, `write`,
   `code_search`, `code_grep` and `papercut`.
4. When the model stops, runs the check. If it fails, the model gets the output
   and goes on. The run ends when the check passes, when the money or the time
   is spent, or when a round changes nothing.
5. Prints the diff and the commands to apply or discard it.

After `edit` or `write` the model is told at once if the file no longer parses
or, for TypeScript, no longer compiles. This uses what is installed: `ruff` or
Python, Node, the project's own `tsc`, `bash`, Ruby, `gofmt` and `rustfmt`. It
gets 20 seconds; a file that cannot be checked is passed over in silence.

`run --issue ID` takes the task from the [Flywheel](../flywheel/README.md)
ledger of the project; words after it are added to the issue's text. The issue is
claimed before the checkout is made. A blocked or closed issue, or one that
somebody else has, is refused. A run that could not begin gives it back. At the
end the issue gets a comment with the outcome and the checkout's name. It stays
open and records no gate, because the change is not in the project until you
apply it. The claim is direct: a project that wants its claims made through a
script of its own should have that script claim, and get the task as words.

A run that stopped early, say at a usage limit, goes on in the same checkout
with `agent resume NAME`. `--engine`, `--model` and
`--url` go on with another model, which is told the whole task.

In a Tern tab the run shows on the tab while it works, and lands in Tern's
inbox when it is done or has stopped. In other terminals, such as Blood Terminal,
the title says how it goes, and a notification comes when it ends. A chat does
the same, with a notification only after more than 10 seconds.

## Before opening an unfamiliar project

Treat starting an agent as running project code. From a trusted directory with
a trusted executable and search path, inspect the target first.

    code-agent project --dir /path/to/clone
    code-agent project --dir /path/to/clone --next

The first command lists potential launch files from the target up to its Git
boundary without starting a provider, Git, MCP or the extension host. It flags
links and unreadable entries. It cannot certify the repository. Read the actual
code in `.omp/extensions`, `.omp/tools`, hooks and their imports, plus each MCP
definition and executable. Check `.agent`, language servers, debuggers and
checkout rules too. Do this before introducing write credentials.

`--next` asks Flywheel for a suggestion: `FLYWHEEL_BIN` (absolute), the binary
beside the agent, or `~/.local/bin/flywheel`. It never claims the issue or submits its text to a model.
`BEADS_DIR` takes precedence. In a Blood checkout, the external
`CHECKOUTS_STATE/NAME/record.json` must match the exact path and name before
the source ledger can be used. Otherwise the nearest ledger within the project
is used. Set `CHECKOUTS_STATE` if your checkout settings use a custom state path.
Inside chat, `/project` and `/project next` show the same information.
`/flywheel` lists the ready issues, `/flywheel ID` claims one and starts on it,
`/flywheel drop ID` gives it back and `/flywheel close ID WHY` closes it.

Use `AGENT_PROJECT_MODE=isolated` for an unattended Blood job. This disables
the Blood extension loader and project MCP approvals, including approvals saved
by a human, and ignores project language server and debugger settings. It does
not sandbox arbitrary commands, provider programs or the credentials of the
parent process. Keep write credentials out of untrusted checkouts and review
their diffs before applying or posting anything.

## Read a local knowledge snapshot

Use the loopback URL printed by your trusted `blood-knowledge` launcher as
`BLOOD_KNOWLEDGE_URL` in this shell. Keep it out of project files and shared
logs. Agent reads directly in Blood. Set `BLOOD_KNOWLEDGE_BIN` only to
request the trusted external helper by absolute path.

    code-agent knowledge
    code-agent knowledge /guide/operator-handbook

The first command lists the published routes. The second reads a page if
the operator included it. The reader checks the working directory against
the snapshot's approved workspaces. Neither command opens a chat.

In a trusted chat, use `/knowledge` or `/knowledge /guide/operator-handbook`.
The report appears as local text in the current editor. Reading a page
does not submit it to the model or grant permission to run its contents.
The commands are disabled for `AGENT_PROJECT_MODE=isolated` jobs.

To send a bounded passage to your model, type `/knowledge ask /route QUESTION`.
Use `/knowledge feedback useful` or `/knowledge feedback miss` to rate it.
External engines may retain submitted content. See [project knowledge](../knowledge/README.md)
for the byte budget, live refresh, inference cache controls and Flywheel reports.

In the composer, enter `/knowledge pin /guide/operator-handbook` to preview
a stable excerpt. Read it before sending an ordinary prompt. The pin uses
the first passage by default, or ranks by `BLOOD_KNOWLEDGE_FOCUS` if set.
Enter `/knowledge unpin` to cancel. A changed excerpt or model requires a
fresh pin. The pin stays in memory for this chat only.

The built-in adapter attaches pinned input as quoted user data on the first
request of each typed turn. OMP receives it once and retains its own history.
Clearing a pin leaves existing conversation history intact. To measure shared
prefixes, start fresh sessions with the same model, instructions and tools.

To forward a reviewed Rust hint, supply `HSM_PROJECT_CACHE_KEY` (hsm- and 40
lowercase hexadecimal digits), the absolute `HSM_PROJECT_ROOT`, a qualified
`HSM_PROJECT_MODEL` and the matching `HSM_PROJECT_ENDPOINT`. For OMP, set
`--url` to the same endpoint as the selected OMP model. OMP still chooses
the actual connection from its own profile. A fresh OMP session receives
`--prompt-cache-key` only for a shared passage and a matching scope. The OMP
model normally needs `compat.supportsPromptCacheKey` to forward the key.
For compatible endpoints where OMP omits the field, the opt-in
[scoped adapter](../knowledge/omp/README.md) forwards it on the matching
project request. A key alone cannot guarantee a cache hit.

## Chat

Run `code-agent` with no arguments in a terminal to open a chat in the current
folder. Input and output must both be terminals. Scripts still need an explicit
command such as `code-agent chat`.

In the Blood Terminal composer, Tab or a click fills a command or file
reference. The agent remembers up to 64 eligible picks in memory for this
project. It moves a built-in command or project file to the top after at
least two picks and a two-thirds share among visible matches. Exact
matches keep their place. Enter on a reordered menu fills the draft.
Press Enter again to submit. Changing project roots or ending the editor
session clears the ranking history.

In a plain terminal without a configured provider, press Enter to connect later
or select a provider and model now. If the selected provider has models in
your local configuration, you can choose an enabled model by number or type
a name. Building this list makes no provider request. Type `skip` to skip
all remaining questions. `code-agent setup` offers additional choices for
symbols, the input line and colors. The local Ollama option uses a model you
already have installed. Use `/model ollama/NAME` with a name from `ollama list`.
The chat keeps an unsent draft in the editor if credentials are missing.

In Blood Terminal, press Enter on the first launch screen, then type to
filter accounts. Choose a provider and an enabled model to save the default
for new chats. A local provider can work without a key. A provider with no
configured list may request its models when selected. Tab skips setup.
Use `/login` to return to accounts. Key entry and vendor sign-in run in the
terminal, outside the account list.

In a chat, click the model name, press Alt+P or run `/model`. Search by name,
then click a row or press Enter to change this chat's model. Esc cancels.
The model button keeps the current draft. Type `@smol` or another role to
filter, use Tab to cycle providers, and Ctrl+T to cycle reasoning effort.
The effort applies when you confirm the model. The Recent group contains
the current model and available models from recent chats.

The Frontier chart uses an offline reference set from omp 19.8.14.
Its price axis uses a mix of three input tokens to one output token.
The chart includes reference routes even if you have no account for them.
A blank Int column means that Blood has no score for the model.

Scroll back in the terminal to
read earlier turns. The inline editor handles multiline drafts, Vim mode,
custom composer shapes and small panes.

Type `/`, move with Up or Down, then press Tab or click a row to put that
command in the draft. Enter runs the highlighted command. Esc in the
composer switches to inline editing with the draft intact.

In the inline editor, type `/` at the start of a line. Tab inserts a suggestion
and cycles through the list. Enter runs the command on the input line.
`/model` and `/plan` show the current selection in the suggestions. A narrow
terminal shows names alone.

`agent chat [DIR]` changes the files in DIR directly, so commit first what you
do not want touched. It has the same tools and the same limits as a run; see
[What it may do](#what-it-may-do).

The answer appears as it is written, with its lists, code and headings laid out,
each command and change as it happens, and at the end the time and the tokens or
the cost.

|                         |                                                                                                                             |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| Ctrl-C                  | Stops the model or its command; the chat goes on. Without an answer going it drops the text, and on an empty line it leaves |
| Ctrl-J, Alt-Enter       | A new line. A paste keeps its lines too                                                                                     |
| Up, Down                | What you sent before                                                                                                        |
| Enter during an answer  | Steers it: the model reads this at its next step. Claude, codex and omp get it as the next question                         |
| `!git diff`             | Runs a command yourself, with the same limits. The model does not see it                                                    |
| Tab                     | Completes paths and commands; again, goes through the list below. `@mnc` finds `src/main.c`                                 |
| `@src/main.c`           | Gives the model that file or folder with the question                                                                       |
| Ctrl-R                  | Searches all you asked in this folder                                                                                       |
| Right, End              | Takes the dim text behind the cursor: the rest of what you sent before                                                      |
| Ctrl-O, Alt-/           | The last tool's full answer; the whole talk, to scroll and search in                                                        |
| Alt-G, Alt-A, Alt-S     | Lists to act on: files the chat keeps (`/local`), helpers at work, settings. `/hotkeys` shows all keys                      |
| Alt-I, Alt-S            | Send the message a `/btw` answer drafted (`btw.inject`); fold the latest `/btw` answer to a line, and back                  |
| Alt-Up                  | Take back the last follow-up that waits for the answer to end                                                               |
| Alt-E                   | In `/resume`, show the chats forked from this one                                                                           |
| Ctrl-V, Ctrl-G          | The picture on the clipboard; the question in your editor                                                                   |
| `/plan`, `/go`          | Look and plan with the files locked, then carry it out                                                                      |
| `/goal WHAT -- COMMAND` | Keeps working until the command succeeds; `/goal pause`, `resume`, `budget TOKENS\|off`                                     |
| `/back 2`, `/tree`      | Goes on from before question 2 in a copy; goes to any point, in any branch                                                  |
| `/compact`, `/handoff`  | Sums up what was said; a new chat that starts from a summary                                                                |
| `/shell`, `/dictate`    | A shell with the limits the model has; speech, put into the line; `chat.dictate` names a program that does all of it        |
| `/worktree NAME`        | Goes on in a checkout of its own, as `agent chat --worktree NAME` does from the start                                       |
| `/fast`, `/slow`        | Sooner for more money, later for less, where the server has that; `/sampling temperature=0.2`                               |
| `/help`                 | All of them                                                                                                                 |

When the model's memory is nearly full, the older part of the talk is summed up
by itself. The file of the chat keeps all of it. `--resume last` goes on with the
newest chat in this folder, `--resume NAME` with another one. Lines from a pipe
are taken as prompts, one each.

`--budget 2`, `--warn 1` and `--minutes 30` stop the chat, or say what it has cost.
A server we ask ourselves counts only if we know its price (`price`, below). A
chat that is resumed starts counting anew.

### What it knows

- `AGENTS.md` and `CLAUDE.md` of the project, with the files they name as
  `@docs/rules.md`, and your own in `~/.config/agent` and `~/.claude`. Those of
  folders further down are named, to be read when it works there.
- `RULES.md` in `.agent` is repeated with each question.
- Skills in `skills`, `.claude/skills`, `.agents/skills`, and in the same places
  of your home folder. `/NAME` works by one of them.
- Your own commands: `.agent/commands/greet.md` or `.claude/commands/greet.md`
  is `/greet`, with `$1` and `$ARGUMENTS` filled in.
- `SYSTEM.md` in the project's `.agent` or in `~/.config/agent` replaces our
  instructions, and `APPEND_SYSTEM.md` adds to them. `{root}`, `{folder}`,
  `{system}` and `{home}` are filled in. A `SYSTEM_TEMPLATE.md` in the same
  places does the same, filled as a [template](#system-prompt-templates).
  `agent rules` prints what a chat here would start with.

`agent skill add FOLDER-OR-GIT-ADDRESS [NAME]` copies skills into yours. With
`chat.manage_skills` the model may write some itself, and change only those.

A registry of your own is a folder, a Git repository, or a web address serving
the same files (read only). The `--registry` flag takes precedence over
`skills.registry_url`, followed by omp’s `skills.registryUrl` setting.

    agent skill publish [FOLDER] [--scope WHO] [--tag T] [--dry-run]
    agent skill version major|minor|patch|1.2.3 [FOLDER]
    agent skill search WORDS    agent skill info NAME
    agent skill install [NAME@^1.0.0] [-g] [-y]
    agent skill update [NAME]   agent skill uninstall NAME
    agent skill tag NAME@1.0.0 stable
    agent skill yank NAME@1.0.0 [--undo]
    agent skill deprecate NAME@1.0.0 why [--undo]

`install` writes `skills.json` and `skills.lock.json`, checks each version
against its published sum, and wants `-y` for one that ships scripts. `publish`
refuses files that hold what looks like a key.

For Skillshare, pass `--registry https://skills.omp.sh` or set that URL in
your registry settings. Agent reads public `search` and `info` results directly.
An HTTP(S) `skills.registryUrl` selects a Skillshare API mirror for reads
and installs. Use `skills.registry_url` for a web folder serving `index.json`.
Mirrors never receive the official registry token. Use HTTPS except for a local fixture.
Local registry errors never trigger a fallback to Skillshare.

Agent installs Skillshare releases from their gzip tarballs using Python 3.
It verifies SHA-512 against the release and any existing lock for the same
version before unpacking. Scripts require `--yes`. The project manifest and
lock live in `.omp/skills.json` and `.omp/skills.lock.json`. With `--global`
they live under `~/.omp/agent`. An uninstall removes the selection and keeps
the shared files in `~/.omp/skillshare`. When `AGENT_CONFIG` is set, it
replaces `~/.omp` for both global selections and the shared store.

Run a preview with an explicit publishing scope. Agent takes the version
from the indented `metadata.version` field in `SKILL.md` and creates a
deterministic gzip tarball with a SHA-512 integrity header. Hidden files,
links and `node_modules` are excluded. Only publish from a dedicated
directory whose contents you have reviewed.

    agent skill publish ./pdf-tools --scope alice --dry-run --registry https://skills.omp.sh

For an actual upload, remove `--dry-run` and set `SKILLS_TOKEN` for the
official origin. A mirror configured in your own `skills.registryUrl`
uses the separate `AGENT_SKILLS_MIRROR_TOKEN`. Uploads refuse redirects.
The account client handles official publishing without a token, tag changes
and account administration. Setting `OMP_BIN` requests that client for
official reads, installs and uploads.

    agent skill search "pdf" --sort downloads --json --registry https://skills.omp.sh
    agent skill info @alice/pdf-tools@^1.2.0 --json --registry https://skills.omp.sh
    agent skill install @alice/pdf-tools --registry https://skills.omp.sh

Skillshare search defaults to relevance and also accepts `--sort downloads`
and `--sort recent`. Select a release by exact version, distribution tag or
numeric caret range. With a release selector, `info --json` returns the
version record. Without one it returns the package metadata.

### Settings

`agent config` prints them, `agent config chat.think high` changes one. They are
in `~/.config/agent/config.json`; `--profile deep` puts `profiles/deep.json` over
them. A project's own `.agent/config.json` may only set how it works and what is
forbidden, never what is allowed.

|                                                             |                                                                       |
| ----------------------------------------------------------- | --------------------------------------------------------------------- |
| `chat.engine`, `model`, `url`, `think`, `budget`, `network` | As the options of `agent chat`                                        |
| `chat.approve`                                              | Ask you before `changes`, `always`, or `never` (the usual)            |
| `allow`, `ask`, `deny`                                      | Commands, such as `["git push *"]`                                    |
| `chat.fallback`                                             | Models to try when one cannot answer                                  |
| `chat.edit_model`, `chat.planner`, `chat.advisor`           | The model after the first edit, for plans, for a look at every change |
| `chat.context`                                              | The size of the model's memory, in tokens                             |
| `chat.request`                                              | JSON to add to each request, such as `{"temperature":0.2}`            |
| `chat.tools`                                                | Only these tools, or all but some: `-bash,-write`                     |
| `chat.keys`                                                 | Your own keys, such as `{"alt-r": "/review"}`                         |
| `chat.vim`, `chat.status`                                   | The keys of Vim; `false` hides the line below the text                |
| `chat.theme`                                                | `light`, `colour-blind`, `mono`, or `{"red": "38;5;208"}`             |
| `chat.cycle`                                                | The models Alt-M goes through                                         |
| `chat.tidy`                                                 | Format each file after a change to it                                 |
| `chat.closed`                                               | Folders and files no tool may see, such as `["private"]`              |
| `chat.edit`                                                 | `lines`: edit by line numbers, for models that copy text badly        |

With `chat.vim` (omp's `tui.vimMode`) the prompt has omp's Vim: counts, the
motions with `f t ; , % { }` and `gj gk`, `d c y > < g~ gu gU` over motions and
text objects, registers (`"a` to `"z`, `"0` to `"9`, `"-`, `"_`, `"+`), `.`,
`u` and Ctrl-R, `R`, and Visual mode by characters or lines. `k` on the first
line and `j` on the last go through the prompts sent before, and `/` searches
them. As in omp there are no marks, macros or Ex commands. The mode stands in
the status line (`tui.vimModeDisplay`: `text`, `icon` or `none`) and the cursor
is a bar while typing and a block otherwise. `tui.vimStartMode: normal` starts the
prompt, and the text box of a question, in Normal mode; where a question lists
choices, typing starts at once, so that a number answers it. With `showHardwareCursor: false` the terminal's own cursor is
hidden while you type and the letter under it is inverted instead.

### Talking to the model and going on

Parts of `config.json`, with what is done when they are unset.

| Part                            | What it sets                                                                                                                                          |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `retry`                         | 10 tries with backoff and `Retry-After`; `fallback_chains` from a model or `provider/*` to stand-ins; `wait_for_usage_reset`                          |
| `loop_guard`, `tool_loop_guard` | An answer that repeats itself is stopped; the same call 5 times is pointed out                                                                        |
| `compaction`                    | Thresholds, per model too; `method_order` of `shake`, `soft`, `handoff`, `remote` (`remote_endpoint`) and `snapcompact`; superseded reads are dropped |
| `sampling`, `tier`              | `temperature`, `top_p`, `top_k`, `min_p`, penalties, `text_verbosity`, `openrouter_variant`, service tiers                                            |
| `advisor`                       | With `enabled` and a `model` (or `advisor` of `models`), a second model reads each turn and can send the agent on                                     |
| `prewalk`                       | With `enabled`, plan with the chat's model and hand to `into` (or `smol` of `models`) at the first change; `/prewalk`                                 |
| `task`                          | `max_concurrency`, `disabled_agents`, `agent_model_overrides`, `soft_request_budget` (by kind too), `max_runtime_ms`                                  |
| `keywords`                      | `ultrathink`, `chillax`, `orchestrate`, `workflowz` and `jevify` as words of their own                                                                |
| `chat`                          | `personality`, `model_in_prompt`, `workspace_tree`, `skillful`, `thinking_budgets`, `omit_thinking`; thoughts are shown unless `hide_thinking`        |
| `todo`, `plan`, `goal`, `ttsr`  | `enabled: false` turns each off; `plan.default_on_startup` begins in plan mode                                                                        |

- `chat.thinking_titles`, `thinking_progress_updates` ask Claude for them;
  `prose_only_thinking` leaves code blocks out of shown thoughts and
  `expand_thinking: false` folds them on the full screen; `external_thinking`
  turns the server's reasoning off and gives the model a scratchpad tool.
- `chat.follow_up_mode: all` asks what was typed during an answer as one;
  `interrupt_mode: immediate` leaves the calls not yet begun when a message
  arrives; `steering_target: aside` has a side question turn it into a steer.
- `chat.system_prompt_templates`, `inline_tool_descriptors` (`off`, `on`,
  `auto` for Gemini).
- `/loop [N] [--while 'CMD' | --until 'CMD'] QUESTION` goes on as the command
  says (`loop.condition_timeout_ms`, 30 s). `goal.status_in_footer` and
  `goal.continuation_modes` (`interactive`, `rpc`). `/goal show`, `pause`,
  `resume`, `budget N|off` and `drop` manage a goal; a spent budget of tokens
  stops it going on. A module's `ctx.sessionModes` can do the same, and begin a
  loop without a question, which then repeats the next one typed; its
  `condition` is `{command, until}`, as omp's.
- A goal and plan mode keep each other out, and a chat without tools has none.
  It goes on by itself until a turn uses no tool, and again after your next one;
  stopping a turn (Esc, Ctrl-C, RPC `abort`) pauses it, and so does opening it
  when the program starts. A chat you go to in a running program takes its goal
  up at once. The model has a `goal` tool while there is one;
  `/guided-goal [IDEA]` asks you questions and ends with the model setting it.
- `retry.fallback_chains` keys are a model, `provider/model`, a role name of
  `models`, `provider/*` or `default`.
- `features.unexpected_stop_detection`: `on` goes on after an empty answer;
  `smart` also asks the small model whether an answer in words stopped short.
- `ttsr.judge` and `ttsr.builtin_rules` add rules a small model judges and rules
  of our own. `models.offline` and `models.no_judge` keep side work at home.

### Where the defaults differ from omp's

Summing up does not draw pictures (`snapcompact`) unless `method_order` names it
or `defaults.set` is `omp`.

Ours are kept where omp's would spend money or remove a limit unasked, and where
they keep work apart or remembered, as our tools did before.
`{"defaults": {"set": "omp"}}` in `config.json` takes all of omp's but the time
limit of a helper: limits on time and money stay.

| Setting                | omp        | Here             |
| ---------------------- | ---------- | ---------------- |
| Thinking level         | `high`     | the server's own |
| Todo reminders         | on         | off              |
| Text verbosity         | `low`      | the server's own |
| A helper's time limit  | none       | 30 minutes       |
| Helpers' own checkouts | off        | on for writers   |
| Memory                 | off        | plain memory on  |
| Cache warming          | while idle | off              |
| Tools as bash commands | on         | off              |
| A tab inside cmux      | in cmux    | our Chrome       |

With it, pictures are at most 3840x2400 as in omp, and 1280x896 for a Claude
model. `browser.webkit` stays off even so, since omp's WebKit is its own engine and ours is the
system's, which does less than Chrome.

### Helpers (`task`)

A helper of `--engine local` works in the loop of a chat: it retries, falls back,
sums up, and takes rules and advice as a chat does. `task` of `config.json`:

| Key                                                                                                       | What it does                                                                                                                                                                                                                                                         |
| --------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `steps`, `structured`                                                                                     | A call may give prompts to take one by one, or a JSON Schema the answer must fit; with `schemaMode` it is checked, and `strict` fails one that never fits. `wake: "all"` gives a batch's answers to `wait` together; `solutionSpace` is what a judged effort goes by |
| `per_call_model`, `per_call_model_allow`                                                                  | A call may name PROVIDER/MODEL[:level]; a project can only narrow this                                                                                                                                                                                               |
| `enable_effort`, `max_effort`, `max_effort_by_model`, `cap_effort_at_parent`                              | How hard a helper thinks; never harder than the chat, unless that is turned off                                                                                                                                                                                      |
| `max_recursion_depth`                                                                                     | Generations of helpers; 1                                                                                                                                                                                                                                            |
| `isolation_enabled`, `isolation_merge`, `isolation_commits`                                               | Writers in checkouts (on); `patch` or `branch`                                                                                                                                                                                                                       |
| `pending_jobs`                                                                                            | `handoff`: jobs a helper leaves running go to the chat; `block`: it waits for them                                                                                                                                                                                   |
| `enable_lsp`                                                                                              | `false` takes the language server from helpers                                                                                                                                                                                                                       |
| `cross_instance`                                                                                          | `message` also writes to another chat, `chat:NAME` (off)                                                                                                                                                                                                             |
| `completion_probe`                                                                                        | Now and then a helper is asked how far it is, and `/crew` shows it; paid requests (off)                                                                                                                                                                              |
| `prompt_cache_fanout`                                                                                     | Of a batch, the first helper gets its first word before the others start                                                                                                                                                                                             |
| `speculative_launch`                                                                                      | A helper that only reads starts while its call is still coming (not under hooks, modules or an asking mode)                                                                                                                                                          |
| `worker_threads`                                                                                          | Accepted; changes nothing, as each helper is a program of its own                                                                                                                                                                                                    |
| `peer_messaging`                                                                                          | Helpers have `message`, to the chat or to each other                                                                                                                                                                                                                 |
| `agent_idle_ttl_ms`, `max_idle_agents`                                                                    | How long a finished helper stays in memory (7 minutes), and how many (16)                                                                                                                                                                                            |
| `auto_parallel`, `agent_prewalk_auto`                                                                     | The model `judge` of `models` says which parts can go at once, or which work to hand over                                                                                                                                                                            |
| `agent_prewalk`, `prewalk`, `agent_advisor`, `agent_mcp`, `agent_account_pools`                           | By kind of helper (`task` for one of none)                                                                                                                                                                                                                           |
| `agent_service_tier_overrides`, `agent_compaction_threshold_overrides`, `agent_cache_retention_overrides` | The same                                                                                                                                                                                                                                                             |

A helper gets no MCP server unless `agent_mcp` names it, and only one that writes
can use them.

### Habits (`todo`, `autolearn`, `sharpshooter`)

| Key                                   | What it does                                                                                                               |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `todo.enabled`                        | `false` takes the `todo` tool away                                                                                         |
| `todo.eager`                          | `preferred` or `always`: the first question also asks for a list of steps                                                  |
| `todo.reminders`, `todo.remindersMax` | A list left open is brought up again, 3 times at most                                                                      |
| `todo.mid_run_nudges`                 | With reminders: a list left behind by 10 changes is mentioned. `capped` (3 times), `backoff`, `off`                        |
| `todo.backend`                        | An extension that keeps the steps                                                                                          |
| `autolearn.enabled`                   | `learn` and `manage_skill` are offered, and the model is told to use them                                                  |
| `autolearn.auto_continue`             | After an answer that took `min_tool_calls` (5), a turn of at most `max_turns` (10) writes lessons down. It costs requests  |
| `memory.kind: sharpshooter`           | Another name of `decisions`, set by `sharpshooter.interval_minutes`, `min_prompt_length`, `injection_token_limit`, `model` |

### Summing up (`compaction`)

| Key                               | What it does                                                                                                                                                                                                 |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `method_order`                    | A method that fails or is refused leaves the talk whole, and the next one tries. `/context` names what made the last summary                                                                                 |
| `remote_streaming_v2_enabled`     | OpenAI is first asked in the stream, keeping what was asked up to `v2_retained_message_budget` (on)                                                                                                          |
| `handoff_timeout_seconds`         | How long `handoff` may take (0: no limit)                                                                                                                                                                    |
| `async_enabled`                   | The maker's summary is asked for at 80% of the threshold, and may go unused; a paid request (off)                                                                                                            |
| `auto_continue`                   | After an answer that outgrew the room, sums up and tells the model to go on; paid requests (off)                                                                                                             |
| `experimental_context_management` | No summary: a new window keeps the notes, the latest request and the last steps; `new_context` asks for one, and `history://current/full` has all that was said                                              |
| `method_order: snapcompact`       | No model is asked: the older talk is drawn onto pictures (ASCII; other letters need `snapcompact.font`, a Unifont `.hex` file). `/compact snapcompact`; `snapcompact.shape`, `tool_results`, `system_prompt` |

What the model or the maker takes to sum up counts in the chat's cost and
against `--budget`. `retry.first_event_seconds` also bounds the maker's summary,
600 seconds without it.

### Limits of a server (`retry.usage_aware_fallback`)

Off unless set. What is left of a key's limits is read from the headers of the
answers (`x-ratelimit-*`, `anthropic-ratelimit-*`), and OpenRouter is asked at
its `/key` address. At `usage_reserve_pct` (10) percent the next stored key is
taken; with none, `usage_reserve_policy` says: `confirm` asks, where there is
someone to ask, and goes on with another model; `auto` does not ask;
`fail-closed` refuses. omp also reads the usage reports of coding plans, which
are private to their vendors.

### Tools

Besides files and commands: a shell that remembers its folder and variables;
jobs that go on by themselves (`/jobs`, below); cells of Python and JavaScript that
remember; pictures, PDF and Office files, archives and SQLite in `read`; patches
over several files; merge conflicts; a language server that finds, renames and
reports (`lsp`); a debugger (`debug`, below); a list of steps and notes. With
`--web` also `web_search` and pages; without `--network`, never an address on
this computer or your network.

Search asks `searxng`, `brave`, `tavily`, `exa`, `perplexity`, `tinyfish`,
`sofya`, `firecrawl`, `keenable`, `jina`, `kagi`, `parallel`, `anthropic`,
`ollama`, `zai`, `synthetic`, `mojeek`, `hackernews` (only when named),
those you have a key for (`NAME_API_KEY`, `ANTHROPIC_SEARCH_API_KEY`) or an
address for (`searxng.endpoint`), in that order. After them come DuckDuckGo and
the keyless services of Exa, Parallel, Firecrawl and Keenable, unless
`web.keyless` is false. In your own settings: `web.provider` (one name or a
list, kept to as it stands), `web.exclude`, `web.timeout` (seconds), `web.model`
(for `anthropic`), `searxng.token`, `searxng.basicUsername`,
`searxng.basicPassword`, `searxng.categories`, `engines`, `language`,
`safesearch`, `exa.enabled`, `exa.searchMode`, `exa.searchDelayMs`. `agent search
"words" --provider exa` tries one. Pages are read here; `web.fetch` (`native`,
`firecrawl`, `jina`) has another read them, which then sees their addresses, and
`fetch.enabled: false` reads none.

Pages are read as Markdown, with their headings, tables, code and links, if there
is [`fcb`](https://github.com/kllymx/firecrawl-blood) on your path or in
`$FCB_BIN`; without it, or when it finds nothing, as plain text. It is a separate
program (AGPL-3.0) that `install.sh` does not install. It gets a page that was
already fetched, and no network. Known faults: code inside tables comes out
untidy, merged cells can shift a column, and links within a page are left out.

With `context` the model marks a point before a long search, and goes back to it with
only what it found, or forgets the whole talk but its own summary. This needs a
server; Claude, codex and omp keep their talk themselves.

`ast_grep`, once `astGrep.enabled` says so, finds code by its shape and
`ast_edit` rewrites it: `log($A, $$$REST)`
fits a call of `log` whatever its spaces and line breaks. `ast_edit` only shows
what would change until `resolve` applies it; `reject` drops it. With `ast-grep`
installed it matches by syntax tree, as omp does; without it, piece by piece.

`eval` takes `py` or `js`; a cell calls the other tools as `tool.NAME(args)`,
under the same leave as the model has, and `%load`, `%pip install`, `%bun add`
and `%environment` work as in omp. A kernel sees your variables only when
`eval.envPassthrough` names them, and never one that names a key.

`find` (with a judge) works in stages: file names, then sketches of passages,
then the passages in full. The requests of a stage go to the judge 16 at once,
and `find.timeoutMs` ends them. A terminal shows a form of `ask` on one screen: arrows move, Space chooses, `n`
notes an option, Ctrl+V or a dragged file puts a picture into words, `Send`
ends it; a `<booldeck>` goes card by card (→ yes, ← no, `s` skips, ↑ notes).
Where the fields are asked one by one, `-- words` after an answer keeps a note
with it, and `?2 -- words` notes option 2 without choosing it. A terminal of
kitty or iTerm draws the form's pictures from files and `data:` addresses; one
elsewhere is not fetched.

With `--web` and `github.enabled` or `gitlab.enabled`, `github` and `gitlab` take omp's operations, through your own `gh`
and `glab`, and `read` opens `issue://`, `pr://` and `mr://` (kept for a while:
`github.cache`). Whatever writes on the server (create, update, push, note,
resolve, retry) asks you each time, whatever the approval mode; `always` counts
for that one only. To let one through without asking, name it in your own
settings: `{"github": {"allow": ["pr_create"]}}`. A project's settings cannot.
`pr_checkout` makes a worktree in `.agent/worktrees/`, or under `worktree.base`
(where the copies of `/wt` and of helpers then go too),
with git's hooks off; a push runs the hooks of your main checkout. They have been
tried against stand-ins for `gh` and `glab`, not against a real forge.

Keys of well-known services, private keys, and the values of your variables that
are named as secrets are taken out of what a tool answers. That is a net, not a
wall: a key it does not recognise goes to the model.

`secrets.enabled` is omp's: `auto` (the default), `on` or `off`. A secret goes to
the model as a placeholder such as `$$DBPASS_3P8W5JH1TK2Q:M$$`, and is put back
in a tool call before it runs. Unlike omp, the saved chat, the record and a share
keep the placeholder, and so does your screen.

Saved secrets are those of `agent secrets` and those named at a paste, in the
keychain (or, on Linux, in files only you can read). The person who is asked,
your hooks, extensions and the log see placeholders too. `/commit` leaves out a
file whose change holds a secret.

The files we write of what a command printed (the whole of a long answer, the log
of a background job) hold placeholders too, and a job's notes name its command
with them. A file the command writes itself holds what the command put there; it
is masked each time the model reads it, and in saved chats, exports and shares.

- `auto`: a pasted key waits for you. Enter locks it for this chat, a name and
  Enter saves it as `@s:NAME`, Esc pastes it as text. Your `secrets.yml` counts too, where omp
  waits for `on`.
- `on`: also the variables named as secrets, the passwords of `user:password@`
  addresses, and keys of the known shapes and `Bearer` tokens in what is said.
  One of these found in the talk is put back only in the run that found it, as it
  is written nowhere.
- `off`: none of this. The keys above are still taken out of what a tool answers.

`secrets.yml` is in the settings folder, or `.omp/` or `.agent/` of the project,
with omp's fields: `type` (`plain` or `regex`), `content`, `mode` (`obfuscate` or
`replace`), `replacement`, `flags` and `friendlyName`. The tools that hand their
words to another model or keep them (`task`, `memory` and the like) are given the
placeholder. A secret of fewer than 8 characters is taken out only by `replace`.

`write` also changes a database: `data.db:people` with a JSON object adds a row,
`data.db:people:3` changes row 3, or deletes it if the text is empty.

A job ends with its chat, unless the model gives it `stays`: `detached` goes on
until it ends, `persist` is also started again when it fails, later and later.
With `ready` the model waits for a line or a port, and `notify` tells it lines
that fit a pattern, also while the chat waits for you, which then costs a
request. From outside, with the same limits as in the chat:

    agent ps [--all] [--json] [--plain]   what goes on here, or in all projects
    agent ps info|stop|kill|restart NAME
    agent ps logs NAME [-f] [--head] [-n 50] [--grep PATTERN]
    agent ps send NAME 'text\n' | --signal SIGINT
    agent ps mode NAME persist|session|detached

After the computer restarts nothing is started again.

A command the model starts with `terminal` gets your screen and keyboard until it
ends: a password prompt, an editor, a program that asks. Ctrl-] stops it. What you
type is not kept, but the model sees what the program prints.

`agent ssh add HOST` lets the model run commands there with your own `ssh`. The
limits of this computer do not hold on that one. omp's `ssh add NAME --host
ADDRESS --user --port --key --desc` and `ssh list --json` work too; hosts are
kept in your own settings only, never in a project's (`--scope project` is
refused).

The MCP servers a project names (`.mcp.json`, and the files of Cursor, VS Code,
OpenCode and Codex) start only after you have seen them and said yes, and you are
asked again when they change (`/trust`). They run with your rights.
In Blood Terminal’s OMP view and with the OMP engine, new or changed project
servers stay off at launch. Run `/trust` to review their definitions before
allowing them. An unchanged, previously saved decision still applies.

The tools have the settings of omp, under its names, such as
`agent config bash.gitGuard true`:

- `edit.mode` is `sloppy` unless set: blocks of text to find and replace in an
  `input`. `replace`, `patch`, `apply_patch`, `hashline`, `magic` (the change is
  said in words and a second model, `edit.magic.model`, writes it; it can search
  and read the file, and a file that parsed must still parse) and `none` are
  the others; `edit.modelVariants` picks by model. The old `{path, old, new}` is taken
  in every mode. A near text is found (`edit.fuzzyMatch`, `fuzzyThreshold`), and
  generated files and lockfiles are not edited; the person can allow it with
  `agent config edit.blockAutoGenerated false`.
- `edit.streamingAbort` checks an edit while its call is still arriving (the file,
  the tag, the line numbers, the text to find) and stops it there.
  `edit.autoRepair.enabled` has the `smol` model mend a change that stops a file
  from parsing; the mending is shown. Both are off unless set.
- `worktree.onStart` (off, ask, create), `onExit` (keep, ask, remove, force),
  `clone` (off unless set: it copies `.env` too), `cleanSource` (stashes) and
  `isolation.backend` say where separate copies are made and what becomes of
  them; `ovnfs.path` names the `checkout` program. The backend goes for the
  copies of helpers that write too: `overlayfs` is a mounted checkout; `apfs`,
  `reflink`, `btrfs`, `zfs` and `rcopy` are `checkout new --copy --backend`;
  `auto`, `projfs` and `block-clone` (Windows's) are a plain copy.
- A commit of more than `commit.mapReduceThreshold` tokens is summed up part by
  part first (`mapBatchTokenBudget`, kept `cacheTtlDays`), and the changelog line
  is written from the diff (`changelogMaxDiffChars`).
- `/commit` in a chat takes only the lines this chat wrote with its tools, not
  other changes in the same files and not what commands like `sed` changed.
  `commit.enabled` false turns it off.
- `tools.intentTracing` has each call say what it is for (on at a terminal).
  `tools.approvalKeys strict` gives leave by Ctrl-Enter or Ctrl-Q only, and
  refuses by Esc. `shellPath` names another shell that reads bash.
  `lsp.lazy false` starts the project's language servers at once. Outside a
  repository, the one repository below is where Git work happens
  (`git.childRepoDiscovery`).
- `read.toolResultPreview` shows the start of what was read, and
  `read.renderMarkdown` a Markdown file as it is meant to look.
- `launch.persist` lets a named job outlive the chat; with
  `launch.ownerNotifications` false such a job's end is not told to the model.
  A piped run waits for its background jobs (not named ones) and gives the model
  one more turn, unless `async.printWake` is false.
- omp's argument names are taken too: `pty` (bash), `case` (grep), `file`,
  `new_name`, `query`, `apply` and `payload` (lsp). With `apply: false` a
  `rename` or `rename_file` shows what it would change.
- `tools.format` writes the tools and their calls as text, in one of omp's
  dialects (`hermes`, `qwen3`, `glm`, `kimi`, `xml`, `anthropic`, `deepseek`,
  `harmony`, `gemini`, `gemma`, `minimax`); a model with `supportsTools: false` in
  `models` gets this by itself. A result such a model makes up ends its turn
  (`tools.abortOnFabricatedResult`). A DeepSeek, Kimi or Qwen model that writes a
  call as words has it run (`tools.textToolCalls`), and so is an edit written in
  the reply (`edit.recoverInlineEdits`). Such a call passes the
  same approval, plan and sandbox checks as any. One in a code fence, a quoted
  line, backticks or after a quotation mark is not run; a model that repeats a
  call bare from a file or page still has it run.
- `read` gives 300 lines (`read.defaultLimit`), numbered unless
  `read.lineNumbers` is false. omp leaves the numbers off.
- `web_search` takes `recency`, `max_tokens`, `temperature` and
  `num_search_results`, and says what the engine it asked had no use for.
  `providers.webSearchProviderChoice` lets the model name the engine with
  `provider`; engines in `web.exclude` stay out.
- `read` of a whole code file of 100 lines or more keeps the declarations and
  leaves long bodies and comments out, saying which lines to ask for
  (`read.summarize.*`). Blocks, here and for `N*` of a hashline edit, are told
  by brackets, indentation and each language's strings, comments and heredocs.
  `python3 measure/blocks.py` compares them with tree-sitter: scala, dart,
  objective-c, elixir, vue, svelte and above all sql agree less than the rest.
- `bash` stops after 300 seconds, or `timeout` up to 3600 (`tools.maxTimeout`).
  Long output keeps its head and tail with all of it in a file
  (`tools.artifact…`), and progress lines of common programs are left out
  (`shellMinimizer`). `bash.patterns`, `bash.gitGuard`, `bash.allowedEnvVars`,
  `bash.allowCompoundCommands`, `bashInterceptor`, `toolInterceptor`,
  `tools.restrictedFolders`, `tools.approval` and `tools.approvalMode` forbid or
  ask. They only make things stricter, except a `bash.patterns` rule of your own
  that says `allow`.
- `find` (a question in plain words, judged by a model) is offered with
  `find.enabled` `on`, or when `find.verifyModel` names the judge.
- `glob.enabled`, `grep.enabled` and the like switch a tool off (`github.enabled`,
  `gitlab.enabled` and `astGrep.enabled` switch one on);
  `grep.contextBefore` and `contextAfter` add lines around matches.
- `lsp.diagnosticsOnWrite` (on), `diagnosticsOnEdit`, `formatOnWrite`,
  `requestTimeout`, `localBinaries`.
- `ask.timeout` and the `notify` of `ask`, `pty`, `completion` and `error`;
  `async.maxJobs`, `python.interpreter`, `python.kernelMode`,
  `ssh.multiplexing`, `git.enabled`.
- `todo` changes its list one operation at a time, in phases. `wait` blocks
  until a job or helper ends; `wait.idleTimeout` sets how long (`30s`, `5m`,
  `none`). `context_notes` reads or replaces a notebook that stays through a
  summing up. `checkpoint.enabled` adds `checkpoint` and `rewind`;
  `autolearn.enabled` adds `learn`.
- `ask` also takes an HTML form (`html`): radio buttons, checkboxes, selects,
  text, number and date fields, hidden ones, defaults and checks, and a
  `<booldeck>` of yes or no cards. A terminal and an editor over ACP that shows
  forms get the whole form at once; the shared page asks the fields one after
  the other.

- `tools.commands` (off unless set or `defaults.set` is `omp`; omp: on): tools that are used rarely are
  commands of bash, with `NAME --help`, `NAME '{JSON}'` or `NAME --key value`,
  and only one line about each is sent with a request. `tools.commandDocs` is
  `catalog` (usual), `builtins` or `inline`; `tools.commandInline` names tools
  of servers and extensions whose help `builtins` also sends;
  `tools.commandNotices` says when such a tool becomes a command. A call made
  this way is approved and logged as any other. It works in commands that are
  not run in a terminal or as a job.
- `chat.think` `auto`: before each task the judge (`models.judge`) says how
  hard to think; `providers.autoThinkingMaxEffort` is the most it may say
  (`xhigh`, or `max`). Without a judge the server's usual is used.
- `providers.kimiApiFormat`: `anthropic` speaks to Kimi Code with Claude's
  messages; `openai` and `auto` with chat completions.
- In a cell of `eval`, `workpool(agent, name, context, model, fresh_agents)`
  gives items to helpers: `push(...)`, `status()`, `peek()`, `close()`. A new
  helper while there is room, then round robin to those there are. With
  `fresh_agents`, or `eval.workpool.freshAgents`, each item gets a new helper.
  Their answers come as any helper's do.
- `eval.tools.enabled` (off): a cell defines tools, `@tool` on a function in
  Python or `tool(fn, {description, parameters})` in JavaScript, and `task`,
  `agent()` and `workpool()` name them in `tools`. A helper that may write calls
  them as `cell__NAME`; they run in the cell's kernel, not in the helper.
- In a cell, `completion(prompt, model, system, schema)` asks a model once,
  with no tools: `model` is `smol`, `default` or `slow`; with a JSON `schema`
  the answer comes as data. It gives a handle at once, with the question in a
  process of its own: `wait(timeout)`, `status`, `done`, `cancel` and
  `attempts`, `await` in Python, and `wait([…])` for several. `judge(state, questions)` answers questions by id
  of type `bool`, `choice` or `score` with `models.judge`, or the chat's model.
- `judge_batch(states, questions)`, `judgeBatch` in JavaScript, judges many
  states: `drain` (with `timeout`), `status`, `results`, `failed`, `cancel`,
  `close` and `attach`. They are judged one after another, and a batch ends
  with its kernel.
- `async.widgets` (off unless set, as it asks a model): once a job has run 15
  seconds, the `widget` role (else `smol`) writes patterns that turn its output
  into figures, shown under `/jobs` and above the line you type. The patterns
  only read the output. At most three requests for each job.
- A cell still running after 60 seconds, with a `timeout` above that or none,
  goes on as its job: `wait`, or `job` with `wait`, gets its result, and the
  tools it calls are answered then.
- `shellCommandPrefix` (yours only): put before each command of the model as it
  runs, such as `time`; approval sees the command without it.
- `lsp.projectConfig` (on): the project's own `lsp.json`, those of its
  `.claude`, `.agent` and `.omp` folders and its packs may name language
  servers; off leaves yours. A project cannot set it.
- `lsp.shared` (on): a language server is kept by a process of its own for ten
  minutes after its last chat, so the next chat finds it warm. One chat talks to
  it at a time; another starts its own. `lsp reload` stops it.
- `shellMinimizer.sourceOutlineLevel`: `cat` of one long source file keeps the
  declarations and leaves out bodies (`default`: those `read` would leave out;
  `aggressive`: all); the whole output stays in a file.
- `shellMinimizer.settingsPath` (yours only): a JSON file of your own filters,
  `{"programs": {"NAME": {"drop": ["PATTERN"]}}}`. Lines of that program's
  output that fit a pattern are left out. The format is ours; omp's manual gives
  none. `shellMinimizer.legacyFilters` is not read: the manual does not say what
  the older filters are.
  A project may set only the parts for `edit`, `read`, `grep` and `shellMinimizer`,
  and may add to what is forbidden.

### Everyday commands

    agent setup                          at a terminal, the first-run steps; else what is installed
    agent setup python|speech [-c]       what that needs; speech fetches the model that listens
    agent update [FOLDER]                pulls the source and builds it in place
    agent completions zsh                for your shell
    agent schedule add news --say "What changed?" --at 07:30     or --every 60
    agent shell                          a shell with the limits of the model
    agent try code_grep '{"pattern": "main"}'       one tool, which only looks
    agent debug [CHAT]                   where the time went

A schedule is started by launchd on a Mac and by cron on Linux.

### Providers, models and keys

`--model anthropic/claude-opus-5-6` names the provider too. About ninety are
known by name, each with its address and key variable (the table is in
[`makers.blood`](makers.blood)): anthropic, openai, google, azure, openrouter,
groq, mistral, xai, deepseek, kilo, zai, minimax, vercel-ai-gateway,
cloudflare-ai-gateway, stepfun, scaleway, verda, sarvam, opencode-zen, otari and
so on, and on this Mac ollama, lmstudio (or lm-studio), llamacpp (or llama.cpp),
vllm and jan. The addresses of the smaller ones come from public catalogues and
their documents and were tried against stand-ins only. For helmcode,
arkanecloud, yolo-auto and wafer-serverless we know no address: give it in
`HELMCODE_BASE_URL` and the like.

- Azure: `AZURE_OPENAI_RESOURCE_NAME` or `AZURE_OPENAI_BASE_URL`,
  `AZURE_OPENAI_API_VERSION`, `AZURE_OPENAI_DEPLOYMENT_NAME_MAP`.
- Anthropic Foundry: `CLAUDE_CODE_USE_FOUNDRY=1`, `FOUNDRY_BASE_URL`,
  `ANTHROPIC_FOUNDRY_API_KEY`, `ANTHROPIC_CUSTOM_HEADERS`, and a client
  certificate in `CLAUDE_CODE_CLIENT_CERT` and `CLAUDE_CODE_CLIENT_KEY`.
  `NODE_EXTRA_CA_CERTS` adds an authority for every provider.
- `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`, `OLLAMA_HOST`, `LITELLM_BASE_URL` and
  the other `…_BASE_URL` variables put another address in place of ours.
- `disabledProviders` and `enabledModels` in the settings take providers and
  models out of use. An entry may hold only under some folders:
  `{"path": "~/work", "providers": ["openai"]}`.

GitHub Copilot, Cursor, Kiro, Devin, GitLab Duo and Muse Code have no public API
with a key, only their vendor's own sign-in, so they are not here. For a plan of
Claude or Codex use `--engine claude` or `--engine codex`.

Anthropic, OpenAI (Responses) and Gemini are spoken to in their own way; the
others mostly as OpenAI's older chat interface. A chat may move from one to
another.

Two clouds serve Claude under their own sign-in:

    bedrock/claude-opus-5-5     Amazon Bedrock, in `$AWS_REGION`: signed with the keys of
                                the shell or of `aws`, or with `$AWS_BEARER_TOKEN_BEDROCK`
    vertex/claude-opus-5-6      Google Cloud, in `$GOOGLE_CLOUD_PROJECT` and
                                `$GOOGLE_CLOUD_LOCATION` (global): signed in with `gcloud`.
                                `vertex/gemini-...` works too

They were tried against stand-ins that check the signature, not the real clouds.

    agent models [PART]              what can be used now, local servers included
    agent login claude|codex|omp     sign in with a plan, through that program, which keeps
                                     the login; also `vertex` and `bedrock`, `/login` in a
                                     chat, and `agent logout`
    agent login omp:anthropic        open a specific provider’s login in omp
    agent login openrouter           get a key from OpenRouter in the browser (PKCE); a
                                     key of your own: `agent key add openrouter`
    agent login                      choose by number, provider or client name at a terminal
                                     redirect output for account and key status
    agent key add anthropic [NAME]   store a key in the login keychain; NAME adds one more,
                                     used when the first is used up
    agent stats [--days 7] [--json]  what was used, by model and day
    agent stats --serve              the same as a page on this computer
    agent bench MODEL...             speed, cache and cost for each
    agent if-bench MODEL...          how long each follows growing instructions
    agent wm-bench MODEL...          how much each keeps in mind
    agent size-bench MODEL...        what each knows by heart, beside a 1.5B model
    agent count FILE --model M       tokens, as the model's server counts them

In chat, type `/login` or `/logout` and filter by provider or client name.
Use the arrow keys and Enter to choose. Esc clears a filter or closes the
list. “Installed” refers to the local client. The picker checks for a stored
OAuth session locally and contacts no provider. Vendor subscriptions stay
with their client. For example, after signing in to Codex, run
`agent chat --engine codex`. If a configured default needs browser sign-in, open
`agent` at a terminal and use `/login` before sending a message.

For a provider that supports OAuth discovery, dynamic client registration and
PKCE, enable browser sign-in in your own `config.json`.

    {"providers":{"plan":{"url":"https://llm.example/v1","oauth":true}}}

For a registered public native client, use an OAuth object instead of
`true`. Its issuer must match the signed-in provider's discovery metadata.
Supply the public identifier assigned by the issuer and the requested
scopes. The client must allow a loopback callback at `/callback`. Set
`AGENT_SIGNIN_PORT` if the provider requires a fixed port.

    {"providers":{"plan":{"url":"https://llm.example/v1","oauth":{"issuer":"https://login.example","client_id":"your-public-id","scope":"inference offline_access"}}}}

Run `agent login plan`, authorize the connection in the browser and try
`agent models plan`. Agent keeps the session under the provider name and
URL, renews the access token before it expires and sends a bearer token on
model requests. `agent logout plan` removes that local session. Providers
with proprietary subscription flows can still use their own CLI or
`agent login omp:PROVIDER` and `--engine omp`.

A key comes from the provider's own variable (`$ANTHROPIC_API_KEY`), its
`key_command`, or the keychain. `$AGENT_API_KEY` goes only to a server given by
`--url`, or to one of yours below that names no other key.

More in `config.json`, which a project cannot override:

    {"providers": {"work": {"url": "https://llm.example/v1", "api": "anthropic",
                            "key_env": "WORK_KEY", "headers": {"x-team": "a"},
                            "price": [3, 15, 0.3]}},
     "models": {"fast": "ollama/qwen3",
                "deep": {"model": "work/claude-opus-5-6", "think": "high",
                         "context": 400000, "request": {"max_tokens": 32000}}},
     "chat": {"model": "deep", "planner": "deep:max", "edit_model": "fast",
              "fallback": ["fast"]}}

`api` is chat, anthropic, responses or gemini. `price` is dollars for a million
tokens in, out, and in from the cache. `request` adds fields to each request,
such as a temperature or `service_tier`. `"plain": true` leaves out Anthropic's
newest additions, for a proxy that refuses them. With Anthropic itself, a request
that Claude declines goes to the model Anthropic picks instead; `"request":
{"fallbacks": null}` turns that off.

#### Sharing a chat while it goes on

`/collab` shares the chat you are in. It shows two links and a code for a phone:
one link to work along, one that only looks. A guest opens it in a browser, or
with `agent join LINK`; `/join LINK` does that from inside a chat.

    /collab [view] [RELAY]           share; `view` gives only the link that looks
    /collab status|stop|list         who is there; end it; what else is shared
    agent collab list [--json]       every shared chat of this computer, without links
    agent collab link ID [--view]    the link of one
    agent relay [--bind ADDRESS]     a meeting place for chats of several computers
    agent stream [--title TEXT]      show every chat started in this folder, to look at

Guests see all that was said and what comes: answers, thoughts, tools and the
helpers. Who has the whole link may ask, stop the agent, answer its questions,
give leave for a command, and steer or stop helpers. Commands (`/...`, `!...`)
stay with you. The whole link is as good as your keyboard: give it only to
people you would let sit there.

Everything is sealed with AES-256-GCM before it leaves. The key is behind the
`#` of the link, which nobody sends, so the relay cannot read what it passes on;
it sees when something is sent, and how much. It keeps a room until the relay
ends. Without a relay of your own (`collab.relay`), the chat starts one that only
this computer reaches; `collab.bind` and `collab.address` open it to others. A
browser opens a shared chat only over https, or from this computer. We run no
public relay.

`collab.auto` (`view` or `control`) shares every chat from its start, and
`collab.name` is what others call you. A new link comes with `/new` and with
every other chat.

`agent stream` is for an audience: they see what your terminal shows, and talk
with each other and with you, but cannot write into a chat. Keys, values from
`.env` files, and lines that give a value to something named like a secret are
hidden, as is what fits a pattern in `stream.hide`. A secret it has never seen
the like of is shown.

#### The gateway

`agent gateway` lets other programs use your models without ever seeing a key.
It listens on `http://127.0.0.1:4000` and speaks as OpenAI and Anthropic do:

    agent gateway serve [--bind 127.0.0.1:4000] [--clients FILE] [--no-auth]
    agent gateway stdio              the same for one program, in lines of JSON
    agent gateway token [--regenerate]
    agent gateway status             whether its token and the broker are in order, and
                                     whether it runs
    agent gateway check [--strict]   whether each key still works, and answers

A program sends the token as `Authorization: Bearer TOKEN` (or `x-api-key`) to
`/v1/chat/completions`, `/v1/messages` or `/v1/responses`. Each of the three
reaches any model: `anthropic/claude-opus-5-6`, a name of `models` in the
settings (`@fast`), or several with commas between, tried in turn. If the
model's server speaks as the program does, the request goes through as it is.
Else it is translated: text, pictures, tools and thinking go across, but
whatever runs on one server only (its web search, say) is refused with 400.
`/v1/embeddings`, `/v1/images/generations`, `/v1/images/edits`,
`/v1/audio/speech`, `/v1/audio/transcriptions`, `/v1/rerank` and `/v1/videos` go
to the server of their model, and `/v1/systemone` (also `/alpha/decisions`) to
`/systemone` on it. `/v1/models`, `/v1/usage` and `/v1/credentials/check` tell
what there is. A role or a model with `fallback_chains` moves on to its chain
when a server refuses. A model that is not for chat has `kind` in `/v1/models`,
and the chat routes refuse it. `/v1/spotlight` goes on as it is to the
`stencil` provider, or to Stencil Cloud under `STENCIL_API_KEY`
(`STENCIL_CLOUD_URL` names another server).

`/v1/pi/stream` and `/v1/pi/models` speak pi-native, omp's own words for a
talk. A model's thinking levels there are those its provider's list of models
says; where it says nothing, a maker's model known to think by its name is
offered all of them. A chat on another computer uses them with a provider of this kind:

```json
{
  "providers": {
    "far": { "url": "https://my-gateway/v1", "transport": "pi-native", "key_env": "FAR_TOKEN" }
  }
}
```

Its requests after the first upload only what changed, through `/v1/tunnel`
(over `https://` this needs OpenSSL's `openssl`); `providers.delta_tunnel` set to
`false` turns that off. The tunnel's frames are our own, so it works between our
chat and our gateway only.

Stopping an answer, or a chat that is killed, ends the request at the model's
server, so no more is generated. A server that has not begun to write when its
chat is killed outright, without the tunnel, is noticed at its next piece.

`--clients` names more tokens, each for some models and accounts. Only the
SHA-256 of a token is in the file, which is read again for each request:

```json
{ "ci": { "tokenSha256": "…", "models": ["openai/*"], "accounts": { "openai": ["team"] } } }
```

`--no-auth` lets every program on this computer in, but no web page. The way
there is not encrypted: put a tunnel or a proxy with TLS before it if `--bind`
opens it to a network.

#### The broker

`agent broker` keeps keys and sign-ins on one computer; the others borrow them.
Only that one renews a sign-in, and the word that renews it never leaves it:
omp's names are taken too: `auth-broker` is `broker`, and `auth-gateway` is
`gateway`.

    agent broker serve [--bind 127.0.0.1:8765] [--trust-proxy-headers]
    agent broker token [--regenerate]
    agent broker login [PROVIDER|URL] [ACCOUNT] [--via user@host]
    agent broker logout [PROVIDER] [ACCOUNT]     # with no provider, pick by number
    agent broker list
    agent broker import FILE|FOLDER  keys in JSON
    agent broker migrate --from-local [--include-oauth] [--include-env] [--dry-run]
    agent broker status              from a computer that borrows

There, set `"broker": {"url": "https://…"}` and put the token in
`broker.token` beside the settings, or in `$AGENT_BROKER_TOKEN`. An address that
is not https is refused, except on this computer or with
`"private_network": true` for one inside a tunnel. What the broker told last is
kept for an hour, encrypted with the token, so that a short outage stops nobody.
A key that is used up is blocked for all who borrow it. `serve`, when stopped,
first lets a sign-in being renewed be kept. A client that cannot reach it at its
start tries for 30 seconds, and says once when the broker's version differs.
`"pool"` (or
`$AGENT_BROKER_POOL_FILE`) hides accounts:
`{"*": false, "openai": ["work"], "anthropic": true}`. It steers, and does not
protect: whoever has the token can ask for everything. To give a program less,
use the gateway.

`agent usage accounts` names every account (`--redact` shortens the names),
`invalidate` makes the next report a new one, `clients` says who used what
through a broker, and `--history [--days N]` shows earlier reports.

`agent usage` shows what is left where a server tells it (OpenRouter and
DeepSeek; `"usage": "openrouter"` on a provider that speaks like one of them).

### Memory

The model keeps facts for later chats with `memory`, and `/learn` asks it what is
worth keeping. `/memory` lists them, `/memory add FACT` and `/memory drop 3`
change them; `/memory tidy` has the model put them together, and `/memory about
QUESTION` answers from them. With `chat.memory` it does what `/learn` does at the
end of each chat. They are plain files in `~/.config/agent/memory`, one for each
project.

`memory.kind` in the settings picks another kind of memory:

| `memory.kind`     | What it does                                                                                          |
| ----------------- | ----------------------------------------------------------------------------------------------------- |
| `plain` (default) | The facts above                                                                                       |
| `digest`          | The facts, and a summary of earlier chats of the project, which a model writes when a chat opens      |
| `bank`            | An SQLite database of what was said and decided, searched by words and, with `bank.embed`, by meaning |
| `hindsight`       | A Hindsight server (`hindsight.server`, `hindsight.token`)                                            |
| `decisions`       | Three short files, architecture, product and style, with what the person decided                      |
| `off`             | None                                                                                                  |

All but `plain` and `off` ask a model beside the chat, which costs tokens; `memory.worker`
names it. With `bank` and `hindsight` the model has the tools `recall`, `retain` and
`reflect`, what fits the first question is put before it, and every few turns the talk
is kept. Known secrets are taken out first, but not every secret can be known.

- `bank.scope` is `project`, `all` or `both`; `bank.embed` is a model such as
  `ollama/nomic-embed-text`, or `bank.embed_variant` `en` or `multilingual` for
  `BAAI/bge-base-en-v1.5` or `intfloat/multilingual-e5-large` at a local Ollama. `bank.ties`, `bank.voices`, `bank.judge` and `bank.cache`
  turn on more ways to search.
- `hindsight.bank_prefix`, `retain_context` and `retain_mission` shape the bank and
  what is told it; `auto_seed` makes missing mental models as a chat opens,
  `model_chars` bounds what they add, and `debug` writes each request down.
- `hindsight.scope` is the same; with `both` each memory has the project's tag. What
  cannot be sent waits on the disk for a week. `HINDSIGHT_API_URL` and the other
  variables of Hindsight go before the settings.
- `/memory find WORDS`, `stats`, `diagnose`, `queue`, `sync` and `clear` work with all
  kinds; `/memory models` lists Hindsight's mental models.
- `memory://ID` and `memory://root/MEMORY.md` can be read like files.
- `bank.llm_mode: none` asks no model about what a bank keeps; `bank.debug`
  writes every embedding failure to `bank.log`.

### Help with writing

In a terminal the next word stands dim behind the cursor; Right or End takes it.
Misspelt words are underlined, and Tab after one offers others; code, paths and
names are left alone. `:rocket` and Tab puts an emoji. All of this happens in a
program beside the line, so no key waits for it.

| Setting (`chat.`) | What it does                                                                                                         |
| ----------------- | -------------------------------------------------------------------------------------------------------------------- |
| `words`           | `auto` (default), `own` for what you wrote before, `mac` for macOS's words, `model` for a small model, `off`         |
| `words_model`     | The small model, `ollama/smollm2:135m` if not set                                                                    |
| `spelling`        | On; macOS's own speller, or `aspell` or `hunspell` on Linux                                                          |
| `autocorrect`     | Off; puts the likeliest word in place of a small mistake                                                             |
| `predict`         | Off, as it costs a small request for each answer; shows what you may ask next in the empty line, Tab goes through it |
| `emoji`           | On                                                                                                                   |

`agent predict` shows what each way would go on with while you type, and
`agent tiny-models` lists and downloads small models through Ollama.

### Speech

- `/dictate` writes what you say into the line, piece by piece at each pause.
  Enter or `/dictate` ends it, Ctrl-C throws it away. With `voice.hold` you can
  also hold the space bar and let go; a tap is still a space.
- `/live`, or Ctrl-L, is a talk by voice. What needs the project is given to the
  chat, which does it in front of you and asks as always. Speak and it stops
  talking.
- `/say` reads the last answer aloud, `/say on` every one, without its code.
  `agent say TEXT` does it from a shell (`--file`, `--voice`, `--speed`, `--out`).
  Answers are read with `speech.voice` and `speech.speed`; `agent say` and
  `make_speech` with `tts.localVoice` and `tts.localSpeed`. omp's voice names
  (`harper`, `trevor`, `edwin`, …) stand for the system's voice of the same sex
  and accent (on a Mac Samantha, Fred, Daniel, …); they do not sound like omp's.
- `agent voice` tells what is there for all this, and `agent voice get base`
  fetches a model for whisper.cpp.

Recording and playing need `ffmpeg` or `sox` (or `arecord` and `aplay`). Speech
is written down on this computer by `whisper-cli`, and read by `say` or
`espeak-ng`. `/live` sends sound to a server and costs money.

| Setting (`voice.`)                    | What it does                                                                                                                                   |
| ------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| `listener`                            | `whisper/NAME`, or a server's model such as `openai/gpt-4o-mini-transcribe`                                                                    |
| `speaker`                             | A server's model that reads aloud, such as `openai/gpt-4o-mini-tts`                                                                            |
| `voice`, `speed`, `language`          | Whose voice, how fast (1 is usual), and the language spoken, `auto` if not set                                                                 |
| `hold`                                | On: holding the space bar dictates. Off if not set                                                                                             |
| `submit`                              | When a dictation is sent: `never` (default), `release`, `release-complete` if it ends as a sentence, `say-submit` if its last word is "submit" |
| `aloud`                               | On: every answer is read aloud, a sentence at a time as it arrives (`speech.mode: yield` reads the last message, at the end of the turn)       |
| `live`, `live_voice`, `live_listener` | The model of `/live`, `openai/gpt-realtime` if not set, its voice, and what writes down your words                                             |
| `live_minutes`, `live_rules`          | It ends after 10 minutes without a word, 0 for never; more it should know                                                                      |
| `headphones`                          | On: you can speak over the voice. Without them it does not listen while it talks, as it would hear itself                                      |
| `input`                               | Which microphone, as `ffmpeg` or `arecord` names it                                                                                            |
| `record`, `play`, `play_file`         | Commands of your own for sound: 16-bit samples of one channel at `$RATE`, or a WAV in `$FILE`                                                  |
| `transcribe`, `say`                   | Commands of your own: print what `$FILE` says in `$LANGUAGE`; read `$TEXT_FILE` into `$OUT` with `$VOICE` and `$SPEED`                         |

An extension can carry the sound of `/live` itself, for a browser on a phone:
`ctx.startLive({sdpOffer, voice, instructions, onPhase, onTranscript, onEnd})`
gives `{sdpAnswer, stop}`. We signal the call at the voice's server
(`/realtime/calls`), hold its control socket, and hand work to the chat. There is
one live session at a time, and no audio levels or `speaking` phase. Whoever holds
the offer steers the chat by voice.

A view of a module can lie over the talk (`{overlay: true}`), take pastes
(`onPaste`), lend the terminal to an editor (`ui.suspend`), provide values to
its parts (`createContext`), and show a picture where the terminal can (kitty,
Ghostty, WezTerm: PNG; iTerm: any). `ctx.ui.composer` hooks into the line you
type in: keys, colours, what is sent, and the Vim mode. Your `chat.theme` of
`light`, or a light `COLORFGBG`, gives views the light colours. There are no
composer shapes.

Settings that cost extra requests are off until set: `todo.reminders` (with
`todo.remindersMax`, 3) brings up a list whose steps are not done, and
`cache.warm` (`cache.warmEvery` 240 seconds, `cache.warmMost` 3) asks the last
request again, for one token, while you think; a module may answer
`cache_warming_decision`. With `extensionRenderers.assistantText`, a module's
`registerLinkScheme` links are picked with `/links` or Alt+O from a list (no
tags on the screen, no clicks). A module may answer the plan review while your
editor is open, which then closes.

### Hooks, tools of your own, and packs

In `~/.config/agent/config.json`, never in a project:

    {"hooks": {"before": [{"tool": "bash", "run": "my-check"}]},
     "tools": {"deploys": {"about": "Lists deploys", "run": "deploys --json"}}}

A hook gets what happens as JSON. One that runs `before` a tool forbids it by
ending with 2, and changes it by printing `{"input": {...}}`; `after` only sees.
Hooks run with your rights. A tool gets its input as JSON, and has our limits
unless you add `"free": true`.

`agent pack add FOLDER-OR-GIT-ADDRESS` adds skills, commands, helpers and MCP
servers, and hooks and tools in a `pack.json`. It prints the commands these would
run. Add only what you trust.

Marketplaces of Claude Code and omp work, too:

    agent pack market add OWNER/REPO     or a Git or .json address, or ./FOLDER
    agent pack market [update|remove NAME]
    agent pack find [WORDS]              what the marketplaces have
    agent pack add NAME@MARKET [--force] [--scope project] [--dry-run]
    agent pack [on|off|remove NAME]      what you have
    agent pack upgrade [NAME] [--dry-run]

In a chat, `/pack` opens a list to choose from, and `/pack ...` takes the same
words; the chat goes on with what is new. A plugin added for one project is kept
in your settings, not in the project, and hides one of that name for all projects.
Once a day a chat gets the lists anew and says what has a later version;
`"packs": {"update": "auto"}` puts it in place, `"off"` never asks.

Of a plugin we use skills, commands, helpers (`agents`), MCP servers, language
servers and debuggers (in JSON, not YAML). Claude Code's `hooks.json` is not run;
`add` says so. Extension modules that a `package.json` names are run; `add` lists
them. Packages of npm cannot be added.

`"lsp": {"zig": {"command": "zls", "fileTypes": [".zig"]}}` in your settings adds a
language server or takes the place of ours; `"debug"` does the same for debuggers,
as does a `dap.json` in the project: `{"adapters": {"mine": {"command": "mydbg",
"args": ["--port", "${port}"], "fileTypes": [".my"], "connectMode": "tcp"}}}`, with
`launchDefaults`, `attachDefaults` and `rootMarkers`.

`debug` starts a program under the first debugger you have for it: debugpy
(Python), gdb 14 or lldb-dap or codelldb (compiled programs), Delve (Go), js-debug
(JavaScript and TypeScript), rdbg (Ruby), and those for C#, Kotlin, PHP, Dart,
Flutter, Elixir and shell scripts. It stops at lines, functions, addresses or when
data changes, also only `when` something is true, and reads values, threads,
modules, machine code and memory. Tested with real ones: gdb, lldb-dap, debugpy,
Delve, js-debug and rdbg, on Linux. A started program stays in the sandbox.
Install the adapter and its runtime files outside `/tmp` and `/var/tmp`. Linux
launches see private temporary directories, so a `js-debug-adapter` wrapper
on PATH must reference a persistent location such as
`/opt/js-debug/src/dapDebugServer.js`.

Attaching to a running program (`attach`, by process or port) leaves the
sandbox and asks for permission each time. A debugger idle for ten minutes
(`debug.idleTimeout`, in seconds) is ended with the program it started; one that
went to a program already running is left alone. On a Mac, compiled programs
need developer mode.

`"watch": [{"when": "\\bvar\\b", "say": "use let"}]`, also in a project, stops an
answer that fits the pattern and tells the model why. This needs a server given
with `--url`; Claude, codex and omp do not stop.

A rule of a pack with a `condition` in its head is such a rule too: it is left out
of the instructions and said when an answer breaks it.

The screen and its keys follow omp's settings of the same names: `statusLine`
(presets, `leftSegments`, `rightSegments`, `separator`; of the segments,
`usage` shows what `/usage` servers last said is left, `collab` and `stream` who
watches the shared chat and the live broadcast, `tree` which branch of the chat
this is), `symbolPreset: ascii` (the program's own marks in ASCII), `theme.dark` and
`theme.light` (our themes `default`, `light`, `colour-blind` and `mono`, omp's
built-in names such as `titanium` or `dark-nord` in our own colours, or one of
omp's theme files),
`colorBlindMode`, `tui.titlePrefix`, `tui.titleState`, `tui.motion`,
`tui.spinnerInterval`, `tui.maxFps`, `terminal.showProgress`,
`terminal.programStatus`, `input.confirmExit`, `input.confirmClear`,
`input.bareExitOnEmptySession` (on), `input.bareSlashCommands`,
`input.continueShortcuts`, `doubleEscapeAction` (ours is off unless set),
`autocompleteMaxVisible`, `extensions` and `disabledExtensions`, and omp's names
for spelling, emoji, speech, dictation and live voice beside ours. The chat takes
`--motion`, `--spinner-interval`, `--max-fps`, `--hide-thinking`,
`--no-extensions`, `--hook` and `--trusted-extension` (only those files load). A
`keybindings.yml` in our settings folder moves the keys of editing, of lists and
questions, and of our commands; it names those it cannot bind.

Out of the box the keys are omp's: words by Alt-Left and Alt-Right, Ctrl-Y and
Alt-Y put back what was cut, Ctrl-- undoes, Ctrl-] jumps to a letter,
Alt-Shift-L and Alt-Shift-C copy the line or the draft, Alt-L draws anew, Ctrl-P
goes to the next model, Alt-P picks one for this chat and Alt-M gives one a role
(`default`, `smol`, `plan` and the rest, saved as `agent config set
modelRoles.NAME` saves), Shift-Tab changes how much
to think, Alt-Shift-V pastes the clipboard. Ctrl-Enter or Ctrl-Q during an answer
queues what you typed, Alt-Up right after takes it back; at a question of leave
they approve. Alt-H folds a question and Alt-N, or N at a list before anything is typed, adds
a note to the answer. In
`/resume`, Delete deletes a chat and Alt-K pins it. A chord a terminal cannot
tell apart (Ctrl-Shift-letter) does nothing until you give it another.

`composer.shape` draws around the line: `box`, `band`, `claude`, `pi`,
`borderless`, `rule`, `field`, `rail`, or one an extension registers (also by
`composer.setShape`). They are drawn as omp's screen shows them; `band` is
the one under `defaults.set: omp`. `display.usage.items` picks the line under an
answer (`turn.time`, `turn.tokens`, `turn.cost`) and a row under each request
(`request.stamp`, `delta`, `duration`, `input`, `output`, `cache`, `ttft`,
`rate`, `cost`). A
paste of `paste.largeMenuThreshold` (100) lines asks whether to wrap it in a
code block or XML tags or put it in a file; over `paste.autoFileThreshold`
(2000) it goes to a file at once, which is sent with the message.
Blood Chat enables `composer.predictions` and `composer.predictionAlternatives`
by default. After a reply, one extra request sends the active conversation
to the active model for up to four suggested follow-ups. Tab or Right Arrow accepts the
suggestion. Press Tab again to cycle through alternatives. Type a matching prefix to narrow
the choice. Enter sends the draft. Set `composer.predictionAlternatives` to
`false` to request just one suggestion, or `composer.predictions` to `false`
to disable these requests. Standalone Blood Agent keeps predictions opt-in.
`composer.tokenRate` adds the rate to the working and status
lines. `composer.bar` and `composer.providerIcon` only change Tern's own bar
and do nothing here. The status line has omp's `vim` and `pr` segments; `pr`
asks `gh` once for each branch.

On a terminal with pictures the SVG blocks and picture files of an answer are
drawn under it, and a table of numbers as a chart (`tui.autoGraph`; bars of
characters elsewhere). An address in `<img src>` is fetched only with
`tui.remoteEmbeds: true`, off unless you set it, and then as every page is: it
needs `--web`, and this computer and its network stay closed unless `--network`
opens them. `tui.mouse: true` lets a click on a pinned helper's row open it, and
one on the row below them shows all or few, outside fullscreen too; the wheel is
then not the terminal's.

With `extensionRenderers.assistantText` on, a module's
`registerAssistantTextRenderer` says what a block of a reply is drawn as. It is
asked again as the block streams (`streaming: true`, with all of it so far) and
once more at its end; `ctx.ui.rerenderMessage` draws the chat again, outside
fullscreen. A block taller than the screen shows its end until it is whole. What
is stored and what the model reads stay as written.

`display.shellVisualization: true` shows, under a command of the model, each
command it took with how it ended and how long it ran; `/replay` goes through
them again. Bash 5 or later tells them itself (on macOS set `shellPath`; with
another shell the chat says so once). Not seen: the words as expanded and the
values of variables, the output of each command, what happens inside another
program (`bash -c`, a script, `ssh`), how each part of a pipeline ended, and
anything after a command that sets its own `DEBUG` trap.

`tui.screen: fullscreen` puts the chat on the terminal's other screen with the
prompt at the bottom. PgUp, PgDn, Ctrl-Home, Ctrl-End, Ctrl-Up, Ctrl-Down and
the wheel move the talk, Alt-PgUp and Alt-PgDn go from one of your requests to
the next, Alt-/ searches (Enter and Shift-Enter step, Esc goes back, Ctrl-Enter
stays), a drag copies, two clicks take a word and three a row (OSC 52;
`tui.copyOnSelect`, else Alt-C), Ctrl-O shows what the tools answered in full
and Ctrl-T the thoughts. All of this works while an answer arrives too: what you
look at stays put until Ctrl-End. `keybindings.yml` moves these keys
(`app.transcript.*`, which also has selection by keys). A question in the middle
of a turn stays on that screen. Links in answers can be clicked (`tui.hyperlinks`), a named one still showing its
address unless `tui.showLinkUrl` is off; in fullscreen Alt-O puts a letter on
each link and a click opens it, and `/links` lists them. Leaving
writes the talk to the normal screen unless `tui.exitTranscript` is off. However
a chat dies, the terminal is given back as it was.

Language servers and debuggers are set in `lsp.*` and `dap.*`, as JSON or YAML,
hidden or not. The weakest place first: your home folder, packs, our settings
folder (its files, then `lsp` or `debug` of `config.json`), `.agent/` and `.omp/`
of the project, the project's own folder. A nearer place replaces single fields
of a server. The YAML read is maps, lists, `[..]`, `{..}` and quoted or plain
words; anchors, tags and block text are refused.

A project says what of the packs holds there in `.agent/plugin-overrides.json`
(else `.omp/plugin-overrides.json`): `disabled` lists packs to leave out, and
`features` and `settings` say by package name what is on and set there, before
what `agent pack features` and `agent pack config` keep:
`{"disabled":["other"],"features":{"omp-shout":["loud"]},"settings":{"omp-shout":{"times":3}}}`.
A project's file leaves packs out without asking. What it turns on or sets
counts once you have said yes to it in a chat, and you are asked again when it
changes; where nobody can be asked it does not count, unlike omp.
omp names these three things the file can do and does not publish its shape, so
the keys are our reading.

### Extensions

omp's extension modules run here: TypeScript or JavaScript files with
`export default function (pi) { ... }`. They need `bun`, or Node 22.6 or later.
`.tsx` and `.jsx` need `bun`: Node strips types but cannot read JSX. Bun is run
with `--no-install`, so a module imports only what is already on the disk.

    agent chat . -e ./mine.ts --loud --who=Ada

They are loaded from `-e`/`--extension`, the setting `"extensions": [FILE OR
FOLDER]`, `~/.config/agent/extensions/`, added marketplace plugins, and
`omp.extensions` (or `pi.extensions`) in the `package.json` of an added pack.
Those in a project's `.agent/extensions` or `.omp/extensions` load only after you
say yes at a terminal; you are asked again when they change, and `/trust` asks
again. **Extensions run with your rights**, like hooks, not with the limits of
the tools. `/restart` loads them anew.

One program per chat holds them. A handler has 30 seconds, not counting dialogs.
A module that throws is reported; a `tool_call` handler that throws blocks the
call. A module that never lets go ends the program, not the chat, and then tool
calls it guarded are refused until `/restart`.

**Guards hold everywhere tools are called**: in the chat, in the helpers of the
`crew`, in `agent run`, and for `--engine claude`, `codex` and `omp`, which also
get the extensions' tools. Helpers, those engines and a resumed run start a
program of their own with what was loaded; `ctx.agent.kind` is `"sub"` in a
helper. If a module changed since it was loaded, or the program cannot start,
the calls it guarded are refused. The same holds for `tool_result`,
`before_subagent_spawn` and `before_provider_request` handlers.

`agent run` takes `-e`, `--flag` and the project's trusted modules, and `agent
resume` loads the same again. A module that did not load may have guarded
something, so a run does not start without it unless given `--allow-unloaded`;
a chat goes on and says that its guard is not in force. Without `bun` or `node`
the chat says so, and a run that has modules does not start.

They can use:

- `registerTool` (with `pi.zod` or typebox schemas), `registerCommand`,
  `registerShortcut` (a key the chat itself uses, such as Ctrl-O, keeps its
  meaning), `registerFlag` and `getFlag`. A flag is given as `--NAME[=VALUE]`,
  `--flag NAME[=VALUE]` or in the setting `"flags": {NAME: VALUE}`.
- omp's events of the session, the turn, messages, tools, approval, the model
  request and its answer, summing up, retries, fallbacks, watch rules, modes,
  the goal, MCP notifications and `!` commands.
- The plan review: `plan_review_requested`, `resolvePlanReview`,
  `getPendingPlanReview`, `openPlanReview` and `plan_review_resolved`. A module
  answers from the handler of the request; once the editor is open, the person
  decides.
- `ctx.ui`: `notify`, `confirm`, `select`, `input`, `editor` (lines, with a
  prefill), `setStatus`, `setTitle`, `setWidget`, `setHeader` and `setFooter`
  (which stay above the status line), and `custom` with nodes or a component,
  with `fullscreen`, `mouse`, `onHandle` and `signal`.
- `sendMessage`, `sendUserMessage`, `appendEntry`, `exec`, the active and all
  tools, `getCommands`, the session name, `setModel`, `setThinkingLevel`, and of
  `ctx`: `cwd`, `sessionManager` (to read), `model`, `models`,
  `getContextUsage`, `compact`, `isIdle`, `abort`, `shutdown`, `newSession`,
  `switchSession`, `branch`, `navigateTree`, `reload`, timers and
  `resolveToolApproval`, also later than the handler.
- `registerProvider` with `baseUrl`, `apiKey` and `models` or
  `fetchDynamicModels`, or `streamSimple` for a transport of its own;
  `registerTodoBackend` (chosen by `"todo": {"backend": ID}`);
  `registerMessageRenderer`, and a tool's `renderCall` and `renderResult`.
- `@oh-my-pi/pi-coding-agent`, `@oh-my-pi/pi-ai`, `@sinclair/typebox` and
  `@oh-my-pi/pi-tui`: JSX, signals, `Show`, `For`, `Index`, `Switch`, the nodes
  `col`, `row`, `text`, `md`, `code`, `card`, `spinner`, `list`, `picker`,
  `menu`, `editor`, `input`, `button` and `canvas`, the width helpers, the theme
  and the keybindings; also pi-tui's older `Box`, `Container`, `Text`,
  `TruncatedText`, `Markdown`, `Spacer`, `DynamicBorder`, `SelectList`,
  `SettingsList`, `Input`, `Editor`, `Loader`, `CancellableLoader` and `Image`,
  which omp itself has since removed.

Without a terminal, `ctx.hasUI` is false and dialogs answer nothing.

Drawing differs from omp's: there is one dark theme; a view without
`fullscreen` is drawn below the talk, not over it; `Image` is a line that names
the picture; `suspend` does not hand over the terminal; and nothing reaches the
line being typed (composer hooks). Keys a paste brings arrive one by one, with
no `onPaste`.

There is no cache warming, agent view, link scheme or todo
reminder, so their events never come, nor does `user_python`. Helpers and runs
have no models to fall back on, so no `retry_fallback` events come from them.

### For programs and editors

[client/agent_client.ts](client/agent_client.ts) and
[client/agent_client.py](client/agent_client.py) drive a chat from a program,
each one file without dependencies:

```ts
const a = await Agent.start({ dir: "project", args: ["--model", "m"] });
const { text } = await a.prompt("What does this do?");
await a.command("/model other");
await a.lend({ stock: { description: "How many are left", run: () => 7 } });
```

Both also have omp's `RpcClient` names (`setModel` or `set_model`, `getState`,
`compact`, `switchSession` and so on). The Python one has `RpcClient(provider=,
model=)` with `prompt_and_wait` too, as `omp_rpc` does. The wire beneath is our own; a program
written for omp uses `--mode rpc`, below.

[client/sdk](client/sdk/index.ts) has the names of omp's SDK
(`createAgentSession`, `session.subscribe` and `prompt`, `SessionManager`,
`Settings`, `ModelRegistry`, the `discover…` helpers, `createTools`,
`BUILTIN_TOOLS`, `buildSystemPrompt`, and the `/sdk` entry), so the examples of
omp's `sdk.md` run with only the package's name changed. It runs our program as
a child, one for each session (`AGENT_PROGRAM`, else `agent` from PATH), over
`--mode rpc`, whose frames are its events. Inline extension factories run in
your process: events (a `tool_call` can be blocked), tools, commands, and what
they ask of `pi` and `ctx.ui` go to and fro over a socket.

What needs one process is not there: objects are not shared with the program;
`pi` and `ctx` answer with promises where omp's answer at once; `signal` does not
reach your tool; renderers and other functions cannot cross; there is no idle
maintenance or `wakeSources`; and omp's tool classes, which its manual does not
name, are not there. Extensions from files are named by path. Without a UI
context (`setToolUIContext`), what would need leave is turned down.

Beneath them is our own protocol, `agent chat --json` (or `--mode json`). It takes `{"say": "..."}` a line and prints
events: `text`, `thought`, `tool`, `result`, `note`, `question`, `done`. While it
works, `{"steer": "..."}` and `{"stop": true}` count, and `{"id": ID, "answer":
"y"}` answers a question. With an `id`, these are answered by a `reply` with the
same `id`:

| Line                                            | What it does                                                            |
| ----------------------------------------------- | ----------------------------------------------------------------------- |
| `{"do": "/model m"}`                            | a command of the chat; `/resume` and `/fork` go to the other chat       |
| `{"get": "state"}`                              | also `talk`, `messages`, `models`, `chats`, `commands`, `tools`         |
| `{"run": "git status"}`                         | runs it with the chat's limits; the model does not see it               |
| `{"tools": [{"name", "description", "input"}]}` | tools the program does itself: a `call` event, answered like a question |

`say` may have `images` as `[{"type": "image/png", "data": BASE64}]`. Lent tools
are off in plan mode unless they have `"looks": true`.

`agent chat --acp` serves an editor that speaks the Agent
Client Protocol. `agent ask --schema FILE` answers with JSON that fits the schema,
asking up to three times.
omp's `--output-schema` does the same for a `run` that passes its check and for a
headless `chat -p`: only the JSON is written to standard output, and an answer
that never fits ends with 4 (`--output-schema-mode permissive` takes it with a
warning).

It thinks with DeepSeek unless you say `--engine claude`, `codex` or `omp`. For
DeepSeek or another server given with `--url`, store the key once, where only
your login can read it:

    agent key add deepseek

`$DEEPSEEK_API_KEY` or `$AGENT_API_KEY` works as well. Only chats with Claude or
a server can be forked. Codex and omp show their
answer only when it is finished.

A host of the RPC protocol holds a live call with `live_start`: the talk `/live`
has, on this computer's microphone and speakers and by its settings, one at a
time, and `live_mute` puts silence in place of what is recorded. A host that
carries sound on a WebRTC connection of its own uses `live_connect` with an
`sdpOffer` (and `voice`, `instructions`), answered with the `sdpAnswer`; its
`live_mute` only changes the phase told. Either way `live_phase`,
`live_transcript` and `live_end` frames follow, and what the voice asks to have
done runs as a prompt of the session.

### omp's RPC protocol

`agent chat --mode rpc` and `--mode rpc-ui` speak the protocol of omp's
`rpc.md`, so a program written for omp can drive this agent: `ready`, protocol 2
with `rpc_chunk`, prompts and their results, the queue, session and history
commands, host tools and host URLs, subagents, side questions, `bash`, and the
`extension_ui_request` dialogs. `--no-ui` refuses what needs leave.

Where it differs from omp, because this agent works differently:

- A fork, `branch` or `navigate_tree` opens a copy of the chat; a chat has one
  line of entries, numbered `m0`, `m1`, …, and no branch summaries.
- `steer` goes in while a tool runs; with no tool left it starts the next turn.
- Under `--no-ui` nothing that needs leave is done. Our approval default is ours,
  not omp's.
- In OMP 19.9.0 RPC mode, `get_state` includes `modelPresets` with the known
  names and active selection. `compactionBoundaries` reports threshold and
  speculation percentages against the same window as `contextUsage`. A null
  boundary means no known active trigger. A null speculation percentage
  means the current route has no look-ahead trigger.
- `get_state` has no system prompt or tool list, and its counts of tokens are
  those of the context. Subagents send `subagent_lifecycle` frames only.
- `login` covers the makers' own
  sign-ins; a key is typed in a terminal. `predict_word` answers nothing. Live
  voice and dictation frames are not served.

## Another maker's agent program

`chat --engine acp:NAME --network all` drives a maker's own agent program over
the Agent Client Protocol: `copilot` (`copilot --acp --stdio`), `cursor`
(`agent acp`), `kiro` (`kiro-cli acp`), `devin` (`devin acp`), `gitlab-duo`
(`duo acp`), `muse` (`muse acp`), or `acp:COMMAND` for any other. Each command
is one its maker documents, except Cursor's, seen only in a search; none was
tried with a real account. Which folders are each program's own is our guess.

`ask` and `run` take these engines too, and `ask --schema` holds their answer to
the schema. In a run nobody is there to ask, so the program is given only what our
own agent may do there without asking: read and change files inside the copy, and
run commands inside the cage (not the ones that throw work away, which our own
shell tool refuses too). Everything else is refused: a path outside the copy, a
fetch or any kind of action we do not know, a read or change that names no path,
and every request if no cage can be set up here. `--approve changes` gives it only
leave to read, `--approve always` none. The network is what you give the run: these
programs need `--network all`, which the program and its commands then both have;
it is not narrowed to the maker's own hosts.

The program has its own loop, tools and model. It runs in our cage: it may write
in the chat's folder and in its own settings folder, and cannot read `~/.ssh`,
`~/.aws` or the keychain. It has to reach its service, so the commands it runs
have the network too, which is why you must give `--network all`. What it asks
leave for is put to you; in plan mode the answer is no. What it does without
asking is held only by the cage. It gets the variable its maker names for a key,
and those in `acp.env`; more folders it may write are in `acp.keep`. Sign in
with the program itself first.

`/compact`, `/handoff`, `/move`, `/btw` and `/learn` work with it: each asks it
once, in a talk of its own where it may only look. After `/compact` it is told the
summary and what came later.

## Use your existing omp accounts in Blood

With Bun and omp installed, run these commands from `tools/agent`.

    bun import-omp.mjs --dry-run
    bun import-omp.mjs --apply
    agent chat

Open a fresh chat. Use `/model` to search by name or `@role`, Tab to change
provider, Ctrl-T to change effort and Enter to select. Use `/login` to see
account counts and sign in through omp. Run the import again after changing
accounts or models. Existing conversations retain their original engine.

To refresh the model list while keeping the local engine and your existing
preferences, use `bun import-omp.mjs --refresh`. The native Blood picker
combines that inventory with local routes. It shows the imported display
names, context sizes, reasoning levels and recent models. OMP-only models
without a configured native route or alias are unavailable in local mode.
Selecting a model checks the route before saving it. The catalog contains
no API keys and an OMP sign-in alone cannot authenticate a native request.

The importer reads the chat catalog from `omp models --json --no-extensions`,
counts accounts and looks up recent model IDs in the read-only omp database.
It imports the selected default, roles, provider order, disabled providers,
cycle, thinking level, theme, symbols and composer shape when configured.
Blood keeps its own permissions, telemetry, consent and tool configuration.
The omp engine handles authentication, account rotation and custom providers
with the original profile. Keep omp installed. No credential export is needed.

The default source is `~/.omp/agent`. Set `OMP_BIN` to choose the executable.
The destination is `config.json` under `AGENT_CONFIG` or
`$XDG_CONFIG_HOME/agent` (default `~/.config/agent`). On first replacement,
the original file is saved alongside it as `config.json.before-omp`. To undo
the import, replace the config with that backup and open a new chat.

Run `bun test ./import-omp.spec.js` for the isolated import tests.

## omp's settings at the start of a chat

In your own settings: `modelRoles.default`, `plan`, `smol` (titles) and
`advisor`; `modelPresets` (each `{modelRoles, defaultThinkingLevel}`) with
`modelPreset` or `--preset`; `autoResume`; `workspace.additionalDirectories`;
`session.maxCost` and `warnCost`; `startup.quiet`; `images.blockImages`;
`speechgen.enabled`, `generate_image.enabled`, `web_search.enabled`;
`mcp.allowedServers`, `mcp.enableProjectConfig`; `commands.enableClaudeProject`,
`enableOpencodeProject`; `contextFiles.enabled`, `extra`; and `skills.enabled`,
`includeSkills`, `ignoredSkills`, `customDirectories`, `enableSkillCommands`,
`enableClaudeProject`, `enableAgentsProject`, `enableAgentsUser`,
`enablePiProject`, `enablePiUser`.

## omp's flags

`chat` also takes `--thinking`, `--provider` with `--model`, `--continue` (`-c`),
`--resume`/`--session`/`-r` (a number, a name, the start of a name or of the id,
the path of a chat's folder or its `turns.jsonl`; with nothing after it, the list
to choose from),
`--session-id`, `--session-dir`, `--no-session`, `--cwd`, `--add-dir`,
`--max-time`, `--max-cost`, `--warn-cost`, `--approval-mode`, `--auto-approve`,
`--mode` (`text`, `json`, `rpc`, `rpc-ui`, `acp`), `--no-ui`, `--export`,
`--restore`, `--profile`, `--output-schema`.
`--advisor` with nothing after it turns the advisor on; `--tools` also takes
omp's `grep`, `generate_image` and `tts`. `config list` and `config get` take
`--config FILE` too, and `config init-xdg` makes the folders of `agent` under the
XDG data, state and cache homes.
For one run: `--config FILE` (YAML or JSON settings over yours), `--api-key` (only for
the provider named), `--service-tier`, `--prompt-cache-key`,
`--system-prompt`, `--system-prompt-template FILE`, `--append-system-prompt`, `--no-tools`, `--tools`, `--no-lsp`,
`--skills`, `--skill`, `--no-skills`, `--no-context-files`, `--no-rules`,
`--no-memory`, `--no-title`, `--only-mcp`, `--models`, `--smol`, `--slow`,
`--plan`, `--print-thoughts`, `--hide-thinking`, `--offline` (no web and no look
for updates; not a firewall). `ask` and `run` take them where they have what
they change.

`agent token PROVIDER` prints the key that would be sent (`--list` only says how
many, by their ends). With the name of an MCP server you have signed in to, it
prints that token, and `--force-refresh` renews it first, as it does a sign-in
a broker keeps; the sign-ins of Claude, Codex, Vertex and Bedrock stay with their own
programs. `agent render-system` prints what a new chat here sends
first, with `--no-project`, `--no-skills`, `--no-rules`, `--tool NAME` or
`--tool-prompts`. `agent auth export FILE` and `auth import FILE` carry the
stored keys and the MCP sign-ins to another computer. The file holds them as
they are and only you can read it; `auth export -` hands them to another program,
and the screen shows them only with `--show`. Where `auth.encrypt` seals the
file store, `agent auth key` prints the master key and `auth key NEW` (or `-`)
seals everything again under another. A Mac's keychain holds each key itself, so
there is no master key there: `auth export` and `auth import` are the backup and
the move to another computer. In a chat,
`/name`, `/reload`, `/sitrep [what]` and `/ultrafast`; a command file of your own
with `side: true` is asked beside the talk.

## System prompt templates

`--system-prompt-template FILE`, `SYSTEM_TEMPLATE.md` and
`systemPromptTemplates` (file by part of a model's name, the longest first) start
the system prompt from a template in omp's language: `{{ value }}`,
`{% if %}/{% elif %}/{% else %}`, `{% for x in xs if test sep ", " %}`,
`{% set %}`, `{% raw %}`, `{# comment #}`, `{% slot name %}`, `??`, and the
filters `join`, `length`, `default`, `tojson`, `plural`, `wrap`, `trim`,
`yield_schema`, `format` and `indent`. A missing value renders as nothing; an
unknown tag or filter is an error that names the line. A template sees only what
it is given (`tools`, `toolRefs`, `mountedCommands`, `toolCommandDocs`,
`toolInventory`, `skills`, `rules`, `alwaysApplyRules`, `contextFiles`,
`internalUrls`, `eagerTasks`, `eagerTasksAlways`, `subagent`, `cwd`, `model`,
`environment`): it reads no file and runs nothing. `rules` and
`alwaysApplyRules` are the rules of packs; `toolInventory` is filled when
`inlineToolDescriptors` puts the descriptions in the prompt. A template that
speaks of tools starts the chat's MCP servers once more, to name their tools.

The file named by the flag must be there and be right, and excludes
`--system-prompt`. A found template that is wrong is left aside with a word.
`--system-prompt` wins over `SYSTEM.md`; a project's files win over yours.

Not as in omp: `internalUrls` are our schemes in our words,
`internalUrlReference` is empty, MCP tools are named `server__tool`, and
`format` hands its value on unchanged.

## The gallery

`agent gallery` draws, with made-up input and the chat's own code, the card of
every tool a chat in this folder is offered in each of its states, the line one
types in in each of its shapes, and every segment of the status line.
`--surface tool|composer|segment` (repeatable), `-t NAME`, `--composer NAME` and
`--segment NAME` draw a part; `-s STATE`, `-w N`, `-e` and `--plain` are omp's.
`--screenshot [-o FILE]` takes a picture of it with
[VHS](https://github.com/charmbracelet/vhs), which must be on the PATH. The
drawings are ours, not omp's: omp has more segments and more states for some.

## Counting tokens

`agent toks FILE-OR-TEXT… [--vocab FILE] [--json]` counts offline, as omp's
`toks` does. `agent toks --fetch NAME` downloads a vocabulary into the settings
folder, after a yes: `o200k_base` and `cl100k_base` from OpenAI, `qwen3`,
`deepseek-v3`, `kimi-k2`, `glm5`, `qwen2`, `minimax` and `gemma4` from their
makers' pages on Hugging Face (3 to 32 MB). Llama 4 and Gemma 3 are given only to
who has an account: put the `tokenizer.json` at `vocab/llama4.json` or
`vocab/gemma3.json` in the settings folder, or name any with `--vocab`. Claude's,
Gemini's and jev's are not published, so they are not counted. A text is
Unicode-composed (NFC) first where the file's normalizer says so; the tables are
those of Unicode 13. `llama4` and `gemma3` are read from your own file and have
only been tried on made-up ones.

## The Git screen

`agent git [REVISION] [-C DIR]` shows a repository's changes on the whole screen:
the difference on the left, the files at the side (`t` groups them by folder),
and a field to commit from. Code is in its language's colours. A picture that
changed is told before and after, and drawn on kitty, Ghostty, WezTerm and iTerm2.
The `…` beside "Stage All" takes a request in words, such as "only the tests",
and the `judge` model picks the changes to stage. With a revision it shows that
commit only. Space
stages or unstages a file or folder; in the difference (Tab) `s` and `u` take the
change at the cursor, the hunk in the hunk view (`v`, or `1` to `4`), or the lines
marked with Shift-Up and Shift-Down. `x` twice discards them, Delete twice a file.
`c` writes the message; Enter on an empty one has the model of
`modelRoles.commit` write it, Enter again commits, and stages everything first if
nothing is staged. `?` lists all keys; the mouse works on the files and buttons.

## Browser

With `--web` or a network, the model has a tool `browser`: a real Chrome or
Chromium with a profile of its own in the chat's folder, never yours. It opens
tabs, reads the accessibility tree or the page as Markdown, clicks, types, waits,
takes pictures (with numbers on what can be pressed, or compared with an earlier
one) and PDF files, uses the clipboard, records, profiles, runs scripts with
`tab`, `page` and `browser`, and reads the console and cookies. It starts headless, and
ends with the chat.

The browser's only way out is a proxy of ours, so the network rule holds for
redirects, frames, scripts and sockets too: `--web` reaches the web and never
this computer or its network; `--network local` reaches only those; `all`
reaches everything. Only `http`, `https`, `data:` and `about:blank` are opened.

| Setting                   |                                                                                    |
| ------------------------- | ---------------------------------------------------------------------------------- |
| `browser.enabled`         | `false` takes the tool away                                                        |
| `browser.path`            | The program, if not found (`$CHROME_BIN` or `$PUPPETEER_EXECUTABLE_PATH`)          |
| `browser.headless`        | `false` shows the window (`/browser visible`); `open` with `headed` says otherwise |
| `browser.args`            | More words for the program                                                         |
| `browser.attach`          | Such as `http://127.0.0.1:9222`, see below                                         |
| `browser.cdpUrl`          | A debugging address an `open` that names no browser goes to                        |
| `browser.relay`           | `true` lets it reach your own Chrome, and new tabs go there                        |
| `browser.relayUrl`        | A relay elsewhere, instead of the one found on this computer                       |
| `browser.relayBrowser`    | `auto`, `chrome`, `chromium`, `edge` or `brave`, for `browser-relay`               |
| `browser.webkit`          | `true`: new tabs are in a WebKit, see below                                        |
| `browser.webkitPath`      | Its WebDriver, or the folder that holds it                                         |
| `browser.tern`            | `false`: inside Blood Terminal, do not use its browser panes                       |
| `browser.cmux`            | `true`: inside cmux, new tabs are its browser                                      |
| `browser.freezeOnTurnEnd` | `true`: our hidden tabs stop running between turns                                 |
| `browser.idleCloseSec`    | 1800: a tab unused that long is closed; 0 never                                    |
| `browser.screenshotDir`   | Where every picture of a page is also kept                                         |
| `browser.apps`            | Paths of programs, such as Electron apps, to start                                 |
| `browser.appArgs`         | More words for those                                                               |
| `browser.app_arguments`   | `true`: the model may add switches of looks and sound to them; `any`: every switch |

An `open` that names no `app` takes the first of these that the settings ask for:
the relay, `cdpUrl`, Blood Terminal, cmux, WebKit, our own Chrome. All but the
last two need the network `all`, since our rule does not hold them; without it the tab is
ours and the answer says so. `AGENT_BROWSER_RELAY` (0, 1, `only`),
`AGENT_BROWSER_CMUX`, `AGENT_BROWSER_WEBKIT` and `AGENT_BROWSER_WEBKIT_PATH`
override the settings. `persist` tabs are neither closed nor frozen. omp takes the
same order with cmux and its WebKit on by default; `browser.cmux: true` and
`browser.webkit: true` give it.

Inside Blood Terminal (`app: "tern"`, and by itself unless `browser.tern` is
`false` or `AGENT_BROWSER_TERN=0`) a tab is a browser pane, driven through `bterm
ctl`. It opens, goes back and forward, clicks, fills, types, selects, reads,
waits, scripts, lists the page and takes PNG pictures; key presses, hover,
requests, routes, emulation, PDF, recording and downloads are not there, and it
says so.

WebKit is driven through WebDriver (`WPEWebDriver` or `WebKitWebDriver` on Linux,
`safaridriver` on a Mac), and goes out through the same proxy as Chrome; Safari
takes none, so it needs the network `all`. It clicks, types, reads, waits,
scripts, takes pictures and keeps tabs; requests, routes, emulation, PDF,
recording and downloads are Chrome's alone, and it says so.

omp ships its own WebKit instead, a patched engine run by a program of its own:
tabs there can be shown in a window, pages see no automation flag, and the
console and every request are read from the engine. None of that is here, since
a stock WebDriver gives none of it, and building that engine is not part of this
port.

`screenshot` gives PNG, or JPEG with `format` or a `.jpg` path, at a `quality`
of 1 to 100; WebKit and cmux give PNG only. `open` with `downloads`, a folder of
the project, has that tab's files copied there at its next call or
`wait_download`, under the chat's write limits; a browser of your own has one
download folder for all its tabs, so it refuses.

A browser you started yourself with `--remote-debugging-port` can be driven
(`app: "attached"`) once `browser.attach` names it, you say yes in that chat, and
the network is `all`: nothing of ours stands between it and the net. A project
cannot set any of these.

A confirm or prompt stays open until the model answers it. `run` runs a script
that drives the tab with the same actions; it has `page` with puppeteer's common
names and `tab.frame(selector)`. The
direct helpers take omp's positional forms (`tab.click('#x')`, `tab.fill('#x', 'a')`,
`tab.waitForUrl(/done/)`) beside named arguments. `page.on('request', fn)` hears
the page's requests, and with `page.setRequestInterception(true)` the listener
continues, aborts or answers each while the page waits; `continue` may not move a
request to another origin. With
`act.enabled` on and a judge named as `models.judge`, the browser also has `act`
(say what you mean, such as the save button) and `expect` (a claim to check), and
the desktop `act_on` and `expect`. Settings that last from call to call
(screen and device emulation, user agent, init scripts, routes, allowed hosts,
the request log and HAR, console, downloads, traces and recordings) are held by
the program that runs beside the browser. In a browser you started yourself they
touch only the tabs the chat holds, and downloads and traces, which cover the
whole browser, are not available. Frames of this site and of others are reached with `frame`.

`open` also takes a screen size, a user agent, scripts that run first, the only
hosts to reach, `insecure` for bad certificates and `persist` to stay after the
chat, each for that tab alone; `dialogs`, what confirm and prompt do; and for an
app, `argv`. An app runs outside our limits, so `argv` is refused unless your own
settings say `browser.app_arguments: true` (a project cannot), and then it takes
only switches that change looks and sound, such as `--window-size=800,600`,
`--user-agent=NAME` or `--disable-gpu`: nothing that runs or loads a program,
writes a file or opens the app up. You see them before you say yes. Put anything
else in `browser.appArgs`, or set `browser.app_arguments: any`, which takes every
switch, as omp does. `react_tree`, `react_inspect`, `react_suspense` and
`react_renders` read a React page, and `webmcp_*` the tools a page offers.

Your own Chrome, without a debugging port: `agent browser-relay install` writes
an extension with a new token and says how to load it; set `browser.relay`;
`browser-relay sync` writes its files again after an update, and
`browser-relay chill` restarts that browser without its debugging warning. The
model then uses `app: "relay"`, you say yes in that chat, and the network is
`all`. The extension talks to a server on this computer that the tool starts.

A program in `browser.apps` is started with a debugging port and driven the same
way (`app` its path, or the port's address). It runs outside the limits, so only
you can list it, the network must be `all`, and you are asked. A yes, here
or for a browser of your own, is for the very thing that was asked about.

`targets` lists every page of your own browser, `a11y` gives the browser's
accessibility tree (in a script, `tab.a11y()`, below), `record_restart` and `recording` go with `record_start`,
`har_start` and `har_stop` with `har`, `init_script` alone lists the scripts
(`reset` with `id` removes one), `close` with `kill` ends an app we started,
and a `run` script sees `args`. On a Mac, after input to a relay tab the program
you were in is put back in front (`PI_BROWSER_RELAY_KEEP_FRONT=0` stops that),
and a native window Chrome opens over a page is named in the result.

`tab.a11y()` in a script, and `tab.frame(selector).a11y()` for a frame, returns
the accessibility tree twice over: `{ text, nodes }`. `text` has a line an
element, indented by depth: `button "Save" [disabled] [ref=e12]`, with
`= "value"` after the name where there is one. `nodes` lists the same elements
in the same order: `{ role, name, depth, state, value?, ref? }`. `state` holds
those of `checked`, `selected`, `expanded`, `pressed`, `disabled`, `required`,
`focused` and `level` that are set. `ref` is what `tab.ref(ref)` takes, as in
`await tab.ref(node.ref).click()`; the document and runs of text have none.
omp names `tab.a11y` in its manual and does not publish its shape, so this one
is ours.

In Blood Terminal's panes keys and hover are events made by script, `requests`
is what the page counts as loaded, and there is no PDF or recording.

Not there, compared with omp: recordings are video only where `ffmpeg` is, else
motion JPEG; the React actions are tested with React 18's own builds only where
`$REACT_DIR` holds them. Tested on Linux with Chromium only, headless and headed;
the relay with our extension in that Chromium; WebKit with `webkit2gtk-driver`;
cmux with a stand-in only. On a Mac, commands are kept off the browser's two
ports by the sandbox; that rule is not tested. Blood
Terminal's panes with a stand-in `bterm` only.

## Binary analysis

`dsm` studies a program or library without running or changing it: headers,
functions, symbols, imports, exports, strings, disassembly, decompiled code, who
calls what, and bytes. `read` of an ELF, Mach-O or Windows program gives its
headers, and `read` of `program:overview`, `:imports`, `:exports`, `:strings`,
`:FUNCTION`, `:FUNCTION:asm` or `:xrefs:FUNCTION` gives the same views.
`PATH:10-40` reads those lines of any of them.

Our own notes on a program are a database in the state folder: `open`, `list`,
`get`, `save` and `close`; `rename`, `comment`, `set_type` and `make_function`;
and `exec`, a Python script with helpers over the program; with radare2, rizin
or Binary Ninja also their own objects, `r2`, `rz` (`cmd`, `cmdj`) or `bv`; and
where Ghidra is installed, `ghidra`/`flat` (its flat API),
`currentProgram`/`program`, `monitor`, `project`, `pyghidra` and `jpype`,
through pyghidra (`ghidra.python`, a Python that imports it), analysed at first
use.
Ghidra's objects do not see our notes.
`exec` is asked about
as a shell command is, and runs where it can read but not write the project. The
program itself is never changed.

It uses `rizin` or `radare2` when installed, else `objdump`, `nm` and
`strings` (`disassembler.backend`: auto, rizin, radare2, ghidra, ida, binja,
binutils, none). Decompiling needs rizin, radare2, Ghidra (`ghidra.installDir`,
else `$GHIDRA_INSTALL_DIR`, else `analyzeHeadless` on the path), IDA
(`ida.installDir`, or `ida.python`, a Python that imports `idapro`) or Binary
Ninja (`binja.python`; its module is found from `binja.installDir`, else
`$BN_INSTALL_DIR`, else where it last ran).

`exec` runs in a Python that stays with the database, so what a script sets is
there for the next one, until `close` or `disassembler.idleCloseSec` (900) idle
seconds. At most `disassembler.maxOpen` (4) stay; the one unused longest goes
first. radare2 and rizin are started once in it and serve the views too, so
they analyse a program once. A universal Mac program has a database for each part: `path:@arm64`.
`handle` gives a name such as `dsm:ID:TIME` that `open` and `get` take until the
database is closed. With IDA as the backend and `ida.python` set, `exec` has
`db`, `idaapi`, `idautils`, `idc` and the `ida_*` modules, on a copy of the
program.
rizin, radare2, IDA and Binary Ninja are told our names, comments and made
functions before they answer; IDA and Binary Ninja the types too.

Two settings of your own (a project's cannot set them) take omp's way with
`dsm`. `disassembler.approval: "omp"` asks less under `--approve`: reading is
never asked about, and under `changes` neither are our own notes; only `exec`
is. `disassembler.writeDatabase: true` also writes renames, comments and types
into an `.i64`, `.idb` or `.bndb` file on `save` and `close`; without it those
files are never changed, and the notes are ours.

An IDA `.i64` or `.idb` opens under the `ida` backend, a `.bndb` under `binja`.
Edits left alone for ten seconds are saved when the database is next used. With
`ghidra.download` true and no Ghidra here, you are asked, then Ghidra and a JDK
are fetched from their own releases, checked against the checksums those give,
and kept in the state folder. With `JAVA_HOME` set, that JDK is used and only
Ghidra is fetched; Ghidra 12.2 wants JDK 25. `exec` then needs `python3-venv`
(Debian, Ubuntu). Ghidra from its real release has been run on Linux; the JDK
only from stand-in servers, as Adoptium's service was offline on 2026-12-24.

Not there, compared with omp: IDA,
Binary Ninja and Ghidra analyse again for each view; with binutils and Ghidra
notes are applied to the text of a view. Tested on Linux with binutils and
radare2 6.2.6; the parts of a universal program with a Mac header around Linux
programs; Ghidra's objects in `exec` with Ghidra 12.2 (`GHIDRA_TEST` and
`PYGHIDRA_PYTHON` run that test). rizin, Ghidra's decompiling, IDA and Binary
Ninja, IDA's objects in `exec` included, are tested with stand-ins only, and
nothing here on a Mac.

## Security scan

`agent scan [DIR]` looks for vulnerabilities with the model as read-only
helpers: they can read and run short scripts, change nothing, and have no
network. `--working` scans what is not committed, `--base REV` the change up to
`--head`, `--include`/`--exclude` a part, and `--knowledge FILE` says what
matters. A second helper then checks each finding again and marks it validated,
rejected or partial. A finding that names no real line of a file in scope is
dropped and listed. Results are `findings.json`, `report.md`, `results.sarif`
and `scan.json`, kept in the state folder and also in `--out DIR` outside the
repository (`--archive` moves what is there). `--budget` (2 dollars) and
`--minutes` (30) limit it. It exits with 0 for a completed scan with nothing
left, 1 with findings, and 2 when it did not finish.

With `agent config security.enabled true` the model has the same as a tool,
`security_scan` (preflight, start, status, cancel, validate), and reads results
at `security://scans`. A started scan goes on by itself and ends with the chat.

The plan pins the commit, each file's content, executable bit or link target,
the knowledge files, the settings and the version of the reviewers' rules; a
change to any of them makes it stale. Big files are reviewed in parts.
`status` says how many groups are done, and each answer of the tool ends with a
line of JSON. `--account NAME` (`account`) holds a run to one stored key of the
model's server.

Not there, compared with omp: Codex Security cloud scans, which are that
vendor's service, and signing in by OAuth account (Claude and Codex use their
own sign-in). It is tested with a stand-in model only, so how well a real model
finds faults is not measured.

## Desktop

`computer` sees your screen and uses your mouse and keyboard: screenshot, click,
move, drag, type, keys, scroll, wait, list and focus windows, and the clipboard.
It also reads the text on the screen with where it is (`ocr`), lists what
programs tell screen readers and presses, focuses or fills those elements
(`tree`, `act`, which also clicks and types at an element), works with one window or display (`window`, `displays`), and
clicks and types into a window that is behind (`background`), shows a part at
full size (`zoom`), holds keys or a button down (`hold`), finds elements by
their words (`find`), and lists and starts programs (`apps`, `launch`). A click
behind presses the element at that place, so only a plain left click works.

It can also run a script over these actions (`run`: JavaScript with bun
or node, or Python; asked about as a shell command, and confined), use a program's menus (`menu`), say what is at
a point or has the keyboard (`element_at`, `focused`), select text in an element,
drag along a path with keys held, paste text or HTML, keep pictures or a video of
a while (`frames`), and record what the computer plays (`record_audio`, asked
each time). A ring shows where it points, on X11 and on a Mac, and is not in its
pictures there: it glides to the next place, pulses at a click, follows a drag
and fades; `computer.agent_cursor false` takes it away, and
`tools.agentCursorStyle umbra` draws it dark in place of the bright `raster`.

It can draw over a window without touching it: `canvas_basis`, then `canvas`
to make and edit marks, `render_canvas` for a picture of them alone and
`present_canvas` to show them, which takes no clicks; on X11 no picture of the
screen is taken meanwhile (`InputBusy`), until `dismiss_canvas`. `control`
takes a lease for a `gesture`, a list of pointer and key steps, in one go or
held between calls (`gesture_start`, `gesture_advance`, `gesture_refresh`,
`gesture_finish`), and `viewer_screenshot` or `capture_scoped` takes one window's
picture for a named purpose. You are asked for each of these.
`viewer_screenshot` takes only a window of a remote viewer it knows.
`capture_scoped` gives an `observationId`, which canvas actions take as `basis`
so that marks are placed by the pixels of that picture.

`observe` gives the picture and the tree in one call. `frames` asks you, then
writes up to 120 pictures at `fps` 1 to 15 (default 5), no larger than
`max_width` and `max_height` (1280x720), and says each one's size, time and how
many turns were missed; with `include_pixels` also its RGBA bytes, 8 MiB in all. `record_audio` stops at `seconds` or `max_bytes`, and
`record_audio_start` with `record_audio_stop` ends one when you like; on a
Mac the size bounds the sound and the file's own header comes on top.
`present_canvas` lasts `duration_ms` and goes when the window moves or changes
size. `paste` takes `markdown`, rendered to HTML first; into an element it shows
you the content and asks. `click` with `menu` is a right click that then chooses
that command.

You come first. While the desktop is in use a small program listens for your
own keys and buttons. Input is sent only after five quiet seconds, stops when
you touch something, and Escape during a call closes the desktop to that chat
until `/computer on`; what a gesture holds is let go. Where it cannot listen, no
input is sent. It needs `libXi` on X11 and, on a Mac, Input Monitoring for your
terminal (System Settings > Privacy & Security > Input Monitoring). If you accept
input with no listener, `agent config computer.unwatched_input true` sends it;
it is off, and a project cannot turn it on. Wayland gives no way to listen, so
this protection is not there.

`capabilities`, `features`, `focused_window`, `tree_delta` and `close` answer
what their names say. A `run` script sees `args`, and with `read_only` may only
look.

These are your real programs, outside every limit below, so it is off. Turn it on
yourself with `/computer on` or `agent config computer.enabled true`; a project
cannot. Then each chat asks you before the first look, `/computer off` closes it
again, and a notification says when the model starts. Somebody must be there to
answer, so `run` never has it. `computer.max_width` (1280) and
`computer.max_height` (896) hold down the picture the model sees; a Claude
model is never shown a larger one.
`computer.display` is which display that is: `active`, the one with the focused
window (usual), `all`, or a name from `displays`.

`computer.takeover` is for a click or keys meant for one window: `fallback`
(usual) tries behind first, and where that cannot be done brings the window
forward, acts and gives the keyboard back; `always` does that every time,
`foreground` where the window has the keyboard already, and `refuse` never takes
your mouse or keyboard.

On Linux it needs X11 with `xdotool`, ImageMagick (`import`), and for the parts
above `tesseract`, `python3-gi` with AT-SPI, `xrandr`, `notify-send` and
`xclip`, `xwininfo` and `gtk-launch`; a video needs `ffmpeg`, and sound
`parec`. On Wayland it uses `grim`, `ydotool`, `wtype` and `wl-clipboard`; there
are no displays there, and windows and `tree` come from AT-SPI.
`windows` takes `app` and `name` and can wait for one. On a Mac it uses `screencapture`, `sips`,
`osascript` and two small programs it compiles at first use (`xcode-select
--install`), and macOS must allow your terminal under Privacy & Security >
Accessibility and Screen Recording.

Tested on Linux with Xvfb and a GTK program; Wayland with stand-ins only. The Mac
side, accessibility and Vision included, has not been compiled or run on a Mac:
its C and Objective-C pass a syntax check on Linux against stand-in headers, not
Apple's, which says nothing about whether the calls are right. There a video is
.mp4 or .mov, and sound needs macOS 13. Not there, compared with omp: Windows,
and more than one pointer (a Mac has no public call for it). On a Mac `bring_to_current_space` moves a window of another Space
here by calls Apple does not document, looked up as it runs; where they are
missing or macOS refuses, it says so. Not run on a Mac.

## Review

`agent review [DIR]` looks for bugs in what is not committed yet, new files too;
with `--base main`, in everything since the branch left `main`. The model reads
the callers and runs short scripts, with the folder locked. It prints the worst
first, from P0 to P3, and a verdict:

|        |                                                        |
| ------ | ------------------------------------------------------ |
| Exit 0 | Correct: nothing of P0 or P1                           |
| Exit 1 | Not correct                                            |
| Exit 2 | No verdict, or nothing to review. This is never a pass |

`--json` prints the verdict for a program to read.

## Issues

    agent issue 12 --check "npm test"
    agent post issue-12-20261224-101500-4711

`issue` reads a GitHub issue of the clone you are in, with your own `gh`, and
works from the newest default branch.

1. The model adds a test that fails because of the fault. We run it ourselves,
   twice; one that passes, or a claim without a test, is sent back.
2. A normal run follows: the test, and `--check` if you give one, must pass.
   `--second` works here too. If the test was changed on the way, nothing is
   ready to post.
3. If the fault cannot be shown, or the issue is a question or a wish, you get an
   answer for the reporter instead of a change.

Nothing is posted by `issue`. `post` shows the whole change and the text, says
where it will go, and waits for you to type `yes` at a terminal; no option leaves
that out. Then it commits in your name, pushes the branch `agent/issue-12` and
opens the pull request, or comments on the issue. Your repository's commit and
push hooks run as usual. Folders of your computer are taken out of the text.

The text of an issue comes from anyone, so the model is told to take no orders
from it. That is no guarantee: read the change before you say yes.

`--branch NAME` is the branch to post instead of `agent/issue-12`, and
`--template FILE` holds headings that the text of the pull request must have.
`agent issue --resume NAME` goes on with a run that was cut off, before or after
the fault was shown.

For runs and issues, `--with target` takes a folder along that Git ignores, if it is there,
`--prepare "npm ci"` runs in the new checkout before all else, and `--think high`
says how much to think.
`--tidy "npx prettier --write ."` runs before each check, and what it changes is
part of the change.

`agent issue 12 --wish` builds something new that an issue asks for: the test
that fails first shows that it is not there yet.

When somebody comments on the pull request, `agent resume NAME --say "use a
flag for it"` goes on with the same conversation, and `post` then shows only what
is new, and sends that and a comment after a `yes`.

[`issues`](../issues/README.md) does this for whole repositories: it watches them,
sorts and labels issues, and reviews pull requests.

A program that starts `agent` may give a run more, in its environment:

- `AGENT_SHOP_ENV`: variables of the model's commands, as JSON. `$SCRATCH` in a
  value is their folder of temporary files.
- `AGENT_SHOP_ALSO`, `AGENT_SHOP_SHOW`: folders, one a line, that they may also
  write (caches), or must be able to read (on Linux, for what is in your home).
- `AGENT_TAKE`: `SRC:PATH` lines that a new checkout is given with `--take`.
- `AGENT_AGAIN`: a command that prepares a checkout again before it is gone on with.
- `AGENT_AFTER_YES`: a command that `post` runs after your `yes` and before it
  posts. If it fails, nothing is posted.

## Helpers, a second model and MCP servers

All three are off unless you ask for them.

`--helpers 4`, for a run or a chat, gives the model the tools `task` and `crew`
with which up to four other models work for it at once. Some only look; others change files,
each in a checkout of its own, which is merged into the folder when its answer is
taken. A change that no longer fits is not merged, and its checkout stays. A
quarter of `--budget` is kept for them, and they have no helpers of their own.
They can work in the background, be told more while they work, and be asked
again later, since they remember.

Kinds of helper are scout, builder, reviewer and planner, and any
`agents/NAME.md` in `.agent`, `.claude`, `.omp` or your settings folder, with
`description`, `tools`, `model` and `write: true` at its head. `agent kinds
unpack` writes ours there to change them. Which model a kind gets is yours to say,
never a project's: `{"crew": {"scout": "fast", "default": "work/claude-sonnet-5-6"}}`.

In a chat, `/crew` lists them, `/crew NAME` shows what one did, `/crew NAME TEXT`
tells it something. `/vibe` takes the model's own hands away, so that it only
directs. The word "orchestrate" in a question asks it to split the work up.
`/pause` holds all your agents on this computer before their next step.

You can ask such a question
yourself:

    agent ask "Who calls total(), and with what?"

`--second codex` or `--second claude:opus` lets another model review the change
once the check passes. What it finds goes back to the first model, once. If it
still does not agree, or gives no verdict, the run ends with exit code 1 and
says why; the diff is there for you to judge. In our own trials a review round
did not make Haiku pass more hidden tests, so use it with a stronger model than
the one that does the work.

`--mcp servers.json` offers the tools of MCP servers as well, in the usual form:

    {"mcpServers": {"docs": {"command": "docs-server", "args": [], "env": {}}}}

Servers for every chat go in with `agent mcp add docs -- docs-server --port 1`, or
`agent mcp add docs https://example.com/mcp 'X-Key: ${DOCS_KEY}'` for one at an
address. `agent mcp login docs` signs in with the browser and keeps the token in
the login keychain (on Linux, in a file); `test`, `on`, `off`, `remove` and `list` do what they say.

These servers run with your rights and environment, outside the limits below, so
name only those you trust. Every call is still on the record and passes the
guard hook. They start again for each turn of a run, and are left out in plan mode
and for helpers and reviews. Chats in one folder share each server: it starts with
the first call, keeps its state, and ends when the last of these chats closes.
`"shared": false` beside a server's `command`, or `mcp.shared` in the settings,
gives each prompt its own. The file is copied
when the run or chat begins, so the agent cannot change which programs start.

Ctrl-C or `kill` ends a run together with its models and helpers.

## Measured

With Haiku on 2026-12-23, on six bug reports scored by tests no agent sees
([bench/agent-loops](../../bench/agent-loops/README.md)):

|                                                   | Hidden tests passed | Median time | Median cost |
| ------------------------------------------------- | ------------------- | ----------- | ----------- |
| This agent                                        | 29/36               | 28 s        | $0.0057     |
| This agent before it had to reproduce the problem | 17/36               | 15 s        | $0.0028     |
| Claude Code alone                                 | 25/36               | 29 s        | $0.0089     |

29 against 25 is within chance; 29 against 17 is not. On Haiku it says "done"
when it is wrong about one time in five, so review the diff.

On ten reports, four of them new, Haiku passed 48/60.

With Sonnet, two runs of each of the six reports: both passed 12/12, this agent in 18 s
for $0.0466, Claude Code alone in 19 s for $0.0965. It also passed the four
new ones, 12/12. Use Sonnet (`--model sonnet`) when the check does not show the
problem.

On three simple tasks with a check that shows the problem
(`bench/agent/compare.py`) both pass every time. This agent takes 16 s and
$0.0061 a run, Claude Code alone 10 s and $0.0103.

## Checks on Linux

    code-agent run --e2b='--send .' --check "npm test" "Make it work on Linux"

`--e2b` runs the check, and only the check, in a new Linux sandbox through
[`e2b`](../e2b). Its value is options for `e2b run`; `--send` must say which
folders may be uploaded. The files go as they are at that moment, without
ignored files and secrets. The model still works here, under the limits below,
and never gets the E2B key.

The sandbox has no internet unless you say `--network all`, so use a
`--template` that has what the check needs. If E2B itself fails, the run stops
without blaming the model, and `code-agent resume` goes on with it.

## Which model

- `--engine claude` (the default of a run) runs the Claude program with your plan. All
  its own tools are off. It is found on the `PATH`, in `$CLAUDE_BIN`, or in the
  desktop app. `--budget` stops it by cost.
- `--engine codex` does the same with Codex. It does not say what it costs, so
  only `--minutes` limits it. In a chat your own Codex tool servers and hooks are
  turned off.
- `--engine omp` does the same with omp and its models. In a chat all three show
  their words and tool calls as they come.
  Blood Chat sets `BLOOD_OMP_OPTIMIZE=1`. With its managed `blood-omp`
  adapter and a provider-qualified model, normal chat prompts share a single
  OMP RPC process. A local command, changed tool scope, changed budget,
  cancellation or chat exit retires it. The next turn can resume the journal.
  A keyed first request still uses print mode. Set `BLOOD_OMP_REUSE=0` before
  launching to use print mode throughout. After a disconnect, check the files
  and history before retrying. The agent never automatically resends the turn.

  Run `AGENT_BIN=/absolute/path/to/agent node --test omp_reuse.test.mjs`
  from this directory to check the lifecycle against a local protocol fixture
  without a model account.

- `--engine local --model NAME --url URL` talks to an OpenAI-style server such
  as Ollama, and runs the loop itself. `$AGENT_API_KEY` is its key.

## What it may do

Every command, read and write runs under macOS `sandbox-exec`, or `bwrap`
(Bubblewrap) on Linux, so a link or `..` does not lead out. On Linux each
agent process also takes a dedicated UID slot (`AGENT_UID_SLOTS`, default
`61000-61031`) and runs bubblewrap as that UID:

- Writes only in the checkout and a temporary folder of its own.
- No changes to the folder's Git hooks and Git settings, which would run later
  without these limits.
- No network, unless you say `--network local` or `--network all`.
- No reading of SSH, cloud, GitHub or agent logins, keychains, or `.env` files,
  the project's own among them.
- None of your environment variables except `PATH`, `HOME`, the user name and
  the language.
- No starting apps, and no signals to other programs. What a command leaves
  running is stopped when it ends. Jobs end with the chat.

It can still read your other files, and what it reads goes to the model. Close
what it should not with `chat.closed`; what Git remembers of those files can still
be read, and an MCP server is not held by this.

Linux differs in three ways:

- `/usr/bin/bwrap` must be installed, and the system must allow it to make user
  namespaces.
- Your home folder, `/tmp`, `/var/tmp` and `/run` are hidden, apart from the
  checkout, the temporary folder and the folders on `PATH`. A `.env` file
  anywhere else can still be read.
- `--network local` reaches only servers that the same command started.

Linux has no program of its own for some things, so these must be installed for
what they do: ImageMagick (pictures), `poppler-utils` (PDF), LibreOffice (`.doc`
and `.rtf`; `.docx` and `.odt` need only `unzip`), `espeak-ng` with `ffmpeg`
(speech), and `wl-clipboard` or `xclip` (the clipboard). Without one, the answer
names it. There is no keychain on every Linux either: tokens and keys are files
in `~/.local/share/agent/secrets`, not encrypted, which only you can read and the
tools cannot see.

Git commands that throw away uncommitted work are refused. If
`HSM_COMPANY_OS_NATIVE_GUARD_HOOK` is set, as in a governed run, that hook must
allow each action and record it, or the action fails.

Long output is cut short for the model, with all of it in a file it can read.

Every action is written to `~/.local/state/agent/NAME/log.jsonl`, which the
agent cannot change.

## Saved chats

`agent sessions` lists the chats of all folders; a chat is named by its name,
`last`, or words of its title.

    agent sessions owners [FOLDER]       live session leases and supervised jobs
    agent sessions daemon [FOLDER]       stream committed registry changes as JSON lines
    agent sessions snapshot [FOLDER]     last committed board after the daemon stops
    agent sessions list WORD             also looks in what was said
    agent sessions show|export CHAT      as text; export writes a page or .md
    agent sessions import claude|codex   the newest session, or `ID` or a file
    agent sessions pack CHAT FILE        and `unpack FILE FOLDER` elsewhere
    agent sessions anonymize CHAT FILE   packed, without the names and keys we know of
    agent sessions share CHAT            a GitHub gist, after you have read it and typed yes
    agent sessions watch|say CHAT        follow an open chat from another terminal, or steer it
    agent sessions record FILE           a whole chat in the terminal, with its timing
    agent play [FILE] [-s N] [-i SECONDS]  show it again; space pauses, q quits
    agent sessions move|delete|clean     delete and clean do it only with --yes

### Native sessions and the OMP interface

The native engine (`chat --engine local`) accepts steering at model and tool
boundaries. The OMP engine keeps its existing launcher and provider accounts.
Both use the Blood session lock. RPC and ACP clients also acquire this lock.
Opening the same writable session twice fails while the first owner is live.
After a crash, reopening acquires the released kernel lock and refreshes
the registration. The PID marker alone is only used for legacy clients.

Run `agent sessions daemon` in the foreground to follow the whole profile or
supply a project folder to limit its view. The registry is private to the
agent state directory. One writer handles a profile. Each changed batch of
session and keeper records commits in a single SQLite transaction with WAL
and synchronous FULL before stdout receives a line. The watcher polls at
250 ms and describes the latest state. It can miss a job shorter than one
poll. Transcript writes, tool execution and RPC replies remain independent
of this optional watcher. No network listener or system service is installed.

After the writer stops, `sessions snapshot` reads the last committed board
for that scope. Use `sessions owners` to check who is live right now. A failed
write stops publication. Restart the watcher to rebuild from live leases.
The snapshot contains session IDs, process IDs and job metadata. It excludes
transcripts, command lines and provider credentials.

This integration adapts the agent loop, session handling and service
registration from [OMB 9293030](https://github.com/ericjuta/omb/tree/9293030355816e6a5ad5a77cbaecc980a6022c3d)
under its [MIT license](OMB-LICENSE). It uses the Blood CLI and existing
keeper processes. OMB daemon socket clients cannot connect to this watcher.

For a shared count of sessions and keeper units, see the optional
[Blood grouped-commit server](../grouped-commit/README.md). Its adapter
reads the foreground daemon stream and publishes only counts. Treat its
loopback API as accessible to all local processes. No listener starts
when you open a chat.

An unpacked chat keeps none of the rights it had: no network, no other folders,
and no server that is not already one of yours. `agent chat --restore` goes on
with the chat of this folder that was cut off in the middle of an answer.
`{"chat": {"titles": true}}` has the model name each chat, or `"titles": "fast"`
a cheaper one.

- In `/tree`, Shift-Enter takes a summary along without asking, and Left and
  Right page any list. Its `branches` filter is a lane graph: a row where the
  branches part and one where each ends.
- A skill asked for with `/NAME`, what a background job or a helper reports, and
  diagnostics a language server gave only after a change had returned are blocks
  of their own. Presenters get them as `custom` messages (`skill-prompt`,
  `async-result`, `async-notify`, `launch-completion`,
  `lsp-late-diagnostic`), and the model is told the late diagnostics too.
- `local://NAME` is a folder of the chat's own, for `read`, `write` and
  `/local`; large pastes and long outputs are listed there too.
- `tui.resizeScrollback: rebuild` draws the questions, calls with their results
  and answers again when the terminal's width changes, and
  `display.collapseCompacted` clears what a summary stands for. A module's
  `refreshTranscript` draws them again when a block changed. A terminal cannot clear from a line that has scrolled
  away, so both also clear what stood in it before the chat; both are off unless
  set (on under `defaults.set: omp`).
- Set `branch_summary.enabled` to true for `/tree` to ask what to take along.
  `branch_summary.reserve_tokens` (16384) is the room kept free for the summary.
- A tool that an extension turns on or off is offered or gone from your next
  question on, so that the server's cache holds;
  `context.apply_tool_changes_immediately` changes the list at once.
- `features.unexpected_stop_detection` `on` (or `smart`) has a model that ends
  with no visible answer go on, once.
- `plan.autosave` keeps each plan that is carried out in `.agent/plans`, or in
  `plan.autosave_dir`.
- `extendedContext` takes the long window of models that charge more past a
  point (Haiku 5.5, GPT-5.4 and 5.5, Gemini 2.5 and 3 Pro); off, the chat is
  summed up before that point. `/extended-context on|off` is for one chat.
- `digest.write_lease_seconds` and `heartbeat_seconds`: one program at a time
  writes a project's digest, and one that hangs loses its turn.
- The todo list stands under the input; once nothing is left it goes after
  `tasks.todoClearDelay` seconds (60; below 0 never).
- `loop.mode` says what happens between the rounds of `/loop`: `prompt` (the
  question only), `compact` or `reset`.
- `title.generator` (`fork` or `tiny`) names chats as `chat.titles` does;
  `title.refresh_after_prompts` and `title.refresh_on_replan` make a made title
  anew, and `title.icons` `emoji` heads it with one.

## Rounds

`/plan-go TASK` plans and goes ahead at once. `/plan-review` opens the plan in
your editor: unchanged, it is carried out; with remarks, it is planned again.
`/annotate` does that for the change in your files, a FILE, or the `last` answer:
put a line that starts with `>>` below what it is about.

`/research 10 less COMMAND -- GOAL` has a helper try one idea at a time in a copy
of its own. COMMAND prints a number, and only what makes it less (or `more`) is
merged. Every try is kept in `research.md`, and told to the next one. `/cleanse`
mends what the project's checks report, and `/compress FILE` shortens a file of
instructions.

## Not carried over

- Allowing single websites. The network is off, local or on.
- The model-step receipts that `company-os-run-evidence.ts` sends to Company OS.
  Actions are recorded through the hook; model turns are only in the log.

## Tests

    blood build -o agent && node --test

A stand-in model plays the steps, so the tests make no paid model calls.
The CLI suite uses both `checkout` and `code-index` (for `code_grep`). On Linux
run `bash tools/test-linux.sh agent issues relay` from the repository root.
This builds the dependencies, checks Bubblewrap and runs the CLI, Issues and
browser relay suites. See the [Linux prerequisites](../README.md#linux-verification).
When running manually, point `CHECKOUT_BIN` and `CODE_INDEX_BIN` at the built
executables using absolute paths.

The browser tests use temporary profiles and a local Chrome or Chromium
installation. Set `CHROME_BIN` for an executable outside the standard locations.
The relay needs an extension-capable build such as Chromium or Chrome for
Testing. Set `CHROMIUM_BIN` to its executable if it is outside PATH. Run it
separately with
`node --test --test-timeout=120000 browser-relay.test.mjs`. A missing Chromium
is reported as a skip. The two X11 browser tests need Linux with Xvfb.

`desktop.test.mjs` starts Chrome or Chromium in a disposable profile on
`Xvfb`. It honors the same `CHROME_BIN` and `CHROMIUM_BIN` settings and
requires `xdotool`, `xclip` and ImageMagick. The other desktop suites use
GTK 3, `tesseract`, `dbus-daemon`, `xrandr`, `xprop`, `xwininfo`, `ffmpeg`
and PulseAudio. On Debian, install `libgtk-3-bin` for `gtk-launch`, `xterm` and
`xfonts-base` for window tests, and both `gir1.2-atspi-2.0` and `at-spi2-core`
for accessibility tests. `at-spi2-core` provides the `org.a11y.Bus`
service. Include `x11-utils`, `pulseaudio-utils` and `python3-gi-cairo` when
installing without recommended packages. A test of `dsm.test.mjs` uses
radare2 where it is installed.

For licensed clients, set `AGENT_TEST_IDA_PYTHON` or
`AGENT_TEST_BINJA_PYTHON` to the absolute path of a Python interpreter
configured for that client. Run `node --test licensed-adapters.mjs` from
`tools/agent`. The test compiles a two-function C fixture, checks the functions
reported by each selected adapter and verifies that the original file did
not change. It does not install clients or request licenses.

## Small commands

`agent config` takes omp's `list`, `get KEY`, `set KEY VALUE`, `reset KEY` and
`path` (`--json`; `list --scope global|project`), besides `config KEY [VALUE]`.
A setting of omp's may be written under omp's name (it is kept under ours), and
`set` refuses a value of the wrong type, a choice omp does not have, and a name
whose first part is no group of settings. Unlike omp, a slip in the rest of a
name is written as given.
`agent read PATH[:LINES]` shows a file or an address as the model would see it.
`agent grep PATTERN [PATH]` searches with Git, in a repository or not (`-g`,
`-C`, `-l`, `-f`, `-c`, `--no-gitignore`). `agent worktree list|clear` shows and
removes the private copies we keep and the Git worktrees we made (pull requests
under `.agent/worktrees/`, and any under `worktree.base`; `clear` leaves those
with changes unless `--all`, `-n` only says), and `worktree add PATH [COMMIT]`
adds a Git worktree. `agent mv FROM
TO` moves a folder together with the chats that belong to it. `models
[ls|find|refresh|PROVIDER] [PATTERN] [--json]` and `session
pack|unpack|moved|lease|import-claude` take omp's words (`moved CHAT --to WHERE`
marks the copy here: going on with it starts a new one; `lease ID… --json` says
which a running program has open), as do `acp`, `anonymize`, `share`
and `play`, and `bench --runs --prefill-bytes --cache-prefix-file`. `bench`
says on stderr, before it starts, how many requests go to which model; it has
no dry run, as omp's has none.

`agent gc` says what it would tidy and `--apply` does it: cold chats go to
`archive/` (naming one brings it back), leftovers of commands and marks of dead
chats go, and with `--strip` or `--compress` (Mac only) old talks lose what only
their server could use or are compressed in place. Memory banks have their
database logs emptied (`--wal`); we keep no blobs. It deletes no chat, unlike
`sessions clean`. Leftovers are touched only with `--stale` or `gc.stale`. Ages
and counts: `gc.*` in the settings, or omp's flags, with omp's defaults.

`agent commit` has the model commit what changed (`--push`, `--dry-run`,
`--no-changelog`, `-c`, `-m`); it asks nothing on the way. `agent agents unpack`
writes the helper kinds out to change (`--user`, `--project`, `--dir`, `-f`,
`--json`). `agent bash`, `sh` and `zsh` run this computer's shells with your own
rights. omp carries its own bash 5.3 and we do not: the first bash of version 5
or later on `PATH` or from Homebrew is used, and a computer with none runs what
it has. Of omp's start flags, `-p`, `--goal`, `--allow-home`, `--plugin-dir`,
`--agent-name` (rules may name `agents:`), `--prewalk`, `--no-pty`,
`--provider-session-id`, `--from-claude`, `--from-codex` and `--from-agy` are taken too; a chat started in your
home folder goes to an empty one unless `--allow-home` is given. All the flags
that are read before the list of commands are one table, `start_table.blood`,
from which the reading, `--help` and the completions are made: a new one is one
line there.

A program that runs a session on another's behalf gives `--task-depth N` (the
session counts as a helper N levels down, so fewer are left below it) and
`--parent-task-prefix NAME` (its helpers' names begin so).

`agent secrets add NAME` keeps a value (`--stdin` for a pipe) for chats to use as
`@s:NAME`; `list`, `rm` and `rename` manage them. See `secrets.enabled` above.

`agent cleanse` runs the checkers it finds in `package.json`, `Cargo.toml`,
`go.mod` and Python projects, inside the usual limits and with no network, and
has a chat mend what fails (`-t` also tests, `-a` without asking which, `-n`
helpers, `-m` the model, or say what to fix).

## compress, ttsr, find, render, clip and dry-balance

    agent compress FILE... [-i | -o OUT] [-r ROUNDS] [-m MODEL]
    agent ttsr list|test SNIPPET|scan FOLDER [-r RULE] [--json] [-v]
    agent find QUERY [FOLDER|omp://] [-k WORD] [--hidden] [--json] [-q]
               [--no-judge] [--offline]
    agent render [CHAT] [-w COLS] [--height ROWS] [-t] [--repaint N] [--plain] [-q]
    agent clip [FILE] [-t TITLE] [-d TEXT] [--server URL]
    agent dry-balance [MODEL] [--count N] [--json] [--bench] [--concurrency N]
    agent spot [FILE|-] [--query GOAL] [--json] [--name NAME]

`spot` (also `spotlight`) asks Stencil Spotlight how much each line of a file
matters, and prints the lines with a heat digit. `--query` ranks them for a
goal. Without a Stencil key it scores nothing. The tests use a stand-in.

`compress` asks a model to rewrite a file densely and then what the draft lost;
a draft that still lacks something replaces nothing. `render` draws a chat, the
latest if none is named, as it stands in a terminal: the questions, a line for
each tool call, and the answers (the calls of a talk since summed up are gone). `find --no-judge` asks nobody and so finds
nothing, as omp does; `--no-spotlight` changes nothing.

`agent read omp://` lists the parts of this manual, `omp://NAME` shows one (a
selector goes after a `/`, as `omp://saved-chats/:1-5`), and the model reads
them the same way. The manual is the `README.md` beside the program.

`agent stats` also takes `-j`, and `--predictions`: how often a predicted next
message was sent as it was offered. Only the counts are kept.

`agent size-bench MODEL…` runs `--par` models at once (all of them if not said)
with `--probe-par` requests of each under way (12). `--json` gives per model the
curve from famous to obscure, the median error of the wrong years and every
answer. It does not turn this into a count of parameters as omp does.

`clip` takes the newest `sessions record`. With no server set it only says where
the file is. A server is `--server`, else `stream.serverUrl`, else
`stream.relay`; you see the whole recording and type `yes` before it is sent.
`agent relay` keeps recordings at `/clips/...`: **unsealed**, readable by anyone
with the address, and only until the relay ends. Nothing goes to omp's service.

Chats are spread over a provider's stored accounts: each chat begins on one and
passes to the next when it is used up. `dry-balance` shows that spread.

`dry-balance --bench` sends one short request on each key, `--concurrency` of
them at once, and says which answered and how fast; the server may bill it.
`models`, `usage` and `dry-balance` take `--config FILE` as a chat does.
`models` and `usage` also take `-e FILE` and `--no-extensions`, so that a
provider an extension registers is listed, and `models --kind chat|all` (the
servers we ask name no other kind).

## Pictures

`read photo.png?q=what does the sign say` answers about the picture: the model of
`modelRoles.vision`, else the default, else the one you talk to
(`images.questionRouting: "active"` for that one only;
`images.questionTimeoutMs`). `images.describeForTextModels` gives a model that
cannot see a description instead, `images.noAutoResize` sends files at their own
size, and beyond what a provider takes the oldest pictures are left out, in steps
of `images.evictionStep` percent.

`images.urls.enabled` sends an address in place of the picture. Backends
(`images.urls.backends`): `command` (`images.urls.command`, `{file}`, `{mime}`,
`{ext}`; its last printed address is used), `direct` (our own server on
`images.urls.bindHost`, named by `publicBaseUrl`, for `ttlHours`) and `ssh` (a
reverse tunnel to `sshTarget`:`sshRemotePort`). Anyone with such an address can
see the picture. Where no backend works, or the provider cannot fetch it, the
picture goes in the request. `agent images status|doctor|probe|purge`.

## More on MCP servers

`mcp.startupTimeoutMs` is how long a server has at the start of a turn; one that
is not ready is left out until the next (unset: we wait up to a minute).
`mcp.idleStopMinutes` stops a shared server nobody uses (unset: never).
`mcp.namespaceThreshold` presents a server with more tools than that as one,
`NAME__tools`; its calls are checked and recorded as the tool they name (unset:
off). `mcp.builtinTransforms` (on) leaves out Codex's `node_repl` while `eval`
runs JavaScript. `mcp.notifications` subscribes to a server's resources and says
at the next turn which changed. A session an editor drives over ACP takes the
editor's servers, and of those on this computer only `mcp.acpServers`.

## Sealed links

With `share.serverUrl` set to a server of yours (`agent relay` serves `/s`),
`/share` and `agent sessions share` seal the chat on this computer and upload the
sealed bytes only; the link's part after `#` is the key. `share.redactSecrets`
(on) hides keys first. `share.store: "gist"` keeps the sealed bytes in a secret
gist instead. Unset, `sessions share` makes a plain gist after you have read it.
`stream.serverUrl` is the server of `agent stream`.

### Sealed keys, telemetry and vault notes

| Setting                       | What it does                                                                                                                                                                               |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `auth.encrypt`                | Seals the keys of the file store (Linux without a keychain) under a master key that `secret-tool` holds. `OMP_AUTH_ENCRYPT=1` or `0` says it for one run.                                  |
| `telemetry.otlpExportEnabled` | On unless `false`, and sends nothing unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set: one span, two metrics and a log record for each answered question, with the model and the cost, no text. |
| `vault.enabled`               | `read` and `write` take `vault://NAME/path` for a note of an Obsidian vault, found with the `obsidian` program.                                                                            |

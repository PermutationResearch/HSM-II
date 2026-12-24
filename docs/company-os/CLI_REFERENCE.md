# Company OS command line

This page is the terminal reference for Company OS, for people at a terminal
and for coding agents that shell out to it. It covers every command, the flags
all commands share, the exit codes, and a few short recipes. For connecting an
AI client (Claude Code, Codex, Cursor, and others) see
[Connect agents](./CONNECT_AGENTS.md).

The command surface is defined once, in
`services/company-os-mcp-server/src/cli-spec.ts`. The parser, per-command help,
`company-os schema`, shell completion, and the agent skill file are all
generated from that table. When this page and `company-os <command> --help`
disagree, the help is right.

## One command, three names

| Name         | What it is                                        |
| ------------ | ------------------------------------------------- |
| `company-os` | The canonical name. Help, hints, and docs use it. |
| `cos`        | A short alias of the same program.                |
| `companyos`  | The older spelling, kept as an alias.             |

In a source checkout, `./company-os` runs `scripts/company-os`, the launcher.
The launcher owns the local-stack verbs and hands every other verb to the
operator CLI. It rebuilds the CLI first when the CLI is missing or any file
in `src/` is newer than the build. No list of forwarded verbs exists that could
drift from the CLI; an unknown verb is the CLI's own usage error (exit 2).

The installed `company-os` binary is the operator CLI itself. Its local-stack
verbs (`up`, `down`, `stack …`, `desktop`, `run dump`, `doctor --execution-path`)
hand off to the launcher: the source checkout's `scripts/company-os`, or the file
named by `COMPANY_OS_LAUNCHER`.

Two words keep their launcher meaning in a checkout for compatibility:

| You type                | In a checkout                                                               | Canonical spelling           |
| ----------------------- | --------------------------------------------------------------------------- | ---------------------------- |
| `company-os status`     | Workspace readiness: prints the workspace URL (Tern and `action` parse it). | `company-os stack status`    |
| `company-os run RUN_ID` | Database dump of one run.                                                   | `company-os run dump RUN_ID` |

For CLI sign-in state use `company-os auth status` or `company-os whoami`. With
the installed binary, bare `status` is an alias of `auth status`.

## Signing in

Operator commands need a signed-in session.

```bash
company-os login                                       # local host, opens a browser
company-os login --console-url https://HOST --device   # remote or headless
company-os auth status                                 # who, which company, which host (also: whoami)
company-os logout
```

- `login` uses an authorization-code request with PKCE in your browser. The
  browser is only the authorization handshake.
- `login --device` prints a Console URL and a one-time code to stderr. Open the
  URL on a device where you are signed in and enter the code. Use it on a
  headless terminal.
- The default Console URL is `COMPANY_OS_CONSOLE_URL`, or `http://127.0.0.1:3050`
  when that is unset. A remote URL must be HTTPS and an origin only (no path or
  credentials); plain HTTP is accepted only for loopback.
- If you are already signed in, `login` refuses and tells you to run `logout`
  or `login --force`.
- Only a refresh credential is stored, never a long-lived access key. On macOS it
  is a mode-0600 file, `~/Library/Application Support/Company OS/cli-refresh.json`.
  On Linux it uses `secret-tool`; on Windows it uses the Credential Manager
  vault. `logout` revokes the CLI session on the host, then deletes the local
  credential.
- Refreshes are serialized across processes by a lock next to the credential,
  so parallel `company-os` commands (an agent running several at once) share
  one refreshed session instead of logging each other out.
- Credentials supplied in the process environment take precedence over the saved
  session. A saved session takes precedence over an old local host binding.
- `auth login` and `auth logout` are aliases of `login` and `logout`.

## Flags every command accepts

The CLI removes these before the command parses its own flags, so they behave
the same everywhere. A `--` ends them; anything after it belongs to the command.

| Flag                        | Environment       | Meaning                                                                                                                                                                                                                                                                                 |
| --------------------------- | ----------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--json`                    | `COS_FORMAT=json` | Print the canonical JSON payload. This is the default whenever stdout is not a terminal.                                                                                                                                                                                                |
| `--format json\|table\|ids` | `COS_FORMAT`      | Choose the output format. `table` is the default on a terminal.                                                                                                                                                                                                                         |
| `--table`                   |                   | Alias of `--format table`. A payload that is not a list still prints as JSON.                                                                                                                                                                                                           |
| `--quiet`                   |                   | Alias of `--format ids`: primary ids only, one per line.                                                                                                                                                                                                                                |
| `--fields a,b.c`            |                   | Project list rows, or the payload, onto these fields (dotted paths reach into objects). A bare `--fields` lists the field names available. A list projection prints an array of rows and drops the paging envelope.                                                                     |
| `--all`                     |                   | Follow offset pagination to the last page. Applies to `task list`, `run list`, and `approval list`. Pages are fetched with `--limit 200` unless you pass a limit. The merged payload reports `page.pages`, `page.rows`, and `page.truncated` (true if the 100-page bound cut it short). |
| `--company ID`              | `COS_COMPANY`     | Act on this company (alias `--company-id`). Defaults to the company bound to your session.                                                                                                                                                                                              |
| `--no-input`                | `COS_NO_INPUT=1`  | Never prompt; fail with the missing flag instead. Prompting is already off unless both stdin and stderr are terminals.                                                                                                                                                                  |
| `--no-color`                | `NO_COLOR`        | Disable color. Also off when `TERM=dumb` or stdout is not a terminal.                                                                                                                                                                                                                   |
| `--help`, `-h`              |                   | Help for the command. With `--json`, the command's machine-readable schema.                                                                                                                                                                                                             |
| `--version`, `-V`           |                   | Print the CLI version.                                                                                                                                                                                                                                                                  |
| `--map[=tree\|paths\|json]` |                   | Print every visible command in one call (first argument only). Offline.                                                                                                                                                                                                                 |

The `mcp` and `action` sub-CLIs keep their own flag handling (see their help).

### Safety flags on mutations

| Flag                    | Meaning                                                                                                                  |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `--dry-run`             | Runs the real handler, including reads, then prints the planned request instead of sending it. No `--confirm` is needed. |
| `--confirm`             | Required on mutating commands in strict mode (the default).                                                              |
| `--idempotency-key KEY` | Sent as the `Idempotency-Key` header so a retry of the same request is safe.                                             |

On a terminal, a mutation without `--confirm` does not fail. The CLI prints the
dry-run plan to stderr and asks `Send this request to Company OS? [y/N]`.
Answering anything but `y` sends nothing and exits 4. With `--no-input`, or off
a terminal (scripts and agents), the command fails with exit 4 and a hint that
is the same command with `--confirm` added.

### What `--confirm` means

`--confirm` acknowledges that you asked for a mutation. It is not a human
approval and does not grant authority. The host still applies its own principal,
idempotency, spend, settlement, and Gate checks, and can refuse. Use `--dry-run`
to see what would be sent.

A recorded approval is a separate object. See [Approvals](#approvals).

### Idempotency keys

- `task run` requires `--idempotency-key`. The host binds an exact retry to one
  normalized execution intent and refuses conflicting reuse with HTTP 409
  (exit 7).
- `task create`, `run pause`, `run resume`, `api`, and
  `mcp connectors enable|disable` accept it optionally.
- Pick a key that names the intent, for example `task:TASK_ID:run:1`.

## Exit codes and errors

Each failure kind has one exit code. A caller can branch on `$?` without
parsing stderr. `company-os schema` publishes the same table.

| Code | Kind                    | Retryable | Meaning                                                                                                                             |
| ---- | ----------------------- | --------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| 0    |                         |           | Success.                                                                                                                            |
| 1    | `error`                 | no        | Unexpected failure, including a host defect (HTTP 500); read the message.                                                           |
| 2    | `usage`                 | no        | Bad command, flag, or argument. Also HTTP 400/422 input refusals.                                                                   |
| 3    | `auth_required`         | no        | Not signed in, or the session expired or was revoked (HTTP 401).                                                                    |
| 4    | `confirmation_required` | no        | A mutation ran without `--confirm` in strict mode, or you declined the prompt.                                                      |
| 5    | `approval_pending`      | no        | The host accepted a write but parked it for a human approval. The payload still prints.                                             |
| 6    | `not_found`             | no        | The company, task, run, approval, or receipt does not exist (HTTP 404).                                                             |
| 7    | `conflict`              | no        | Idempotency-key reuse or stale state (HTTP 409/412).                                                                                |
| 8    | `policy_denied`         | no        | Principal, Gate, spend, or policy refusal (HTTP 403).                                                                               |
| 9    | `unavailable`           | yes       | Host unreachable, timed out, rate limited (429), or 502/503/504. Safe to retry. A plain 500 is a host defect and exits 1 (`error`). |
| 10   | `check_failed`          | no        | `doctor` found a failing check, or `verify task                                                                                     | run | receipt` found drift or a failed verification. |

Off a terminal, an error is one JSON line on stderr, so the last stderr line is
always the error:

```json
{
  "error": "approval_required",
  "message": "Approval confirmation required before …",
  "kind": "confirmation_required",
  "exit_code": 4,
  "retryable": false,
  "hint": "company-os task create --title Draft --confirm"
}
```

- `error` keeps its historical values (`approval_required`,
  `company_os_api_error` with `status` and `body`, `company_os_cli_error`), so
  older parsers keep working.
- `hint` is the host's own remediation when a refusal carries a `detail`.
  Otherwise it is the one command most likely to move you forward: the command's
  `--help` for a usage error, `company-os login` for auth, the confirmed command
  for exit 4, `company-os doctor` for an unreachable host.
- On a terminal the same error reads `Error (kind): message` and `Hint: …`.

Exit 5 also prints one JSON line on stderr with `"outcome":"approval_pending"`
and the hint `company-os approval list --status pending`.

`mcp doctor` and `mcp status` keep their own nonzero exit for a failed check.
The launcher's local-stack verbs (`up`, `stack status`, …) keep their own exit
codes and their `company-os failed: … / log: …` stderr contract.

## Start here

| Command                                                | Purpose                                                                                                                                                                                                                                      |
| ------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `company-os today [--limit N]`                         | What needs you now, most urgent first: pending approvals, failed runs, tasks waiting on an admin, then running agents. Each row carries the command that acts on it. A table on a terminal, `company_os.today.v1` JSON elsewhere. Read-only. |
| `company-os doctor [--company ID] [--limit N]`         | Client preflight (credentials, active company binding, server health) plus the host's authoritative checks. Exit 10 if any check fails.                                                                                                      |
| `company-os doctor --execution-path codex [--offline]` | The static host check for the native Codex execution path. Needs no running stack (launcher).                                                                                                                                                |

`scripts/company-os-today.mjs` builds on it for the Tern plugin's Today block
and status count: it puts the stack and login blockers first and adds this
checkout's Beads backlog (`company_os.tern_today.v1`).

## Local stack

These run the launcher (see [One command, three names](#one-command-three-names)).

| Command                                                                          | Purpose                                                                                             |
| -------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| `company-os` or `company-os up` (`stack up`)                                     | Start or reuse the local workspace and open it. Prints one workspace URL.                           |
| `company-os up --no-open`                                                        | Start or reuse without opening a browser.                                                           |
| `company-os up --force-restart`                                                  | Stop checkout-owned listeners first, then start.                                                    |
| `company-os up --smoke`                                                          | Start or reuse, then run the live chat smoke check.                                                 |
| `company-os stack status` (`status` in a checkout)                               | Print the workspace URL if API, runtime, and Workspace are healthy.                                 |
| `company-os down` (`stop`, `stack down`)                                         | Stop local services started from this checkout.                                                     |
| `company-os desktop`                                                             | Start or reuse Company OS through the Zeron desktop app.                                            |
| `company-os chat [--company ID] [--model MODEL] [--prompt TEXT \| --start TEXT]` | In a checkout: the host-governed OMP terminal UI. Installed: a plain terminal chat (`--thread-id`). |
| `company-os tui [--model MODEL] [--company ID]`                                  | Open the Zeron terminal projection.                                                                 |
| `company-os run dump RUN_ID [--company ID] [--database-url URL]`                 | Print everything recorded about one run as JSON. Read-only; RUN_ID must be a UUID.                  |
| `company-os map [--summary]`                                                     | Measure source lines, tests, and recent edits as JSON.                                              |

The launcher refuses to stop processes it does not own that happen to use the
same ports. Ports are set with `HSM_COMPANY_CONSOLE_PORT` and `HSM_CONSOLE_PORT`.
Defaults and the first-run path are in
[COMPANY_OS_AGENT_CHAT_LAUNCH.md](./COMPANY_OS_AGENT_CHAT_LAUNCH.md).

### Install lifecycle

```bash
company-os install   [options]    # stack install
company-os upgrade   [options]    # same as install --upgrade
company-os rollback  [options]    # restore the previous stack and desktop
company-os uninstall [options]    # stop the stack, keep data volumes
company-os purge     [options]    # remove stack, data volumes, desktop app, config
```

Installer options: `--dir PATH` (default `~/.hsm-ii`), `--image REF`,
`--profile companion|full|dev`, `--no-start`, `--no-open`, `--desktop MODE`,
`--desktop-manifest URL`, `--credential-gateway`, `--provider-key-file PATH`,
`--telemetry on|off`. `purge` deletes data; `uninstall` does not.

### Other launcher verbs

| Command                                                                                                                      | Purpose                                                                                                      |
| ---------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| `company-os pack validate\|preview\|test\|export PATH [options]`                                                             | Offline pack tooling. Example: `pack preview packs/example --task prepare_report`.                           |
| `company-os registry [args]`                                                                                                 | Command-registry policy and validation (runs the `company-os-command-registry` binary through cargo).        |
| `company-os external-runner claim\|progress\|complete\|reconcile --company-id UUID [--run-id UUID --runner-id ID] [options]` | Drive an external runner lane. Needs `HSM_COMPANY_PRINCIPAL_TOKEN` and a bearer token or a 0600 bearer file. |

## Companies and profiles

| Command                                                                           | Purpose                                                                                        |
| --------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| `company-os company list`                                                         | List the companies you can reach.                                                              |
| `company-os company use ID_OR_SLUG`                                               | Bind the CLI session to another company. Runs a new authorization, so it may open the browser. |
| `company-os company profile show`                                                 | Show the active document brand profile.                                                        |
| `company-os company profile set --file PROFILE.json [--confirm \| --dry-run]`     | Store a governed profile override.                                                             |
| `company-os company invoice-format show`                                          | Show the invoice format section.                                                               |
| `company-os company invoice-format set --file FILE.json [--confirm \| --dry-run]` | Store an invoice format. The file may be a full profile or only the format.                    |

The file must be a JSON regular file of at most 128 KiB. A full profile has the
schema `company_os.document_brand_profile.v1` with `brand` and `invoice_format`
objects. Preview first:

```bash
company-os company profile set --file PROFILE.json --dry-run
```

## Tasks

| Command                                                                                                                                                                         | Purpose                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| `company-os task list [--state S] [--agent REF] [--limit N] [--offset N]` (`tasks`)                                                                                             | List tasks. `--limit` is 1 to 200; `--all` reads every page.                                     |
| `company-os task show TASK_ID`                                                                                                                                                  | Show one task.                                                                                   |
| `company-os task create --title TEXT [--specification TEXT] [--owner REF] [--priority N] [--idempotency-key KEY] --confirm`                                                     | Create a task. `--priority` is 0 to 100.                                                         |
| `company-os task assign TASK_ID --agent REF --confirm`                                                                                                                          | Assign a task to an agent.                                                                       |
| `company-os task events TASK_ID [--after-seq N] [--limit N]`                                                                                                                    | Page through a task's events.                                                                    |
| `company-os task run TASK_ID --idempotency-key KEY [--prompt TEXT] [--skill SLUG] [--risk LEVEL] [--backend NAME] [--worker-lane NAME] [--resume-if-stale] [--watch] --confirm` | Start a run for a task. `--watch` prints the start response, then follows the run until it ends. |
| `company-os task cancel TASK_ID [--reason TEXT] --confirm`                                                                                                                      | Set the task state to cancelled.                                                                 |

```bash
company-os task create --title "Investigate deployment" --confirm
company-os task run TASK_ID --prompt "Collect evidence" \
  --idempotency-key "task:TASK_ID:run:1" --confirm --watch
```

## Runs and events

Every run command lives under `run`. The older top-level spellings remain as
aliases and behave identically.

| Command                                                                                               | Alias                    | Purpose                                             |
| ----------------------------------------------------------------------------------------------------- | ------------------------ | --------------------------------------------------- |
| `company-os run list [--task-id ID] [--status S] [--limit N] [--offset N]`                            | `ps`, `runs`             | List agent runs. `--all` reads every page.          |
| `company-os run show RUN_ID`                                                                          | `inspect`, `what`, `why` | The run story: canonical status and recorded steps. |
| `company-os run events RUN_ID [--after-seq N] [--through-seq N] [--limit N] [--follow] [--poll-ms N]` | `events`                 | Page through execution events, or stream them.      |
| `company-os run timeline RUN_ID`                                                                      | `timeline`               | The run's workflow frames.                          |
| `company-os run diff RUN_ID FROM_FRAME_ID TO_FRAME_ID`                                                | `diff`                   | Compare two frames.                                 |
| `company-os run preview RUN_ID FRAME_ID --operation rewind\|fork\|replay`                             | `preview`                | Preview a frame operation before proposing it.      |

`run events` details:

- Without `--follow` it returns one JSON page. `--limit` is 0 to 200.
- With `--follow` it prints one JSON event per line, advances by the server's
  `last_seq`, drains once after the run reaches a terminal status, and ends with
  one summary line (`run_id`, `status`, `last_seq`). Resume an interrupted
  stream with `--after-seq` set to the last `last_seq` you saw.
- `--follow` cannot be combined with `--through-seq`, `--limit 0`, `--fields`,
  or `--all`.
- `--poll-ms` is 100 to 60000 (default 1000).

Governed controls (all need `--confirm` unless noted):

| Command                                                                                             | Alias | Purpose                                                                                                    |
| --------------------------------------------------------------------------------------------------- | ----- | ---------------------------------------------------------------------------------------------------------- |
| `company-os run pause RUN_ID [--reason TEXT] [--for 30m\|2h\|3d] [--idempotency-key KEY] --confirm` |       | Ask the host to pause a run. `--for` sets a hold of up to 7 days. See the note below.                      |
| `company-os run resume RUN_ID [--reason TEXT] [--idempotency-key KEY] --confirm`                    |       | Release a run's operator hold (`POST …/agent-runs/RUN_ID/wait-resume`); the wait poller re-admits the run. |

`run pause` is not usable on a running worker yet. The host refuses it with
409 `pause_pending_worker_yield` (exit 7) until the cooperative yield lands,
and records nothing. The vocabulary (`company-os vocabulary`) marks pause
`unsupported` for the same reason. To hold a run today, `run steer` it,
`task cancel` it, or have the agent park itself on the `operator_release`
predicate; `run resume` releases that hold.
| `company-os run steer RUN_ID --text TEXT --confirm` | `steer` | Send guidance to a live run. |
| `company-os run rewind RUN_ID FRAME_ID` | `rewind` | Rewind a run to a frame. Takes no `--confirm` or `--dry-run`; the host decides. Run `run preview` first. |
| `company-os run replay RUN_ID FRAME_ID` | `replay` | Replay from a frame. Same rules as `rewind`. |
| `company-os run fork RUN_ID FRAME_ID --source-checkpoint-id ID --branches JSON --confirm` | `prepare-fork` | Prepare a successor fork. |
| `company-os run select-winner FORK_ID WINNER_BRANCH_ID --rationale TEXT --confirm` | `select-winner` | Pick the winning branch of a fork. |

`--branches` is a JSON array of 2 to 16 objects, each with `label`,
`workspace_slug`, and `budget_scope`:

```bash
company-os run fork RUN_ID FRAME_ID --source-checkpoint-id CKPT \
  --branches '[{"label":"a","workspace_slug":"ws-a","budget_scope":"scope-a"},
               {"label":"b","workspace_slug":"ws-b","budget_scope":"scope-b"}]' \
  --dry-run
```

## Approvals

| Command                                                                                          | Purpose                                                                                                                             |
| ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- |
| `company-os approval list [--status S] [--limit N] [--offset N]` (`approvals`)                   | List the approval inbox. Rows from before the current envelope format are labelled `legacy_unverifiable`. `--all` reads every page. |
| `company-os approval show APPROVAL_ID`                                                           | Show one approval.                                                                                                                  |
| `company-os approval approve APPROVAL_ID [--reason TEXT] --confirm`                              | Record approved.                                                                                                                    |
| `company-os approval reject APPROVAL_ID [--reason TEXT] --confirm`                               | Record rejected.                                                                                                                    |
| `company-os approval decide APPROVAL_ID --decision approved\|rejected [--reason TEXT] --confirm` | The same, with the decision as a flag.                                                                                              |

A decision refreshes the host's inbox first and binds your choice to the stored
presentation, subject, and request digests. It never accepts an approval shape
you supply. The host still checks that your principal may decide it, and it
refuses model-driven principals. Review with `approval show` before you decide.

## Receipts and verification

| Command                                            | Purpose                                                                                                 |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `company-os receipt list [--limit N]` (`receipts`) | List receipts, newest first. Without `--limit` it returns every receipt the host sends, often hundreds. |
| `company-os receipt show RECEIPT_ID`               | Show one receipt.                                                                                       |
| `company-os receipt verify RECEIPT_ID`             | Check a receipt against its source. Exit 10 when a supported verification fails.                        |
| `company-os verify task TASK_ID`                   | Replay a task's lifecycle history and compare it with the live projection. Exit 10 on drift.            |
| `company-os verify run RUN_ID`                     | The same check for a run.                                                                               |

Receipt ids carry a family prefix: `terminal:`, `run_event:`, `governance:`, or
`spend:`. Use the id exactly as `receipt list` prints it, for example
`terminal:<receipt-uuid>`.

- Terminal receipts are verified by recomputing the stored canonical hash and
  checking chain linkage and the company head.
- Families without a digest contract return `verification_supported=false`. That
  means "not verifiable", never "verified", and exits 0: there was nothing to
  check, not a failed check.
- `verify task` and `verify run` return `verified`, `has_drift`, and
  `drift_kind`. Missing history or a replay failure is not reported as verified.

## Memory and context

| Command                                                                                   | Purpose                                           |
| ----------------------------------------------------------------------------------------- | ------------------------------------------------- |
| `company-os memory search [QUERY] [--scope SCOPE] [--latest-only] [--artifact-type TYPE]` | Search company memory.                            |
| `company-os context --run-id RUN_ID`                                                      | Show the host's context utility output for a run. |

## Usage and cost

| Command                                  | Purpose                                                    |
| ---------------------------------------- | ---------------------------------------------------------- |
| `company-os usage [--limit N]`           | Usage report from the host.                                |
| `company-os cost [--limit N]`            | Cost report from the host.                                 |
| `company-os stats [--limit N]`           | Operator statistics from the host.                         |
| `company-os operator-status [--limit N]` | The host's operator status utility.                        |
| `company-os utilities`                   | List the operator utilities the host offers.               |
| `company-os vocabulary`                  | List the host's operator verb vocabulary and dispositions. |

`--limit` is 1 to 200.

## Agents

| Command                                                                                                                                                       | Purpose                                                                                                                                    |
| ------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `company-os agent setup --client claude-code\|claude-desktop\|codex\|cursor\|gemini\|windsurf [--yes \| --dry-run \| --status] [--api-base URL] [--no-skill]` | Connect one coding agent: register the Company OS MCP server in its config and, for agents with a skills directory, install the CLI skill. |
| `company-os agent skill`                                                                                                                                      | Print the CLI skill (`SKILL.md`) for any agent that reads skills or rules files.                                                           |
| `company-os setup [--agents detected\|all\|LIST] [--yes \| --dry-run]`                                                                                        | Register the MCP server with every detected agent (guided on a terminal).                                                                  |
| `company-os connect CLIENT [options]`                                                                                                                         | Configure one MCP client, starting the local companion unless `--no-start`.                                                                |

`agent setup` writes two things:

- The agent's MCP config, exactly as `setup --agents CLIENT` does.
- A short skill file generated from the command spec. Claude Code loads it from
  `~/.claude/skills/company-os/SKILL.md` (or `$CLAUDE_CONFIG_DIR`), Codex from
  `~/.codex/skills/company-os/SKILL.md` (or `$CODEX_HOME`). Other agents have no
  user skills directory; the report says so, and `agent skill` prints the text to
  paste into their rules.

`--status` and `--dry-run` write nothing and report `add`, `update`, or
`unchanged` for each part. On a terminal without `--yes`, the CLI shows that
preview and asks first; off a terminal it needs `--yes`.

The skill tells agents to read before writing, to save tokens with `--fields`,
to dry-run before any change, to add `--confirm` only when the user asked for
the change, and never to decide an approval on their own.

## Machine interface

| Command                                | Purpose                                                                                                                                                                                                                                                                                 |
| -------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `company-os schema [COMMAND…]`         | The command tree as versioned JSON (`company_os.cli.schema.v1`): every command's path, aliases, arguments, flags with types and ranges, effect, mutation contract, output kind, paging, handler, and examples, plus the global flags and exit codes. Works offline, without signing in. |
| `company-os COMMAND --help --json`     | The same, for one command.                                                                                                                                                                                                                                                              |
| `company-os --map[=tree\|paths\|json]` | Every visible command with its summary, as an indented tree, one path per line, or JSON with effects and aliases.                                                                                                                                                                       |

When a coding agent runs the CLI (it sets `CLAUDECODE`, `CLAUDE_CODE_ENTRYPOINT`,
`CODEX_SANDBOX`, `CURSOR_AGENT`, `GEMINI_CLI`, `CLINE_ACTIVE`, `OPENCODE`, or
`AI_AGENT`), root help ends with an `[Agent guidance]` block: how to discover
commands, preview with `--dry-run`, read exit codes, and hand sign-in links to
a person. People running the CLI never see it.
| `company-os api [METHOD] PATH [--query K=V]… [-f K=V]… [--input FILE\|-] [--idempotency-key KEY] [--confirm \| --dry-run]` | Call any host API path with this session's credentials. |
| `company-os completion bash\|zsh\|fish` | Print a shell completion script. |

### `api`

The escape hatch for routes that have no command.

- The method defaults to `GET`. `POST`, `PUT`, `PATCH`, and `DELETE` are
  mutations and follow `--confirm` and `--dry-run` like every other write.
- The path must start with `/api/`. Dot segments, encoded separators, query
  strings, fragments, spaces, and control characters are refused; pass
  parameters with `--query`.
- `--field`/`-f KEY=VALUE` sets a string field of the JSON body. `--input FILE`
  (or `-` for stdin) supplies a JSON body of at most 1 MiB; fields merge over it.
  `GET` takes no body.
- The host applies the same principal and policy checks as for any other call.

```bash
company-os api /api/company/operator-vocabulary
company-os api GET /api/company/companies/ID/tasks --query state=open --fields id,title
company-os api POST /api/company/companies/ID/tasks -f title=Draft --dry-run
```

### Shell completion

```bash
company-os completion zsh  > "${fpath[1]}/_company-os"
company-os completion bash > ~/.local/share/bash-completion/completions/company-os
company-os completion fish > ~/.config/fish/completions/company-os.fish
```

Each script registers `company-os`, `cos`, and `companyos`, and asks the CLI
itself for candidates (`company-os __complete WORDS…`), so the scripts never
encode the command surface. Commands, subcommands, flags, and enum values come
from the spec. Task, run, approval, receipt, and company ids come from the host:
one bounded read (2.5 s) per resource, cached for 60 seconds in
`$XDG_CACHE_HOME/companyos/` (on macOS `~/Library/Caches/companyos/`, mode 0600).
Completion never prompts and prints nothing when you are signed out or the host
is down.

## MCP

The `mcp` command checks the MCP side of a signed-in session and manages host
connectors. For client setup see [Connect agents](./CONNECT_AGENTS.md).

| Command                                                                          | Purpose                                                                                 |
| -------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| `company-os mcp [status]`                                                        | Verify the company, host, CLI grant, MCP tools, and connectors.                         |
| `company-os mcp doctor [--client omp]`                                           | Show each read-only connection check. Exits nonzero on a failed check.                  |
| `company-os mcp tools [--search QUERY]`                                          | List the tools this session actually exposes.                                           |
| `company-os mcp connect CLIENT`                                                  | Configure a client. Same as `company-os connect CLIENT`.                                |
| `company-os mcp connectors list\|show ID\|resources ID\|prompts ID`              | Read host-owned connector state.                                                        |
| `company-os mcp connectors enable\|disable ID --confirm [--idempotency-key KEY]` | Request a governed connector change; prints the host's receipt or refusal.              |
| `company-os mcp serve --stdio`                                                   | Serve this session's read-only tools over MCP stdio. Stdout carries protocol data only. |

Flags: `--company-id UUID` on every subcommand except `serve` and `connect`; `--json` on the rest; `--table` and
`--quiet` on `tools` and `connectors list` (`--quiet` prints tool names or
connector keys). `CLIENT` is `omp`, `codex`, `claude`, `cursor`, `windsurf`,
`gemini`, or `generic`. `mcp connect` also takes `--agent-dir PATH` (omp),
`--project-dir PATH`, `--api-base URL`, `--install-dir PATH`, `--no-start`, and
`--open`.

`company-os help mcp [topic]` and `company-os mcp --help` print per-command help.

## Common workflows

### Check readiness

```bash
./company-os up --no-open        # start or reuse the stack
./company-os stack status        # prints the workspace URL when healthy
company-os login                 # once per machine, or when the session lapses
company-os doctor                # client and server checks; exit 10 on failure
company-os today                 # what needs you
```

### See what needs approval and decide one

```bash
company-os approval list --status pending
company-os approval show APPROVAL_ID
company-os approval approve APPROVAL_ID --reason "Checked the draft" --dry-run   # preview
company-os approval approve APPROVAL_ID --reason "Checked the draft"             # asks, then records
```

Read `approval show` before deciding. `--confirm` does not replace your own
review and does not widen what your principal may approve.

### Follow a run

```bash
company-os run list --status running
company-os run events RUN_ID --follow       # NDJSON until the run ends
company-os run show RUN_ID                  # canonical status and story
company-os run steer RUN_ID --text "Wait for the Q3 data before posting" --confirm
```

To start and watch in one step, use `task run ... --watch`.

### Verify a receipt

```bash
company-os receipt list
company-os receipt show terminal:RECEIPT_UUID
company-os receipt verify terminal:RECEIPT_UUID
company-os verify run RUN_ID                # replay history against the live run
```

A receipt whose family has no digest contract reports
`verification_supported=false`. Treat that as unverifiable, not as a pass.

### Script it

```bash
company-os task list --all --fields id,title,state > tasks.json
company-os run list --status error --quiet | xargs -n1 company-os run show
company-os verify task "$TASK_ID" >/dev/null
case $? in
  0) ;;
  10) echo "drift in $TASK_ID" ;;
  9) echo "host unavailable; retry" ;;
  *) echo "verify did not run" ;;
esac
```

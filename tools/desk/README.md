# desk

The Company OS cockpit as a desktop app, written in Blood. It replaces the
cockpit panels of `integrations/tern-companyos`; [`tools/term`](../term/README.md) shows
the same panel inside a terminal of our own.

    desk                 open the window
    desk read            print the same thing in a terminal
    desk read --json     for a program

| Page    | What it shows                                                                       | Where it comes from            |
| ------- | ----------------------------------------------------------------------------------- | ------------------------------ |
| Today   | what needs you, running agents, what is next                                        | `scripts/company-os-today.mjs` |
| Work    | issues in progress, ready and blocked                                               | `flywheel`, or `br`            |
| Company | approvals, tasks waiting on an admin, runs, setup                                   | the operator CLI               |
| Code    | size, most edited files, edits by area                                              | `scripts/company-os-map.mjs`   |
| Actions | the commands Tern's palette had                                                     | `scripts/company-os`           |
| Agent   | code search, a chat with an agent, the index, and a form that gives an agent a task | `code-index`, `code-agent`     |

Keys: arrows or `j`/`k` choose, Enter opens, `1`–`6` change page, `R` or F5
reads again, `W` opens the Console signed in. A first click chooses a row and a
second opens it. It reads again every five minutes. On the Agent page letters and
digits go to its text fields; arrows, Enter and F5 still work.

Opening an issue starts a governed chat in a new tab of the running Blood
Terminal. Set `HSM_BTERM` to choose its executable. Desk also checks the user
and system Applications folders and `~/.local/bin`. If Blood Terminal is
unavailable, Desk tries Tern, then Terminal. Setting `HSM_TERN_BIN` explicitly
selects Tern. A task for an agent opens a tab too. It works on a private copy,
may spend $2 at most, and ends with a diff to review. The app never approves,
claims or changes anything itself.

## How it works

`desk read --save` collects everything into `~/.local/state/desk/board.json`,
one page at a time. The window starts that in the background and draws the
file, so a slow or broken source never freezes it. Reads through the operator
CLI run one after another, because its saved login is good for a single use.

`HSM_COMPANY_OS_REPO`, `HSM_COMPANY_OS_NODE`, `HSM_COMPANY_OS_BR`,
`HSM_COMPANY_CONSOLE_PORT` and `HSM_TERN_BIN` mean the same as in the Tern
plugin. `CODE_INDEX_BIN` and `CODE_AGENT_BIN` name those two programs.

## Not carried over

The status segment in Tern's bar, the parts that talk to Carly, the plugin's
self-repair, and the Console log shortcut.

## Tests

    ./build.sh test
    ./build.sh && node --test cli.test.mjs
    ./desk --headless-render picture.png --frames 40

On Debian releases that link kernel headers into `/usr/lib/linux/uapi`,
install Bubblewrap and enable unprivileged user namespaces. The build uses
a temporary copy of the headers visible to the compiler under `/usr/include`.
The system headers stay unchanged.

On builds without a native window host, `--headless-daemon` runs the
window's board polling handler every 500 ms using the system clock. This exercises the
background refresh without requiring a display. Drawing a PNG still requires
the native renderer.

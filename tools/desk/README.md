# desk

The Company OS cockpit as a desktop app, written in Blood. It replaces the
cockpit panels of `integrations/tern-companyos`; Tern stays the terminal.

    desk                 open the window
    desk read            print the same thing in a terminal
    desk read --json     for a program

| Page | What it shows | Where it comes from |
| --- | --- | --- |
| Today | what needs you, running agents, what is next | `scripts/company-os-today.mjs` |
| Work | issues in progress, ready and blocked | `flywheel`, or `br` |
| Company | approvals, tasks waiting on an admin, runs, setup | the operator CLI |
| Code | size, most edited files, edits by area | `scripts/company-os-map.mjs` |
| Actions | the commands Tern's palette had | `scripts/company-os` |

Keys: arrows or `j`/`k` choose, Enter opens, `1`–`5` change page, `R` or F5
reads again, `W` opens the Console signed in. A first click chooses a row and a
second opens it. It reads again every five minutes.

Opening an issue starts a governed chat about it in a new Tern tab (Terminal if
Tern is missing). The app never approves, claims or changes anything itself.

## How it works

`desk read --save` collects everything into `~/.local/state/desk/board.json`,
one page at a time. The window starts that in the background and draws the
file, so a slow or broken source never freezes it. Reads through the operator
CLI run one after another, because its saved login is good for a single use.

`HSM_COMPANY_OS_REPO`, `HSM_COMPANY_OS_NODE`, `HSM_COMPANY_OS_BR`,
`HSM_COMPANY_CONSOLE_PORT` and `HSM_TERN_BIN` mean the same as in the Tern
plugin.

## Not carried over

The status segment in Tern's bar, the parts that talk to Carly, the plugin's
self-repair, and the Console log shortcut.

## Tests

    blood test
    blood build -o desk && node --test cli.test.mjs
    ./desk --headless-render picture.png --frames 40

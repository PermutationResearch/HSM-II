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

## Linux graphics build

For a standalone window, set `BLOOD_SRC` to a Blood checkout containing
`f3fc22cb0beab5bef698feaf274a7d472deb61af`. The default is
`~/hsm-stack/blood-src`. Install the Linux graphics development packages
listed in [Terminal's Linux setup](../term/linux-test.sh), including
Wayland, XCB, xkbcommon, FreeType, HarfBuzz and Fontconfig. The renderer
uses wgpu-native 29.0.1.1 and a Vulkan driver.

With Wayland headers installed, `build.sh` copies the pinned host and app
runner to a temporary workspace. Blood 0.0.23 rejects the upstream inline
assembly for library names, so the generated manifest links the libraries
explicitly. The source checkout and installed packages stay unchanged.

To separate dependency setup from offline tests, run the following from
`tools/desk` with a new workspace directory outside the source tree.

    work=$(mktemp -d)
    ./build.sh --prepare "$work/desk-work"
    (cd "$work/desk-work" && blood test desk)
    (cd "$work/desk-work" && blood build desk.main -o "$OLDPWD/desk")
    node --test cli.test.mjs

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

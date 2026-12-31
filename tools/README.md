# Blood tools

Our local coding stack, written in [Blood](https://github.com/anomalyco/blood) 0.0.23. The agent and the terminal use 0.0.26.

| Program                                | What it does                                                          | Instead of                   |
| -------------------------------------- | --------------------------------------------------------------------- | ---------------------------- |
| [code-index](code-index/README.md)     | finds code by meaning, words or exact text                            | the Rust `code-index`        |
| [blood-knowledge](knowledge/README.md) | local HTML and Markdown snapshots using Blood Web and Node 24         |                              |
| [flywheel](flywheel/README.md)         | issues, ranking, evidence gates                                       | `br`, `bv`                   |
| [checkout](checkout/README.md)         | private copies of a folder, diff, merge back                          | `ovnfs`                      |
| [agent](agent/README.md)               | a coding agent confined to a checkout (installed as `code-agent`)     | `omp`, `oc persist`          |
| [desk](desk/README.md)                 | the Company OS cockpit                                                | the Tern plugin's panels     |
| [term](term/README.md)                 | a terminal with that cockpit in it                                    | Tern, in part                |
| [keep](keep/README.md)                 | keeps the terminal's programs running with no window (part of `term`) | Tern's kept sessions         |
| [microvm](microvm/README.md)           | one command in a throwaway Linux machine                              | `vmon vmm`                   |
| [issues](issues/README.md)             | watches GitHub repositories: sorts, mends, reviews; a person posts    | `roboomp`                    |
| [durable-js](durable-js/README.md)     | checkpoint JS and TypeScript jobs and resume them in new processes    | dquickts host                |
| [abhost-client](abhost/README.md)      | send browser commands to a separately installed ABHost                | ABHost client                |
| [e2b](e2b/README.md)                   | commands in Linux sandboxes at E2B                                    | `scripts/e2b/sandbox.py run` |

    bash tools/install.sh               # build and install into ~/.local/bin
    bash tools/install.sh --old-names   # also answer to `br` and `bv`
    bash tools/install.sh --undo        # put the originals back

From a trusted shell, inspect an unfamiliar project before starting an agent.
The [Agent project report](agent/README.md#before-opening-an-unfamiliar-project)
is also available through Blood Terminal and the Issues watcher.

    code-agent project --dir /path/to/clone
    bt-project --next                    # current Blood Terminal pane
    issues project owner/name --next     # watched clone

Review the listed files, including extension dependencies and MCP commands,
before giving a process access to credentials. The Flywheel suggestion is
read-only. You decide what to run and which changes to apply.

A task from start to end:

    flywheel create "Fix the date parser" --type bug
    code-agent run --issue ID --check "npm test"
    checkout diff NAME -p
    checkout apply NAME
    flywheel close ID --reason "..."

`--issue` claims the issue before the work starts, gives its text to the agent,
and leaves a comment with what came of it. A person closes it after applying the
change. In a chat, `/flywheel` lists what is ready and `/flywheel ID` starts on
one. `issues` keeps the ledger of a watched clone when its entry has `ledger`.

The terminal is built apart, by `term/build.sh`, with its own [look](look/README.md)
(files and Git changes in a pane) and `keep`.

The other folders here are unrelated.

## Linux verification

Use a disposable Linux checkout and an unprivileged user with Blood 0.0.23,
Node 24, GNU timeout, Git 2.50+ and lsof installed. Run from the repo root.

    BLOOD_TEST_LOGS="$PWD/linux-logs" bash tools/test-linux.sh core
    BLOOD_TEST_LOGS="$PWD/linux-browser" bash tools/test-linux.sh browser
    bash tools/test-linux.sh desk code-index flywheel e2b

`core` builds and tests checkout, then builds code-index and agent, tests the
agent CLI, and finally builds and tests issues. To repeat one stage with its
dependencies use `checkout`, `agent` or `issues`. Checkout mount and networking
tests need a disposable host with FUSE 3, NFS client support, sshd, iproute2,
iptables, ping and passwordless sudo. Flywheel tests use Python 3.
Agent and issues need `/usr/bin/bwrap` with working user namespaces. The
runner checks this with a read-only sandbox before compiling the agent and
saves any failure in `agent-sandbox.log`.

Checkout's signal tests wait for both the shell and its background child to
disappear. In a disposable Linux guest, keep the guest's init process as
PID 1 or use a child-reaping init inside the test PID namespace. Using
`runuser` alone as PID 1 can leave exited children visible to the tests.
Keep the network and mount isolation in place when repeating these cases.

On disposable Linux guests such as E2B with `strace` installed, the NFS
durability test also needs permission to mount. Use the following command
only in a throwaway VM with trusted sources. It runs the Checkout options
file through passwordless sudo, checks that the traced NFS test ran and
passed, and runs every other Checkout file as the guest user.

    BLOOD_TEST_NFS_ROOT=1 bash tools/test-linux.sh checkout

`browser`, `desktop` and `extended` run the
remaining agent files individually. See [agent prerequisites](agent/README.md#tests).
For browser tests install Chromium, Xvfb and tmux. To test only the headless
extension relay alongside the CLI and Issues, run the following command.

    bash tools/test-linux.sh agent issues relay

This reuses the same binaries and requires an extension-capable Chromium.
On Debian install both `chromium` and `chromium-sandbox`.
Code index needs clang,
SQLite's headers and CLI with FTS5 contentless deletion, and the repository
Cargo.lock. The build fetches locked Blood packages and uncached grammar sources.

Run `bash tools/test-linux.sh durable-js abhost` for the runtime and browser protocol tests. The first build checks and compiles the pinned native dquickts source.

Each command gets a separate log and exit code. The default limit is 20 minutes
for the agent build and 10 minutes for other commands. Set `BLOOD_TEST_SECONDS`
to override both limits. Collect logs before discarding the machine.
Run [microVM](microvm/README.md#tests) and [terminal](term/linux-test.sh)
separately on fresh disposable hosts. Both modify system files.

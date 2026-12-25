# look

Files and Git changes in a terminal pane. Blood Terminal opens it beside a shell
with ⌘⇧F (files) and ⌘⇧G (changes); it works in any other terminal too.

    look [FOLDER]           what is in a folder
    look FILE               read a file
    look changes [FOLDER]   what has changed in its Git repository
    look find [FOLDER]      open a file by its name
    look pick [FOLDER]      choose a file whose path is typed into Blood Terminal
    look processes          what runs on this machine, the busiest first
    look board FILE         a Markdown task list as cards
    look db FILE            an SQLite database, through `sqlite3`

Arrows, Page Up and Down, the wheel, a click to choose and a second to open. The
line at the bottom names the other keys: `e` opens your editor (`VISUAL`,
`EDITOR`, else `vi`), `/` finds and `n` finds the next (in a folder, `t` narrows the list to the names
that have what you type; `t` and Enter with nothing shows all again), `.` shows hidden files,
`g` goes from a folder to its changes, `q` quits.

In the changes, `s` stages or unstages the chosen file, `c` runs `git commit` as
you would, with your editor and the project's hooks, `l` shows the last 200
commits as a graph, and `b` the branches: Enter switches, `a` makes a new one.
Lists are read again every two seconds, so what an agent does shows up.

In the changes of a file, `space` marks lines and `s` stages (or unstages) the
marked ones, or the whole hunk under the cursor when none is marked. `x`
discards a file or those lines, only after you answer `y`. `u` takes back the
last of these changes and `U` makes it again, for as long as `look` stays open.

`look FILE:LINE` opens the file at that line.

Opened by Blood Terminal with no folder, the first list follows the folder of the
pane you work in; `P` pins it.

In a folder, files that Git sees as changed say so. `N` makes a folder, `r`
renames or moves, `o` sorts by name, newest or largest, `f` finds a file by
letters of its path, and `F` searches the lines under the folder (`PATTERN --
*.js` keeps to such names); `R` then replaces in the files found, writing the
new text as it is. `L` changes line endings and `E` turns UTF-16 or Latin-1 into
UTF-8. `u` takes each of these back.

`space` marks lines of a file or a change and `a` hands them, with their path,
line numbers and your note, to the agent's prompt (inside Blood Terminal). On a
commit, `a` asks the agent to explain it.

In the changes, `M` commits with a message the agent writes, which you edit
first; `z` stashes; `d` opens `git difftool`; `h` shows the pull requests, issues
and Actions runs that `gh` tells of, where `c` comments, `m` merges and `r` runs
again. In the log, `z` takes the last commit back and keeps its changes. In the
branches, `d` deletes one and `v` reviews what HEAD has against it: `v` there
marks a file read until it changes. With `LOOK_AUTO_FETCH=SECONDS` it fetches
and moves the default branch up where that loses nothing.

A file of JSON lines (`.jsonl`) lists its records; Enter shows one and `:` puts
a `jq` filter to the file. In a database, `:` runs the SQL you write.

`o` also has your own order, where `J` and `K` move a name (kept in
`~/.look-order`). In a replacement `$1` to `$9` are what the pattern caught.

On a pull request, `d` shows its diff. `C` keeps a comment on the marked lines
and `A` sends all the comments to the agent. In the changes, `S` stages the files
the agent says fit your description, and `G` shows Git's signing, SSH and diff
tool settings; Enter changes one.

On records, `t` lists the key paths and `w` changes a record with a `jq`
expression. On a table, `w` sets one cell (`ROWID column=value`) and `p` plots
the last column as bars.

`look cards waiting|all|parked|agents` shows panes of Blood Terminal as cards:
Enter answers a waiting one, brings a parked one back or goes to it.

It shows text without colors for the language, up to 8 MB. What a file or
its name holds cannot steer the terminal, and showing a change starts no program
that the repository names, such as an external diff.

    (cd ../keep && blood build -o keep)
    blood test && blood build -o look && node --test

The tests run it in a real terminal through [`keep`](../keep/README.md).

## The editor

`look edit FILE[:LINE]`, and `e` in the viewer when neither `VISUAL` nor `EDITOR`
is set.

| Key                  | What it does                                                                 |
| -------------------- | ---------------------------------------------------------------------------- |
| ^S, ^Z, ^Y, ^Q       | save, undo, redo, quit                                                       |
| ^D                   | one more cursor at the next place this word stands                           |
| alt-j, alt-k         | one more cursor below or above; esc keeps one                                |
| ^T                   | fold or unfold the deeper lines below                                        |
| ^_ (ctrl-/) or alt-c | comment or uncomment                                                         |
| ^F, ^G               | find, go to a line                                                           |
| ^N                   | complete: the language server, note names after `[[`, else words of the text |
| alt-d or F12         | follow a `[[link]]` or go to the definition; alt-b comes back                |
| alt-r or F2, alt-a   | rename everywhere, what the server offers                                    |
| alt-m                | Markdown formatted (on for `.md`; the line with the cursor is as written)    |
| alt-s                | auto-save on or off, kept for next time                                      |

A quit saves nothing and loses nothing: unsaved text is kept in
`~/.local/state/look/drafts` and comes back when the file is opened again.

Colors come from `.sublime-syntax` files: built-in ones for Rust, Blood, Python,
JavaScript and TypeScript, shell, C-like languages, data files and Markdown, and
yours in `~/.config/look/syntaxes`. Read are `variables`, `contexts`, `match`,
`scope`, `captures`, `push`, `set`, `pop`, `include` and `meta_scope`; `embed`,
`branch_point` and `extends` are not. `look highlight FILE` prints a file colored.

The language server for a file name ending is set in `~/.config/look/languages`,
one `ending = command` per line; without it rust-analyzer, pylsp, gopls,
typescript-language-server, clangd or bls is tried. Diagnostics are not shown.

`look note new`, `look note session NAME` and `look note block ID` open Markdown
notes in `~/.local/share/look/notes`.

## Pictures, PDFs, video and sound

`look FILE` (or Enter on it) shows a picture, a PDF page or a video's first frame
with the kitty graphics protocol; ←→ turn PDF pages, `o` opens the file in its
usual program, and space plays sound or video there. PNG is shown as it is. For
the rest the system's tools make the picture: `sips` and `qlmanage` on macOS,
ImageMagick, `pdftoppm` and `ffmpeg` elsewhere. Turning pages needs `pdftoppm`.
Video is not played inside the pane.

## Native chat

`look chat [AGENT]` talks to an agent over the Agent Client Protocol: `code`
(ours), `claude`, `codex`, `copilot`, `agy`, `vibe`, or your own, one
`name = command` per line in `~/.config/look/agents`. A vendor's agent needs its
own ACP program installed. MCP servers come from `~/.config/look/mcp.json`.
Messages are formatted; thoughts and tool runs fold (↑↓ then space); changes are
shown as diffs, with the files of each run under their folders; subagents have
their own cards; a number answers a question; ^C stops a turn. The line at the
top is the chat's link, which `bterm ctl open` or ⌘-click reopens. When the
agent's version changes, the chat says so with the notes it sends.

With the file `~/.config/look/native-chat`, typing `claude`, `codex`, `copilot`,
`agy`, `vibe` or `code-agent` alone in a Blood Terminal shell opens this chat.
Palette: Native Chat, Agent Inspector (context, cost, tools and subagents of
every running chat), Peek What Needs You, and Assistant, a chat whose agent is
given the terminal itself as an MCP tool (`look mcp`).

## Notebooks, profiles, screens and other machines

`look notebook FILE` (or `look FILE.ipynb`): space runs the cell, `R` all of
them, `e` edits, `a` and `m` add a code or text cell, `D` deletes, `u` takes it
back, `p` shows a cell's picture. Cells run in one kernel: a Jupyter kernel when
`jupyter_client` is installed, plain Python otherwise.

`look profile PID [SECONDS]` samples a process (`sample` on a Mac, `perf` on
Linux) and draws a flame graph; `look profile FILE` draws stacks written as
`a;b;c count`.

`look screen [HOST]` shows a screen about once a second and passes clicks and
keys to it; Ctrl-] leaves. A Mac asks for Screen Recording and Accessibility.
There is no sound.

`look remote NAME [FOLDER]` lists the files of a machine `bterm ctl remote add`
knows: `g` fetches one to Downloads, `p` puts one there.

`look assistant` lists what the coding agent asks on a timer, with who made each
entry, and what it remembers: `r` runs a schedule now, `p` pauses or resumes it,
`x` deletes a schedule or forgets a fact. The agent has no pause of its own, so a
paused schedule is removed from it and kept in `schedule-window.json` beside its
settings until resumed. A plugin's schedule, allowed with
`bterm ctl plugin schedules NAME`, shows here with the plugin's name.

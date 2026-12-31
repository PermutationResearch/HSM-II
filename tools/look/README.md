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

When Blood Terminal opens Look without a folder, the file tree follows the
focused pane in its own window. Press `P` to pin the tree to the current
folder. Press `P` again to resume following.

Press `z` on a folder to expand or collapse it in place. Reopening a branch
restores its expanded folders. Press `Z` to collapse the entire tree. Enter
still opens the selected file or folder on its own page. In manual order,
`J` and `K` move an entry among its siblings.

In a folder, files that Git sees as changed say so. `N` makes a folder, `r`
renames or moves, `o` sorts by name, newest or largest, `f` finds a file by
letters of its path. `L` changes line endings and `E` turns UTF-16 or Latin-1 into
UTF-8. `u` takes each of these back.

Press `F` to search under the folder with a regular expression. Add a glob
such as `apple -- *.js` to limit the search to matching names. Results appear
as they arrive. Enter opens a match while the search continues. Go back from
the results to cancel. Look displays up to 500 matches and stops after a
minute. When the search finishes, press `R` to replace matches in the files
shown. Use `$1` through `$9` for capture groups and `u` to undo the change.

`space` marks lines of a file or a change and `a` hands them, with their path,
line numbers and your note, to the agent's prompt (inside Blood Terminal). On a
commit, `a` asks the agent to explain it.

In the changes, `M` commits with a message the agent writes, which you edit
first; `z` stashes; `d` opens `git difftool`; `h` shows the pull requests, issues
and Actions runs that `gh` tells of. On one of them, `m` lists what can be done:
approve or ask for changes, merge (squash, rebase, merge commit or auto-merge),
ready or draft, close and reopen, edit title, labels, assignees and reviewers,
check out in a new tab; on a run, run again or cancel. Merging, closing,
approving and running ask first. In the log, `z` takes the last commit back and keeps its changes. In the
branches, `d` deletes one and `v` reviews what HEAD has against it: `v` there
marks a file read until it changes. With `LOOK_AUTO_FETCH=SECONDS` it fetches
and moves the default branch up where that loses nothing.

While reading a commit, pull request diff or branch comparison, press `V`
for the changed files. Enter jumps to the chosen file. Use `[` and `]` to
move between files without returning to the list. For commits and pull
requests the picker jumps within the open diff, keeping your marked lines
and review comments.

A file of JSON lines (`.jsonl`) lists its records; Enter shows one and `:`
filters them: words found in a key or a value, `.level=error` or
`.status="404"` for one field, or `jq:` and a query (a query that starts with
`select(` needs no `jq:`). The query only selects values that are there; `w`
changes a selected one. To transform them, run `jq` in a terminal. In a database, `:` runs the SQL you write.

`o` orders by name, date modified, size, by hand or date created, and `v` turns
it around.

`o` also has your own order, where `J` and `K` move a name (kept in
`~/.look-order`). In a replacement `$1` to `$9` are what the pattern caught.

On a pull request, `d` shows its diff. `C` keeps a comment on the marked lines
of a file, a change, a commit or that diff, or on a whole changed file from the
list; `O` lists the comments, where `w` rewords one and `d` deletes it, and `A`
sends them all to the agent. They are kept in the repository's Git directory,
show beside their lines, follow them when the file changes, and are marked
outdated when the line is gone. In the changes, `S` stages the files
the agent says fit your description, and `G` shows Git's signing, SSH and diff
tool settings; Enter changes one.

On records, `t` lists the key paths and `w` changes a record with a `jq`
expression. On a table, `w` sets one cell (`ROWID column=value`) and `p` plots
the last column as bars.

`look cards waiting|all|parked|agents` shows panes of Blood Terminal as cards.
The waiting list and overview include focused panes across windows and omit
the pane showing the cards. Enter answers a waiting one, brings a parked one
back or goes to it. Parked ones stand under what they need, and Backspace
closes one after asking.

The viewer highlights source files and reads up to 8 MB. What a file or
its name holds cannot steer the terminal, and showing a change starts no program
that the repository names, such as an external diff.

Build from the terminal workspace so the editor can use the pinned regular
expression library. Run these commands in `tools/look` on macOS.

    bash ../term/build.sh --test
    work=${HSM_TERM_WORK:-../term/build}
    KEEP_BIN="$work/keep/keep" LOOK_BIN="$work/look/look" node --test look.test.mjs

The tests run in a real terminal through [`keep`](../keep/README.md). They use
Core Image on macOS or `zbarimg` on Linux to read pairing codes. Set
`LOOK_JUPYTER_PYTHON` to a Python with `jupyter_client` and `ipykernel` to run
the optional Jupyter test.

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
| alt-t, alt-f         | go to the type definition, list the references                               |
| alt-m                | Markdown formatted (on for `.md`; the line with the cursor is as written)    |
| alt-s                | auto-save on or off, kept for next time                                      |
| alt-w, alt-v         | save under another name, revert to saved                                     |
| alt-z                | wrap long lines; up and down still move by whole lines                       |
| Alt+F5, Alt+Shift+F5 | next and previous change since the last commit                               |
| alt-e, alt-l         | read with another encoding (UTF-8, UTF-16, Latin-1), convert line endings    |

A file that is not UTF-8 opens as UTF-16 (marked at its start) or Latin-1 and is
saved the same way. A file another program changed is not saved over: auto-save
leaves it, and ^S asks to be pressed again.

A quit saves nothing and loses nothing: unsaved text is kept in
`~/.local/state/look/drafts` and comes back when the file is opened again.

Run `look syntaxes` to create and open `~/.config/look/syntaxes`. A
`.sublime-syntax` file there colors matching files, both sides of a diff and
Markdown code fences. For example, save this as `zed.sublime-syntax` to color
`widget` in `.zed` files and fences labeled `Zed` or `zed`.

```yaml
name: Zed
file_extensions: [zed]
contexts:
  main:
    - match: '\bwidget\b'
      scope: keyword.control
```

The longest ending wins, so `blade.php` takes precedence over `php`. Matching
a built-in name such as `Rust` replaces its rules even for its original file
endings. A bterm plugin can list grammar files or folders inside its package in
the top-level `syntaxes` array of `plugin.toml`. Look loads plugins by ID and
folders by filename. Later definitions win, with your own folder last.

Open pages and the editor pick up changes on a half-second idle check. Failed
patterns and grammars without a name or main context are skipped and listed in
`~/.local/state/look/syntaxes.log` (under `XDG_STATE_HOME` when set).
`look highlight FILE` prints a file colored. The reader and diff views keep
syntax state as you scroll. A jump through a long file processes up to 128
lines at a time, yielding sooner once a line takes the batch to 32 KiB.
Redrawing the same rows reuses their colors. Look reads `variables`, `contexts`, `match`, `scope`, `captures`,
`push`, `set`, `pop`, `include` and `meta_scope`. Use `extends: Packages/Base/Base.sublime-syntax`
to inherit a grammar by filename from the registered files or built-ins.
Child variables override inherited patterns. Matching contexts replace the
parent context unless they use `meta_prepend: true` or `meta_append: true`.
A missing parent or chain deeper than 16 levels invalidates the child.
For multiple parents, give `extends` a list of grammar paths. Look processes
them in order, loads the shared base once and lets the last definition of a
variable win. Unrelated bases and conflicting syntax versions are rejected.
An `embed` can name a local context, a registered grammar file or a
`scope:source.language` target. The host's `escape` ends the guest even
inside a nested context. `embed_scope` supplies its default color and
`escape_captures` colors the closing delimiter. Escape patterns can refer
to opening captures with `\1` through `\9`.

Use `branch_point` and an ordered `branch` list to try alternative contexts.
A matching `fail` discards that trial's stack and colors and retries the
next alternative. Look checks up to 128 following lines and eight nested
trials. The old and new sides of a diff are evaluated independently.

The language server for a file name ending is set in `~/.config/look/languages`,
one `ending = command` per line; without it rust-analyzer, pylsp, gopls,
typescript-language-server, clangd or bls is tried. Diagnostics are not shown.

`look note new`, `look note session NAME` and `look note block ID` open Markdown
notes in `~/.local/share/look/notes`.

## Pictures, PDFs, video and sound

`look FILE` (or Enter on it) shows a picture, a PDF page or a video's first
frame with the Kitty graphics protocol. ←→ turn PDF pages and `o` opens the file
in its usual program. Look displays PNG directly and uses `sips`, `qlmanage`,
ImageMagick, `pdftoppm` or `ffmpeg` for other formats. Turning pages needs
`pdftoppm`.

Space plays video or audio in the same pane when `mpv` is installed. During
playback, Space pauses, ←→ seek and `q` returns to the preview. Look selects
mpv's [Kitty or true-color terminal output](https://mpv.io/manual/stable/#video-output-drivers)
for video. Without a supported player it uses a browser pane in Blood Terminal
or the system player elsewhere. Set `LOOK_PLAYER` to choose another player.

## Workplane

Run `look workplane [AGENT]` to arrange independent ACP chats on a single
canvas. The agent defaults to `code`. The same named commands and MCP settings
as native chat apply to every sheet. To use omp here, configure an ACP adapter
in `~/.config/look/agents`. The standalone omp CLI requires `look chat omp`.

- Press `N` to draft a sheet beside the selected one, or double-click empty
  space to pick its position. Enter with a nonempty prompt starts a new
  agent in the current directory. Esc discards the draft.
- Pan with the arrow keys, scroll wheel, or a drag on empty space. Zoom with
  `+` and `-` or Ctrl-scroll. Press `0` to fit the sheets or `1` for 100%.
- Drop a title in the middle of a second sheet to exchange their positions and sizes.
  Drop near an edge to place the dragged sheet alongside it.
- Press P to pin the selected sheet while working on another. Each press moves
  the preview to the next corner and the fifth hides it. S toggles read-only
  sheets for the selected chat's subagents.
- Drag a title to move a sheet. Drag its right edge, bottom edge or lower
  right corner to resize. Double-click a title to center it.
- Tab cycles sheets. Each one shows the current turn's elapsed time, recent
  output, tool count and status. Open the selected chat with Enter or click
  its body. Answer a permission request with its number, inspect diffs, send
  follow-ups or cancel a turn with Ctrl-C. Esc returns to the canvas.
  Other chats keep running. The terminal stays blocked while any sheet
  needs a decision.
- `X` then `y` stops the selected agent and removes its sheet. `Q` then
  `y` stops all remaining agents and exits. Layouts are in memory only.

## Native chat

`look chat [AGENT]` talks to an agent over the Agent Client Protocol: `code`
(ours), `claude`, `codex`, `copilot`, `agy`, `vibe`, or your own, one
`name = command` per line in `~/.config/look/agents`. A vendor's agent needs its
own ACP program installed. MCP servers come from `~/.config/look/mcp.json`.
alt-w puts each run's work under one `Worked for` head, a line a step, and alt-t
shows thoughts in full; both are kept.
Messages are formatted; thoughts and tool runs fold (↑↓ then space); changes are
shown as diffs, with the files of each run under their folders; subagents have
their own cards; a number answers a question; ^C stops a turn. The line at the
top is the chat's link, which `bterm ctl open` or ⌘-click reopens. When the
agent's version changes, the chat says so with the notes it sends.

Press alt-l in an ACP chat to copy its link using OSC 52 in terminals that
allow clipboard writes. `look chat-link AGENT ID` prints a link for a script.
Open it with `look chat-link URL`. Inside Blood Terminal this focuses the
running chat by its Keep handle, even after a move. A closed chat resumes
through the agent's session loader.

`look roam [NAME]` opens [Pi Roam with Blood Agent](../roam/README.md). Use Ctrl-L between turns for another model or `look chat-link bterm://chat/roam-agent/NAME` to reopen a saved profile.

`look chat roam --load PROFILE` follows a [Pi Roam conversation](../roam/README.md).
Open the same pane with `look chat-link bterm://chat/roam/PROFILE`. Only the
profile name travels in the link. Use Tab to target the agent or people,
Ctrl-T for shared terminals, Ctrl-G for requests and Ctrl-Q to detach.
For a Blood-owned conversation, use `look chat roam-local --load ID` or
`bterm://chat/roam-local/ID`. This launches Blood Agent on the pane's TTY.

`look chat omp` starts an installed omp with a fresh `--session-id` and prints
its link. `look chat omp --load ID` resumes it with `omp --resume ID`. An
explicit omp ACP command in the agents file takes precedence. Tern documents
the `tern://omp?…` scheme without specifying the query key. Look emits
`tern://omp?session=ID` and accepts `sessionId` or `id` as aliases, as well
as `bterm://chat/omp/ID`. Links take a single ID. Agent names and IDs may
contain ASCII letters, digits, underscores, dots and hyphens and must start
with a letter, digit or underscore.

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

`look screen [--view-only] [HOST]` shows a local or SSH display about once a
second. Ctrl-G toggles between viewing and controlling. In view-only mode
Look forwards neither clicks nor keyboard input. Ctrl-] leaves the block.
On macOS, Screen Recording and Accessibility permissions allow capture,
left clicks and keys. X11 uses ImageMagick `import` and `xdotool` and also
supports middle and right clicks and vertical scrolling. Keyboard translation
follows the displayed machine, including Home, End and Ctrl+Left/Right.
Ctrl-Z cycles through centered zoom levels from 100% to 400%. Ctrl-P toggles
pointer motion while controlling the screen. On macOS motion needs cliclick.
Switching to view-only releases the pointer. List displays with
`look screen --list-displays [HOST]`. The optional `LOOK_DISPLAYS` program
receives the host as its only argument.
Ctrl-S toggles remote sound, initially off. It uses `parec` on the remote host
and `aplay` or `ffplay` locally.

`look remote NAME [FOLDER]` lists the files of a machine `bterm ctl remote add`
knows: `g` fetches one to Downloads, `p` puts one there.

`look carly ctl VERB [ARGS]` sends supported window actions to `bterm`.
`look carly remember TOPIC FACT` appends a line to the assistant's memory.
Use `look carly recall TOPIC` to print that file. For voice input,
`look carly dictate` runs the operator's `LOOK_VOICE_RECORD` and
`LOOK_VOICE_TRANSCRIBE` shell commands in order. Both receive the same
temporary WAV path in `$1`. The transcript goes to standard output.

`look assistant` lists what the coding agent asks on a timer, with who made each
entry, and what it remembers: `r` runs a schedule now, `p` pauses or resumes it,
`x` deletes a schedule or forgets a fact. The agent has no pause of its own, so a
paused schedule is removed from it and kept in `schedule-window.json` beside its
settings until resumed. A plugin's schedule, allowed with
`bterm ctl plugin schedules NAME`, shows here with the plugin's name.

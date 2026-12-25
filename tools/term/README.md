# term

Blood Terminal with the Company OS cockpit beside its panes, in one Mac app. It
is `bterm`, the terminal that comes with Blood (MIT), plus the changes in
`desk.patch` and the panel of [`tools/desk`](../desk/README.md).

    tools/term/build.sh             # build "Blood Terminal.app" in tools/term/build
    tools/term/build.sh --test      # and run bterm's and our tests
    tools/term/build.sh --install   # and put it in ~/Applications

It takes `bterm` from a clone of github.com/anomalyco/blood in
`~/hsm-stack/blood-src` (or `BLOOD_SRC`), at the commit named in the script.
`HSM_TERM_WORK` puts the build elsewhere, such as on another disk.

## What we changed

- The panel: ⌘⇧O or the button at the top right shows and hides it. A row is
  chosen with one click and opened with a second. A command it starts gets a tab
  of its own, which stays open afterwards. Esc gives the keyboard back to the
  terminal.
- A browser takes the panel's place with ⌘⇧B or the globe at the top right, for
  the page you are building or its docs. A bare port such as `3000` opens that
  port of this Mac. ⌘L goes to the address, ⌘[ and ⌘] back and forward, ⌘R loads
  again, ⌘W closes it, and Esc gives the keyboard back to the terminal. It opens
  web pages only, downloads nothing, gives no page the camera or microphone, and
  sends nothing you type to a search engine ([`web`](web/web.m)).
- ⌘⇧F opens the files of the terminal's folder in a pane beside it, and ⌘⇧G its
  Git changes, to read, stage and commit: [`look`](../look/README.md).
- The look: panes are rounded with space around them, the one with the keyboard
  has a blue edge, and tabs are as wide as their names.
- A tab shows how its programs are doing, when they say so in the
  [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)
  (OSC 7501), as omp and `code-agent` do: blue works, amber needs you, green is
  done, red stopped. Out of sight, the last three also come as a Mac
  notification. The reader is `status.blood` in [`tools/keep`](../keep/README.md).
- Programs outlive the window: [`keep`](../keep/README.md) runs them. Closing a
  pane or tab ends its program; closing the window or quitting does not. The
  quick terminal still ends its program.
- The next start shows the same windows, tabs and splits, with their names and
  sizes, and each pane shows the program it showed. A program that ended, say
  because the Mac restarted, gives a new shell in the same folder.
- ⌥⇧⌘T reopens the tab or window closed last. The programs of a closed tab have
  ended, so it comes back with new shells in the same folders.
- Sessions are sets of tabs under a name. ⇧⌘N starts one; the command list
  switches, renames and locks them. The session you leave is written down and its
  programs run on. A locked session cannot be closed.
- Tabs are reordered by dragging them along the bar. A pane is moved by dragging
  it with ⌘⌥: onto the middle of another the two change places, near an edge it
  goes to that side, and onto the bar it gets a tab of its own. ⌥⇧⌘ with an arrow
  swaps it with its neighbour.
- Files dragged from the Finder onto a pane put their paths at its prompt.
- ⌘⇞ ⌘⇟ ⌘↖ ⌘↘ scroll by a page and to either end. ⌘← ⌘→ ⌘⌫ go to the
  start and end of a line and delete back to its start.
- Where the shell marks its commands, the command list copies the last command or
  its output, or those at the top of the view once you have scrolled back. It also
  pastes the selection, opens all the pane holds in your editor, and sizes a pane
  to a third, a half or two thirds. `bterm ctl` reads the same with `text`,
  `view`, `command` and `output`, and `whoami` names the pane a shell is in.
- The command list also goes to any pane of another window or session: type part
  of its folder, title, tab or session, or `running`. `bterm ctl find` does the
  same.
- A shortcut may be several presses in a row, written `ctrl+b>c`. The palette's
  "Record a Shortcut" takes an action's name, then the presses, then Enter.
  `bterm ctl bind KEYS ACTION` and `unbind KEYS` do the same.
  A modifier tapped alone counts, written `tap:cmd`, so `tap:cmd>tap:cmd` is
  Cmd twice.
- `tabs = "side"` puts the tabs down the left, with every session's tabs, and
  under a tab's name what an agent in it says it is doing
  (`agent_activity = false` hides that). The palette has "Toggle Tab
  Orientation" and "Show or Hide Sidebar". The wheel over the list steps through
  tabs; `side_numbers = true` numbers them through every session, and
  `side_auto_hide = true` leaves a strip that opens while the pointer is on it.
- `cursor_style = "block"`, `"bar"` or `"underline"` sets the cursor's shape for
  new panes; a program may still change it.
- The shortcuts are Tern's unless you say otherwise: ⌘K the command list, ⇧⌘K
  clear, ⌥⌘W close the tab, ⌃⌘B type in all panes, ⌃⌘= even out, and the rest as
  Tern's settings guide lists them (`BT_TERN_KEYS` in `bt_keys.blood`).
  `key_preset = "ghostty"` keeps the earlier keys, which also stay for a settings
  file with `[keys]` of its own and no preset named. `"tmux"`, `"kitty"` and
  `"cmux"` lay that terminal's usual keys over those. Your own `[keys]` win.
- A theme of your own is a Ghostty or Alacritty colour file, or a CSS file that
  sets `--tv-bg`, `--tv-fg`, `--tv-cur` and `--ansi0` to `--ansi15` (with
  `@import "name";` of a built-in theme to start from; other CSS has no effect), in the `themes`
  folder beside the settings. `bterm ctl theme import SOURCE` takes a file, a
  web address, a GitHub file page or a terminalcolors.com theme page.
  `theme list` and `theme set NAME` choose.
- `bterm ctl set KEY VALUE` changes a setting and it applies at once.
- `bterm ctl send-pane PANE session NAME` or `window N` takes a pane to another
  session or window while its program runs on; `bterm ctl inspect` lists every
  pane, those of sessions not shown too.
- `new_tabs_in_home = true` in the settings file starts new tabs and splits in
  your home folder.
- Scripts and agents tell the running app what to do with `bterm ctl`: list,
  open, split, focus, name, move and close tabs and panes, open `FILE:LINE` in
  your editor, and answer the pane that needs you. `bterm ctl --help` lists it
  all. The program is in the app at `Contents/MacOS/bterm`.
- The command list (⌘K or ⇧⌘P, or the magnifying glass) starts with the other tabs,
  those that need you first, with what their program said. ⇧⌘U goes straight to
  the next one that waits, stopped or is done.
- "Rename Tab" and "Type in All Panes" are in that list. With the second, every
  terminal in view in the tab has the blue edge and gets what you type: not the
  panes a zoom hides, not viewers or agent chats. Another tab in front ends it.
- Helpers such as VoiceOver can press the buttons, which `bterm` ignored.
- Started from the Finder, it opens in the home folder.
- The panel reads Company OS every five minutes only while its window has the
  keyboard. A window opened in the background does not pretend to have it.
- "New Block" (`bterm ctl new-block`) splits the largest pane along its longer
  side. "Restart Shell" puts a new shell in the same place and folder. "Keep
  Pane When Its Program Ends" leaves the pane up after `exit`.
- "Park Pane" sets a pane aside while its program runs on, also over a restart
  of the app; "Unpark Last Parked Pane" brings one back. `bterm ctl parked`
  lists them, those that need you first, and `unpark NAME` picks one.
- "Go to Directory…" and `bterm ctl cd FOLDER` take a shell to a folder.
- `bterm ctl process` lists the processes of a pane, `clients` what `keep` runs,
  `events` says each change among the panes as a line, `restart-app` starts the
  app again, and `quit --end-programs` ends every program on the way out.
- "New Agent Chat", "Agent Jobs", "Agent Chats So Far", "Agent Usage Limits"
  and "Ask the Agent…" open `code-agent` (or `CODE_AGENT_BIN`) in a new pane.
  "Send Selection to Agent" (or the last command and its output) puts the text
  in the agent's prompt, unsent; `bterm ctl to-agent TEXT` does the same.
- "Notification Center" and `bterm ctl notices` keep what programs asked of you,
  grouped by tab, while the app runs.
- Files dropped above the panes open in `look`; on a pane their paths are typed.
- "Open File by Name…" and "Task Manager" are `look`; `bterm ctl look …` opens
  any of its pages.
- Settings: `shell = "/bin/bash"` for new panes (empty: `$SHELL`),
  `scroll_speed = 1` to `10`.
- A click opens a link; `link_click = "cmd"` asks for Cmd (Ctrl elsewhere),
  which always opens one. Programs that read the mouse get the plain click. A
  file path opens in `look` at its line; `file_links = "reveal"` shows it in the
  Finder instead.
- "Move Pane to Session…" and "Move Pane to Window…" ask for the name or number;
  "Insert Path…" picks a file and types it, quoted, at the prompt.
- "Waiting Cards", "Mission Control", "Parked Panes" and "Agent Job Cards" are
  `look cards`.
- At a zsh, bash or fish prompt, `? how do I …` asks the agent. A command its
  answer ends with waits on the line: Enter runs it, or change it first. bash
  older than 4 (the one macOS ships) only prints it.
- A click on a file in a pane shows it over the tab's panes until Esc.
  `glimpse = false` opens it beside them instead.
- `file_links = "editor"` opens a clicked path in `$EDITOR` at its line and
  column.
- "Picture in Picture" floats the pane in a small window above the others
  ("Dock Floating Pane" brings it back; corners and hide have their own entries).
  `bterm ctl pip [PANE]`, `dock`, `pip-corner`, `pip-hide`.
- "Hibernate Pane" and "Wake Pane" stop and continue the pane's programs.
- With shell integration the cursor is a bar at a zsh or bash prompt.
- `widgets = "dir branch clock load usage"` puts those lines under the side list.
- `keep_lines` (3000) is how many lines of each pane's scrollback `keep` writes
  to disk, to show again after a crash or a restart of the computer; 0 writes
  nothing and removes what is there. See "What is kept on disk" in
  [`../keep/README.md`](../keep/README.md).
- `tmux -CC` (also `tmux -CC attach`) shows each tmux window as a tab and its
  panes as panes, with what was on them. Typing goes to tmux, panes closed here
  are killed there, and Escape in the pane tmux runs in detaches. Dragging a
  divider does not resize tmux's panes.
- A pane that runs tmux has a line of the session's windows under it; a click
  shows one. `tmux_status = false` leaves it out. It needs `keep`.
- `native_prompt = true` draws the prompt in zsh, bash and fish from the parts
  in `prompt_segments` (`dir,git,status,duration,host,time`; bash has no
  duration) in the `prompt_style` `lean` or `blocks`. A change shows at the next
  prompt of shells that already run.
- `command_blocks = true` draws a line over each command of a shell that marks
  them. Point at a command's block for how it ended and how long it ran;
  scrolled into its output, that stays at the top. Click it to copy the output,
  or `⧉` beside it for the command. `bterm ctl blocks` tells the same.
- Long output folds to its first and last five rows: `Fold` on the badge of a
  command that printed more than a screen, "Fold or Unfold Long Output" in the
  command list (`bterm ctl do fold_output`), or by itself when a command ends
  with more than `fold_output` lines (0, the default, never). A click on
  "⋯ N lines" opens it, and so does finding something inside it. Copy Command
  Output and a selection dragged across a fold take the folded rows too. While
  anything is folded, pictures are not drawn in that pane, and a selected line
  is not joined to the rows it wraps onto. A resize that wraps the lines anew
  may open folds.
- What `du`, `ls -l`, `git status`, `git log --oneline` and `docker ps` printed
  is drawn as a table or with badges when the command ends; `Raw` and `Lens` on
  its badge turn it over to the text and back. A command with a pipe or a
  redirect is left alone. `command_lenses = false` turns all of them off,
  `lenses_disabled = "du git.log"` some. With shell integration, the two git
  commands run without a pager (`GIT_PAGER=cat`) so that there is output to draw.
- "Tidy Tab Title" takes a name from the agent. "New Block…" lists the kinds of
  block; bind `new_block_chooser` to a tab or split key to be asked every time.
- "Start at Login: On or Off" (`bterm ctl login-item`) writes a LaunchAgent.
- "All Settings" lists every setting in pages; Enter changes one.
- `bterm ctl closed` lists what was closed; `reopen N` brings that one back.
- Notes sent with OSC 9 or OSC 777 come as notifications when the pane is out of
  sight, and are kept in the Notification Center.
- `quote_urls = true` quotes an address pasted alone; `auto_fetch = true` lets
  the changes view fetch every five minutes.

## What Tern has and this does not

Tabs down the side, control from a phone, and plugins. The browser belongs to
the window, one each, and not to a tab or split.

## Changing it

`widget.patch` changes Blood's terminal widget (`pkg/ui/terminal`), which is
built from the same source commit as the app, under the name `tview`. It applies
only to the files it was made from, and a test says so.

Edit the sources in the build folder, then remake the patch there with
`git diff --no-index --no-prefix` against the same files as `git archive` gives
them for that commit.

## Browser panes

`bterm ctl browser open URL` puts a web page in a pane of its own, with tabs,
find, downloads, camera and microphone permissions, unpacked extensions and
separate cookie stores (`--profile NAME`, `repo` or `session`). `--no-focus`
leaves the keyboard where it is. A program drives the page with `snapshot`,
`act`, `eval`, `capture` and `pick`, reads it with `url` and `title`, and waits
for it with `wait PANE`. `bterm ctl --help` lists every word. In each shell of a
pane `HSM_BTERM` is the path of the running `bterm`.

It can also send real keys and pointer events (`key`, `mouse`), read the page's
`console` lines, `requests` and `dialogs` (`--since N` for what is new), one
request's headers and bodies (`request PANE N`: the page's `fetch` and
`XMLHttpRequest` calls, the first 3000 characters of a body; of the page itself
only what came back in the headers; images and scripts have neither), answer a
`dialog`, give files to a file field (`upload`), and save a `pdf` or a `record`ing.
`eval` waits for a promise. The page's own lines are told by a script in the page,
so a hostile page can add to them or leave some out.

`bterm ctl browser canvas FILE` is a whiteboard in such a pane.

## Other machines

`bterm ctl remote add NAME user@host` reaches a machine over ssh and keeps
programs there with `keep`; `remote open NAME` is a pane on one, which comes back
when the line drops. `bterm ctl share` serves this machine's panes to a browser,
sealed with a key that is in the address and in a code for a phone; the page
itself is not sealed, so listen beyond this machine only on a network you trust.

## Plugins

A plugin is a folder with `plugin.json` in `~/.config/bterm/plugins`. Its
programs may be in any language.

```json
{
  "commands": [{ "name": "deploy", "title": "Deploy", "run": ["./deploy.sh"], "place": "split" }],
  "lenses": [{ "pattern": "git log*", "run": ["./graph.py"] }],
  "routes": [{ "pattern": "*.csv", "run": ["./table.sh"] }],
  "layouts": [
    {
      "name": "dev",
      "steps": [
        ["split", "right"],
        ["type", "npm run dev", "--enter"]
      ]
    }
  ],
  "on_command": ["./record.sh"],
  "on_spawn": ["./wrap.sh"]
}
```

`commands` open a `split`, a `tab` or run `quiet`; they are listed under Plugin
Commands in the palette. A lens gets a command's output on its input, in a pane
of its own. A route opens the files it claims. `on_command` gets
`BTERM_COMMAND`, `BTERM_EXIT` and `BTERM_PANE`; `on_spawn` gets what a new pane
would run and may print something else. Manage them with
`bterm ctl plugin install|link|remove|list|test` and run them with
`bterm ctl plugin run NAME.COMMAND` or `plugin layout NAME.LAYOUT`. Plugins run
with your rights, without budgets, and cannot add keys or change the window's
own parts. Nothing is brought in by a project folder. `install` and `link` ask
you to type the plugin's name at a terminal, so an agent's tool call cannot do
it. This stops accidents, not a hostile program: whatever already runs as you
can write into the plugin folder itself.

## The agent's bar, and updates

A program that reports `composer` over OSC 7501 (`tools/agent` does) gets a bar
under its pane: the provider's first letter, then folder, branch, pull request and
cost as it lists them, and the model beside Send. With less room the last ones go
first. Send types Enter into the pane. `bterm ctl bar` says what it shows.

Updates are off until you name your own checkout: `bterm ctl update from FOLDER`.
`bterm ctl update` lists what the branch it follows has that you do not; `update
apply` asks for a typed yes at a terminal, fast-forwards, and builds and installs
the terminal (and `tools/agent` as `code-agent`); `update back` builds what was
there before. Nothing is checked or installed on its own.

`bterm FOLDER` starts there, and `-e COMMAND` runs a command, as `--cmd` does.

## Moving panes and tabs

Drag a tab along the bar to change its place. Drag a pane with Cmd and Option
held, or by its header once `pane_headers = true`, onto another pane: the middle
swaps them, an edge splits there, and the tab bar gives it a tab of its own.

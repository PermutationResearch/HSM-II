# term

Blood Terminal puts the Company OS cockpit beside its panes. It builds on
`bterm`, the terminal that comes with Blood (MIT), with the changes in
`desk.patch` and the panel of [`tools/desk`](../desk/README.md).

## Open the Blood port of omp

In a new integrated Bash, Zsh or Fish shell, run `bt-project` to inspect the
current folder before opening a chat. `bt-project --next` also shows the next
Flywheel issue. Both use `CODE_AGENT_BIN` or `code-agent`. Review the
[launch files](../agent/README.md#before-opening-an-unfamiliar-project)
before trusting project code. New and changed project tools and extensions
stay inactive in the native OMP view until reviewed with `/trust`.

Run `code-agent chat` with the matching [Agent](../agent/README.md) build
in a new shell. The PR preview also installs that build as `blood-agent`.
On first launch, choose an account and a default model or press Tab on
the provider screen to skip. Use `/login` to return to accounts. Click the
model name under a draft or press Option+P (Alt+P) or Ctrl+Shift+M to
switch models for this chat. The structured editor handles these shortcuts
after custom key bindings. In the model picker, Tab cycles
providers and Ctrl+T cycles reasoning effort. Press Enter to choose a model.
Press Esc to close the picker. The composer moves below the conversation
after the first message. Press Esc in the composer to keep editing inline. The `omp` command still starts upstream
omp when installed.

Scroll with the wheel, trackpad or scrollbar. The view stays on the same
message while new output arrives. Click the round down arrow beside the
scrollbar to follow the stream again. Narrow windows show **Latest** above
the composer instead. **Last prompt** goes to your newest message. **Last command** goes
to the most recent shell command or, if there was none, the last tool.
The arrow buttons step between prompts. Page Up and Page Down scroll a
page, Alt with either jumps between prompts, Ctrl+Up and Ctrl+Down scroll
a line, and Ctrl+Home and Ctrl+End go to the top and bottom.

When the provider sends visible thinking, click its header to fold or
reopen it. It opens while streaming and folds when complete unless
the imported omp settings say to keep it expanded. Hidden thinking has
only a live status indicator. Dots along the rail mark new paragraphs.
The meter above the composer uses the latest provider token count and the
selected model's context window when both are available.

Shell previews keep the command and the last ten lines
of output. Edits show change counts and line numbers when supplied in the
diff. Eval shows a five-line preview. Click **Expand**, **Show all**, or the
header chevron to read the full result supplied by the tool.
Ctrl+O expands or collapses all results. Click a relative path on a Read,
Write or Edit result to open the file without leaving the chat. The agent's visibility settings
still determine which details reach the terminal.

Click the branch under the composer to review changes in the same pane.
The **Git Changes Here** and **Files Here** shortcuts use the same review
panel in omp. On a Mac, press Option+Cmd+G or Cmd+Shift+E respectively.
Cmd+Shift+G goes to a folder and Cmd+Shift+F searches the project, as in Tern.

While a window edge is dragged, the chat wraps again, the composer stays at the
bottom and replies keep arriving. A reader who scrolled up keeps the same words
in view at every width. The chat follows new output again once its end is in
view, or after a message is sent. Cmd+Up goes to the start of the reply, then to
the one before it. Cmd+PageUp, Cmd+PageDown, Cmd+Home and Cmd+End move the chat
too. **Move Pane to Tab…** and **Close Session…** are in the command list.
On wide windows, choose **Split**, **Inline** or **File** beside the diff.
Use the **Branches** tab to inspect a branch tip. The folder under the
composer opens **Files**. Choose **Move…** there to change the agent's
working directory when idle. Browsing a project is read-only and keeps
your draft. Use Left and Right to change tabs, Up and Down to select a
row, Enter to open it, Esc to go back and Q to close the review.

Click in a draft to place the caret. In the Mac preview, right-click the
composer for **Copy Draft**, **Paste** or **Choose Model…**. Ctrl+V pastes
in the composer and keeps its normal meaning in a shell. Right-click a
tab for tab actions, or use the × on the active or hovered tab.

New or changed project MCP servers stay inactive when the native composer
opens. Use `/trust` to inspect their definitions and decide whether to run
them. Review the commands in private since they may include credentials.
Unchanged approvals and refusals are remembered.

Under **Settings → Agents**, Reader uses a centered conversation, Spine
adds a timeline, and Console uses the pane width. Choose how work and
thinking fold, show or hide the context line, and keep the home composer
expanded when focus moves away.

Reader keeps list numbers, indents wrapped lines under their parent item
and dims nested text. Click a project file written as inline code to
preview it in **Files**. Escape backs up one page. The preview checks
the resolved path against the local project. Remote panes skip this action.
The copy icon beside the turn summary copies the original Markdown.
The summary counts cached input once and shows cost when supplied.

Right-click a reply for **Copy**. Right-click empty space for pane actions.
**Zoom** and **Picture in picture** appear when the tab has a split.
**Park** leaves a kept process running. **Unpark last pane** brings it back
beside the active pane. **Record pane** writes a local recording of the
kept terminal output until you choose **Stop recording**. A shell also
offers scrollback search, opening scrollback in an editor, clearing the
local display and restarting the shell. A keeper may replay earlier
output on reconnect.

### Keep a chat running and connect a phone

In the guarded Mac preview, **Open Blood.command** uses a single private
profile across launches. The **Sessions** button in the top bar opens a
new agent tab, resumes a saved chat, switches named sessions, or detaches
the windows. **Show Files** opens the file view for the current project.
**Blood Sessions.command** lists kept programs,
opens another agent tab, reopens a closed tab, and lets you detach the
desktop. Detach leaves the programs running. Open Blood again to reattach
with the draft, cursor and conversation intact. Closing a tab can end its
program. After a reboot or an ended agent, open Blood and use **Resume last
saved chat** or type `/resume` to pick a saved conversation. Unsaved drafts
stay in the live keeper's memory and cannot survive its termination.

Choose **Pair phone** only on a trusted network. Enter the Mac's LAN address
and port, then use the link in the [iOS](../ios/README.md) or
[Android](../android/README.md) client. Access covers all programs in this
profile. Keep the sharing window open while connected. Ctrl+C stops the
listener. **Revoke device** removes access for a specific device. A bundled
keeper renders submitted chat messages and tool status for mobile clients.
Unsent editor contents stay on the desktop. Existing shell panes still
share their terminal screens.

For development, install `session/preview.sh` and `session/manage.sh` under
those two command names beside the preview app and its guarded `bin/`.
Run `KEEP_BIN=/path/to/bundled/keep node --test session/preview.test.mjs`
to check reattachment routing and phone access on loopback.

## Window controls

The first tab exposes the same controls as a second tab. Wide windows
include Split Right, Split Down and Find alongside the command palette.
Open the palette with Cmd+Shift+P on macOS or Ctrl+Shift+P on Linux.
Search by pane title, folder, session or command. Click a category or use
Tab and Shift+Tab to switch categories without losing the query. On narrow
windows the category button cycles through the same choices. Use the arrow
keys to select, Enter to open and Esc to close.

Find starts at the most recent match. Use Enter or Down to go forward,
Shift+Enter or Up to go back, Alt+C to toggle case, Ctrl+U to clear the
query and Esc to return to the shell. The matching controls appear beside
the search field as space permits.

    tools/term/build.sh             # Linux binaries or a macOS app in tools/term/build
    tools/term/build.sh --test      # run Blood tests before building
    tools/term/build.sh --install   # ~/.local/bin on Linux or ~/Applications on macOS

On Linux, the default build puts `bterm`, `look` and `keep` together in
`tools/term/build/app`. Keep them together when moving the binaries.
`INSTALL_DIR="$HOME/bin" tools/term/build.sh --install` chooses another
installation directory. Installation replaces those three names. Add that
directory to your PATH to run `bterm`. The embedded WebKit panes require macOS.
Linux screenshots and movies require a build with the Wayland, XCB, XKB,
FreeType, HarfBuzz, Fontconfig and wgpu-native v29 headers and libraries,
plus a Vulkan driver at runtime. Mesa's software driver works without a GPU.
Panel commands start in an interactive login environment for Bash, zsh and
fish, so agents and their Git subprocesses inherit the shell's PATH.

The build uses Blood 0.0.26 for the compiler, regular expressions and Linux
renderer. The terminal app, widget and VT patches target the Blood 0.0.23
source. The build script pins both commits. Keep both in the clone of
github.com/anomalyco/blood at `~/hsm-stack/blood-src` (or `BLOOD_SRC`).
For separate shallow clones, set `BLOOD_SRC` to the 0.0.26 clone and
`BLOOD_TERM_FORK_SRC` to the 0.0.23 clone.
`HSM_TERM_WORK` puts the build elsewhere, such as on another disk.

## Release a macOS build

The ordinary build uses ad hoc signing. To distribute it, first run
`tools/term/build.sh` on a Mac with Xcode, a Developer ID Application
certificate and a saved `notarytool` keychain profile. Substitute your
certificate name and profile below. This step submits the app to Apple.

    tools/term/release-macos.sh \
      --identity "Developer ID Application: Name (TEAMID)" \
      --keychain-profile "release"

The script signs a copy of the helpers and app with the hardened runtime
and secure timestamps. After Apple accepts it, the script staples and
validates the ticket, checks the signatures and Gatekeeper assessment,
then writes `Blood Terminal.zip` beside the original app in the same
build directory. Run `node --test tools/term/release.test.mjs` on Linux
or macOS to check the workflow entirely with local fixtures.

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
  has a blue edge, and the tab strip keeps the active tab in view. Use the
  arrows at either end to reach tabs that don’t fit.
- A tab shows how its programs are doing, when they say so in the
  [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status)
  (OSC 7501), as omp and `code-agent` do: blue works, amber needs you, green is
  done, red stopped. Out of sight, the last three also come as a Mac
  notification. The reader is `status.blood` in [`tools/keep`](../keep/README.md).
- Programs outlive the window: [`keep`](../keep/README.md) runs them. Closing a
  pane or tab ends its program; closing the window or quitting does not. The
  quick terminal ends its programs on close. Use **Keep Quick Terminal as a Tab**
  or `bterm ctl quick keep` to move its active tab and running programs to a
  regular window. `bterm ctl quick` toggles the quick terminal and reports
  `shown` or `hidden`.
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
  goes to that side, and onto the bar it gets a tab of its own. ⌃⇧⌘ with an arrow
  swaps it with its neighbour.
- Files dragged from the Finder onto a pane put their paths at its prompt.
- ⌘⇞ ⌘⇟ ⌘↖ ⌘↘ scroll by a page and to either end. ⌘← ⌘→ ⌘⌫ go to the
  start and end of a line and delete back to its start.
- Where the shell marks its commands, the command list copies the last command or
  its output, or those at the top of the view once you have scrolled back. It also
  pastes the selection, opens all the pane holds in your editor, and sizes a pane
  to a third, a half or two thirds. `bterm ctl` reads the same with `text`,
  `view`, `command` and `output`, and `whoami` names the pane a shell is in.
- The command list also goes to a split here or a pane in another window
  or session. Type part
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
  On macOS, ⌥⇧⌘← and ⌥⇧⌘→ move tabs. Use ⌃⇧⌘ with an arrow to move a pane.
  `key_preset = "ghostty"` keeps the earlier keys, which also stay for a settings
  file with `[keys]` of its own and no preset named. `"tmux"`, `"kitty"` and
  `"cmux"` lay that terminal's usual keys over those. Your own `[keys]` win. If you used
  the terminal before these keys came and have none of your own, a note says
  once which keys changed; click it to close it.
- A theme of your own is a Ghostty or Alacritty colour file, or a CSS file that
  sets `--tv-bg`, `--tv-fg`, `--tv-cur` and `--ansi0` to `--ansi15` (with
  `@import "name";` of a built-in theme to start from; other CSS has no effect), in the `themes`
  folder beside the settings. `bterm ctl theme import SOURCE` takes a file, a
  web address, a GitHub file page or a terminalcolors.com theme page.
  `theme list` and `theme set NAME` choose.
- `bterm ctl theme set omp` or `theme = "omp"` follows `theme.dark` in
  `~/.omp/agent/config.yml`. `omp-dark` is equivalent. Choose `omp-light`
  for `theme.light`. Choose `omp-auto` to follow macOS appearance changes.
  On Linux the same option watches `kdeglobals` for a light or dark ColorScheme
  and GTK 4 and 3 settings.ini for an explicit `gtk-application-prefer-dark-theme`.
  It starts dark and stays dark if no preference is available.
  Set `OMP_PROFILE` before launching the terminal to use
  `~/.omp/profiles/NAME/agent/` instead. Both nested and dotted keys work.
  The terminal checks for changes twice a second. To stop following, choose
  another theme. `theme = "agent"` still reads Blood Agent’s `config.json`.
  For a theme called `mine`, the dark appearance checks `dark-mine.json`
  then `mine.json` in the terminal’s `themes` folder, then in the profile’s
  `themes` folder. These files can supply terminal colours and a 16-entry
  ANSI palette, token references, hex colours and xterm indexes. Matching
  built-in names use Blood’s palette. Other names fall back to Blood Dark
  or Blood Light.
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
- The command list (⌘K, ⇧⌘P or the Command button) starts with the other tabs,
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
  lists them, those that need you first, `unpark NAME` picks one and
  `close-parked NAME` ends one.
- "Go to Directory…" and `bterm ctl cd FOLDER` take a shell to a folder.
- `bterm ctl process` lists the processes of a pane, `clients` what `keep` runs,
  `events` says each change among the panes as a line, `restart-app` starts the
  app again, and `quit --end-programs` ends every program on the way out.
- "New Agent Chat", "Agent Jobs", "Agent Chats So Far", "Agent Usage Limits"
  and "Ask the Agent…" open `code-agent` (or `CODE_AGENT_BIN`) in a new pane.
  `bterm ctl ask "What changed?"` opens a pane and leaves the answer there.
  "Send Selection to Agent" (or the last command and its output) puts the text
  in the agent's prompt, unsent; `bterm ctl to-agent TEXT` does the same.
- `bterm ctl open 'tern://omp?session=ID'` and `bterm://chat/AGENT/ID`
  route to Look's chat handler. Use **Copy Chat Link** (⌥⇧⌘C on Mac or
  Ctrl+Alt+Shift+C on Linux) for the active chat. `bterm ctl copy-link`
  prints the URL and copies it when running with a display.
  The terminal accepts identifiers containing
  ASCII letters, digits, underscores, periods and hyphens, with no leading
  period or hyphen. Links cannot supply a path or extra arguments.
- An agent in another tab that starts waiting comes to the middle of the window,
  over the dimmed tab, with the keys; once it no longer waits it is back in its
  tab. Click the strip above it or press Cmd+Shift+U (Ctrl+Alt+U on Linux)
  to cycle through the waiting panes in this window, oldest question first.
  Esc puts off one question. Clicking the dimmed area puts off the whole stack.
  `bterm ctl peek [next|previous]` also cycles and prints the pane ID.
  `bterm ctl answer TEXT` replies to the question in the middle.
  Automatic peeking pauses while you type. With `bring_waiting = false`
  you can still peek manually, including at questions you put off earlier.
- A command that fails in a pane out of sight stays as a card at the top right,
  with how long ago, until that pane runs another command. A click goes to the
  pane, × closes the card. `bterm ctl cards` lists them.
- "Notification Center" and `bterm ctl notices` keep what programs asked of you,
  grouped by tab, while the app runs.
- Files dropped above the panes open in `look`; on a pane their paths are typed.
- "Open File by Name…" and "Task Manager" are `look`; `bterm ctl look …` opens
  any of its pages.
- Set `shell = "/bin/bash"` for new panes. An empty value uses `$SHELL`.
- `scroll_speed` multiplies wheel movement by 1 to 10. Set
  `smooth_scroll = true` to spread local scrolling over several frames in
  whole rows. Programs that request mouse reporting still receive wheel
  events directly. `scrollbar = "auto"` fades the thumb after scrolling.
  Choose `"always"` to keep it visible while the pane has scrollback or
  `"never"` to hide it and disable dragging.
- A click opens a link; `link_click = "cmd"` asks for Cmd (Ctrl elsewhere),
  which always opens one. Programs that read the mouse get the plain click. A
  file path opens in `look` at its line; `file_links = "reveal"` shows it in the
  Finder instead.
- "Move Pane to Session…" and "Move Pane to Window…" ask for the name or number;
  "Insert Path…" picks a file and types it, quoted, at the prompt.
- "Waiting Cards", "Mission Control", "Parked Panes" and "Agent Job Cards" are
  `look cards`.
- At a zsh, bash or fish prompt, `? how do I …` asks the agent. Type `?` by itself
  to enter the question at an `Ask:` prompt. A command its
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
- With `shell_integration = true`, OSC 133 prompt and input marks select a bar
  cursor. The command execution mark restores a block. Programs can change
  the shape afterward. These marks work over SSH as well as locally. Blood
  installs hooks for zsh, bash, fish and interactive PowerShell (`pwsh`) on
  Linux and macOS. The PowerShell pre-execution mark uses PSReadLine.
- `widgets = "dir branch clock load usage"` puts those lines under the side list.
- `keep_lines` sets how much scrollback Keep saves per pane for recovery after
  a crash or restart. It defaults to 3,000 lines and accepts up to 100,000.
  Set it to 0 to stop saving scrollback and remove existing copies. Alternate
  screens are excluded by default. To include them in recovery, start Keep
  with `HSM_KEEP_SAVE_ALTERNATE=1`. See "What is kept on disk" in
  [`../keep/README.md`](../keep/README.md).
- `tmux -CC` (also `tmux -CC attach`) shows each tmux window as a tab and its
  panes as panes, with what was on them. Typing goes to tmux, panes closed here
  are killed there, and Escape in the pane tmux runs in detaches. Dragging a
  divider previews the split locally and resizes the panes in tmux on release.
- A pane that runs tmux has a line of the session's windows under it; a click
  shows one. `tmux_status = false` leaves it out. It needs `keep`.
- `native_prompt = true` draws the prompt in zsh, bash and fish from the parts
  in `prompt_segments` (`dir,git,status,duration,host,time`; bash has no
  duration) in the `prompt_style` `lean` or `blocks`. A change shows at the next
  prompt of shells that already run.
- `native_completion = true` shows shell matches in a popover beside the
  cursor in new, integrated Keep shells. Tab opens it, Tab or Down selects
  the next match, Shift+Tab or Up selects the previous one, Enter inserts
  the suffix without running the command, and Escape closes the list.
  `bterm ctl completions` prints the current choices. The menu shows up to
  128 distinct prefix matches for ordinary unquoted words. It uses fish
  completions, zsh's configured completers or command and file matches, and
  Bash 4+ command, file, function and word-list completions. Older Bash
  keeps its usual Tab binding.
  When you insert the same short command-like word at least twice and it
  wins two thirds of the votes among the current matches, it moves to the
  top. Enter still inserts only the suffix. Browsing and Escape never count.
  Each window remembers up to 64 choices as digests scoped to the local
  working directory. Closing the window forgets them. Remote panes and
  panes without a known local directory keep the order from the shell.
- `command_blocks = true` draws a line over each command of a shell that marks
  them. Point at a command's block for how it ended and how long it ran;
  scrolled into its output, that stays at the top. Click it to copy the output,
  or `⧉` beside it for the command. `bterm ctl blocks` tells the same.
- Long output folds to its first and last five rows: `Fold` on the badge of a
  command that printed more than a screen, "Fold or Unfold Long Output" in the
  command list (`bterm ctl do fold_output`), or by itself when a command ends
  with more than `fold_output` lines (0, the default, never). A click on
  "⋯ N lines" opens it, and so does finding something inside it. Copy Command
  Output and a selection dragged across a fold take the folded rows too.
  Folding leaves wrapped lines intact at the boundary and keeps Kitty images
  visible. It excludes rows occupied by absolute or relative placements and
  virtual image placeholders. Images elsewhere in the pane leave folding
  available. When a resize changes the wrapping, the fold follows the original
  logical lines while both endpoints remain in scrollback.
- What `du`, `ls -l`, `git status`, `git log --oneline` and `docker ps` printed
  is drawn as a table or with badges when the command ends; `Raw` and `Lens` on
  its badge turn it over to the text and back. A command with a pipe or a
  redirect is left alone. `command_lenses = false` turns all of them off,
  `lenses_disabled = "du git.log"` some. With shell integration, the two git
  commands run without a pager (`GIT_PAGER=cat`) so that there is output to draw.
  Bash, zsh and fish also recognize plain Git aliases such as `git config alias.lg
  'log --oneline'`. Shell aliases beginning with `!`, short status formats,
  logs with patches or statistics, and individually disabled lenses keep their
  usual pager. The override lasts for one command.
- The Tern Surface Protocol (TSP) draws a document in a pane. For a static
  table or card, open a `flow` with `listen: false`, add a single `main`
  region, then close with `keep: true`. This prints its rows without sending
  anything to the shell.
- Run `bterm ctl tsp PANE listen on` only for a trusted program that reads raw
  input. Its v1 hello receives an `r` reply before DA1. A listening surface
  receives an `e` acknowledgement for each accepted frame. Use
  `bterm ctl tsp PANE listen off` to clear all surfaces and stop replies.
- An `inline` document (the default mode) covers the shell until it closes.
  Open a `screen` above it for a full-pane view. The inline document keeps
  accepting frames underneath and returns when the screen closes. A screen
  opened in the alternate buffer lasts only until the program leaves that
  buffer. A `flow` draws among shell output. Closing with `keep: true`
  retains the main inline region until the next prompt or commits a flow
  to scrollback. Closing a screen always discards it.
- Each live document supports a `main` region, a bottom `dock` and a `layer`
  drawn over the top rows. Sequence numbers start at 1 per document. Each
  `f` frame applies its operations together. They include `add`, `del`, `move`,
  `text` (append or replace), `splice` (UTF-16 offsets), `set` and `focus`.
  The earlier `u` replacement for `main` also works. Supported kinds are
  `col`, `card`, `text`, `table`, `button`, `input` and `editor`.
- Click a label with `actions.click` to send its action. Buttons default to
  `click`. The same event can be sent with `bterm ctl tsp PANE action ID ACT`.
  A program that lists `edit` in its hello receives caret clicks, Home and
  End, and replacements of selections it has set with `anchor` and `cursor`.
  Use `bterm ctl tsp PANE edit ID FROM TO TEXT` to propose a replacement
  directly. Offsets are UTF-16 code units and must fall on scalar boundaries.
  Only the program's next frame changes the field.
- An `input` holds one line. An `editor` holds up to 64 logical lines, each
  up to 256 bytes, with a 16 KiB total limit. Use `maxLines` to cap its
  height. The view follows the caret unless `followCursor` is false or
  `topline` pins a zero-based line. Set `topline` to null to release it.
- Send bodies over 65,536 bytes in consecutive chunks with the same verb
  and `c` token. Include `m=1` on every chunk except the last. A different
  message interrupts the sequence. An `f` frame can carry up to 400,000,000
  bytes after assembly. Other supported messages can carry up to 24 MiB.
- With `edit` enabled, drag within a field or hold Shift with an arrow,
  Home or End to select text. Typing or pasting proposes one replacement
  for the selected range. Scroll the wheel over a capped editor to move
  through its lines, then keep scrolling at the edge to move the document.
- A `text` node accepts `spans` with plain strings and styled runs such as
  `{"t":"Passed","s":"strong success"}`. The terminal maps emphasis,
  strikeout, dimming and status colors to its active palette.
- Each document holds up to 96 nodes and 64 visible rows. Frames are limited
  to 32 operations. Layout uses grid cells. CSS, soft wrapping in editors
  and persistent document scroll anchors are unsupported.
- "Tidy Tab Title" takes a name from the agent. "New Block…" lists the kinds of
  block; bind `new_block_chooser` to a tab or split key to be asked every time.
- "Start at Login: On or Off" (`bterm ctl login-item`) writes a LaunchAgent.
- "All Settings" lists settings by page. Enter changes one.
  `bterm ctl settings catalog [KEY]` prints keys, pages, types and defaults
  separated by tabs. `bterm ctl theme pane NAME` changes the active pane's
  colours. Use `theme pane default` to restore the window theme.
- `bterm ctl register` installs a desktop entry on Linux or registers the
  application bundle on macOS. `register windows-script` prints file association
  commands for a Windows host with `bterm.exe` on its PATH.
  From WSL with Windows interop enabled, run `bterm ctl register windows`
  to register Explorer file and folder actions, the folder background menu,
  `.bterm` files and `bterm:` chat links under the current Windows user.
  Add `--tern` only to take over `tern:` links. Keep the same distribution
  and executable path, or rerun registration after moving the program.
  Opening a selection needs a graphical session in that distribution.
- `bterm ctl browser draw FILE move X Y DX DY` moves the topmost shape at a
  point. `bterm ctl browser export-canvas FILE` writes board JSON to stdout.
- `bterm ctl plugin status` reports loads, reloads and removals detected during
  manifest refresh. `plugin supports block KIND` and `plugin supports chrome KIND`
  check the advertised plugin vocabulary.
- `bterm ctl closed` lists what was closed; `reopen N` brings that one back.
- Notes sent with OSC 9 or OSC 777 come as notifications when the pane is out of
  sight, and are kept in the Notification Center.
- `quote_urls = true` quotes an address pasted alone; `auto_fetch = true` lets
  the changes view fetch every five minutes.

`update_check = true` (off by default) asks your checkout's remote every hour
for the name of its newest commit and notes when you lack it. Nothing is
fetched or installed until you run `bterm ctl update apply` and say yes.
`bterm ctl notified` lists what was handed to the system's notifications.

Hold Space in the "Ask the Agent…" field to speak. `voice_record` is a command
that records into "$1" until it is ended (`arecord`, or `ffmpeg` on a Mac, when
empty); `voice_transcribe` is a command that prints what is said in "$1". Two
words or more are sent when you let go.

### Agent Chat in Blood Terminal

In Settings, press Command-F or Control-F to filter pages, then use the up
and down arrows to navigate. Enter saves an edited field and Escape cancels
it. Agents contains Reader, Spine and Console, the folding controls and the
context line. Click the token count above the draft to inspect usage for
the last completed reply. Missing counters are omitted. Escape closes the
details without sending the draft.

In a native Agent draft, drag or use Shift-Left and Shift-Right to select
text. On macOS, Command-A selects the draft, Command-C copies and Command-X
cuts. Copy Draft includes soft-wrapped and offscreen text when the paired
Agent supplies it. Control-V also pastes text in the native editor.

Live voice device choices and echo cancellation, noise suppression and
automatic gain are passed to newly launched panes. They affect supported
live audio clients. Dictation commands are separate.

The macOS tab menu has optional launch budgets. A vCPU choice sets parallel
job hints for Cargo, CMake, Go, OpenMP, Rayon, Accelerate, OpenBLAS and
MKL in new shells. RAM targets apply separately
to Go and Node.js processes. Existing environment variables take priority.
These budgets cannot cap aggregate usage or resize an already running job.
Both default to Off and are saved per tab.

For running local Keep panes on macOS, set a budget and choose **Apply live
limits…** in the tab menu. Confirm the warning. **Stop live limits** stops
enforcement and keeps the defaults. Only the defaults survive reopening.
The command line equivalents for the active tab are:

```sh
bterm ctl limits live 1 0     # one CPU shared across this tab, no RAM limit
bterm ctl limits              # check for Live limits active
bterm ctl limits off          # stop enforcement and clear the defaults
```

A nonzero RAM value in GiB requires `--allow-oom-kill`. **A breach can end
the largest process immediately, including the shell, and lose unsaved work.**
The bundled user-level supervisor samples the summed physical footprints
and CPU times of visible processes every 20 ms. It pauses and resumes
processes to regulate CPU. Bursts can exceed the limit between samples.
It cannot track detached processes or remote tasks. Shell job control may
notice pauses. Normal shutdown releases pauses, but forcibly killing the
supervisor can leave jobs stopped. No privileged service is installed.

To measure a built app on an idle Mac, run
`BT_TEST_LIVE_LIMITS=1 BTERM=/path/to/bterm node --test --test-name-pattern="macOS live limits" ctl.test.mjs`.
The memory test uses a temporary copy with a 32 MiB test unit. Only synthetic
workers in an isolated Keep profile run under that policy.

## Report an issue

`bterm report issue --message "Tabs disappeared" --capture-window --json`
saves a draft with a picture of Blood Terminal's own window. Use
`--screenshot PATH` instead to attach an existing image. Omit both flags
to save just the text. For a feature request or performance problem, use
`feature` or `performance` in place of `issue`. Without `--message`, pipe
up to 16 KiB of UTF-8 text into the command.

The command prints a local ID, wrapped in a JSON object with `--json`.
Read `report.md` and the optional `window.png` under
`~/.local/state/blood-terminal/reports/ID`, or `$HSM_TERM_DIR/reports/ID`.
The draft includes build and system details and the last 40 log lines when
available. Use `--no-log` to omit them. Repeat `--redact X,Y,W,H` to black
out rectangles in the copy, measured in pixels from the top left. An invalid
rectangle cancels the draft. Your source image stays untouched.

To file the reviewed Markdown as a GitHub issue, run
`bterm report submit ID --repo OWNER/REPO` and confirm at the terminal.
This uses your signed-in `gh` account. Images stay local. Remove the
relative image link from the draft or attach the redacted image yourself.
The original interactive `bterm ctl report WHAT` remains available.

## Testing the app

After `tools/term/build.sh --test`, run the shell controls and WebKit tests
from the repository root. The WebKit tests open their own terminal window.
Run these separately from the keep and look suites.

    node --test --test-concurrency=1 tools/term/*.test.mjs

For a disposable Linux machine, use `bash tools/term/linux-test.sh`. It installs
packages, installs checksum-verified wgpu-native under `/usr/local` and
replaces system header symlinks. The runner shares the macOS
build script and tests the Linux binaries installed in its workspace. On ARM64,
supply a native `$HOME/luau/luau` for the optional Luau cases. The bundled
download targets x86-64.

The remote pane test starts a loopback `sshd` as the test user. This server
must be able to allocate a pseudo-terminal for that user. If the remote
check succeeds but the prompt never appears, check the server log for
`chown(/dev/pts/...)` or login record errors. A noninteractive SSH command
can succeed on a host that refuses interactive sessions. On Debian, compare
`findmnt -n -o OPTIONS /dev/pts` with `getent group tty`. The `hsm-blood`
E2B image assigns new pseudo-terminals to that group (GID 5).

See [the Tern checklist](../parity/tern.md) for remaining differences.

## Changing it

`widget.patch` changes Blood's terminal widget (`pkg/ui/terminal`), which is
built from the same source commit as the app, under the name `tview`. It applies
only to the files it was made from, and a test says so.

Edit the sources in the build folder, then remake the patch there with
`git diff --no-index --no-prefix` against the same files as `git archive` gives
them for that commit.

## The command line, in Tern's words

- A pane is named by its number (`1.2`), `@focused`, its title or the name of a
  program it runs, as `SESSION/NAME` to look in one session. `--window W` says
  which window to check first for a bare number. A session prefix also
  applies to numbers, so `other/1` means pane 1 in the session named other.
  `--json` makes the command answer in JSON.
- In a new kept shell, `bterm ctl capture "$BTERM_PANE"` reads that pane even
  after a move. Both `BTERM_PANE` and `TERN_PANE` hold `@kept:NAME`. Commands
  that accept pane titles can use this handle while the session is shown.
  `bterm whoami` gives its current numeric address. Add `--json` for the pane
  details, including quick terminals. It uses `KEEP_NAME`, then a stable handle
  in `BTERM_PANE` or `TERN_PANE`. `TERN_EXE` points to the running terminal binary
  and `TERN_PANE_SOCKET` names the Blood control socket. `TERN_WINDOW_KEY`
  records the original window (empty for the first) even after a move.
  `TERN_IDENTITY` holds a JSON array of `{user, host}` entries from the
  inherited chain through the local shell. `whoami` appends those names and
  `whoami --json` includes them as `identity`. Processes can change their own
  environment, so use the chain for diagnostics only.
- `bterm ask TEXT` prints the answer in the current shell, even with no window open.
  `bterm ctl ask TEXT` opens the answer in a separate pane.
- `bterm reopen [KEY...] [--json]` restores windows by their saved keys.
  It starts the terminal when needed. Add `--headless` to start it without
  a display. The JSON reply includes `started` and the `reopened` keys.
  Use `""` for the first window and omit keys for all closed windows.
  `bterm ctl inspect --json` lists the keys in `windows` and `closed`.
  Launch restores up to eight windows. With more than eight, only the first
  opens and the rest stay available through `reopen`. The numbered history
  command `bterm ctl reopen N` still handles both closed tabs and windows.
- The commands `quick` and `whoami` can omit `ctl`.
  `bterm ctl idle-hibernate SECONDS` opts the running app into pausing
  unfocused agents that have only waited for you for that long: a chat of
  Blood's own with its composer open, or an agent that reports idle. A chat with
  a background job or helper, or one that asks again at times, keeps running,
  as do quiet programs that report nothing. Use **Keep Pane Awake**
  or `bterm ctl keep-awake [PANE]` to toggle an exemption. Focusing a pane, or
  typing to it from a phone or `bterm ctl`, resumes its process tree. Turning
  the feature off with `bterm ctl idle-hibernate off` resumes all such panes.
  Manual `hibernate` and `wake` remain available without this option. These
  actions pause execution and preserve scrollback, without paging memory to disk.

  Restarting a shell asks first when that ends a program, and
  `bterm ctl restart` refuses then unless it is given `--force`.

  Use `bterm restart` to relaunch with programs kept or `bterm restart --headless`
  for a windowless relaunch. **`bterm daemon stop` ends all kept programs**
  and exits the running terminal. To open a folder with a command name, give
  its path with `./` or `--dir`.

- `new session NAME`, `new tab [SESSION]` and `split PANE right|down` take
  `--cwd DIR`, `--keep-open`, `--end-on-success` and `-- PROGRAM`. Their pane
  closes when the program succeeds, unless kept open; `new-tab -- PROGRAM` and
  `split right -- PROGRAM` leave a shell behind it as before. The main session
  stays, so `--end-on-success` is refused there.
- `wait PANE` ends with the program's status, or 124 after `--timeout SECONDS`.
  `--until prompt` needs a shell that marks its prompts; `--until idle=MS` needs
  a program `keep` holds.
- `capture PANE` prints the screen, with `--scrollback` all that is held, as
  text, `--ansi` or `--html`. `send PANE` types `keys`, `text`, a `paste` or
  `mouse press|release|move COL ROW`, the last only to a program that asks.
- `events` prints plain lines; with `--json` or `--filter opened,closed` JSON
  lines.
- `open` takes several `PATH:LINE:COL`, `--split right|down`, `--tab`,
  `--preview` (one pane for looking, and the keyboard stays) and `--wait`, which
  ends with 1 when an editor ended badly. Your editor does the editing, so only
  its exit status says that changes were thrown away (`:cq` in vim).
- `move PANE below|above|left-of|right-of PANE`, `tab N`, `new-tab` or
  `window W [--whole-tab]` moves a pane, and `keep-open PANE on|off` says whether
  it stays when its program ends.

## Browser panes

`bterm ctl browser open URL` puts a web page in a pane of its own, with tabs,
find, downloads, camera and microphone permissions, unpacked extensions and
separate cookie stores (`--profile NAME`, `repo` or `session`). Without
`--profile` a page opened by `bterm ctl browser open`, which is what an agent
calls, keeps its data in a store named `agents` and runs no extensions. It can
still drive a page you opened. `--no-focus` leaves the keyboard where it is. A
program drives the page with `snapshot`, `act`, `eval`, `capture` and `pick`,
reads it with `url` and `title`, and waits for it with `wait PANE`. `bterm ctl --help` lists every word. In each shell of a
pane `HSM_BTERM` is the path of the running `bterm`.

It can also send real keys and pointer events (`key`, `mouse`), read the page's
`console` lines, `requests` and `dialogs` (`--since N` for what is new), one
request's headers and bodies (`request PANE N`: the page's `fetch` and
`XMLHttpRequest` calls, the first 3000 characters of a body; of the page itself
only what came back in the headers; images and scripts have neither), answer a
`dialog`, give files to a file field (`upload`), and save a `pdf` or a `record`ing.
`eval` waits for a promise. The page's own lines are told by a script in the page,
so a hostile page can add to them or leave some out.

`bterm ctl browser extension add FOLDER|ZIP`, `list` and `remove PATH` manage the
unpacked extensions, on macOS 15.4 or later.

`bterm ctl browser canvas FILE` is a whiteboard in such a pane.

## Other machines

`bterm ssh [OPTIONS] HOST [COMMAND...]` runs the system SSH client with its
usual options, host-key checks and input. For a host that lacks the current
`TERM` entry, explicitly run `bterm ssh --install-terminfo HOST`. This sends
the local `infocmp -x` description through a separate SSH connection. If the
host lacks the entry, `tic` compiles it into that user's `~/.terminfo`.
Only after the check succeeds does the interactive login start. For custom
ports, identities or jump hosts, use an SSH config alias. In an integrated
Bash, zsh or fish pane the shorter `ssh --install-terminfo HOST` also works
when the shell has no existing SSH alias or function.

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
Commands in the palette. A lens gets a command's output on its input, and what it
prints is drawn over that output in the same pane; `bterm ctl do lens_raw` turns
back to the output, and `bterm ctl lens` says what is shown. More lines than the
output had end with how many are left out. A route opens the files it claims.
`on_command` gets `BTERM_COMMAND`, `BTERM_EXIT` and `BTERM_PANE`; `on_spawn` gets
what a new pane would run and may print something else. Manage them with
`bterm ctl plugin install|link|remove|list|test` and run them with
`bterm ctl plugin run NAME.COMMAND` or `plugin layout NAME.LAYOUT`. Nothing is
brought in by a project folder. `install` and `link` ask you to type the
plugin's name at a terminal, so an agent's tool call cannot do it. This stops
accidents, not a hostile program: whatever already runs as you can write into
the plugin folder itself. A plugin's `schedules` take a second yes, from
`bterm ctl plugin schedules NAME`.

### Budgets

A program run out of sight gets 2 s (a quiet command 20 s), 256 MiB for it and
all it starts, 1 MiB of output, and 600 calls a minute. Past one of these it is
ended and that hook rests 5 s, twice as long the next time up to 5 minutes;
`bterm ctl plugin budgets` and the log say which. A command or route in a pane
of its own is in sight and has no budget. These catch mistakes and are no
security boundary.

### Luau

Luau plugins require Python 3.9 or newer and `luau` on PATH
(`brew install luau` on macOS). The supervisor starts the interpreter for
each request and keeps the plugin's child processes and timers alive between
renders. The entry can use `tern.command`, `tern.lens.define` (`open`, `line`,
`finish`, `event`, `view`), `tern.block.define` (`init`, `event`, `key`, `view` or
`model`, `save`), `tern.fs`, `tern.process`, `tern.log`, `print` and `tern.ui` (`span`, `link`,
`path`, `text`, `col`, `lines`, `row`, `card`, `section`, `rule`, `badge`, `kv`,
`stats`, `meter`, `list`, `table`, `overflow`, `button`, `input`, `node`), drawn as
plain text. A generic `el` node uses its text and children. Each Luau invocation
has a two-second CPU limit, separate from the hook limits above. Time spent
waiting for input in a block does not count toward the CPU limit.

`tern.kv.get(key)` and `tern.kv.set(key, value)` read and write JSON values
in `~/.local/share/bterm/plugins/<folder>/kv.json` using Python 3. Setting a
value to `nil` removes it. A block can define `save(state)` to checkpoint its
state after each handled event. When the same pane or Keep session restarts
the block, `init(cx, args, saved)` receives the checkpoint. A standalone
invocation without a pane or Keep session uses a process-local identity.
The host renders the main, dock and layer trees as consecutive lines.
The host also exposes `tern.context`, `tern.runtime`, `tern.plugin` and
`tern.now()` (milliseconds since the Luau invocation began). Each program
started by `tern.process.run` or `tern.process.spawn` receives `TERN_PLUGIN_DATA`,
the same folder as `tern.plugin.data`.

The following helpers use Python 3 on the host for data conversion and IO.

- `tern.json` provides `encode`, `decode`, `array` and `null`. Empty arrays
  retain their type. Pass `true` as the second argument to `encode` for
  indented JSON. `tern.base64` supports standard and URL-safe data, and
  `tern.sha256(bytes)` returns a hexadecimal checksum.
- `tern.fs.read(path, max_bytes)` requires a regular file and rejects
  symlinks and oversized files when given a byte limit.
- `tern.process.run(argv, opts)` accepts `cwd`, `env`, `stdin` and `timeout_ms`.
  A timeout produces status `-1` and `timed_out = true`.
- `tern.fetch(url, opts)` sends one HTTP or HTTPS request with optional
  `method`, `headers`, `body` and `timeout_ms`. It returns the response status,
  headers, body and timeout flag. Redirects are returned to the caller.
  The buffered response body limit is 16 MiB. The timeout applies to socket
  operations. Pass `stream = function(bytes, head, cx) ... end` to receive
  chunks as they arrive. The same `head` carries status and headers. Returning
  `false` stops delivery with `error = "stopped"`. Streamed results have an
  empty body.
- `tern.timer(ms, fn)` schedules one callback, which receives a fresh window
  context in a window command. Use `timer:cancel()` to drop it. Schedule another
  timer inside the callback to repeat it.
- `tern.process.spawn(argv, opts)` starts an independent child. The returned
  handle has `pid`, `:write(bytes)`, `:close_stdin()` and `:kill(signal)`.
  Choose `"terminate"`, `"interrupt"` or `"kill"`. The `stdout` and `stderr`
  callbacks receive lines, or bytes with `split = "chunks"`. The `exit`
  callback runs after the output drains and receives `pid`, `status` and the
  last 64 KiB of stderr if no stderr callback was supplied.

For `run` and `fetch`, pass a callback or use `:next(function(result) ... end)`.
Buffered requests run synchronously. The supervisor dispatches timers, child
output and streaming responses between handlers. Commands wait for active
handles within their normal budget. Close stdin for children awaiting EOF.

The manifest may be `plugin.toml`, `plugin.json` or both. The TOML reader
recognizes `schema`, `host` (also `service`), `window`, `capabilities`, `styles`,
`[[blocks]]`, `[ui.<name>]` and `[[lenses]]`. A block opens in a pane. Click an
action in a lens or press its displayed number in a block.
Use `ui.button(label, {actions = {click = "open"}})` for a button or
`ui.input(label, {actions = {submit = "rename"}})` for a line of input in
a block. The submitted line arrives as `ev.value`.

Set `entry = "ui.luau"` in `[ui.main]` or select another bundle with
`ui = "name"` in a block declaration. A service supplies the block's model.
Without a service the UI receives `kind` and `args`. The UI returns a table
with `mount(ui, model)` and optional `update(ui, model)` and `event(ui, ev)`.
Use `ui.el`, `text`, `remove` and `bind` to build keyed text rows with click
and submit actions. Call `ui.send` from an event handler to forward an event
to the service. Bound events forward automatically without a handler.
`ui.after`, `every` and `cancel` manage timers. Removing an owner node stops
its timers. The UI can require only declared `modules` by stem and cannot call
the service's process, file or network APIs. Use `ui.menu` and `ui.confirm` to ask for
a choice, `ui.slider` for a range, and `ui.focus`, `ui.bind(key, "keydown")`, `ui.attr` and
`ui.class` to update a view.

In `[ui.main]`, set `styles = ["style.css"]` for text styling. A key
(`#button1`), class (`.accent`) or tag can set six-digit hex foreground and
background colors, bold, italic and underline. The first matching key, class
or tag supplies terminal attributes. Native window mounts and CSS layout are unavailable.
A bundle that declares
`capabilities = ["session"]` can use `ui.cap("session", "panes")` to read
the local pane list only after the user grants that capability.

Call `ui.canvas(key, items)` on an element with pixel width and height
attributes (default 320 × 160). With Python Pillow installed, the host draws
rectangles, paths, text, images and nested clip or translation groups into
a Kitty PNG. For an image named `logo`, declare `images = ["logo.png"]` in
`[ui.main]`. Give an item a `region` to offer a numbered action. Choosing it
sends a `hit` event with the region name as its value. This does not support
pointer coordinates. With a slider focused, use the arrows, Home or End.

Declare `"fs"` for file access, `"process"` for command execution and
`"network"` for `tern.fetch` in the plugin’s `capabilities`. Review them and
type `bterm ctl plugin allow NAME` at a terminal to grant them. Installation
alone grants none of these Luau capabilities. An approved process can access
the same files and network as any other command run under your account.

On each event the interpreter replays earlier requests from cached answers.
It issues a new request only when it reaches a new operation. Long-lived
blocks retain this history for their lifetime.

## Themes from CSS

A theme file may be a Tern sheet. These variables are used: `--tv-bg` or
`--bg-3`, `--tv-fg` or `--t1`, `--tv-cur`, `--tv-cur-ink`, `--tv-sel` or
`--tv-sel-a`, `--ansi0` to `--ansi15`, `--accent`, `--ok`, `--warn` and `--bad`,
written as `#rrggbb`, `#rgb`, `rgb()`, `var()` or `light-dark()` (its dark
half). Of the rules, `[role='tab']`, with `[aria-selected='true']` for the tab in
use, and `.wg` for a widget are read: `border-radius`, `font-weight`, `color` and
`background`. `--r-ctl` rounds tabs and `--r-chip` widgets. A plugin's `styles`
files are read the same way, and the theme wins. `bterm ctl theme look` says what
came of them. The rest have no counterpart here:
`--t2` to `--t4` and the lines `--l1` to `--l4` (we shade them from the text
colour), the surfaces `--bg-1`, `--bg-2`, `--bg-4` to `--bg-6` and `--fill-*`,
glass and popover variables, `--r-card`, `--r-panel`, fonts (`--sans`, `--mono`,
`--tv-font`: set `font_family`), `--tk-*`, `--sf-*`, the search marks `--tv-m*`,
`--live`, `--a1`, `--a2`, `--grad` and `--ink-pen`.

## Layouts, gaps and backgrounds

`Layout: Rail`, `Float`, `Tiles`, `Studio` and `Dock` in the palette each set
where the tabs are, the gap between panes, the widget bar and pane headers;
`Next Layout` goes round them and `Change Gaps…` sets `pane_gap` (0 to 32).
Tern's manual names these five and describes only the 8 points between tiles,
so what the others set here is our choice. `background_image` is a picture,
an animated GIF or a folder of them behind the panes, shown at
`background_image_opacity` (0.2) and changed every `background_slideshow`
seconds (15). A video plays without sound through `ffmpeg`, which is stopped
while no window can be seen.

## The agent's bar, and updates

Run `bterm ctl omp install` to opt into automatic updates of the stable
`omp` command. The installer downloads the binary for this Mac or Linux
machine from the oh-my-pi GitHub release and compares its SHA-256 digest
with that release's manifest before replacing the command. A failed
download or checksum leaves the installed command in place.

New integrated Bash, zsh and fish shells prefer the managed command.
Blood Terminal checks for updates at startup and every six hours while
running. Use `bterm ctl omp check` to check now, `bterm ctl omp status`
to print the installed tag, or `bterm ctl omp stop` to stop updating and
return new shells to the previous PATH. Other installations are untouched.

A program that reports `composer` over OSC 7501 (`tools/agent` does) gets a bar
under its pane: the provider's first letter, then folder, branch, pull request and
cost as it lists them, and the model beside Send. With less room the last ones go
first. Send types Enter into the pane. `bterm ctl bar` says what it shows.

Updates are off until you name your own checkout: `bterm ctl update from FOLDER`.
`bterm ctl update` lists upstream commits. `update notes` summarizes the first 20. After a typed yes at a terminal, `update apply` fast-forwards the checkout,
builds and installs the terminal and installs `tools/agent` as `code-agent`.
If installation fails, it attempts to rebuild and reinstall the previous Git
revision and still reports failure. `update back` does the same rebuild on
request. Neither operation rewinds the checkout.

`bterm FOLDER` starts there, and `-e COMMAND` runs a command, as `--cmd` does.

## Moving panes and tabs

Drag a tab along the bar to change its place. Drag a pane with Cmd and Option
held, or by its header once `pane_headers = true`, onto another pane: the middle
swaps them, an edge splits there, and the tab bar gives it a tab of its own.

## Headless scenarios

Run only scripts you trust. A script can start real programs and record private
output. Each `shot`, `film` or `serve` session uses a fresh home directory and
its own Keep processes. `ctl --file` drives the selected live terminal instead.

Save this as `demo.txt` and run `bterm shot demo.txt --out shots`. The window
image goes to `shots/demo/example.png`. Beside it, `example.json` records the
tabs, focus and pane rectangles in points, using the same fields as `ctl ls --json`.

```text
size 960 600 1
ready
run "printf %s%s hello world" done
expect "helloworld"
split right
ready
focus left
shot example
```

- Supply several files, a directory of `.txt` files, or a built-in name
  (`single`, `split`, `palette`, `find`, `tabs`). With no names, all five run.
  `--flat` writes directly into the output folder. `--theme both` renders light
  and dark versions, marking the dark one with `-dark`. Set the initial size
  with `--size 960x600@2` or `--scale 1`. `--prelude FILE` runs before each script.
- Use one command per line. Double quotes preserve spaces and accept JSON
  escapes. Outside quotes `#` starts a comment. Scripts stop on the first
  error and report its line number. `ready` waits for visible shells to reach
  their prompts. `finished` also checks background tabs. `run "COMMAND"` waits
  up to 1.2 seconds. Add `done` to require completion within about 20 seconds.
  `expect` and `expect-gone` check visible text. `expect-cursor "TEXT"` waits
  for the rest of the cursor row to start with that text. `exited` waits for
  the focused program to end. `wait MS` uses real time. Other commands include `key`, `type`, `click`,
  `tab new`, `rename`, `zoom`, `equalize`, `palette`, `find` and server-side
  `ctl` commands.
- Start `bterm serve --control /path/to/private/term.sock --out shots` and send
  `bterm ctl --control /path/to/private/term.sock --file demo.txt`. Replace
  `--file demo.txt` with `state` to inspect the panes or `quit` to end the session.
  Choose a new Unix socket path inside a private folder.
- In a `shot` script or a `ctl --file` script sent to `serve`, use
  `record start demo fps 10 speed 1`, then `record speed 2` for double speed
  and `record stop` to write `demo.mp4` next to the shots. The end of the file
  also stops recording. The default is 60 fps and normal speed. Each command
  captures its result. A `wait MS` captures frames during the wait at the
  requested pace. During prompt, exit and text waits the recorder captures
  intermediate frames as the shell works. Slow rendering can reduce the
  effective frame rate. Keep the window size fixed during each
  take. Encoding requires ffmpeg.
- `bterm film demo.txt --out demo.mp4 --fps 4` renders one frame per command
  through ffmpeg. Keep the viewport fixed throughout a film. Use
  `--still example --out example.png` to stop at one named shot. Use
  `--sheet first,second --out sheet.png` for a contact sheet in the requested
  order, with up to four shots per row. For continuous
  capture use `record SECONDS` in a movie script (1–60 seconds per command).
  Add `--audio FILE.wav` to mux a soundtrack, or `--audio auto` for a WAV
  beside the MP4 with the same base name.
- `bterm shot --lua project.lua` or `bterm film --lua project.lua` runs a
  trusted Lua program with `lua` on PATH. It runs as the current user, before
  the private terminal starts. Print one scenario command per line, e.g.
  `print("shot initial")`. Blank lines and lines starting with `--` are ignored.
  Use `bterm film --run SCRIPT.lua [ARGS...]` to run a trusted production
  script directly and print its output.

### Editable film cuts

Use a trusted Lua 5.4 project that returns a table. The table names takes
and places commands at beat offsets. At 120 BPM each beat lasts half a
second. Cut points are in beats and a rate of 2 plays twice as fast.

```lua
return {
  width = 960, height = 540, fps = 12, bpm = 120,
  takes = {
    demo = {duration = 4, setup = {"ready"}, events = {
      {at = 0, cmd = "shot first"}, {at = 2, cmd = "split right"},
      {at = 2, cmd = "ready"}, {at = 2, cmd = "shot pair"}
    }}
  },
  shots = {{take = "demo", from = 0, to = 4, rate = 1}}
}
```

Run `bterm film demo.lua --plan cuts.json` to write a new private plan
without launching a terminal. Edit the JSON and run
`bterm film cuts.json --from 1 --to 4 --out demo.mp4`. Add `--mute` to
omit an audio track. A plain text scenario can also be exported with
`--plan`, assigning one beat to each command.

The planner needs Python 3. Render only trusted plans. Each setup and
event runs as a terminal command, including commands needed to reconstruct
a take before the first visible frame. Cuts share a terminal session.

For recorded terminal output, run `bterm film demo.cast --plan replay.json`.
Keep recordings in asciicast v2 format contribute output events only. A
recorded input event never becomes a command. Native Tern sessions and cache files use a different format and cannot be imported.

Use `bterm film cuts.json --cache ./frames --out demo.mp4` to save raw PNG
frames in a private directory (mode 700). The same setup and commands can
reuse those frames after edits to effects, timing or audio. Use `--fresh`
to run the commands again, or `--recut` to fail if no capture matches.
Either flag defaults to `.bterm-film` without `--cache`. The cache requires
a timeline with numeric beats. A Lua plan still runs when loading the
timeline, including during a recut.

For example, replace the `shots` array in the demo plan and add an `audio`
array alongside it. Set the plan's top-level `to` to 5 to include the title.

```json
{
  "shots": [
    { "take": "demo", "from": 0, "to": 1, "title": "Splitting a pane" },
    {
      "take": "demo",
      "from": 0,
      "to": 4,
      "transition": "dissolve",
      "camera": { "from": [1, 0, 0], "to": [2, 1, 0.5] }
    }
  ],
  "audio": [{ "file": "voice.wav", "at": 1, "offset": 0, "gain": 0.8 }]
}
```

Camera coordinates are `[zoom, x, y]`. Zoom ranges from 1 to 10 and each
position ranges from 0 to 1 across the available crop. A transition can be
`cut`, `fade`, `wipe` or `dissolve`. Its `duration` defaults to half a beat.
A title fills its shot and requires FFmpeg's drawtext filter. Audio tracks
use paths relative to the rendered plan. The timeline start (`at`) and
source skip (`offset`) are in beats. Use `--still 2.5` or `--sheet 1,2.5,4`
with a PNG output to sample the edited timeline. Plain scenarios use shot
names for stills and sheets.

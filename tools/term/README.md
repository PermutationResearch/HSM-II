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
- The look: panes are rounded with space around them, the one with the keyboard
  has a blue edge, and tabs are as wide as their names.
- Helpers such as VoiceOver can press the buttons, which `bterm` ignored.
- Started from the Finder, it opens in the home folder.
- The panel reads Company OS every five minutes only while its window has the
  keyboard. A window opened in the background does not pretend to have it.

## What Tern has and this does not

Programs end with the window; there is no background service that keeps them.
Tabs do not show what an agent is doing or that it waits for you. There are no
browser, file or git panes, no side tabs, and no phone access.

## Changing it

Edit the sources in the build folder, then remake the patch there with
`git diff --no-index --no-prefix` against the same files as `git archive` gives
them for that commit.

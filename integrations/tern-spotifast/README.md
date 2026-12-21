# Spotifast Mini for Tern

A native Tern pane controlling the running Spotifast app, with the artwork,
digits, buttons and sliders from your selected Winamp 2 `.wsz` skin. The local
setup uses **Chobits / Chiii** (`chobits-chiii.wsz`).

## Install and open

Requires Tern with the plugin API (verified with 0.9.4), Python 3 for the one-time
skin import, and Spotifast with the native queue-control extension in
[spotifast-control.patch](spotifast-control.patch), based on upstream v0.13.2.
The extension adds `queue --raw` and `queue-play` to the existing playback CLI.
Sign in and set up playback in Spotifast itself first.

From the repository root:

```sh
python3 integrations/tern-spotifast/sync_skin.py
tern plugin link "$PWD/integrations/tern-spotifast"
```

In Tern's command palette, choose **Spotifast: Open mini player**. It opens
to the right of the focused workspace. Controls, artwork and playlist stack
edge to edge as one rectangle, matching the selected skin. Opening it again
reuses and docks the existing player in that tab. Tern also supplies **New Spotifast Mini Player block**.
Move, resize, dock or float it with Tern's normal pane controls.

The import reads only Spotifast's selected skin setting and local archive. It
copies the source BMPs to the ignored `skin/` directory; it never changes
Spotifast's theme or settings. Keep the original skin creator's rights and
attribution when sharing artwork. The third-party skin is not bundled in Git.
Re-run the importer after choosing a different skin. On other platforms or
with a different settings location, pass the selected archive explicitly:

```sh
python3 integrations/tern-spotifast/sync_skin.py /path/to/selected.wsz
```

## Controls

- Previous, play, pause and next use Spotifast's playback commands. The square
  button pauses playback (the CLI has no distinct stop command).
- Click the position bar to seek, or open details for the ±10s buttons.
- Click the skin's top-left menu dot or press D to show/hide track details
  and extra controls. The default view fills the pane with the complete player and playlist.
- Click the volume bar to set volume in 10% steps; Up/Down change it by 5%.
- MIX toggles shuffle; REP cycles Spotifast's repeat mode.
- EQ shows or hides the skin's lower artwork, which is visible by default. The equalizer and visualizer
  remain in Spotifast: its CLI does not expose their settings or audio samples.
- PL or P shows or hides the upcoming song list. Eject brings Spotifast forward.
- **Choose playlist** opens a picker inside Tern, including when the queue is
  empty. Choose a saved playlist, type a name, or paste a Spotify playlist link
  and press Enter / **Play playlist**. **Back to queue** or Escape returns to
  the queue. O or eject still opens Spotifast when needed.
- Click an upcoming song to start it in Spotifast. The list comes from its saved
  live queue; a click names the exact song and its queue occurrence.
- Space toggles play/pause; Left/Right select tracks; S toggles shuffle;
  R cycles repeat; O opens Spotifast; F5 refreshes; D opens details; ? shows shortcuts.

The optional details caption keeps full Unicode track names, artist, album, time, volume and
device readable beyond the skin's narrow title display. Blank bitrate and
sample-rate fields retain the source artwork; those values are not provided
by the CLI. No simulated audio spectrum is displayed.

The player fills the available content area as the pane resizes. Controls and
artwork share the upper part of the rectangle; the scrolling playlist fills the
remaining height. Sprites and their click targets use the same relative geometry,
without canvas transforms or fixed 1×/2× size caps. Tern retains its normal small
pane inset. The skin stretches with the pane dimensions.

## Playlist picker

Browsing never starts playback or opens Spotifast. Choosing a playlist starts
its full playlist context and returns to the upcoming-song list. An exact
saved name chooses that playlist; another name uses Spotifast's supported
`play-search --kind playlist` command and plays Spotify's best match. Names
filter the saved list as you type. Playlist links bypass name search.

The picker reads saved/recent playlist links from session metadata and uses
account-matched local library names when present. Older Spotifast versions
may save links without names. With explicit opt-in, Spotify's public
[oEmbed metadata endpoint](https://developer.spotify.com/documentation/embeds/reference/oembed)
provides titles, in batches of 16 with at most four requests at once. It sends
playlist links only, with no Spotify credentials. Public titles are cached for
one day; failed lookups retain existing titles and wait ten minutes to retry.
Unavailable titles show a short identifier and can still be played by link.

This installation's approved opt-in is stored in the ignored
`.playlist-name-lookup.json` as `{"enabled":true}`. It defaults off without that
file. `TERN_SPOTIFAST_PUBLIC_TITLES=0` disables requests; `1` explicitly enables
them. Title caches live in Tern's plugin data directory. The optional
`TERN_SPOTIFAST_CACHE` points at another Spotifast cache root. Local metadata
reads are bounded to 4 MiB. The picker never reads credential files.

Metadata helpers run Python with `-B`, and mutable title caches stay outside
plugin source, so initial imports and background title updates cannot trigger
source hot reloads. Keyboard input belongs to the name field while the picker
is open; playback shortcuts cannot accidentally fire as you type.

## Upcoming songs

The list reads the running app's **live queue** every two seconds over its
existing private, per-user control channel. It never reads the session file to
infer playback order. Pausing or leaving Tern open does not expire the rows.
Native reads request a queue refresh through Spotifast's normal pipeline, capped
at once every five seconds across clients. Initial restored rows are not
selectable until a current queue response anchors them to playback.

A click sends one `queue-play VERSION INDEX URI TOKEN` request. Spotifast checks
that the version and occurrence still identify the chosen song before applying
it. It advances its own queue one confirmed occurrence at a time, preserving
the playlist, later songs and repeated entries. A changed queue reports an
error and refreshes; it cannot silently substitute the song at an old row index.
Tern sends no row-counted `next` commands or standalone track URI.

The native extension confirms actual local playback using the engine's track
sequence and URI. Requested-song previews do not count. Paused playback at
position zero resumes, and repeated songs retain their occurrence. Another
device is confirmed by later playback snapshots; a repeated URI first needs a
measured position before its reset can establish the next occurrence. Device
changes, competing playback actions, errors and bounded timeouts stop pending
selection. Tern displays the target while waiting and shows a specific failure.

The private channel limits replies to 16 KiB. Spotifast publishes a contiguous
prefix of at most 100 rows within a bounded JSON payload; it never truncates an
encoded reply or removes rows in a way that shifts selection indices.

**Choose playlist** stays available for an empty or unavailable queue. It reads
saved playlist metadata only; playback and queue selection remain inside
Spotifast. No Spotify credentials enter Tern or the Python helpers.

The locally installed app needs this extension. An upstream app without these
commands shows an explicit update message; there is no fallback to stale files
or simulated skips. Rebuilding/installing it and its rollback are described in
[NATIVE_QUEUE.md](NATIVE_QUEUE.md).

## Host behavior

Polling and CLI commands run asynchronously in the host half with five-second
timeouts. Playback commands are serialized so rapid clicks are preserved; queued
commands are discarded on disconnect. The pane refreshes every two seconds; opening it never starts music.
Commands use argument arrays without a shell. Closed panes are removed from
the poller, and only display preferences survive reloads. Spotify credentials
stay with Spotifast. A disconnected pane clears old metadata and retries.

macOS resolves the application executable in `/Applications` or
`~/Applications`; other platforms use `spotifast` on the host's PATH. Set
`TERN_SPOTIFAST_CLI` in the **Tern daemon's environment** for another executable.
A running daemon will not inherit a variable set later in a shell.

## Verification

```sh
python3 -B integrations/tern-spotifast/test_player.py
python3 integrations/tern-spotifast/test_library_snapshot.py
python3 integrations/tern-spotifast/test_playlist_titles.py
python3 integrations/tern-spotifast/build_layout.py
```

The thirty-seven integration tests open an isolated native Tern window and control a
temporary Spotifast fixture. They never change real playback or the normal
Tern configuration. `build_layout.py` reproduces `positions.css` from standard
Winamp sprite coordinates as relative pane geometry. Python uses only its standard library.

The suite covers transport, seeking, volume, shuffle/repeat, keyboard input,
offline recovery, malformed data, full-pane sizing before and after zoom, joined vertical stacking,
right-sidebar placement, playlist-preserving selection, shifted queues, repeated occurrences, failed
requests, native confirmations and errors, optimistic track previews, live playback
ahead of the saved file, transport during selection, replacement by another client,
delayed session saves, expired session files, stopped-app recovery, empty queues,
unavailable native queues, visible partial-metadata messages with selectable
resolved songs, and bridges without an explicit queue source.
Picker checks cover large libraries, direct links, saved names, Unicode input,
failed starts and returning to the queue. Ten helper tests cover
account-scoped playlist names, opt-in title lookup, bounded batches,
cache retention and file bounds. Test windows disable external title requests.
Playback mutations use the fixture rather than interrupting the user's music.

Native Rust regression checks in the extension exercise queue snapshots, paced
selection, stale requests, repeated occurrences, paused zero-position playback,
remote confirmation, cancellation, recovery, and payload bounds.

For a real installed-app check, this command starts the specified visible song
and checks the actual URI, playlist context and refreshed following row:

```sh
python3 -B integrations/tern-spotifast/verify_live_selection.py \
  --control /path/to/tern-control.sock --row 5 --allow-playback-change
```

The explicit playback flag is required. This check runs separately from the
isolated fixture suite and requires the updated native queue extension.
Start a fresh playlist using Tern's picker before this check, without opening
that playlist in native Spotifast. A populated native metadata cache can hide
fresh-playlist loading failures. Repeat with row 1 from the refreshed queue,
including a selection while playback is paused.

The seek test originally failed with transformed controls: clicking the middle
of the bar did not produce `seek-to 100`. Replacing canvas transforms with
explicit sprite geometry and matching hit boxes made that test pass. The fluid
layout retains that approach using relative coordinates.
Tern's `ready` command must complete before tests launch a plugin. Its `tree`
output truncates long combined text, so tests read individual status nodes.
The layout regressions reproduced the incorrect bottom placement, side-by-side
playlist and fixed-size centered player before their respective fixes. It checks that the playlist touches the artwork,
shares its width, fits the pane, and reopening reuses the same sidebar.

Local hooks: merge conflicts, case conflicts, large files, Ruff and
gitleaks ran and passed. YAML, TOML, JSON, ShellCheck, rustfmt and Console oxlint were
skipped because the scoped change has no matching files. Gitleaks inspected
the staged diff; this task did not stage any files.

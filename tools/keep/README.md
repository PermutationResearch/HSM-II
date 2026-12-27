# keep

Keeps a terminal's programs running while no window shows them. Blood Terminal
runs every shell through it, so closing the window or updating the app ends
nothing; the next start brings the programs back as tabs.

    keep run NAME -- PROGRAM ARGS   show a program here, starting it when it does not run yet
    keep run NAME                   show one that runs already
    keep list [--json]              what is kept
    keep end NAME                   end it

New programs receive their name as `KEEP_NAME`. In Blood Terminal they also
receive `BTERM_PANE` and `TERN_PANE`, both set to `@kept:NAME`. A script can
pass this handle to `bterm ctl focus` even after a pane moves between windows.
Reattaching to a running program preserves its original environment.

A script or an agent can use the same programs, whether or not a window shows them:

    keep start NAME [--size 120x40] -- PROGRAM ARGS    start it with no window
    keep show NAME [--all]                             its screen as text; --all adds the lines above
    keep type NAME TEXT [--enter]                      type into it
    keep press NAME KEY...                             enter, tab, esc, up, page-down, f5, ctrl-c, alt-b
    keep wait NAME --text TEXT                         until it shows TEXT
                   --idle SECONDS                      until it has printed nothing for that long
                   --state blocked                     until it says so: idle, working, done, blocked, error
                   --end                               until it ends, with its exit code
                   [--timeout SECONDS]                 give up after that, with exit code 124

`list --json` has each program's state, its last message, title and how long it
has been quiet. A program started by an older `keep` must be started again
before `show`, `type`, `press` and `wait` work with it.

`run` starts a keeper for each program: a small process of its own that holds
the program's terminal and draws its screen in memory. When a window attaches,
the keeper sends that screen with its live history, its modes, title, folder
and status reports, and from then on passes everything through. One window at a
time: a newer one takes over. While none is there, the keeper answers what
programs ask a terminal, such as where the cursor is.

The two talk over a Unix socket in `~/.local/state/keep` (or `HSM_KEEP_DIR`),
which only its owner may enter. An idle program costs about 5 MB for its keeper
and 3 MB for the window's side; after a lot of output the keeper holds about 10 MB.

Programs do not survive a restart of the Mac, but what they showed can; see
"What is kept on disk". A window that attaches gets Kitty pictures from the
terminal's image store, including anonymous and multipart uploads. The primary
screen and alternate screen each retain their own placements. Keep converts
inline iTerm2 `OSC 1337 File` pictures to Kitty. The lock that `bterm` shows
at a password prompt does not appear.

    blood test && blood build -o keep && python3 -m unittest test_keep.py

`status.blood` reads the status reports (OSC 7501) for the terminal as well.

## After a restart

A restart of the computer ends every program. One that should come back asks with
`keep again NAME` (from inside: `keep again $KEEP_NAME`), and `keep at-login on`
writes a LaunchAgent that runs `keep resume` when you log in. The program starts
again with no window, in the folder it was in, with the same words. What it had
in memory is gone. `keep end NAME`, `keep again NAME --off`, or the
program ending with exit code 0 takes the wish back.

## From a web browser

`keep serve [--listen ADDRESS:PORT]` shows what is kept and types into it from a
browser. It prints the address, with its key after `#`, and the same as a code
for a phone. Only this machine reaches it unless `--listen` says otherwise. What
is shown and typed is sealed with that key (AES-256-GCM); the page itself is not,
so someone who can change the traffic, not only read it, could change the page. `keep again` and `keep at-login on` bring it back after a restart.

## Pair one phone

Run `keep serve --pair --listen ADDRESS:PORT` on a trusted network. Scan
the code in the phone app or paste the full link. The invitation works once
for ten minutes. The listener keeps it in memory and accepts only the
sealed pairing operation with this credential. It returns a new device
credential in the sealed response. The host share key stays on the host.
Restart with `--pair` for another invitation. Existing paired devices
continue working after restart at the same address.

If the computer is on two private networks, add its other address to the
invitation, for example `keep serve --pair --listen 0.0.0.0:8477 --also 10.0.0.12`.
You can specify two alternate private IPv4 addresses separated by a comma.
Use only trusted addresses that route to this listener. The app shows all
destinations before connecting, uses the same scheme and port for each and
keeps only the address that returns the authenticated device credential.
Adding an address does not create another listener.

Use `keep mobile devices` to list device IDs. Compare with the ID shown
under Alerts on Android or the bell on iOS. Run `keep mobile revoke ID`
to invalidate one device key and remove its push registrations. Revoke
before unpairing a lost or retired phone. Older links printed by ordinary
`keep serve` still grant shared access and are independent of device keys.

## Phone alerts

The [iOS client](../ios/README.md) and [Android client](../android/README.md)
use the share address above. A single blocked status report with no pending
input exposes a prompt identifier. The sealed `decide` call checks it at the
PTY before sending `y` or `n` followed by Return. Manual typing or another
decision consumes that prompt. For a local decision use
`keep mobile decide NAME allow` or `keep mobile decide NAME deny`.
Check what the terminal asks first. A blocked report does not guarantee
that the program expects a yes/no answer.

After enabling alerts, open the bell on iOS or **Alerts** on Android.
By default, a wait needs attention, turn completion is silent and live
status is enabled. While viewing a session the phone waits 30 seconds
before alerting. A still-attached computer terminal that received input
in the last minute holds alerts back until that minute expires. A wait
that resolves in the meantime stays quiet. By default Keep measures input
on its own attached terminals only. An attached terminal with no observed
input gets the shorter grace period. Choose different delays in either app.

On macOS, opt in to desktop-wide quiet time with
`HSM_KEEP_DESKTOP_PRESENCE=1` in the environments of both `keep serve`
and `node push.mjs`. With an attached session, `keep list --json` and the
sealed session list use the shorter of the terminal idle time and the
system's aggregate HID idle time. The system duration is rounded down
to whole seconds and capped at five minutes. No key codes, pointer
coordinates or app names are recorded. An unavailable idle counter leaves
terminal timing in effect.

Android offers an opt-in foreground monitor. For background iOS delivery
run `node push.mjs` alongside the paired Keep server. Set `KEEP_BIN` to the
Keep executable and use the same `HSM_KEEP_DIR`. Configure `APNS_TEAM_ID`,
`APNS_KEY_ID`, and `APNS_KEY_FILE` (a private Apple .p8 signing key kept
outside the repository). The default bundle ID is `ca.hsm.bterm.ios`.
Set `APNS_BUNDLE_ID` if the app was signed with another identifier.
The APNs sandbox is the default. For production builds set
`APNS_PRODUCTION=1`. No Apple credentials are required for local monitoring
or loopback tests.

The sender shares session names, status, counts and prompt identifiers
with APNs. Terminal text and pairing keys stay out of notifications.
Enabling the bell registers device and activity tokens in the owner's
private `mobile.json`. On iOS 17.2 and later the app can register an
`ios-start` token when it enters the background. While work is active,
the sender can start a Live Activity remotely and then use the separate
`ios-live` token for updates and dismissal. Returning to the app requests
removal of both activity tokens. Use `keep mobile list` to see IDs without tokens.
Muting requests removal. If the computer was unreachable, remove each
listed registration with `keep mobile register ID PLATFORM -`.

Run `KEEP_BIN=/absolute/path/to/keep node --test mobile.test.mjs` to
exercise a disposable shell, authenticated calls and APNs payloads over
a local HTTP/2 listener. No Apple service is contacted.

## UDP calls

Run `keep relay serve` to listen at `127.0.0.1:8376` or supply an IPv4 address
and port. Port zero selects a free port. Each datagram carries a single
`keep1 TAG LENGTH BODY` packet. Use a short tag without spaces to associate
the reply with its request. LENGTH counts the bytes of the base64 BODY.
The server uses the same sealed calls, local key file and replay checks as
`keep serve`. It drops invalid packets and replies over 65,507 bytes. Use the
HTTP transport for larger responses. The tag is public and grants no access.

## Share one recording

Run `keep record NAME on`, then `keep record NAME off`. The latter prints
the recording path. Review the output for private information before sharing.
Use the file name alone with an HTTPS destination that accepts PUT, for example

```sh
keep publish demo-1700000000000.cast https://media.example.org/demo.html
```

Keep uses curl to upload a self-contained HTML player with play, pause and
seek controls. The player contains the recording, with no access to your
live sessions. The host controls who can read it. The upload may overwrite
the destination. Keep prints the same address without the query string only
after a successful upload. The host must serve the page there. A signed upload
URL can appear in command history and process listings.

## What is kept on disk

All of it is in keep's folder (`HSM_KEEP_DIR`, else `keep` under
`XDG_STATE_HOME` or `~/.local/state`), which only its owner may enter.

- `NAME.lines`: what the program's screen and scrollback showed, with the
  pictures on the screen, so that it can be put back above the new program when
  the keeper died without warning (a crash, a kill, a restart of the computer).
  **Whatever was on the screen is in it, secrets too.** It is written after
  output rests for a second, and at least every 15 seconds while output goes on;
  it can be read only by its owner (mode 0600).
  - `keep lines N` sets how many lines of scrollback to save, up to 100,000.
    The default is 3,000. Set it before starting a program to grow its live
    history beyond 3,000 lines. Blood Terminal uses `keep_lines`. The screen
    itself is included. A snapshot can be at most 64 MiB. `keep lines 0`
    removes existing snapshots and stops writing new ones.
  - Editors and pagers often draw on the alternate screen. To save that
    screen too, set `HSM_KEEP_SAVE_ALTERNATE=1` before starting the keeper.
    After a crash the last editor screen appears as history above the new
    program. **This can include private text from open files.** Keep skips
    the alternate screen by default and never takes a snapshot while a
    password prompt hides what is typed.
  - It is removed when the program exits by itself, and when `keep end` or
    closing its pane ends it.
  - It stays when the keeper dies first, and when a signal that `keep` did not
    send ends the program, as at a shutdown. A program that exits on that signal
    is covered too: the keeper waits a second and a half before it removes the
    file, and one that is shut down meanwhile leaves it.
  - One that no keeper has written to for 7 days is removed when a keeper next
    starts.
- `keep-lines`: that number.
- `NAME.again`: the folder and words of a program that asked to start again.
- Recordings, only of programs for which `keep record NAME on` was said.

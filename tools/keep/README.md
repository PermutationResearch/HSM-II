# keep

Keeps a terminal's programs running while no window shows them. Blood Terminal
runs every shell through it, so closing the window or updating the app ends
nothing; the next start brings the programs back as tabs.

    keep run NAME -- PROGRAM ARGS   show a program here, starting it when it does not run yet
    keep run NAME                   show one that runs already
    keep list [--json]              what is kept
    keep end NAME                   end it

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
the keeper sends that screen with its last 3,000 lines, its modes, title, folder
and status reports, and from then on passes everything through. One window at a
time: a newer one takes over. While none is there, the keeper answers what
programs ask a terminal, such as where the cursor is.

The two talk over a Unix socket in `~/.local/state/keep` (or `HSM_KEEP_DIR`),
which only its owner may enter. An idle program costs about 5 MB for its keeper
and 3 MB for the window's side; after a lot of output the keeper holds about 10 MB.

Programs do not survive a restart of the Mac, but their screen and last 3,000
lines do, with the pictures on the screen: a keeper writes them to `NAME.lines` in its folder after output rests,
and the next keeper of that name puts them back above the new program. A program
that ends with exit code 0, or that `keep end` ends, takes the file with it.
Pictures with a number (`i=`) come back to a window that attaches; iTerm2's
`OSC 1337 File` pictures are turned into such ones. The lock that `bterm` shows at a password prompt does not appear.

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

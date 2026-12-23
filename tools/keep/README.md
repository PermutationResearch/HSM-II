# keep

Keeps a terminal's programs running while no window shows them. Blood Terminal
runs every shell through it, so closing the window or updating the app ends
nothing; the next start brings the programs back as tabs.

    keep run NAME -- PROGRAM ARGS   show a program here, starting it when it does not run yet
    keep run NAME                   show one that runs already
    keep list [--json]              what is kept
    keep end NAME                   end it

`run` starts a keeper for each program: a small process of its own that holds
the program's terminal and draws its screen in memory. When a window attaches,
the keeper sends that screen with its last 3,000 lines, its modes, title, folder
and status reports, and from then on passes everything through. One window at a
time: a newer one takes over. While none is there, the keeper answers what
programs ask a terminal, such as where the cursor is.

The two talk over a Unix socket in `~/.local/state/keep` (or `HSM_KEEP_DIR`),
which only its owner may enter. An idle program costs about 5 MB for its keeper
and 3 MB for the window's side; after a lot of output the keeper holds about 10 MB.

It does not survive a restart of the Mac. Pictures drawn in the terminal do not
come back, and the lock that `bterm` shows at a password prompt does not appear.

    blood test && blood build -o keep && python3 -m unittest test_keep.py

`status.blood` reads the status reports (OSC 7501) for the terminal as well.

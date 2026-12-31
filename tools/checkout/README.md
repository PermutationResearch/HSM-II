# checkout

Private copies of a folder for agents to work in, with a merge back. It does
what we use `ovnfs` for.

    checkout new . --name fix-dates    open a checkout in ~/agent-checkouts/fix-dates
    checkout diff fix-dates --patch    see what was changed in it
    checkout tree fix-dates            save its files as a Git tree; prints the store and id
    checkout apply fix-dates           merge that into the folder
    checkout ls
    checkout rm fix-dates

    checkout snap fix-dates -m "it works"         remember the files as they are now
    checkout ls fix-dates                         list its snapshots
    checkout diff fix-dates --since 1             what changed after snapshot 1
    checkout fork fix-dates --at 1 --name other   a second checkout from there
    checkout run -- npm test                      run in a copy, deleted afterwards
    checkout new --from 2                         open snapshot 2 again, even after rm
    checkout drop 2                               release snapshot 2
    checkout explain target/x                     which class a path gets, and why
    checkout apply fix-dates --branch dates       put its commits on a branch

    blood build -o checkout

## How it works

- **`checkout new . --name fix --files-only`** opens a local copy for a short
  repair. Blood uses its private Git store for diff and atomic apply. The
  work folder has no usable Git repository, so choose another mode for
  commits, branches, Git-dependent tools or a jj workspace. This mode copies
  the files to disk and cannot be combined with `--lazy`, `--backend`,
  `--rev`, `--from` or `--base`.

- **Small local Git projects on macOS open as Git-enabled copies** when the
  index is at most 128 KiB, no standard package folder is present and Git
  reports no ignored paths other than credentials. Both modes keep an
  independent index, branch history, commits and the source remote.
  Use `--lazy` or `open: mount` for live access to borrowed files.
- **Larger Git folders use a mount.** Nothing is copied when it opens:
  the files are read from Git, and package folders from the folder itself, when
  first used. What is written goes to a private folder. A small server of ours
  runs for this; see "Mounted checkouts".
  On a repeat open, Blood checks the tracked path list, directory
  modification times and top-level names before reusing a scan that found
  no untracked or ignored files. Git refreshes the private index every time.
  A change to the resulting tree or its rules invalidates the cached file
  decisions. Only the most recent scan, plan and immutable tree listing
  are kept in the checkout state directory.
  For a local read Blood can reuse source bytes if they match the Git blob
  ID. After a source edit the mount reads the original blob from Git.
  Inside Blood Agent, if the network policy prevents the server binding a
  local port, ordinary `new` goes directly to a Git-enabled copy. An explicit
  `--lazy` still requires a mount.
- **`--copy` copies instead**, with macOS `clonefile`, so a copy uses new space
  only for what is changed in it. It needs no server and no mount. The folder
  and the checkouts must be on one APFS disk. On Linux the files are copied, so
  such a checkout takes as much space as the folder. A folder without Git is always
  copied, and so is one that cannot be mounted (you are told why). `--lazy`
  fails in that case instead.
- **You get the files as they are**, with edits not yet committed, package
  folders such as `node_modules`, and what Git ignores, as in `ovnfs`. Nothing
  of the last two is ever applied or sent. A mounted checkout reads them from
  the folder until it writes them; a copied one (`--copy`, a folder without Git,
  or where nothing can be mounted) copies them all, which takes their space
  again unless the file system clones files, as APFS does.
- **The repository's own settings come**, copied as the checkout opens: who
  commits, remotes, aliases and the rest. Passwords in URLs and `http.*`
  headers stay behind, which `ovnfs` copies; hooks stay off unless `git_hooks`.
- **Left out** unless a rule says otherwise: Python environments (`.venv`,
  `.tox`, `.nox`, or a folder with a `pyvenv.cfg`), which would run the folder's
  interpreter, and `.DS_Store`, `._*`, `Thumbs.db` and `desktop.ini`. `ovnfs`
  leaves the last four out even when Git tracks them; here what Git tracks
  stays. A folder with a `CACHEDIR.TAG` is a cache, and a file over 100 MB is
  local: both are there, neither is applied.
- **`--backend` says how `--copy` copies**: `apfs` (`clonefile`), `reflink`
  (`cp --reflink=auto` on Linux), `btrfs` (a snapshot, if the folder is a
  subvolume), `zfs` (a clone, if it is a dataset's mount point; needs the right
  to make them) or `rcopy` (nothing shared). btrfs and zfs fall back to
  `reflink`. Secrets and Python environments are removed from a snapshot, so it
  holds what any other copy holds. Both are tested with stand-in programs only.
- **Secrets stay behind.** The names are `ovnfs`'s: `.env` and `.env.*` (not
  `.example`, `.sample`, `.template` or `.dist`), `.netrc`, `.npmrc`, `.pypirc`,
  `.git-credentials`, `credentials`, `credentials.json`, `credentials.toml`,
  `id_rsa`, `id_dsa`, `id_ecdsa`, `id_ed25519`, `*.pem`, `*.key`, `*.p12`,
  `*.pfx`, and what is in `.ssh`, `.gnupg`, `.aws`, `.kube` or `.docker`; also
  `secrets`. One that Git does not track never enters a checkout, where `ovnfs`
  would show it: stricter on purpose. One that Git tracks is in the checkout, as
  in `ovnfs`: changes to it are not applied. Neither goes to another machine or
  a virtual machine: `send` and `push` leave it here, and a mount or share made
  for elsewhere does not show it and refuses to make it (so `git status` there
  lists a tracked one as deleted; do not commit that). Git's history holds what
  was committed, as everywhere. In submodules they are all left out.
- **Changes are counted with Git**, in a store kept outside the checkout. An
  agent confined to its checkout cannot change where `apply` writes, or have
  its own Git settings run.
- **`apply` is a three-way merge** against the folder as it is at that moment.
  By default a conflict leaves every source file alone and exits 1. Resolve
  text markers in the checkout, then run `apply` again. For binary conflicts
  inspect both versions before using `--force` to take the checkout version.
  Use `checkout config set apply merge` to allow partial application and
  text markers in the source as in `ovnfs apply`. The `--atomic` flag overrides
  that setting. Resolve any existing source markers there before switching.
  This protects against merge conflicts. It cannot roll back a disk failure.
  Applies of two checkouts of a folder take turns.
- `apply` needs Git 2.50 or newer. Older versions follow renames in this merge
  and cannot be told not to.
- `apply` never carries package folders, ignored files, or `.beads`.

## Snapshots and forks

A snapshot holds the files that count as changes, and the commit the checkout
stood on. Its number is never given twice. A fork copies the whole checkout, with
its snapshots. With `--at` those files and that commit are put back, while
package folders and ignored files come along as they are now.

`rm` keeps the snapshots, and `ls NAME` still lists them. `new --from 2` opens
one in a new checkout, and counts changes from where the first one did, so
`apply` carries them. `drop 2` releases it, in every fork that has it.

## New from inside a checkout

`new`, `run` and `send` given a checkout, or a folder below one (through a link
too), fork that checkout, as `ovnfs` does; the fork takes no `--with`, `--take`
or `--rule`. With `--rev`, the revision is looked up in the checkout's own Git
folder and opened as a clean view of the folder the checkout came from. The
server never reads through its own mounts, so a folder that holds one is refused,
as is mounting inside a folder that a checkout reads.

A server that answers nothing for two minutes (`CHECKOUTS_STUCK_SECONDS`) is
ended and another takes its mounts; a mount command that takes that long is
ended too. A process the system will not end, stuck in the kernel, is reported.

## Path rules

    checkout new . --rule "hidden docs/private" --rule "cache target"

- `hidden`: left out of the checkout, like a secret.
- `local`: copied, ignored or not, and changes to it stay in the checkout.
- `cache`: an ignored file or folder that is a link to the folder's own, so
  **writes in the checkout change your files**. Both sides see each other at once.

Rules come from `.checkout-rules` in the folder, one a line, or else from the
`rules:` block of `.o2/ovnfs.yml`, then from `--rule`; the last one that matches
wins. Patterns are those of `.gitignore`, without `!`. They are fixed when the
checkout opens. No rule brings a secret in. A rule inside an ignored folder
must name the path without `*`.

`explain [DIR|CHECKOUT] PATH` prints the class of a path and what decided it.
`--take SRC:PATH` copies a file or folder from anywhere to PATH in the checkout,
where it stays. It does not replace a file that is there, except one that `--with`
brought. `run` takes `--name`, `--rule` and `--take` too.

In `.o2/ovnfs.yml`, `~/.o2/ovnfs.yml` and `--rule`, as `ovnfs` reads them, the
first rule that matches wins; in `.checkout-rules` the last does. A rule may use
`ovnfs`'s predicates: `tracked`, `untracked`, `ignored`, `dir`, `cachedir`,
`venvdir`, `secret`, `size > 100MB`, joined with `!`, `&`, `|` and parentheses.
These are settled for the paths there are when the checkout opens. No rule brings
a secret in, where `ovnfs` copies them by default. `local: frozen` copies `local`
paths into a mounted checkout as it opens; without it they are read from the
folder until written.

## Finding and clearing checkouts

    checkout ls --idle 7d --no-diff           not worked in for a week, and unchanged
    checkout prune . --idle 7d --dry-run      say which of this folder's would go

`ls` and `prune` take a folder, `--idle 90s|30m|2h|7d` and `--no-diff`, and all
that are given must hold. Idle time goes by the newest file or folder in the
checkout; ignored files do not count. `prune` needs at least one of the three,
keeps checkouts with changes that are neither applied nor in a snapshot (unless
`--force`), and leaves snapshots, as `rm` does.

`rm` and `prune` keep a checkout with changes that were neither applied nor held
in a snapshot, and keep its snapshots. `ovnfs` refuses only commits that nothing
else keeps, and releases snapshots nothing uses: `--commits-only` and
`--drop-snapshots` do that once, `rm_guard: commits` and
`sticky_snapshots: false` in the settings always. `--sticky-snapshots` keeps
them whatever the settings say. `rm --if-id ID` and `--if-touched TIME`, both as
`ls --json` shows them, remove only the checkout that was looked at;
`drop --if-unused` refuses while something sits on the snapshot.

A checkout whose folder holds all it has, after `apply` or `land`, is removed 24
hours later by the next command, unless its files or commit changed. `ls` shows
when. `stale_purge` in the settings sets the delay; `0` turns this off.

## Searching

    checkout grep 'TODO|FIXME' fix-dates --glob '*.rs' -i -C 2 --max-count 5
    checkout glob '**/*.test.{mjs,ts}' . --type file --limit 20 --mtime

`grep` is `git grep -P` (`-F` or `--literal` for plain text) over a folder or a
checkout, without ignored files (by `.gitignore` or `.ignore`), and in a folder
without secrets. The pattern is Perl's: `\d`, `\w`, `\b`, lazy repeats and `(?i)`
mean what they mean in `ovnfs`, and backreferences and lookarounds work besides.
One difference: `ovnfs` takes a pattern that is not valid as the text it
probably meant, where here it is an error. Finding nothing is not: the exit code is 0 (`ovnfs`'s
`docs/checkouts.md`, "Search: `grep` and `glob`": "Empty results succeed"). As in `ovnfs`, both skip names that
start with a dot (`--hidden`), `node_modules` (`--node-modules`, or name it in
the pattern) and `.git`, and take `--no-ignore`, `--anchored`, `--max-depth`,
`--path` and `--workers`. `grep` also takes `--glob`, `--exclude`, `--type`,
`--mode content|filesWithMatches|count`, `-A`, `-B`, `-C`, `--max-columns`,
`--offset`, `--max-count` (in all), `--max-count-per-file` and `--max-file-size`
(4M of each file unless told). `--multiline` lets a match span lines; it needs
Perl, and the pattern is then a Perl one. `glob` lists files, links and folders,
a folder with a slash after it; `--git-markers --hidden` shows `.git` entries.

## Daily use

    checkout config set apply atomic       or get, unset, list, edit; --global
    checkout source                        the folder of the checkout you are in
    source <(checkout completion bash)     or zsh, fish
    checkout diff fix-dates --stat -- src  lines per file, below one path
    checkout new --base fix-dates          what it started from, to compare with

`config` keeps the program's own settings in `~/.config/checkouts/settings` and
`rules`, `env.*` and `cache.*` in the project's `.o2/ovnfs.yml`, or with
`--global` in `~/.o2/ovnfs.yml`. `--color auto|always|never` colours output;
`auto` colours a terminal, and follows `NO_COLOR` and `CLICOLOR_FORCE`. `ls`
shows the agent session that opened a checkout, taken from `PI_SESSION_ID`.

## Throwaway runs

`run` gives the command our input and output, and ends with its exit code. The
checkout is deleted whatever happens, unless you say `--keep`. Ctrl-C or `kill`
ends the command first, and gives 130. The command is **not** confined: it can
write elsewhere on the disk as you can. Use `code-agent` for programs you do not
trust.

The folder can stand before `--` (`run DIR -- COMMAND`); asked from a folder
inside the repository, the command starts in the same one. The command finds the
checkout's name in `OVNFS_CHECKOUT`, and `--keep` prints name and path.

A checkout is on the branch the folder is on, or the one `--rev` names; a commit,
a tag or `HEAD` leaves it detached.

## Other machines

The local transfer pipeline uses `/bin/bash` with `pipefail` so that a failed
archive stops the transfer even when SSH exits successfully. Both sides need
a tar that supports `--null` and `--no-recursion` (GNU tar or bsdtar).

    checkout plan .                       what would be sent, rebuilt and left behind
    checkout send fix-dates me@box        copy it to ~/agent-checkouts/fix-dates there
    checkout send . me@box:work/dates     open one for this folder and send it there
    checkout pull fix-dates --dry-run     what was changed there
    checkout pull fix-dates               merge that into the checkout
    checkout push fix-dates               copy what was changed here to there
    checkout run --on me@box -- make      run in a copy there, deleted afterwards

A machine with no `checkout` (neither on its `PATH` nor in `~/.local/bin`) is
given this one, at `~/.local/bin/checkout`, when it has the same system and
processor as yours; else you are told to build it there.

### What `send` leaves there

A checkout of that machine's own, mounted, with the path you gave as a link to
it. It has no file yet: **each is fetched from this Mac when first used**, then
kept there. What it writes stays there, for `pull`. It also needs `git` there.

- The link back is a socket there, carried to one here by `ssh -R` from a
  background process here. No login from there to here is needed.
- Over it, `git` there can ask for what is in the tree that was sent and nothing
  else: no other repository or path, no history, no hidden file.
- While the link is down (this Mac asleep or off), files already read work and
  the others fail to read. The next command naming the checkout starts the link
  again. `rm` here ends it, and leaves their checkout with what it had read.
- `grep` there asks this machine which of the files not read yet hold the
  pattern, and fetches only those (`--multiline` reads them all).
- `--copy` copies every file instead, so that it works without this Mac; `send`
  does the same by itself, and says why, where no checkout can be mounted there
  or there is no program for that machine.
- `push` has their checkout fetch all it has not read, as `ovnfs push` does, so
  that it works without this Mac from then on; then it sends your changes.

`--remote-bin PATH` on `send` and `attach` says where `checkout` is there, and
nothing is installed. The other machine needs `ssh` access, a POSIX shell and `tar`.

`plan` also says, as `ovnfs plan` does, which of the files the upstream of your
branch has as they are (`origin`) and which only this machine has (`here`); each
package folder with the files that decide what is in it and a hash of them
(`cache:` entries of `.o2/ovnfs.yml`, else the lockfiles beside the folder); and
a `lock`. The lock is made as ovnfs's public source makes it, from the rules
with where each is written, the declared caches, `env` and the files read, so
the same inputs should give ovnfs's number; that was checked against its source,
not against ovnfs itself. A `.checkout-rules` file gives a number of its own.

`send` uses that split: the other machine is told the upstream's address
(without any name or password in it) and the last commit both sides have, and
fetches that commit without history, in the background. What it got that way
never crosses the link. If it cannot reach the upstream, or has no access, the
files come over the link as before (`upstream.log` there says why). With
`--copy` everything comes from here.

- Secrets, hidden paths, ignored files, package folders and Git history are not
  sent. `plan` lists them, and warns about sent files that look like credentials.
  `attach . --to me@box` is another way to write `send`.
- `pull` is a three-way merge into the checkout, from what both sides last had.
  Conflicts are marked there (`--force` takes the other machine's file where
  lines cannot be merged), and `apply` waits for them. `--from HOST` picks one of
  several machines.
- `push` leaves alone a machine that has changes of its own; `pull` them first.
- `run --on` gives the command our input and output and its exit code. `--keep`
  leaves the copy, linked for `pull`. Without a terminal, being stopped closes
  the connection but may leave the command running there.
- `rm` does not delete what was sent.
- A machine can be listed a moment before it can be reached. `send`, `push` and
  `pull` try a connection that closes on them again for some seconds, where that
  does no harm: the command there never started, or may be run twice.

## Server and mounts

    checkout serve start|stop|status|logs     `status` when none is given
    checkout serve start --proto fuse         how later mounts are made, on Linux
    checkout start|stop|restart|status        the same, as `ovnfs` spells them
    checkout mount fix-dates ~/mnt            a checkout, readable and writable
    checkout mount snap:1 ~/mnt-1             a snapshot, read-only
    checkout mount c ~/mnt --proto fuse       on Linux: by FUSE, not NFS
    checkout unmount ~/mnt

`serve` is an NFSv3 and NFSv4.0 server written in Blood. It listens on 127.0.0.1 only, on a
port it is given, and `mount` starts it when it is not running. Mounting uses
macOS's own `mount_nfs` as you, without `sudo`, into an empty folder of yours.
`serve stop` unmounts everything. Where a mount is in use it refuses the first
time and forces when asked again, as ovnfs does; `ctl stop` does the same. On
Linux an NFS mount in use stays until what is open is closed, since `umount -f`
does no more there; ovnfs does the same. A FUSE mount ends with its server, so
`restart` asks twice for one too. `serve restart` replaces the server under the
mounts, and they stay. **So does a server that was killed**: the next one takes
its port and answers the same file handles, so an NFS mount stays where it is
and a file open in it stays open; what reads or writes meanwhile waits. If the
port has been taken, or after a restart of the machine, what `mount` and `new`
had mounted is mounted again, until `unmount` or `rm` says otherwise, and a file
that was open is then lost. FUSE mounts and `smb` end with their server either
way. `serve.test.mjs` passes this with the NFS clients of Linux and of macOS.

`serve start` and `restart` take the daemon settings of `ovnfs`; each is also a
line of the settings file and, but for `proto`, `CHECKOUTS_` and its name in
the environment. What one `start` or `restart` is given holds until the next.

    --fsync                 what a mount asks to have safe reaches the disk
    --atime                 mounts update access times; they are `noatime` else
    --allow-other           FUSE: other users may use the mount, where
                            `/etc/fuse.conf` has `user_allow_other`
    --blob-cache SIZE       most kept in memory of what was read (`--memory`)
    --write-memory SIZE     small writes held in memory (`ovnfs`'s `--memory`)
    --nfs-io-size SIZE      bytes in one NFS read or write, 4K to 1M
    --nfs-nointr            macOS: `hard,nointr` mounts
    --nfs-xattrs            keep `._` files on disk, which is always done here

Unlike ovnfs, `memory` is what was read and `write_memory` what was written, the
sizes are 256M and 0 unless set, and a transfer is 512K.

The server, its watcher and the links kept for `send` end by themselves within
about 10 s of their state folder being removed, and are not started again. A
mount it served answers errors until you unmount it.

A server that died under a mount is started again by the next `checkout`
command (not after `serve stop`). To have it come back with no command:

    checkout serve install       only this adds anything to your system
    checkout serve uninstall

`install` writes a launchd agent (`~/Library/LaunchAgents`) on macOS, or a
systemd user unit on Linux, that keeps `checkout serve keep` running; that
starts the server whenever it finds it gone. `serve stop` still stops it, until
the next command that starts it. Reading a mount in the seconds before the
server is back can wait until the old mount gives up. Run `install` again after
moving the program. Tried with a real `systemd --user` on Linux; on a Mac only
with a stand-in for `launchctl`.
`--json` works on `start` and `status`.

Where there is no `mount_nfs`, as on most Linux systems, mounts are made by FUSE
instead, lazy checkouts included, and `--proto` chooses. `--proto nfs` there
runs `mount -t nfs`, which only root may.

`--proto smb` mounts through SMB (see below), with a server of its own for each
mount that ends when it is unmounted: by `mount_smbfs` on a Mac, and by
`mount -t cifs`, as root, on Linux. Neither has been tried with the real program:
the test puts a stand-in for `mount_smbfs` that reads the share.

With `--proto fuse`, on Linux, the same server speaks the kernel's protocol on
`/dev/fuse` and `fusermount3` mounts it as you. `ctl`, `unmount` and
`serve stop` reach these mounts as they do the NFS ones.

    checkout ctl status|limit 64M|drop NAME|stop     one request to the server
    checkout serve start --memory 1G
    checkout ctl OP '{"checkout":"fix-dates"}'       ovnfs's admin requests

`ctl OP 'JSON'` takes the request and argument names of `ovnfs` and prints one
reply, `{"id":1,"ok":...}` or `{"id":1,"error":{"code","message"}}`. Each is
done by the verb that does the same, so the fields inside `ok` are those of its
`--json`, not ovnfs's. A refusal to land has the code `conflict`. The requests: `start`, `status`, `restart`, `stop`
(`keep_mount`), `version`, `ls`, `new`, `fork`, `snap`, `diff`, `apply`, `land`, `stats`,
`pull`, `push`, `rm`, `prune`, `drop`, `explain`, `plan`, `grep`, `glob`,
`attach`, `share`. A field with no meaning here is refused, not ignored.
`profile` answers `unsupported`: it returns a Go profile of ovnfs's daemon.

`run` and `subscribe` answer with many lines, one JSON object each. ovnfs
publishes no framing for this, so it is ours:

    checkout ctl run '{"dir":".","command":["npm","test"]}'
    {"id":1,"stream":{"stdout":"..."}}       or "stderr", as it comes
    {"id":1,"ok":{"exit":0}}                 last

    checkout ctl subscribe
    {"at":"...","event":"new","checkout":"fix-dates","detail":"..."}

`stats` has our own fields, not ovnfs's: `since_s`, the number of open
`checkouts`, how many `events` of each kind there were, and the `server`'s
status. ovnfs's totals of processor time, jobs and timers are not kept.

    checkout stats --since 2h

The server keeps in memory what it read from Git, at most 256M: `--memory`,
`CHECKOUTS_MEMORY` or a `memory:` line in the settings file change that.

- Another user of this Mac can reach the port, but not mount or read: `mount`
  leaves a one-time ticket in the state folder, and file handles hold a number
  only the server knows.
- macOS keeps the attributes of a file `X` in `._X` on such a mount. The
  server leaves those out of listings (by NFS, FUSE and SMB), so Git, `rm -r`
  and copies of a folder never meet them; opening one by name works, which is
  how macOS finds them. Renaming is left to macOS, which moves `._X` after `X`.
  Removing `X`, or its folder, takes `._X` along. A `._X` that the source
  tracks, or that does not start as AppleDouble does, is a file like any other
  (an untracked one still stays out of `diff`).
- Extended attributes therefore stay with a file as long as it is in its
  checkout. `fork`, `snap`, `send`, `diff` and `apply` carry the files without
  them, as ovnfs does, which keeps them in its server's memory only.
- A change made through the mount is seen at once. In a checkout's own mount,
  one made beside it (in the source, for a file borrowed from there, or through
  a second `mount` of the same checkout) is seen within 5 seconds; in a plain
  folder mounted with `mount`, within 1 second.
- Outside the small-project default, `new` mounts a Git folder unless
  told to copy by `--copy`, by a line
  `open: copy` in the project's `.checkout-rules`, or by the same line in
  `~/.config/checkouts/settings` (the project's line wins; `--lazy` mounts
  whatever they say).
- Hard links, device files and sockets cannot be made on a mount.
- The mount is `soft`: if the server dies, reads fail instead of hanging.
- The state folder's path must be short: the control socket in it has 103 bytes.

### Other machines mounting

    checkout serve restart --listen 192.168.1.10:2049 --allow 192.168.1.20
    checkout ticket fix-dates        prints the mount command for that machine

With `--listen`, the server also answers at that address, and only to the IPv4
addresses named by `--allow`; this machine's own mounts keep to 127.0.0.1. Each
mount still needs a ticket, which works once. `serve restart` without
`--listen`, or a server started again after a crash, answers this machine alone.

**NFS has no passwords and encrypts nothing.** Whoever is at a listed address,
or can pass for it on the network, can read what is served, and change it.
Use it only on a network you trust; `serve` warns when you do.

## NFSv4.0

The same port also answers NFSv4.0, for clients that ask for it; `mount` and
`new` use NFSv3, as ovnfs's do. `checkout ticket NAME` prints the command:

    mount -t nfs4 -o vers=4.0,addr=127.0.0.1,port=PORT,soft 127.0.0.1:/NAME/TICKET DIR

Linux mount commands include the server's IPv4 address in the options so the
kernel has it even when the `mount.nfs` helper is absent. If you listen on
`0.0.0.0`, replace both occurrences of `THIS-MACHINE` with the server address
reachable from the client.

It keeps open files and byte-range locks, and may hand a client a file to cache
(a read delegation), which it asks back when the file is changed by NFSv3, FUSE
or a `checkout` command. Locks and opens are lost when the server restarts; the
client then opens its files again. It refuses, as ovnfs does, share
reservations, named attributes and minor versions other than 0. Unlike ovnfs,
one mount shows one checkout.

A server with no checkout ends after ten minutes, unless `serve install` keeps
it or `--listen` lets others in; `serve start --idle-exit TIME`, or `idle_exit`
in the settings, sets the time, and `0` keeps it. Beside NFS mounts, which hang
while their server is gone, a guardian runs as with `ovnfs`: it starts a server
that died, once in five minutes at most, until the last mount goes or `serve
stop`.

`checkout mount @all DIR` mounts one folder, by NFSv4.0, that holds every
checkout under its name, those made later too. Where only root may mount, as on
Linux, run it as one who may, or take the line of `checkout ticket @all` (for a
machine listed with `--allow`).

## Holding small writes

To reuse the cache settings of an ovnfs daemon, opt in when starting or
restarting the Blood server.

    checkout serve start --ovnfs --memory 0 --blob-cache 512M

In this mode `--memory` controls pending writes and `--blob-cache` controls
reads. Explicit flags win over `OVNFS_MEMORY` and `OVNFS_BLOB_CACHE`. The
ovnfs defaults are 1G for writes and 512M for reads. Use `--memory 0` to
write through to the OS immediately. This protects against daemon death.
Host power loss still requires an actual disk sync. Without `--ovnfs` the
two OVNFS variables have no effect and the usual write option is
`--write-memory`.

    checkout serve start --write-memory 64M     or CHECKOUTS_WRITE_MEMORY, or
                                                `write_memory:` in the settings

Writes to files of up to 4 MB are then held in the server's memory, which is
what `ovnfs serve -memory` does. It is off unless you ask. They are written out:

- on `fsync`, and by NFS also when the file is closed (NFS asks to commit both
  the same way);
- before anything looks at the file through a mount, and before any `checkout`
  command;
- 5 seconds after the first of them, and when the server is stopped.

**A kill loses what is still held**: by NFS, writes to files not yet closed or
synced, which the program writing them has not been told are safe; by FUSE, up
to 5 seconds of writes, to files already closed too, unless `fsync`ed. A program
that reads a mounted checkout's folder directly, not through the mount, may also
see it up to 5 seconds late. `smb` writes through.

## Sharing with a virtual machine (remote-fs)

    checkout share c [--rw]      prints STATE/shares/c.sock and serves it in the
                                 background; read-only without --rw
    checkout share c --json      returns the same path in the socket field

VM clients can read `socket` from that JSON object. A `ctl share` or admin
socket request with `{"checkout":"c","writable":true}` returns the path in
`ok.socket`. Omit `writable` for a read-only share.

It speaks remote-fs version 1, what `ovnfs share` serves to a virtual machine's
shared home (`--remote-fs home:SOCK[:rw]`), written from ovnfs's public source
(MIT). Only your own user may connect. It runs until the checkout is removed or
`serve stop`; sharing again prints the same socket, and with the other of the two
modes makes it anew. **Untried against a virtual machine**: the test speaks the
frames itself. `--kernel`, for ovnfs's own guest kernel driver, is not there:
it takes that driver and a virtual machine monitor with a device for it.

With a second argument, `share c HOST[:PATH]` shows the checkout to another
machine over ssh, as before.

## SMB

    checkout smb fix-dates                        serves until you stop it
    checkout smb snap:1 --listen 0.0.0.0:4450     read-only, for other machines

It prints the share, the port, the user `checkout` and a password made for this
run, then answers SMB 3.1.1, or SMB 2.1 to a client that does not offer it:

    smbclient //127.0.0.1/fix-dates -p PORT -U checkout%PASSWORD
    mount -t cifs //127.0.0.1/fix-dates /mnt -o port=PORT,user=checkout,vers=3.1.1

- It listens on 127.0.0.1 unless `--listen` says otherwise. The password is
  proven by NTLMv2 and never sent. What passes is signed if the client asks, and
  **encrypted if the client asks** (SMB 3.1.1, AES-128-GCM); the server does not
  insist, so from another machine use `--client-protection=encrypt` or `seal`.
  What is not encrypted is signed with HMAC-SHA256 for a client that offers it,
  as Samba does, else with AES-CMAC, as Linux expects.
- Byte-range locks are kept among those connected, and a client that would wait
  for one waits. Programs on this machine read and write without asking.
- A client that asks for an SMB lease may cache what it reads of a file and keep
  the handle after its program closed it. When someone else opens the file, or
  it changes beside the server (seen within half a second), the lease is broken,
  and an open waits up to 35 seconds for a client that has to answer. With
  `smb_write_cache: true` in the settings (or `CHECKOUTS_SMB_WRITE_CACHE=1`) a
  client that is alone with a file may also cache what it writes; off by
  default, since programs here read the checkout's files without asking. No
  oplocks of the old kind and no folder leases.
- A watcher is told what SMB clients change as they do it: added, removed,
  modified, renamed. What is done beside the server is found by comparing the
  folder, twice a second while someone waits, so a file made and removed between
  two looks is not told.
- Links in the checkout are not shown: following one here could lead out of it.
- Tested with `smbclient`, `smbtorture`'s `smb2.lock` and `smb2.notify` tests
  named in `smb.test.mjs`, and Linux's own `cifs` in a virtual machine
  (`cifs.test.mjs`), and `mount_smbfs` on a Mac; not with Windows.

## Mounted checkouts

    checkout new . --name big              mounted, if the folder has Git
    checkout new . --name big --copy       a copy on disk
    checkout run -- npm test               in a mounted one, then removed

`diff`, `apply`, `snap`, `fork` and `rm` work on both kinds; on a mounted one
`diff` reads only what was written. What differs:

- Package folders, and ignored files brought with `--with` or a `local` rule, are
  **the folder's own until the checkout writes them**: an install run in the
  folder afterwards shows in the checkout. A copy keeps them as they were, which
  is what `ovnfs` documents of its cache paths: a fence at the moment of opening.
  Writes in a checkout never reach the folder either way. `--take` always copies.
  For a copy that does follow the folder, name it with a rule, `cache
  node_modules`: then it is the folder itself, and writes reach it too.
- `serve stop` and a restart of the Mac unmount it. It is mounted again when the
  server next starts: by `serve start`, or by the next command that needs it.
  Until then its folder is empty.
- `git status` run inside it reads every file once, since Git cannot tell that
  they are unchanged.
- Reading through NFS is slower than reading a copy.
- `grep`, `glob` and `ls` look at it in Git and in the private folder, so they
  neither mount it nor read through the mount.

## Linked machines

    checkout link me@box                      link it
    checkout link me@box --remote-bin ~/bin/checkout
    checkout link                             what the linked machines have open
    checkout new me@box:fix-dates             open one here, lazily
    checkout push fix-dates-1                 put what was changed here into it
    checkout attach fix-dates --to me@box --lazy    mount it over there until stopped
    checkout unlink me@box

A linked machine needs `checkout` and `git` on the `PATH` that `ssh` gives a
command, or `--remote-bin` to say where `checkout` is. Opening one of its checkouts fetches the list of files and Git's tree
objects; each file is fetched the first time it is read, over a new `ssh`
connection each, so reuse connections (`ControlMaster`) if there are many.
`apply` does not work on it, having no folder here: `push` and `pull` do.

`attach --lazy` forwards a port there to this server with `ssh -R`, and the other
machine mounts from it. A Mac does that with its `mount_nfs` and needs no
`checkout`. A Linux with no `mount_nfs` mounts by FUSE, with `checkout` there
(put there as `send` does) passing what its kernel asks to this server; that
mount ends when the server here restarts. It reads files as it uses them, what it writes is written here, and
it is unmounted when the command ends. While it is attached, programs on that
machine can reach the server's port. A change made through `attach` can take up
to 5 s to show in the checkout's own mount here, which keeps what it read for
that long; so can a change a `push` made in a linked checkout over there.

    checkout share fix-dates me@box           show it there, read-only, until stopped
    checkout share fix-dates me@box --rw      and let it write

`share` is `attach --lazy` for a checkout you have, and the server itself
refuses changes unless `--rw`. A virtual machine needs neither: give it the
checkout's folder (`tools/microvm`).

## Mesh

    checkout mesh relay --listen 0.0.0.0:4400           on a machine all can reach
    checkout mesh setup --relay 203.0.113.7:4400        on the first; prints a token
    checkout mesh join TOKEN --name laptop              on each other one
    checkout mesh setup --relay off --direct 10.0.0.1:4500      or with no relay
    checkout mesh join TOKEN --direct 10.0.0.2:4500             (all give --direct)
    checkout mesh ls                                    the members, and who is there
    checkout mesh rm laptop
    checkout mesh leave

Members then go by their names: `attach --to`, `send`, `pull`, `push`,
`run --on`, `share` and `new NAME:CHECKOUT` take them, before any `ssh` host of
the same name. Two members need not reach each other, only the relay. A member
needs no Remote Login and no `ssh` setup: the mesh runs an `sshd` of its own and
connects with a key of its own, so `send` leaves a linked checkout there as it
does on any machine. It does use the OpenSSH programs that macOS and Linux have.

Two members behind routers connect to each other directly when the routers let
them (**hole punching**). The relay tells each where it sees the other, both
connect there at once, and the relay is out of the way. Some routers give a new
port to each destination; then nothing connects in 1.5 seconds, what passes goes
through the relay, and that pair is not tried again for ten minutes.
`mesh/log` in the state folder says which way was taken. It has been tried
between two networks behind address translation made for the test on Linux, not
across real home routers, and it is IPv4 only.

`--direct ADDRESS:PORT`, on `setup` or `join`, says where other members reach
this machine itself. A member that gave one is connected to there first, relay
or not, and by the relay only if that does not answer within a second. With
`--relay off` there is no relay at all, so every member needs one. No relay is
hosted for you, as `ovnfs` hosts one: run your own, which does the same work.

- Each member runs an `sshd` of its own, as you, on 127.0.0.1 and on the
  `--direct` address if you gave one, which others on that network can then try.
  It takes the other members' keys alone. So what
  passes is `ssh` from end to end, and the relay cannot read it. No system
  setting is changed, and no key in `~/.ssh` is used.
- **A member can run anything as you on every other member**, as anyone you give
  `ssh` access can. Add only your own machines.
- A token works once, to join. It holds a key, so pass it on as you would one.
- The machine that ran `setup` keeps the list: it has to be there when another
  joins or is removed. `mesh setup` there prints the next token. A member that
  was away learns of changes within a minute of being back.
- A member is there while its end runs: any command that uses the mesh starts
  it, as does `mesh up`; `mesh down` stops it. It does not start by itself after a
  restart of the machine.
- The relay is given as a number, `ADDRESS:PORT`: names are not looked up. It
  keeps nothing on disk.

## Admin socket

A program that keeps one connection open, as with `ovnfs`, dials the `socket`
that `serve status --json` shows: frames of a length in four bytes, little end
first, and that much JSON, at most 16 MiB. It says `{"hello":{"client":"NAME"}}`
and gets `{"welcome":{...}}` of version 5, then sends `{"id":N,"OP":{...}}` for
`{"id":N,"ok":...}` or `{"id":N,"error":{"code":...,"message":...}}`, and
`{"cancel":N}`. `subscribe` is followed by `{"event":{NAME:{...}}}` frames. The
operations and their arguments are those of `checkout ctl`; the fields of the
answers are what `checkout --json` prints.

## Events, settings and version

    checkout subscribe                                  what happens, one JSON line each
    checkout --mount /Volumes/x/co --state ~/co ls      other places, before the command
    checkout version --json
    checkout update [--check]                           take a newer build

`update` needs a release address, `release:` in the settings file or
`CHECKOUTS_RELEASE`: an `https` address or a folder that holds, for each kind of
machine, `checkout-SYSTEM-MACHINE` (as `uname -s` and `uname -m` say, the first
in lower case) and its `.sha256`. With `release_key:` (an `ssh-ed25519 AAAA...`
line) it also needs `.sig`, made by
`ssh-keygen -Y sign -f KEY -n checkout FILE`, and plain `http` is then allowed.
The build is checked, run once to ask its version, and put in place of this one
only if newer. Nothing here publishes a build.

`subscribe` prints each event from the moment it starts until Ctrl-C: `new`,
`fork`, `snap`, `drop`, `apply`, `rm`, `send`, `pull` and `push`. No server is needed
for this: the commands append to `events.jsonl` beside the records, and it follows
that file. Checkouts go to `~/agent-checkouts` and records to
`~/.local/state/checkouts`. `--mount` and `--state` change that, then
`CHECKOUTS_DIR` and `CHECKOUTS_STATE`, then `mount:` and `state:` lines in
`~/.config/checkouts/settings`, in that order. `version` prints the version and
the Blood it was built with.

## Landing commits

    checkout land fix-dates          onto the branch the folder has checked out
    checkout land fix-dates --dry-run

`land` does what `ovnfs` documents for it: the commits made in the checkout go
onto that branch as a fast-forward, and the files they changed are merged into
the folder, whose uncommitted edits stay, as if you had committed there. It
refuses, before writing anything, a detached `HEAD`, staged changes on the
commits' paths, a branch that moved on (`--rebase` replays a clean checkout's
commits), uncommitted changes in the checkout (`--skip-dirty` leaves them there,
unless the commits change the same path), and both sides changing the same
lines (`--markers` writes the markers into the folder and leaves the branch).

`apply --branch NAME` puts the commits made in the checkout on a branch of the
folder's repository. The files there stay as they are, except on the branch the
folder has checked out.

- An existing branch only moves forward. The one the folder has checked out moves
  with its index and the files the commits change, as a `git pull` would, so
  `git status` there never shows the work as undone. If any of those files has
  an uncommitted change, staged or not, or an untracked file stands where one is
  added, nothing moves and the files are named. Other uncommitted work stays.
  `ovnfs` moves only the branch and the index here, leaving the files to read as
  modified. A branch checked out in another worktree is refused.
- If any commit touches a secret (see `SECRETS`), nothing lands, even if a later
  commit takes it out again.
- Changes that were not committed are named, not landed.
- Commits are copied to our own store and looked at there, so an agent's Git
  settings are not run, and it cannot change the commits after the check.
- For work to be committed, open the checkout with `--rev HEAD`. Otherwise it
  also holds your own uncommitted edits, and `git commit -a` there takes them.

A mount by NFS or FUSE takes hard links, named pipes and sockets; SMB shows
neither pipes nor sockets and cannot link. What goes through a pipe or a socket
stays with whoever mounted, and neither is ever in `diff`, `apply` or a
snapshot. Device nodes are refused. A hard link becomes two equal files when it
is applied, and after a restart of the server a mount counts its two names as
two files, though they remain one on disk.

## Windows drive from WSL

To launch from PowerShell, build the pair on x86-64 Linux with Go, Blood
0.0.23 and `file`. Run
`bash tools/checkout/build-windows.sh --wsl /tmp/checkout-win` from the
repository root. Copy both files together to a folder visible to WSL.
Run `.\checkout.exe --help` from that folder. Set `CHECKOUT_WSL_DISTRO` to
select a distribution with Bash and `wslpath`, or use the WSL default.

The Windows launcher runs the adjacent `checkout-linux` engine. It translates
absolute Windows paths, preserves drive letters for mounts and passes through
standard input, output and the engine's exit status. A drive root such as
`D:\` becomes a Linux path for `new` but stays a Windows drive for `mount`
and `unmount`. For `--take`, write the source as a Windows or Linux path
and the destination as a checkout-relative Linux path. Use `run --` before
a child command to pass its arguments unchanged, including Windows paths
intended for a Windows program. The launcher needs WSL for every command.

```powershell
.\checkout.exe new 'C:\work' --copy --name c --take 'D:\test data:fixtures'
.\checkout.exe run --dir='C:\work' -- printf '%s\n' 'D:\test data'
```

Both drive modes need WSL interop, localhost forwarding and a free drive letter.
The server listens on loopback with a fresh password for each mount.

### Windows SMB client

On Windows 11 24H2 or Windows Server 2025 and newer, use a PowerShell session
with permission to [map an alternate SMB port](https://learn.microsoft.com/en-us/windows-server/storage/file-server/smb-ports).
With an existing checkout named `c`, run these commands in the same Windows
account and WSL distribution.

```powershell
.\checkout.exe mount c O: --proto smb
Get-ChildItem O:\
.\checkout.exe unmount O:
```

A drive letter defaults to SMB. The Windows client receives the mapping
through [New-SmbMapping](https://learn.microsoft.com/en-us/powershell/module/smbshare/new-smbmapping).
The password travels over stdin. Checkout removes it from the server's
startup file before mapping. The drive is nonpersistent. Close open files
before unmounting. Checkout checks the remote share before
[removing the mapping](https://learn.microsoft.com/en-us/powershell/module/smbshare/remove-smbmapping).
If removal fails the server stays available so the operation can be retried.

### WinFsp

For older Windows systems or an explicit WinFsp mount, install
[WinFsp and rclone for Windows](https://rclone.org/commands/rclone_mount/#windows).
Make sure `rclone.exe` is on the WSL path. Run
`.\checkout.exe mount c O: --proto winfsp`. The command serves the drive
through [rclone SMB](https://rclone.org/smb/) and stays in the foreground.
Close open files and wait for pending writes to finish before stopping it
with Ctrl+C. The standalone `win-fsp-serve` Unix socket remains available
separately for clients and tests.

## Not carried over from ovnfs

- A hosted relay: you run `checkout mesh relay` yourself, which does the same
  work for your own machines.
- A loaded guest module `ovnfs.ko`: `share --kernel` speaks that protocol, and
  `kfs.test.mjs` is a userspace guest. A real guest still needs the module and a
  VMM doorbell.
- A standalone Windows engine without WSL. `bash tools/checkout/build-windows.sh`
  requests `x86_64-pc-windows-msvc` and checks the PE file type. Blood 0.0.23
  now reaches the native link step. The Linux E2B image lacks the Windows
  SDK and MSVC libraries. The Windows target uses socket polling through
  Blood and falls back to the relay for connections that would need port
  sharing. Both drive mappings use the Linux engine and still need a live
  Windows test.
- No releases are published: `update` takes them from where you put them.

Submodules and repositories inside the folder come with their files and a git
directory of their own, so `git` works in them in the checkout, and forks take
them as they are. What you do inside one is for git there: `diff`, `apply` and
`land` say so and leave it, and `rm` asks for `--force` while it holds work. Where
it cannot be given (no commit yet, or a git directory kept somewhere else) it is
left out and named. `--rev`, `--from` and `--base` start them empty.

`rm` deletes the files for good, so it asks for `--force` if changes were neither
applied nor in a snapshot.

## Speed

    checkout bench [DIR]          the same reading and writing on a disk and a mount
    checkout tune [--project DIR] [--proto P] [--runs N] [--max-regression SHARE]

`bench` reads and writes a 32 MiB file in 1 MiB and 4 KiB pieces, in folders of
its own that it removes. `tune` measures your settings, then protocols and NFS
transfer sizes (and, with `--project`, held writes and `cargo build` three
times), each on a server and a mount that are thrown away. A setting that loses
more than `--max-regression` on any one workload is out; of the rest the best
mean wins, no gain counting for more than twice. It is written to your settings
only if you answer yes.

A Git repository of 20,001 tracked files (80 MB) and 60,000 package files (240 MB),
made for this, on an 8-CPU Linux machine with ext4, medians of three runs:

|        | mounted | `--copy` |
| ------ | ------- | -------- |
| `new`  | 0.22 s  | 1.8 s    |
| `diff` | 0.06 s  | 0.03 s   |
| `rm`   | 0.14 s  | 0.03 s   |

Reading is what a mount pays for. The 20,001 tracked files alone:

|                              | NFS mount | FUSE mount | copy   |
| ---------------------------- | --------- | ---------- | ------ |
| read all tracked files, once | 4.3 s     | 2.1 s      | 0.37 s |
| the same again               | 1.4 s     | 1.0 s      | 0.37 s |
| first `git status` inside    | 1.3 s     | 0.3 s      |        |
| the next `git status`        | 0.04 s    |            |        |

A checkout's own NFS mount goes by what it was told of a file for 5 seconds. Before,
at 1 second, `git status` took 2.1 s and then 0.29 s; reading is the same. The
client already lists with `READDIRPLUS` (without it `ls -lR` takes 1.1 s, not
0.14 s).

An NFS mount asks the server for each file read the first time (`GETATTR`,
`ACCESS`, `READ`), one round trip after another, so it stays about twelve times
slower than a copy however quick the server is. Linux can be told not to ask
again on open (`nocto`), which made a second read 0.37 s; macOS's `mount_nfs`
has no such option. **Where a job will read most of the tracked files, such as a
full build, a test run or a search with another tool, open it with `--copy`.**
The mount pays off where a job touches a part of the files, or where package
folders are large. `checkout grep` and `glob` do not go through the mount.

`rm` of a copy leaves the deleting to a process of its own. Linux copies the data,
where macOS shares it, so a copy on a Mac may well be quicker than here, and
**the mounted way has not been measured on a Mac**. For copies, on this
repository on a Mac (13,156 files and 13 package folders holding some 100,000
more), three runs each: `new` 5.2 to 6.1 s, `rm` 0.2 to 0.3 s; `ovnfs new` took
1.7 s.

## Tests

Build `checkout` with Blood 0.0.23. Use Git 2.50 or newer for `apply`.

    blood build -o checkout && node --test --test-concurrency=1 *.test.mjs

`serve.test.mjs` mounts for real and starts an `sshd` of its own on 127.0.0.1.
On Linux, ordinary mounts use `/dev/fuse` and `fusermount3`. The NFSv3 and NFSv4
integration tests also exercise the Linux kernel clients. Run the full Linux
suite as a regular user in a disposable VM with noninteractive `sudo`.
The mesh tests use network namespaces, change IP forwarding and need `ip`,
`ping` and `iptables` to simulate routers.

On Debian the network tools come from `iproute2`, `iputils-ping` and
`iptables`. The `hsm-blood` E2B template already includes them. To run the
two router and relay cases there after building, start in `tools/checkout`
and isolate forwarding changes in a fresh network namespace. The test
process runs as the original user.

```bash
export PATH="$PATH:/usr/sbin:/sbin"
sudo -n unshare --net --mount --propagation private /bin/bash -ec '
  ip link set lo up
  exec sudo -n -u "$1" env PATH="$2" "$3" --test --test-timeout=75000 \
    --test-name-pattern="^behind two routers|^two machines that cannot" mesh.test.mjs
' mesh "$(id -un)" "$PATH" "$(command -v node)"
```

Check for two passes and no skips. Without noninteractive `sudo ip netns`
the tests are skipped.

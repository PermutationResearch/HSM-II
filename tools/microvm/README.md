# microvm

Small Linux machines on a Mac: one for a single command, or one that stays, can
be paused, and can be copied. It replaces what we used of vibemon.

    microvm run --dir CHECKOUT -- /work/program ARGS
    microvm run --dir CHECKOUT --rw --disk system.ext4 -- sh -c "make test"

The command sees the folder as `/work`, read-only without `--rw`, and nothing
else of the Mac. It runs as an ordinary user, or as root of the machine with
`--root`. Its exit code becomes yours; 124 means it ran out of time, 125 that
the machine failed.

Without `--disk` the machine holds no shell and no tools, so only static Linux
programs in the folder can run. `--disk` takes an ext4 image with a Linux
system in it. What is written to it is kept in memory and lost at the end, or
kept for good in the machine's own copy with `--own-disk`. The image itself
stays as it was either way. The copy takes no room until something changes, so
the image and `MICROVM_HOME` have to be on the same APFS disk.

    --net                      a network of its own, behind the Mac's address
    --share FOLDER:/PLACE[:rw] another folder; may be given again
    --env NAME=VALUE, --folder /PLACE, --input, --terminal

Without `--net` no network device is attached. With it the machine reaches the
internet and also what the Mac can reach at home or at work: there are no rules
for where it may go. Before macOS 26 all machines share one network, and copies
of one snapshot cannot use it at the same time.

## Images

    microvm run --image node:22 -- npm test
    microvm build . --as app [--arg A=1] [--target STAGE] [--file Dockerfile]
    microvm start one --image app
    microvm images [--json] [--remove NAME] [--prune]

An image comes from a registry, Docker Hub's by default, or from a Dockerfile.
Its hashes are checked, and it is unpacked inside a machine, so nothing of it
touches the Mac. Without words to run, the machine runs what the image says; its
variables, folder and user hold too. A registry that needs a login is used with
what `docker login` wrote in `~/.docker/config.json`, but not with a keychain.

A build starts one machine for each stage and keeps the disk after every step, so
the next build goes on from the first step that changed. `--prune` throws these
away. Known are FROM (also stages), RUN (also `<<END`), COPY and ADD of files,
patterns and archives, `--from`, `--chown`, ENV, ARG, WORKDIR, USER, SHELL, CMD,
ENTRYPOINT and `.dockerignore`. LABEL, EXPOSE, VOLUME, STOPSIGNAL and HEALTHCHECK
have no effect. Secrets, `--chmod`, ONBUILD and ADD of an address are refused. A
`--mount=type=cache` is read over, so what it holds ends up in the image.

With `--start COMMAND --ready COMMAND` the finished image is started, and saved
as a snapshot of the same name once the second command succeeds.

A folder that contains your home folder is refused.

## Machines that stay

    microvm start build --dir CHECKOUT --rw --disk system.ext4
    microvm exec build -- npm ci            as often as you like
    microvm snapshot build ready            a template: save it as it is now
    microvm start try-1 --from ready        a copy, with its programs running
    microvm run --from ready -- npm test    a copy for one command
    microvm pause build                     to disk; its memory is free again
    microvm resume build                    `exec` does this by itself
    microvm list [--json]
    microvm stop build
    microvm forget ready

What a command leaves running goes on after it, through a pause and in copies.
Up to 63 commands run at once. A command is stopped when its time is up or when
nobody waits for it any more. `--detach` starts one that nobody has to wait for:

    microvm exec build --detach -- npm run dev      prints its number
    microvm ps build [--json]
    microvm logs build 1 [--follow]                 the first 64 MiB are kept
    microvm kill build 1 [--signal 9]

Files, ports and a shell:

    microvm cp notes build:/tmp/notes        folders too, and back
    microvm forward build 3000 [--as 8080]   for programs on this Mac; no --net needed
    microvm exec build --terminal -- sh

`start --idle 600` pauses a machine by itself after ten minutes in which nobody
used it and no command ran.

- A copy sees the folders of its snapshot, or another `/work` with `--dir`. It
  may change them only with its own `--rw`.
- A machine is not paused or saved while someone waits for a command in it.
- After a pause and in a copy the time of day is set, the random numbers are
  new, and the folder is mounted again. A program that had files of `/work`
  open has to open them again.
- A saved machine holds what was in its memory, secrets too. Only you can read
  the files, which are in `~/.local/share/microvm` or `MICROVM_HOME`.
- A disk image must not change while a saved machine relies on it; if it has,
  the machine is refused.
- macOS opens a saved machine only on the Mac that saved it.
- After a restart of the Mac, machines that were not paused are lost.

On an M-series Mac with an external disk, an empty machine of 512 MiB took
0.4 s to start, 0.3 s to copy and 0.4 s to pause; its snapshot was 21 MB.

## Limits, events and volumes

    microvm start job --minutes 30                 thrown away after half an hour
    microvm start job --seconds 90 --at-end pause  or written to disk then
    microvm timeout job --minutes 5                a new end, from now; nothing takes it away
    microvm start w --count 3 --tag team=red       w-1, w-2, w-3: all or none
    microvm list --tag team=red --state running
    microvm fork job --count 4 [--as NAME] [--rw]  copies of a running machine
    microvm metrics job [--json]                   processors, memory and disk now
    microvm events [job] [--json]                  what happened, also to machines that are gone
    microvm webhook add https://... [--event sandbox.lifecycle.killed] [--secret S]
    microvm webhook list, microvm webhook remove ID
    microvm volume create data, volume list, volume remove data
    microvm start job --volume data:/data          or data:/data:ro

A lifetime counts while the machine runs; one that goes on after it was paused
at its end gets as long again. A copy is made through a snapshot that is thrown
away, so the machine stands still for a moment.

A webhook gets each event as JSON, three times at most until it answers 2xx.
`e2b-signature` is the SHA-256 of the secret followed by the body, in base64
without `=`, as E2B signs them.

A volume is a folder under `MICROVM_HOME`. It has no size of its own: it can
fill the disk it is on.

## Setup

Needs an Apple Silicon Mac, Rust's `aarch64-unknown-linux-musl` target (only
its musl library and linker) and a guest kernel. `vmon-kernel-aarch64` from a
vibemon release works. Put it at `~/.local/share/microvm/kernel` or name it in
`MICROVM_KERNEL`.

    ./build.sh

`build.sh` signs the program locally with the virtualization entitlement;
without it macOS refuses to start a machine.

## How it works

Each machine has a keeper, `microvm hold`, which owns it and answers on a socket
in its folder (`keeper.blood`). `use.blood` is the other end of that socket:
commands, files and ports. `images.blood` and `recipe.blood` make the disks.
`wire.blood` is how they talk. `native/vm.m` starts,
saves and restores the machine through Apple's Virtualization framework.
`native/guest.c` is the first program in the guest: it mounts, asks for a network
address, runs commands and carries their input and output. Both are C because the
framework is Objective-C and Blood cannot link Linux programs on this Mac.

The guest is not trusted. A file copied out of it cannot land outside the folder
you name, not even through a link.

## Not carried over

vibemon's server and E2B API, rules for where a machine may connect, and the Rust provider's grant protocol in
`crates/company-os-remote-exec`, which still uses `vmon`. `tools/parity` lists
every feature.

## Tests

    ./build.sh && MICROVM_KERNEL=... node --test *.test.mjs

They start real machines. Those with disks need `mke2fs`, as images do:
`brew install e2fsprogs`. `blood test` checks how recipes are read.

# microvm

Small Linux machines on a Mac, without a network: one for a single command, or
one that stays, can be paused, and can be copied. It replaces what we used of
vibemon.

    microvm run --dir CHECKOUT -- /work/program ARGS
    microvm run --dir CHECKOUT --rw --disk system.ext4 -- sh -c "make test"

The command sees the folder as `/work`, read-only without `--rw`, and nothing
else of the Mac. It runs as an ordinary user. No network device is attached.
Its exit code becomes yours; 124 means it ran out of time, 125 that the machine
failed or the command printed more than 8 MiB.

Without `--disk` the machine holds no shell and no tools, so only static Linux
programs in the folder can run. `--disk` takes an ext4 image with a Linux
system in it; writes to it are kept in memory and lost at the end.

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
A machine runs one command at a time. A command is stopped when its time is up
or when nobody waits for it any more. `exec` keeps output and errors apart.

- A copy sees the folder of its snapshot, or another one with `--dir`. It may
  change it only with its own `--rw`.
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

## Setup

Needs an Apple Silicon Mac, Rust's `aarch64-unknown-linux-musl` target (only
its musl library and linker) and a guest kernel. `vmon-kernel-aarch64` from a
vibemon release works. Put it at `~/.local/share/microvm/kernel` or name it in
`MICROVM_KERNEL`.

    ./build.sh

`build.sh` signs the program locally with the virtualization entitlement;
without it macOS refuses to start a machine.

## How it works

`main.blood` packs the guest program and the command into a memory archive.
`native/vm.m` starts it through Apple's Virtualization framework.
`native/guest.c` is the only program in the guest: it mounts, runs the command,
kills whatever is left, reports the exit code and powers off. For a machine that
stays, it takes one command after another from the host instead. Both are C
because the framework is Objective-C and Blood cannot link Linux programs on
this Mac.

Each machine that stays has a keeper, `microvm hold`, which owns it
(`stay.blood`). It answers on a socket in the machine's folder. macOS saves and
restores the machine.

## Not carried over

vibemon's server, its E2B API, templates built from recipes, and the Rust
provider's grant protocol in `crates/company-os-remote-exec`, which still
uses `vmon`. roboomp is not ported: we only measured it against `oc persist`,
which stayed the default.

## Tests

    ./build.sh && MICROVM_KERNEL=... node --test cli.test.mjs stay.test.mjs

They start real machines. The disk test needs `mke2fs`.

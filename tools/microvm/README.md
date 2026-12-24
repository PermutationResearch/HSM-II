# microvm

Runs one command in a new Linux machine, then throws the machine away. It
replaces what we used of vibemon: one machine per command, a shared checkout
and no network.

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
kills whatever is left, reports the exit code and powers off. Both are C
because the framework is Objective-C and Blood cannot link Linux programs on
this Mac.

## Not carried over

vibemon's server, templates, snapshots, pause and resume, its E2B API, and the
Rust provider's grant protocol in `crates/company-os-remote-exec`, which still
uses `vmon`. roboomp is not ported: we only measured it against `oc persist`,
which stayed the default.

## Tests

    ./build.sh && MICROVM_KERNEL=... node --test cli.test.mjs

They start real machines. The disk test needs `mke2fs`.

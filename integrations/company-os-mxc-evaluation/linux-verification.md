# Native Linux sandbox verification

Run the native gate on a Linux host with Rust 1.84+, a C toolchain, Node 22.13+,
and the executor's locked npm dependencies installed:

```sh
npm --prefix services/executor ci
node services/executor/scripts/verify-linux-sandbox.mjs
```

The entrypoint exits **1** on macOS/Windows: a platform skip cannot count as
Linux evidence. It rebuilds the locked native launcher, pins that artifact,
disables the development unsandboxed override, and selects the local backend.
It runs direct coding-worker kernel probes without Node permission flags,
followed by the kernel sandbox, shared process lifecycle, local executor,
code-mode host, execution boundary, and execution evidence suites.

The direct probes establish that arbitrary shell execution and loopback sockets
work outside confinement, then check that the coding-worker profile denies
them. Snapshot reads and `/dev/null` writes must work; workspace/outside writes
and outside secret reads must fail with a permission denial. A successful
startup is required, so an unavailable kernel mechanism cannot count as a
successful denial. The admitted executable inode must match the command; a
different admitted entry must be refused before worker output.

For Docker, run as an unprivileged user and disable **only the outer Docker
seccomp filter** with `--security-opt seccomp=unconfined`. The syscall suite has
an unsandboxed `unshare(CLONE_FILES)` positive control; Docker's default filter
can block that operation before our launcher installs its policy. This is an
evaluation environment requirement, not a production launcher permission.
No privileged container is needed. Mount source read-only, copy it to container
storage, install dependencies there, and build there; do not reuse host-built
native artifacts or host npm platform addons.

## Evidence from 2026-10-09

Saved outputs: [native gate](native-gate.linux-arm64.log),
[adapter and regression probes](adapter-probe.linux-arm64.log), and
[blocked MXC SDK report](results.sdk.linux-arm64.blocked.json).

The existing stopped Colima VM was started for this run. Its native host was
Linux `6.8.0-117-generic`, arm64. The disposable container used official Rust
1.90 slim Bookworm, pinned arm64 image digest
`sha256:13c63e00aecdc716d04866b340403995b9ddb0e0c7fcc097dea9c62119191715`,
and Node 24.0.0 arm64 (official archive checked against its published SHA256).
The gate ran as uid 1000, with root-owned Node, and the outer Docker seccomp
filter disabled. The disposable containers and downloaded lab images were
removed after verification; Colima was restored to its original stopped state.

Final native gate: **129 tests; 121 passed, 0 failed, 8 skipped** in 12.2 seconds.
Seven skips were macOS probes; one was the x86_64-only x32 syscall probe. The
cleanup-permission tests ran because the executor was unprivileged. The direct
coding-worker kernel probes also passed.

An isolated tiny Cargo harness compiled the actual
`src/company_os/coding_worker_linux_sandbox.rs` adapter using Tokio's real
process API and libc, then executed the C behavioral probe extracted from
`compile_sandbox_probe` in `coding_worker_runtime.rs`. Snapshot read and stdio
passed; workspace/outside writes, home credential reads, and localhost sockets
were denied. The unsandboxed control failed the probe's denial assertion at
exit 20 because its workspace write succeeded. A temporary helper copy with
the `coding-worker` profile removed failed with `unsupported profile
coding-worker`; the production helper passed. The full root Linux Cargo build
was not run.

The executable-binding regression also failed against the previous helper:
admitting a workspace JavaScript file while commanding the Node binary
incorrectly launched the worker. The strengthened helper requires the admitted
entry to be the command and checks the actual opened executable inode.

Native execution also found a cancellation race before Linux launch
confirmation. The new public regression failed with exit 1 before the fix and
passed after it; the timeout-versus-late-terminal regression also passed after
the fix. A separate nonexistent-interpreter regression confirmed genuine
launcher spawn failure remains an error. Early cancellation never invents
confirmed sandbox evidence.

This evidence covers the kernel and distribution listed above. Windows and
Linux x86_64 runtime verification require their own hosts.

## MXC Linux SDK execution limitation

MXC SDK 1.0.0 was imported and executed with its Linux arm64 native engine and
matching Koffi 3.3.2 native addon, using Debian Bubblewrap 0.8.0. Discovery
reported the Bubblewrap backend as available. Its behavioral probes did not
start in the default Docker environment: the raw SDK result had exit 1 and
`bwrap: Failed to make / slave: Permission denied`.

A separate disposable container with **no host mounts or Docker socket**
tested the outer restrictions independently. Adding `SYS_ADMIN` did not fix
the mount failure under Docker's AppArmor profile, including as root. With
both the outer AppArmor and seccomp profiles disabled, root startup progressed
but failed with `bwrap: Can't mount proc on /newroot/proc: Operation not
permitted`. Nonroot startup remained blocked. This is an outer-container
limitation; it cannot be presented as a behavioral sandbox pass or a security
comparison against Company OS. Run the SDK evaluation on a native Linux host
where Bubblewrap can establish its mount namespaces to complete that comparison.

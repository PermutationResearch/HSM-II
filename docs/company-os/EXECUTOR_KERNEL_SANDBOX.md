# Executor kernel sandbox — per-OS guarantees

Status: 2026-07-28 · beads `hsm-executor-kernel-sandbox-cp1` (macOS layer) and
`hsm-executor-kernel-sandbox-http-linux-nk0` (default-on promotion + Linux layer)

This document states exactly what the kernel-level sandbox under the executor
worker lane guarantees on each operating system — including what it does NOT
guarantee. It exists so nobody infers Linux protection from macOS evidence.

## What this layer is

`services/executor/src/kernel-sandbox.ts` adds a second, kernel-enforced
boundary UNDER the executor's application-level containment (Node
`--permission --no-addons --disallow-code-generation-from-strings`,
`validateSandboxUserCode`, execution-evidence tokens). The escape tests
deliberately run workers with the application layer weakened (no Node
permission flags) and assert the kernel layer alone still blocks the escape —
that is the layer's reason to exist.

`resolveKernelSandbox(request)` returns `{command, args, attestation}`. On
Linux, `runSubprocess` records `attestation {mechanism, profile, enforced}` only
after the launcher confirms over a host-owned pipe that both Landlock and
seccomp were installed. The store-derived attestation is retained with the
same execution ID and returned for success, failure, timeout, interaction wait,
and resume; fields supplied by a worker result are discarded.

## Activation

| Env | Effect |
|---|---|
| `HSM_EXECUTOR_KERNEL_SANDBOX` | Legacy compatibility variable; model-authored `/execute`, `/resume`, and code-mode workers now require the kernel layer regardless of its value. |
| unset | Kernel layer remains mandatory for model-authored execution. |
| `HSM_EXECUTOR_UNSANDBOXED=1` | Generic resolver dev opt-out. Model-authored execution explicitly passes `unsandboxedOptOut: false`, so this cannot weaken `/execute`, `/resume`, or code mode. |
| `HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER` | Host-only packaged-launcher override for Linux deployment/testing. It must resolve to an absolute, executable, regular file owned by root/the executor UID and not group/world writable. Missing, relative, or failed launchers fail closed; there is no `PATH` fallback. |
| `HSM_EXECUTOR_WORKSPACE_WRITABLE=1` | Emergency rollback to the former writable ordinary-worker workspace profile. The default remains kernel read-only. |

## Per-OS guarantee matrix

| OS | Mechanism | Status | What is enforced |
|---|---|---|---|
| macOS (darwin) | Seatbelt (`/usr/bin/sandbox-exec`) profile | **Landed and mandatory for model-authored execution** | Deny-default profile. The ordinary `workspace` profile retains localhost-only access to the governed executor tool API. The `code-mode` profile has no workspace grant and **no network access, including localhost**; nested calls travel only over stdio to Rust. Process exec is pinned to the exact `node` binary. |
| Linux (x86_64/aarch64) | Landlock + seccomp launcher | **Landed and mandatory for model-authored execution** | Landlock grants only the pinned executable, its inode-bound PT_INTERP loader, the host Node process's exact loaded shared objects, measured public runtime files, the exact worker entry, and profile-scoped workspace access—never broad `/proc`, `/sys`, `/opt`, `/etc`, or `/usr` trees. The ordinary worker defaults to a read-only workspace. A one-shot `execveat` descriptor plus sealed `RLIMIT_NOFILE` permits only the initial Node exec; later `execve`, `execveat`, and loader trampolines fail. Seccomp rejects x32, namespace clone bits, clone3, cross-process memory/FD APIs, and privileged syscall families. Code mode also denies socket/socketpair/connect. |
| Windows / other | — | **Fail-closed** | No supported launcher: model-authored workers refuse to start. The generic resolver's explicit development opt-out does not apply to those lanes. |

Points that earn the word "honest":

- **macOS network denial is real here.** Unlike the grok-build note where the
  macOS network rule was a no-op, this profile's external-egress denial is
  asserted by escape tests that run a worker with NO Node permission flags and
  attempt outbound connections.
- **Linux evidence is Linux evidence.** The launcher is built as a standalone
  Rust 1.84 crate during executor packaging. Tests on Ubuntu 24.04 / Linux 6.8
  (aarch64) weaken the Node permission layer and prove an outside-workspace read
  fails, an inside read succeeds, a read-only write fails, code mode cannot
  create even a localhost socket, and an otherwise-successful
  `unshare(CLONE_FILES)` probe is denied only after seccomp is installed. The
  same suite proves all `CLONE_NEW*` bits, `clone3`, `process_vm_readv`, direct
  and fd-based loader trampolines, `/proc` root aliases, `/etc`, `/sys`, and
  `/opt` access are denied against non-vacuous baselines.
- **Architecture evidence is not interchangeable.** The repaired suite passed
  on real aarch64 (Linux 6.8) and x86_64 (Linux 6.17) kernels. The native x86_64
  focused suite includes the architecture-specific x32 denial, absolute-path
  `execveat` denial, and supervisor-death proof. QEMU user mode remains
  explicitly non-counted because it returns `ENOSYS` for Landlock and
  `process_vm_readv`. The final full executor suites covered 125 tests on each
  host: x86_64 passed 118 with 7 platform skips, aarch64 passed 117 with 8
  platform skips, and macOS passed 109 with 16 Linux skips.
- **The ordinary Linux worker retains TCP syscalls for its tool API.** Its real
  injected `tools.call` loopback E2E is pinned, while direct network/module APIs
  remain blocked by the application policy. Unlike code mode and unlike the
  macOS Seatbelt profile, the current Linux kernel layer does not itself filter
  an ordinary worker's TCP destination by IP; classic seccomp cannot inspect
  the pointed-to `sockaddr`. Do not overstate this as kernel-enforced
  localhost-only egress.
- **Vacuous-pass history.** An earlier revision of the escape tests passed
  vacuously when `sandbox-exec` was resolved at the wrong path
  (`/usr/sbin` vs `/usr/bin`): the spawn failed with ENOENT and the "escape was
  blocked" assertion trivially held. Tests now assert `result.error ===
  undefined` first, so a spawn failure can never masquerade as containment.
  Keep that pattern in any new escape test.
- **Per-ancestor traversal literals are load-bearing.** Omitting the ancestor
  directory literals from the profile caused SIGABRT before Node could start.
  If a profile change breaks worker startup, check those first.

## Known residuals (tracked, not hidden)

| Residual | Bead |
|---|---|
| The named `HSM_EXECUTOR_WORKSPACE_WRITABLE=1` rollback profile deliberately restores raw workspace writes; it is not the default and re-opens the lease/hashline bypass while enabled. | Operational rollback boundary |
| Ordinary Linux workers retain TCP syscalls for the governed loopback HTTP tool path; kernel-level IP-destination filtering is not claimed. Code mode denies sockets in seccomp. | Documented platform boundary |

## Cancellation process model

The host deliberately does not create a detached process group. Cancellation
uses `child.kill('SIGKILL')`, with a different complete lifecycle on each OS:

1. **macOS has no intermediate process.** `sandbox-exec` execs Node in place.
   Node's `--permission` denies
   `child_process` with `ERR_ACCESS_DENIED` unless `--allow-child-process` is
   passed, which the executor never does.
2. **Linux intentionally has a trusted supervisor and one confined child.**
   The supervisor is the process the host kills. Before installing Landlock
   and seccomp, the child arms `PR_SET_PDEATHSIG=SIGKILL` and rechecks that its
   expected parent still exists, closing the setup race. After confinement,
   process-form `clone`, `fork`, and `vfork` are denied, while group and
   cross-process signal syscalls are denied. Supervisor setup/runtime errors
   also kill and reap the child.

A `detached: true` + kill-the-process-group change was implemented and then
**deliberately reverted**: it would have traded an unreachable orphan case for a
real regression, because a worker in its own process group no longer receives an
operator's Ctrl-C through the foreground group.

Focused Linux proof waits for runtime sandbox confirmation, resolves the
supervisor's sole child through `/proc`, kills the supervisor, and requires the
confined child to exit. The process-boundary probe separately proves
process-form creation and cross-process signalling remain denied.

## Verifying locally

```sh
cd services/executor
node --import tsx --test src/kernel-sandbox.test.ts
npm test                                              # full executor suite
npm run build                                         # packages Linux helper on Linux
```

The test file selects real enforcement for the host OS. Run it on both macOS
and Linux before changing shared resolver or profile behavior; a single-host
run intentionally skips the other platform's kernel probes.

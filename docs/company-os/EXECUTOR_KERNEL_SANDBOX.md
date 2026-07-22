# Executor kernel sandbox — per-OS guarantees

Status: 2026-07-21 · beads `hsm-executor-kernel-sandbox-cp1` (layer landed) and
`hsm-executor-kernel-sandbox-http-linux-nk0` (promotion + Linux launcher)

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

`resolveKernelSandbox(request)` returns `{command, args, attestation}`;
`attestation {mechanism, profile, enforced}` is recorded as evidence with the
run. It is wired into `runSubprocess` (`sandbox.ts`).

## Activation

| Env | Effect |
|---|---|
| `HSM_EXECUTOR_KERNEL_SANDBOX` | Legacy compatibility variable; model-authored `/execute`, `/resume`, and code-mode workers now require the kernel layer regardless of its value. |
| unset | Kernel layer remains mandatory for model-authored execution. |
| `HSM_EXECUTOR_UNSANDBOXED=1` | Generic resolver dev opt-out. Model-authored execution explicitly passes `unsandboxedOptOut: false`, so this cannot weaken `/execute`, `/resume`, or code mode. |

## Per-OS guarantee matrix

| OS | Mechanism | Status | What is enforced |
|---|---|---|---|
| macOS (darwin) | Seatbelt (`/usr/bin/sandbox-exec`) profile | **Landed and mandatory for model-authored execution** | Deny-default profile. The ordinary `workspace` profile retains localhost-only access to the governed executor tool API. The `code-mode` profile has no workspace grant and **no network access, including localhost**; nested calls travel only over stdio to Rust. Process exec is pinned to the exact `node` binary. |
| Linux | Landlock + seccomp launcher | **NOT BUILT — fail-closed** | `resolveKernelSandbox` refuses to launch a worker at all unless `HSM_EXECUTOR_UNSANDBOXED=1` is explicitly set (dev-only). There is **no kernel enforcement on Linux today**; the refusal is the guarantee. Launcher + Linux CI escape tests tracked by `nk0`. |
| Windows / other | — | **Fail-closed** | Same refusal as Linux. No sandbox, no launch. |

Points that earn the word "honest":

- **macOS network denial is real here.** Unlike the grok-build note where the
  macOS network rule was a no-op, this profile's external-egress denial is
  asserted by escape tests that run a worker with NO Node permission flags and
  attempt outbound connections.
- **Linux has no enforcement, only refusal.** Do not read the macOS escape-test
  evidence as cross-platform. Until the Landlock+seccomp launcher lands and its
  escape tests run in Linux CI, the only Linux guarantee is that governed
  workers will not start.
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
| The `workspace` profile still grants raw `file-write*` on the workspace subpath, so worker code can bypass the lease/hashline-governed TOOL edit path with direct `fs` writes. Only the tool path is governed today. | `hsm-executor-sandbox-readonly-writes-1pn` |
| Linux launcher and HTTP-under-Seatbelt portability validation remain; macOS model-authored execution is already default-on and fail-closed. | `hsm-executor-kernel-sandbox-http-linux-nk0` |
| Linux Landlock+seccomp launcher and Linux CI escape tests. | `hsm-executor-kernel-sandbox-http-linux-nk0` |
| ~~`child.kill('SIGKILL')` kills the direct child only, so grandchildren could outlive cancellation.~~ **Retracted 2026-07-21 — not reachable, see below.** | — |

## Retracted residual: process-tree cleanup

An earlier revision of this document listed "grandchildren can outlive
cancellation" as a residual. That was measured on 2026-07-21 and is **not
reachable in this configuration**. Both would-be paths are closed:

1. **The worker cannot spawn descendants.** Node's `--permission` denies
   `child_process` with `ERR_ACCESS_DENIED` unless `--allow-child-process` is
   passed, which the executor never does. Verified directly: a probe granted
   full `--allow-fs-read` still failed to spawn.
2. **`sandbox-exec` does not fork.** It `exec`s into the node binary
   **in-place**, keeping the same pid — verified by having the worker print
   `process.pid` and observing it equals the `sandbox-exec` pid. So there is no
   intermediate process that a single `child.kill` would miss.

A `detached: true` + kill-the-process-group change was implemented and then
**deliberately reverted**: it would have traded an unreachable orphan case for a
real regression, because a worker in its own process group no longer receives an
operator's Ctrl-C through the foreground group.

**Revisit if** any lane is ever granted `--allow-child-process`, or if the
sandbox launcher changes to fork instead of exec (a Linux Landlock launcher
might). At that point the process-group kill becomes necessary, not optional.

## Verifying locally

```sh
cd services/executor
node --import tsx --test src/kernel-sandbox.test.ts
npm test                                              # full executor suite
```

The kernel escape tests only exercise real enforcement on macOS; on other
platforms they cover the fail-closed refusal path.

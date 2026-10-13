# MXC as a Company OS sandbox replacement candidate

Status: candidate accepted for evaluation; runtime adoption pending verification.
Assessment date: 2026-10-09. MXC production adoption remains gated. Shared native
execution and Linux worker implementation are tracked in
[sandbox portability](../company-os/SANDBOX_PORTABILITY.md).

## Decision

Evaluate Microsoft eXecution Container (MXC) as the replacement for Company OS's
custom low-level sandbox launch machinery. Prefer adopting an upstream execution
library when it can preserve our restrictions. Keep Company OS responsible for
tenant authority, approvals, capability dispatch, governed writes, budgets,
credential filtering, and durable execution evidence.

This is an architectural direction, not evidence that MXC is more secure. The
[native Mac comparison](../../integrations/company-os-mxc-evaluation/README.md)
now supplies behavior and launch-time evidence against published MXC 1.0.0.
Its exec-permission mismatch prevents a direct Mac replacement.

## Evidence snapshot

Upstream commit inspected: `a0b66e63c329d6dcf5efef0e3fa9920025722199`.
Use this revision for reproducible evaluation; select and pin a compatible
published SDK version separately before adding a production dependency.

- [MXC overview](https://github.com/microsoft/mxc/blob/a0b66e63c329d6dcf5efef0e3fa9920025722199/README.md)
- [Seatbelt guide](https://github.com/microsoft/mxc/blob/a0b66e63c329d6dcf5efef0e3fa9920025722199/docs/backends/seatbelt/seatbelt-backend.md)
- [Seatbelt profile implementation](https://github.com/microsoft/mxc/blob/a0b66e63c329d6dcf5efef0e3fa9920025722199/src/mxc-sdk/src/backends/seatbelt/common/profile_builder.rs)
- [Bubblewrap guide](https://github.com/microsoft/mxc/blob/a0b66e63c329d6dcf5efef0e3fa9920025722199/docs/backends/bwrap/bubblewrap-backend.md)
- [Rust SDK types](https://github.com/microsoft/mxc/blob/a0b66e63c329d6dcf5efef0e3fa9920025722199/docs/api-reference/rust/v1/types.md)

## Current boundaries and compatibility

| Surface | Current guarantee | MXC evaluation requirement |
| --- | --- | --- |
| Executor macOS kernel sandbox (`services/executor/src/kernel-sandbox.ts`) | Deny default; pinned Node exec; profile-specific workspace access; outbound host access only for tool-bridge lanes | Generated MXC Seatbelt grants unrestricted `process-exec` and `process-fork`. Preserve pinned exec through a reviewed override or an upstream capability before replacing this path. |
| Executor Linux launcher (`services/executor/native/linux-sandbox/src/main.rs`) | Landlock plus seccomp; admitted inode checks; one-shot exec; syscall restrictions; enforcement confirmation pipe | Bubblewrap supplies namespace isolation. Equivalence for object binding, exec, process creation, signals, and confirmation is unproven; namespace isolation alone does not establish it. |
| Native coding worker (`src/company_os/coding_worker_runtime.rs`) | Hardened worker and vendor CLI have separate trust tiers; non-macOS execution fails closed | Map each tier independently. Do not inherit vendor CLI permissions into hardened workers. |
| Code-mode host (`services/executor/src/code-mode-host.ts`) | No network; host-confirmed containment; stdio nested calls | Preserve zero-network execution, per-cell evidence, cancellation, and host-owned confirmation. |
| Rust code-mode transport (`src/company_os/code_mode_transport.rs`) | Explicit mechanism/profile/evidence acceptance check | Coordinate any new mechanism with the host contract. SDK success alone is not attestation. |
| VCS and staged shell | Separate profiles and governed write boundaries | Migrate after executor parity; do not expand filesystem writes to make a tool work. |

MXC's Seatbelt backend requires macOS 15 or later and applies `sandbox_init`
directly. Its raw `profileOverride` replaces filesystem/network/UI policy
generation: an override keeps profile ownership here and must not be presented
as enforcement of the ignored structured fields. Disable unnecessary nested PTY,
GUI, and Keychain access in hardened lanes.

For outbound tool-bridge access, evaluate the narrow loopback proxy endpoint
instead of enabling inbound traffic merely to obtain host access. Test actual
endpoint reachability and environment changes.

Seatbelt and Bubblewrap are process-scoped and do not support persistent
container lifecycle. Persistent code-mode execution must retain its owned live
process; generic MXC lifecycle APIs cannot supply persistence on these backends.

## Sequential evaluation and adoption plan

1. Build an isolated executor launch adapter against a pinned SDK. Preserve
   structured arguments, stdio/PTY ownership, sanitized environment, timeout,
   cancellation, and teardown. Reject policies the selected backend cannot
   enforce; do not fall back to unrestricted execution.
2. Run a common adversarial behavior suite against the current backend and MXC
   on native macOS and Linux hosts. Reuse the observable probes in
   `kernel-sandbox.test.ts`; assertions about a particular generated command or
   profile are not sufficient for parity. Record pass/fail/skip per host.
3. Verify permitted execution and denied operations: external secrets,
   workspace writes, symlink and inode swaps, external/host network access,
   exec/loader trampolines, namespace creation, cross-process access, inherited
   descriptors, and descendant survival after cancellation. Prove each denial
   probe can perform the operation in a controlled unrestricted baseline.
4. Preserve evidence ownership at `execution-boundary.ts` and the Rust admission
   layer. Record actual backend, policy identity, confirmation, and cleanup
   outcome. Never accept worker-authored enforcement claims.
5. Measure cold/warm startup, streaming latency, memory, packaging dependencies,
   and cancellation completion. Adopt per lane only after correctness passes and
   operational costs are acceptable; then evaluate coding-worker and VCS paths.

## Promotion and rollback

Promotion requires native-host parity evidence, review of permission differences,
supported SDK/OS packaging, and complete cleanup/evidence integration. Keep the
current backend available during the trial. Rollback selects that backend for
new runs and joins/cleans existing MXC work; it never bypasses confinement.

The unrestricted generated Seatbelt exec rule is a known blocker for a direct
default-policy replacement of pinned-exec lanes. Missing confirmation or an
unsupported required policy is also a refusal, not a reason to weaken a lane.

## Verification of this assessment

The native ARM64 Mac comparison ran 11 probes per backend with successful
unrestricted controls: current Company OS 11/11; MXC generated policy 8/11;
MXC with an owned profile plus required shell bootstrap grants 10/11. The direct
shell-exec probe demonstrates a remaining permissions gap in both MXC variants.
The exact current profile failed to launch through MXC. A finite MXC timeout
terminated its worker; launch timings are recorded with the raw results.

The initial kernel-sandbox suite passed 14 tests, failed 0, and skipped 17
Linux-specific tests on this Mac. Subsequent native Linux verification and the
published Node SDK evaluation are recorded in the portability document and
integration artifacts. Windows, PTY, general descendant cleanup, memory
measurements, and MXC runtime adoption remain pending. Keep the current
production Mac backend until the gate is satisfied.

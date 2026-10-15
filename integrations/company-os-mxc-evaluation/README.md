# Company OS versus MXC: native macOS comparison

Decision from the 2026-10-09 run: retain the current production Mac sandbox.
MXC remains a portability candidate, but the tested launch paths do not preserve
our pinned-executable boundary.

## Measured results

Host: macOS 26.5.1, ARM64, Node 24.21.0. MXC: published npm package 1.0.0,
using its native `mxc-exec-mac` binary and exact `1.0.0` JSON contract.
The downloaded archive's SHA-512 was checked against npm metadata:

```text
sha512-7aVR+GHVKveIknZmUtkAEFwUBp61qgEmhJRe1ZyKHJ274yWlKWB/ZfDP/u/whfmDyck0wRNKZN49atlF+SZt2Q==
```

| Observation | Company OS | MXC generated policy | MXC with owned profile and shell bootstrap grants |
| --- | --- | --- | --- |
| Correct results across 11 behavior probes | 11/11 | 8/11 | 10/11 |
| Read outside disposable workspace / follow escaping symlink | Denied | Denied | Denied |
| Write read-only workspace | Denied | Denied | Denied |
| Code-mode workspace read / host TCP connection | Denied | Denied | Denied |
| Tool-bridge host connection and stdout/stderr | Allowed | Allowed | Allowed |
| Spawn `/usr/bin/true` or `/bin/sh` | Denied | Allowed | Denied |
| Direct replacement with `/bin/bash`, without forking | Denied | Allowed | Allowed |
| Median launch-to-exit time, 10 samples | 44.8 ms | 89.2 ms | 85.3 ms |
| Sample p95 (maximum of 10 samples) | 47.0 ms | 89.9 ms | 90.8 ms |

All 11 unrestricted controls succeeded. Denial results therefore demonstrate
operations prevented by confinement, rather than broken fixtures. See
[raw results](./results.macos-arm64.json) for every exit, output, timing, binary
digest, and current-resolver digest. The script collects mismatches as evidence;
exit zero means collection completed, not that every candidate passed.

The exact current Seatbelt profile failed to launch through MXC. MXC starts
`/bin/sh -c`, whereas Company OS directly launches the pinned executable. On this
Mac, enabling bootstrap required `/bin/sh`, `/bin/bash`, and read access to
`/private/var/select`. Those added exec permissions are observable: the native
direct-exec probe succeeds under the adapted profile. Ordinary Node spawn probes
miss this difference because that profile still denies fork.

MXC's native 300 ms timeout completed in 316.8 ms, without the outer watchdog
firing, and its test worker was no longer alive. This proves this worker's finite
timeout behavior; it does not prove detached-descendant cleanup or SDK cancellation.

These timing samples compare native CLI launch-to-exit for a trivial Node
workload. They are not cold-start, throughput, or Node SDK FFI benchmarks.

## Reproduce

Requirements: native ARM64 macOS, Node 24+, and Apple's C compiler. Production
executor code is imported through Node's type stripping; no repository dependency
or runtime configuration is modified.

Download `https://registry.npmjs.org/@microsoft/mxc-sdk/-/mxc-sdk-1.0.0.tgz` into
temporary storage. Verify the archive against the integrity above before
extracting `package/bin/arm64/mxc-exec-mac`. Then run from the repository root:

```sh
node integrations/company-os-mxc-evaluation/compare.mjs \
  --mxc /absolute/path/package/bin/arm64/mxc-exec-mac \
  --output /absolute/path/comparison.json
```

The runner uses disposable files, an ephemeral loopback TCP listener, and a native
probe compiled in its temporary directory. It deliberately omits Node permission
flags so application restrictions cannot conceal kernel-policy differences.
It removes fixtures after completion. The surrounding execution environment must
allow localhost listeners and native sandbox installation. Codex's outer sandbox
refused the listener with `EPERM`; the recorded successful run used approved
execution outside that outer sandbox.

The production sandbox regression command also ran on this host:

```sh
cd services/executor
node --import tsx --test src/kernel-sandbox.test.ts
```

Result: 14 passed, 0 failed, 17 Linux-specific tests skipped.

## SDK evaluation

`sdk-evaluate.mjs` exercises the published SDK on the actual host and selects
Seatbelt, Bubblewrap, or ProcessContainer as appropriate. It uses successful
unrestricted controls, readonly files, a controlled localhost endpoint, stdio,
and awaited cancellation. An unavailable backend is a failed evaluation, never
a passing platform skip. It does not register an MXC production backend.

```sh
node integrations/company-os-mxc-evaluation/sdk-evaluate.mjs \
  --sdk-root /absolute/path/node_modules/@microsoft/mxc-sdk \
  --output /absolute/path/sdk-results.json
```

On this native Mac, SDK 1.0.0 matched 5/6 behavior requirements; arbitrary child
execution remained allowed. Streaming and awaited cancellation completed, with
the worker no longer alive. Full observations and startup samples are in
[SDK results](./results.sdk.macos-arm64.json). These samples came from a separate
run and should not be treated as a controlled performance ranking against the
earlier CLI measurements.

The native Company OS Linux gate passed 121 tests, with eight platform-specific
skips and zero failures, and the actual Rust worker adapter passed its isolated
native behavioral probe. The MXC Linux SDK comparison remains inconclusive:
Docker blocked Bubblewrap mount setup before behavioral execution. See
[Linux verification](./linux-verification.md) for the host, regression evidence,
and exact limits.

## Adoption gate and remaining comparison

Do not substitute the generated MXC policy for the current hardened Mac lane.
Before adoption, establish a direct executable/argv launch path or another
enforceable way to preserve the current exec restriction without extra shell
authority. Keep Company OS's governed writes and host-owned evidence contracts.

Node SDK FFI and awaited cancellation now have native Mac evidence. Windows,
PTY, detached descendants, inode races, memory consumption, candidate
external-egress probes, and production receipt integration remain unverified.
See [portability implementation](../../docs/company-os/SANDBOX_PORTABILITY.md)
for Linux verification and the remaining platform gates. MXC is not rejected for
other platforms by this Mac result. Follow the
[assessment plan](../../docs/plans/2026-10-09-company-os-mxc-sandbox-assessment.md)
for the remaining platform and integration gates.

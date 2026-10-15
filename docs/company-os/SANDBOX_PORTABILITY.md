# Company OS sandbox portability

The executor uses one internal native process interface in
`services/executor/src/sandbox-process.ts`. It accepts an executable and argument
array, prepares the native policy, exposes owned stdio, awaits readiness, retains
host-owned confinement evidence, and awaits termination/close. Code-mode,
ordinary executor subprocesses, and Python sessions use that lifecycle owner.

## Platform contract

| Platform / lane | Implementation | Availability gate |
| --- | --- | --- |
| macOS executor | Existing deny-default Seatbelt profiles | Native spawn, unchanged profile restrictions |
| Linux executor | Existing pinned ELF launcher with Landlock and seccomp | Trusted packaged launcher, kernel policy installation, host fd3 confirmation |
| Linux hardened coding worker | `coding-worker` profile through the same native launcher | Exact launcher path, admitted workspace/executable inode identities, dynamic ELF64 worker, kernel setup |
| Linux vendor CLI / attended worker | Unavailable | Scratch, network and multiple-executable policy not implemented |
| Windows production | Unavailable | Native Windows policy and cleanup evidence not yet verified |
| MXC | Evaluation only | Never selected by production dispatch |

Platform capabilities are a dispatch hint, not runtime enforcement evidence.
Missing Linux artifacts, failed kernel setup, malformed/missing confirmation,
and unsupported platforms refuse execution. The shared interface does not expose
the general development opt-out. Windows refuses even when that environment
flag is set.

The hardened Linux coding-worker profile reads its admitted workspace and system
runtime libraries, denies network and workspace writes, permits only the initial
pinned execution, and allows `/dev/null` as a write sink. The launcher accepts
dynamic ELF64 binaries with a loader; static ELF and shebang scripts are not
supported. Set `HSM_EXECUTOR_LINUX_SANDBOX_LAUNCHER` only to a trusted absolute
artifact path when deploying outside the repository layout. It never resolves a
launcher through PATH.

Existing Company OS admissions, tool authorization, governed writes, budgets,
and execution receipts retain their owners. Sandbox evidence becomes available
only after the host's platform-specific readiness condition. Signal delivery is
not cleanup evidence: callers await process/stdio closure. Missing closure stays
explicit; the interface does not independently claim every descendant is reaped.

Cancelling or timing out before Linux confirmation retains the cancellation or
timeout outcome without inventing sandbox evidence. Actual spawn failures,
malformed confirmation, and confirmation deadline failures remain errors.

## Native Linux verification

On a Linux host with Rust, a C compiler, Node 22.13+ and executor dependencies:

```sh
node services/executor/scripts/verify-linux-sandbox.mjs
# Equivalent package entrypoint:
npm --prefix services/executor run verify:linux-sandbox
```

This command builds the locked native launcher and runs behavioral isolation,
transport, cancellation, and evidence checks. Invoking it on macOS or Windows
fails with a clear statement that no Linux checks ran. Container testing must
avoid an outer seccomp policy that prevents unrestricted positive controls or
masks the sandbox under test. A container is a Linux test host; it does not
prove every deployment kernel has the required features.

The 2026-10-09 ARM64 Linux run passed 121 tests with eight platform-specific
skips and zero failures. Direct coding-worker probes and an isolated harness
compiling the actual Rust adapter also passed. Executable admission mismatch
and early cancellation regressions were demonstrated failing before their
fixes. See [Linux verification evidence](../../integrations/company-os-mxc-evaluation/linux-verification.md).

The native Mac executor suite passed 177 tests with 21 platform-specific skips
and zero failures; executor TypeScript checking passed. The full repository
Rust check did not complete: after disabling an unavailable compile-cache
wrapper, the reliable Cargo runner stopped at its minimum free-disk threshold
(1,501,272 KiB available, 1,572,864 KiB required). After disposable Linux test
cleanup freed space, a retry reached the root crate but reported
`rustc interrupted by SIGBUS`; Cargo exited 138 (`Bus error: 10`). No compiler
diagnostic established a source-code cause. Full root Rust tests were not run.
The isolated Linux adapter build does not substitute for that root check.

## MXC SDK and Windows evaluation

The published MXC 1.0.0 SDK was installed into temporary storage and tested on
native ARM64 macOS. The SDK preserved the tested read-only filesystem and
zero-network policy and supported streaming plus awaited cancellation. It also
permitted arbitrary child execution, which fails Company OS's pinned-executable
requirement. See [SDK raw results](../../integrations/company-os-mxc-evaluation/results.sdk.macos-arm64.json).

Linux SDK discovery succeeded, but Docker mount restrictions prevented
Bubblewrap from starting the probes, including a separate mount-free container
with additional namespace permissions. That comparison is inconclusive and
requires a Linux host where Bubblewrap can establish its mount namespaces.

The same evaluation harness selects Seatbelt on macOS, Bubblewrap on Linux,
and ProcessContainer on Windows. It checks real host availability and never
substitutes a simulated platform for native evidence. Install the SDK into an
isolated directory and run:

```sh
node integrations/company-os-mxc-evaluation/sdk-evaluate.mjs \
  --sdk-root /absolute/path/node_modules/@microsoft/mxc-sdk \
  --output /absolute/path/sdk-results.json
```

On Windows, use Node 24.21.0+ within the Node 24 line, native Windows binaries,
and a real Windows host. The harness is prepared for Windows evaluation;
Windows production containment is not implemented or certified by Mac/Linux
results. Record OS version, SDK/backend availability, denied operations, stdout,
cancellation completion, and skipped probes before proposing promotion.

## Promotion order

1. Maintain native Linux regression evidence for the shared interface and
   hardened worker, including public command construction and kernel behavior.
2. Evaluate Windows through MXC against the same restrictions. Add a production
   Windows adapter only when required policies and cleanup are proven.
3. Package a public SDK after executable/argv, policy, readiness, stdio,
   cancellation, and evidence semantics are proven on the supported platforms.

The Mac result does not justify replacing the Linux backend or claiming
universal superiority over MXC. The
[comparison](../../integrations/company-os-mxc-evaluation/README.md) records the
tested configurations and remaining gaps.

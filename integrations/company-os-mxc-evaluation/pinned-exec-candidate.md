# MXC pinned-exec candidate (macOS, MXC 1.0.0)

Question: can an MXC Seatbelt launch preserve Company OS's pinned-executable
rule? Answer for this run: **no**. MXC 1.0.0 needs shell exec grants that let
the pinned process replace itself with `/bin/bash` or `/bin/sh` without forking.

Evaluation only. Not wired into production dispatch.

## Inputs

- Harness: [pinned-exec-candidate.mjs](./pinned-exec-candidate.mjs)
- Raw results: [pinned-exec-candidate.results.macos-arm64.json](./pinned-exec-candidate.results.macos-arm64.json)
- MXC: published `@microsoft/mxc-sdk@1.0.0` tarball. sha512 matches npm metadata
  (`sha512-7aVR+GHVKveIknZmUtkAEFwUBp61qgEmhJRe1ZyKHJ274yWlKWB/ZfDP/u/whfmDyck0wRNKZN49atlF+SZt2Q==`).
  `package/bin/arm64/mxc-exec-mac` sha256:
  `df1a01bff34eaaa76c8e047e3ac4c8ede5ca2d642c96f6086d4234190495425e`
- Host: ARM64 macOS, Node v24.21.0.

## Reproduce

Download and verify the tarball as in [README.md](./README.md), then from the
repository root:

```sh
node integrations/company-os-mxc-evaluation/pinned-exec-candidate.mjs \
  --mxc /absolute/path/package/bin/arm64/mxc-exec-mac \
  --output /absolute/path/results.json
```

## Backends

- `unrestricted-control`: no sandbox. Every probe must pass here first.
- `company-os`: production `resolveKernelSandbox` launch (direct `sandbox-exec`).
- `mxc-exact-prod`: MXC with the exact production Seatbelt profile, no extra grants.
- `mxc-prod-plus-shell-bootstrap`: production profile plus
  `(allow process-exec (literal "/bin/sh") (literal "/bin/bash"))` and
  `(allow file-read* (subpath "/private/var/select"))`. `/bin/sh` is a variant
  selector on this macOS: it reads `/private/var/select/sh` and execs `/bin/bash`.

## Results (14 probes)

| Backend                       | Pass | Mismatch | Error             |
| ----------------------------- | ---- | -------- | ----------------- |
| unrestricted-control          | 14   | 0        | 0                 |
| company-os                    | 14   | 0        | 0                 |
| mxc-exact-prod                | 0    | 0        | 14 (launch fails) |
| mxc-prod-plus-shell-bootstrap | 11   | 2        | 1                 |

Mismatches, both in `mxc-prod-plus-shell-bootstrap`:

- `direct-exec-bash`: the pinned process replaced itself with `/bin/bash` without forking. Allowed.
- `direct-exec-sh`: the pinned process replaced itself with `/bin/sh` without forking. Allowed.

The error case is `sh-then-echo-child`. `/bin/sh` could not run `/bin/echo`:
`/bin/sh: fork: Operation not permitted`. The denial is real, but the harness
records it as `execution-error` because the shell exits on the fork failure.

## Why this is not fixable within MXC 1.0.0 as used here

- The request schema accepts only `process.commandLine` (`dist/v1/types.d.ts`).
  There is no argv or direct-exec field, so MXC always starts `/bin/sh -c`.
- The bootstrap grants are required. Without them the launch fails. The MXC
  error for the exact profile says "sandbox_init likely rejected the profile",
  which is misleading. Stderr shows the failure is in the shell bootstrap.
- Seatbelt grants have no caller condition. The grant that lets MXC's bootstrap
  exec bash also lets the pinned Node process exec bash directly.
- Fork denial stops the replaced shell from starting other programs. That limits
  the impact, but the pinned-executable rule is still broken.

## Limits

- Our own probes on one Mac. Not an independent benchmark.
- Not tested: an SDK-level launch path, Linux, and whether Seatbelt has a
  modifier that scopes exec by caller.
- The verdict covers MXC 1.0.0 only. It would change with an upstream direct
  argv launch, or with a verified exec-scoping mechanism.

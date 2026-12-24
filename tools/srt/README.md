# Build sandbox

`scripts/srt-run.sh` runs a command under [sandbox-runtime](https://github.com/anthropics/sandbox-runtime)
(`srt`, Apache-2.0), pinned here at 0.0.84. It guards builds against hostile
dependencies: a Cargo build script or npm install script can otherwise do
anything your account can.

```sh
npm ci --ignore-scripts --prefix tools/srt        # once per checkout
bash scripts/srt-run.sh bash scripts/cargo-reliable.sh check --lib
bash scripts/srt-run.sh npm --prefix services/board-receipts ci
bash scripts/srt-run.sh bun install --no-env-file --frozen-lockfile --cwd web/company-console
```

If `srt` is missing, the command does not run.

|             | Inside the sandbox                                                              |
| ----------- | ------------------------------------------------------------------------------- |
| Write       | this checkout, the Cargo target folder, the Cargo and npm caches, `/tmp/claude` |
| Read        | everything except listed credential files and the checkout's `.env*` files      |
| Network     | crates.io and the npm registry only                                             |
| Environment | variables named like a key, token, secret or password are removed               |

The policy is `scripts/srt-build-policy.mjs`. The options are in the header of
`scripts/srt-run.sh`.

## Limits

- Reading uses a deny list, so a secret stored in an unlisted place stays readable.
- `.env`, `.env.*` and `.envrc` are hidden and write-protected in every folder of
  the checkout; `.env.example` stays readable. Bun stops when it cannot read one,
  so pass `--no-env-file`. Builds that need those values do not fit.
- The registries are reachable, so this limits leaks but does not rule them out.
- A build can change files in the checkout that you later run outside the sandbox.
- Programs inside cannot listen on or connect to local ports, so tests that need
  a local server or Postgres do not fit. Neither do tests that start
  `sandbox-exec`, because macOS does not nest sandboxes.
- `sccache` and `ra-jit` are switched off, so Rust builds lose that cache.
- Linux also needs `bubblewrap`, `socat` and `ripgrep`. The runner has only been
  tried on macOS.

This is separate from the executor's own sandbox in
`docs/company-os/SANDBOX_PORTABILITY.md`, which has stricter rules and stays as it is.

## What was checked in 0.0.84 (2026-12-23)

- The npm signature and build provenance point to upstream commit
  `49abe53d05cc28c6de5cf9d556aa397598608ffd`, tag `v0.0.84`.
- `apply-seccomp`, the compiled Linux helper, was taken apart with Zword 0.2.3
  (x64). Its setup steps follow `apply-seccomp.c`. Zword marks its output
  partial, so this is not a proof that the two are equal.
- The two system-call filters stored in the x64 and arm64 helpers were decoded.
  They block the calls the source lists: Unix and VM sockets, `io_uring`,
  mounts and new namespaces.
- The Windows programs and the Java agent were not examined.
- `npm audit` reports a memory-exhaustion advisory in `zod` with no fix yet.
  Here `zod` only reads our own policy.

Before changing the pin, run `node --test scripts/srt-run.test.mjs`, then the
ignored test in `src/harness/srt_sandbox.rs` with `HSM_SRT_BIN` set to the new version.

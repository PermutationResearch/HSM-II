# Company OS regression pilot on E2B

Run the [diagnostics binary](../../crates/company-os-run-diagnostics/src/bin/company-os-regression-pilot/) in fresh E2B `base` sandboxes. Each of ten synthetic terminal records runs with five metadata variations on both the frozen classifier from `32b7afe98f04` and the current Company OS classifier. These 100 executions check the failure class, including cases where no failure should be recorded. They do not run live agent workflows, invoke tools, contact a model, read tenant records or change production settings.

The [runner](../../scripts/company-os-e2b.mjs) uses the official JavaScript SDK and uploads only the Linux executable. The separate [remote execution prototype](remote-execution-backend.md) needs a custom server image for general worker commands. This pilot works independently of that server and requires no exposed worker port.

## Verify locally

Use Node.js 22.19+ and the repository Rust toolchain. From the repository root, choose a new directory for the evidence and keep it for the whole experiment.

```bash
out="runs/e2b/$(date -u +%Y%m%dT%H%M%SZ)"
node --test scripts/company-os-e2b.test.mjs
bash scripts/cargo-reliable.sh build -p company-os-run-diagnostics --bin company-os-regression-pilot
node scripts/company-os-e2b.mjs local --binary "${HSM_CARGO_TARGET_DIR:-target}/debug/company-os-regression-pilot" --output "$out"
```

Local mode executes a trusted native binary on the host with an empty child environment. It requires no SDK, API key or credits. Tests include an SDK double for failures during upload, smoke validation and cleanup. Only a successful hosted smoke proves that the chosen Linux binary actually runs on E2B.

## Check the connection and prepare the upload

Install the pinned SDK. Supply `E2B_API_KEY` through a protected process environment or the ignored root `.env.local` file with permissions `0600`. Keep it out of command arguments, tracked files, logs and sandbox environment variables.

```bash
npm --prefix scripts/company-os-e2b ci --ignore-scripts --no-audit --no-fund
node --env-file-if-exists=.env.local scripts/company-os-e2b.mjs check
```

The check requests one sandbox list page and discards it. It creates no sandbox and cannot verify credit balance or expiry. Check the selected project's limits in the [E2B console](https://console.e2b.dev/) before running workloads.

Build a Linux x86-64 executable suitable for the base image. A static musl build avoids mismatched host libraries. On a native Linux x86-64 host a compatible GNU build also works. Use a stripped binary to avoid uploading debug paths.

```bash
rustup target add x86_64-unknown-linux-musl
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld CARGO_PROFILE_RELEASE_STRIP=symbols \
  bash scripts/cargo-reliable.sh build --release --target x86_64-unknown-linux-musl \
  -p company-os-run-diagnostics --bin company-os-regression-pilot
linux="${HSM_CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/release/company-os-regression-pilot"
```

## Run the paid smoke, then the batch

```bash
node --env-file-if-exists=.env.local scripts/company-os-e2b.mjs smoke --binary "$linux" --output "$out"
```

Inspect `$out/smoke.jsonl` for the successful candidate result, case 1, repeat 1, and a sandbox ID. Run the batch only after this succeeds. A changed binary requires a fresh smoke.

```bash
node --env-file-if-exists=.env.local scripts/company-os-e2b.mjs batch --binary "$linux" --output "$out"
```

The smoke adds one execution to the batch's 100. The runner creates one machine at a time, disables internet egress and public ingress, sets a 15-second command deadline, and awaits destruction after each assignment. [Sandbox timeout](https://e2b.dev/resources/which-sandbox-can-pause-and-resume-a-coding-agent) also kills each machine after 60 seconds if the host exits. At [published base rates](https://e2b.dev/pricing) for 2 vCPU and 512 MiB, 101 full minutes would cost about $0.18 in compute. Actual usage depends on the project's template, pricing and running time.

## Interpret evidence

- Each mode writes its own JSONL file in the selected directory. Existing files are never overwritten. A partial file preserves completed runs after a provider failure. Start a new directory for another attempt.
- Each row includes mode, binary SHA-256, case, variant, repeat, elapsed milliseconds, and the pilot's JSON result. Hosted rows also carry the sandbox ID. Elapsed time includes provisioning, upload and teardown.
- Candidate failures produce a nonzero exit after recording all valid results. Baseline failures are comparison data. An SDK, cleanup, malformed output or process failure stops further launches immediately. If cleanup fails, use the reported ID to check the sandbox in the console.
- Require 100 distinct assignments and 50 candidate passes for a full batch. Match local and hosted rows by case, variant and repeat. The host and Linux builds normally have different digests. Treat repeat counts as reproducibility checks.
- The runner leaves evidence on the host. Never upload full JSONL files or API keys to tracing services. Only the approved operational attributes belong in staging traces.

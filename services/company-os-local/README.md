# Company OS local execution

This service runs a single local operation per process. It links the HSM-II
`hsm-agent-runtime` checkpoint implementation without building the console or
connecting to a database. The Company OS workspace under
`external/company-os-t3/company` builds and launches it. The service targets a
single trusted workstation user. Company IDs namespace the saved files. They
are not authentication or tenant authorization.

## Run and verify

From the HSM-II root, run `npm --prefix external/company-os-t3/company start`.
Open My work, select a planned task and choose Prepare locally. For tests,
run `npm --prefix external/company-os-t3/company test`. The workspace needs Bun,
npm dependencies and Rust. The sandbox and offline HTML import require macOS.
The engine can also be tested independently with
`bash scripts/cargo-reliable.sh test --locked --manifest-path services/company-os-local/Cargo.toml`.

For the browser smoke, start a separate instance with a temporary workspace
directory using `PORT=4829 COMPANY_LOCAL_HOME="$(mktemp -d)" npm --prefix external/company-os-t3/company start`.
Then run `node external/company-os-t3/company/local-smoke.mjs` with Playwright's
Chromium installed or CHROME_BIN set to Chrome. LOCAL_MODEL_TEST=1 requests
a local model handoff. LOCAL_MODEL_TEST=unavailable checks the error path.
Set COMPANY_LOCAL_HOME to isolate both job and routing history during testing.

Run `node external/company-os-t3/company/employee-smoke.mjs` from the HSM-II
root to launch Chrome against disposable Company OS, website and provider
instances. It verifies a saved procedure, browser import, failed model call,
process restart, review, cancellation and reassignment. Add `--live` for the
signed-in Codex and Claude variant. Only that variant sends synthetic prompts
to those accounts. Use `node services/company-os-local/browser/smoke.cjs --public`
for the browser policy tests and public HTTPS read. The worker requires Node.js,
the Company's playwright-core package and Chrome or CHROME_BIN.

## Boundaries

- The host passes JSON on stdin and a server-owned workspace directory as
  the only argument. Responses contain data or an error. The native executable
  has no listening socket. The web host restricts requests to the exact loopback
  origin. POST /workspace manages reviewed copies. POST /employees runs the
  selected procedure and POST /browse submits a confirmed browser plan.
- The client sends text or saved HTML bytes. macOS Seatbelt confines the two
  fixed system tools for word counts and HTML text conversion. These tools accept no
  executable names, live URLs, login profiles or filesystem paths.
  These tools run under process confinement.
- The optional tally operation boots a separate 256 MiB Linux VM with QEMU
  and HVF on Apple Silicon. The Rust guest in guest/init.rs acts as PID 1.
  Its disposable initramfs contains only that program and the supplied text.
  A private temporary directory holds the archive during execution. The VM has
  no network adapter, shell, writable host mount or attached disk. It returns
  line numbers and counts, then powers off. The host resolves the labels.
  The service provides no arbitrary command or persistent machine API.
- Prepare creates an immutable text source and a working copy. Revision and
  approval extend a validated HSM session checkpoint. Reload verifies the
  checkpoint and reuses the saved result. A changed task or instruction
  invalidates the pending review. Only the approved text is downloadable.
  Employee jobs persist the procedure, input and working result before each
  model call. A new request to resume uses that saved step. The owner can
  cancel pending work. Model output is text and cannot add steps or approve.
- Live reads run through a Rust-validated, DNS-pinned destination and a fresh
  Chrome session with a Node transport. Only same-origin public HTTPS GET and
  HEAD are forwarded. The site sees the supplied inputs. Use public data on
  trusted sites. No personal cookies or sign-in profiles are loaded. The
  COMPANY_BROWSER_TEST_ORIGIN loopback exception is for the isolated smoke
  server only. Never enable it on the normal workspace.
- Drafts, edit history and approvals are stored as local plaintext in
  company/.local/workspaces by default. Each company file is locked and
  atomically replaced. Discard removes an unapproved draft. Forget clears
  the standing workflow instruction for future work. Historical drafts and
  receipts retain the instructions used. The browser holds the task index.
  Keep both stores when moving this workspace.
- Built-in model pool ranking and health are separate internal operations.
  Health records carry model IDs, counters, timing and quota windows. The
  server imports legacy SQLite statistics once. Named tiers use the Rust
  router with their own history. The server uses a local metadata snapshot,
  direct API transports and provider clients. No OMP installation is needed.
- A local approval cannot grant live authority. The operator can attach a
  downloaded text copy to a planned task through the signed-in Console mount,
  inspect the complete brief and explicitly create the task. The existing
  Company OS ledger remains authoritative for live work.

## Run a VM tally

The fork build compiles the guest when the Rust target
`aarch64-unknown-linux-musl` and Homebrew QEMU at
`/opt/homebrew/bin/qemu-system-aarch64` are installed. It uses the local
Apple container ARM64 kernel by default. Set `COMPANY_VM_KERNEL` on the
server to use another trusted compatible Linux Image. No container daemon
or downloaded filesystem image is needed. Choose **Count matching records
in a Linux VM** and enter one label per line. The guest trims surrounding
whitespace, skips blank rows and compares labels case-sensitively. An
unavailable VM fails the operation. Use `VM_TEST=1` with the local browser
smoke to verify the real guest.

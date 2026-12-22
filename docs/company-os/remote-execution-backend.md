# Remote execution backend — design note

**Status:** design note plus a prototype (`crates/company-os-remote-exec`),
2026-09-30; local microVM provider added 2026-12-22. No E2B or Firecracker
provider exists yet. Nothing here runs in production or provisions remote
machines, and no Company OS lane uses the microVM provider yet.

## Problem

Every execution path today isolates on the host it runs on:

| Path | Where code runs |
|---|---|
| `BashTool` | Docker (`HSM_DOCKER_BASH`, default on), Seatbelt, or firejail (`src/harness/posix_sandbox.rs`) |
| `coding_worker` lane | `sandbox-exec` child of the Company OS host (`coding_worker_runtime.rs`, `sandboxed_worker_command`) |
| Typed command lane | Host process (`company-os-command-runner`, `ProcessExecutor`) |
| `company_sandbox_exec` | Apple Container on the operator's Mac ([APPLE_CONTAINER_SANDBOX.md](APPLE_CONTAINER_SANDBOX.md)) |
| `company_agent_substrate` | A remote Agent Substrate environment, but driven by the model as a tool, with a host-held bearer token ([AGENT_SUBSTRATE_SANDBOX.md](AGENT_SUBSTRATE_SANDBOX.md)) |

That is enough for one company on one machine. It stops working when:

- a hosted tenant has no device to run on;
- concurrent runs exceed what one host can run;
- tenants run untrusted code (a shared-kernel container is a weak boundary between tenants);
- a run must outlive a laptop.

The missing piece is an **execution backend under a worker lane**: Company OS
admits a run, places its execution in a disposable sandbox somewhere else, and
gets back output, cost, and memory proposals. The admission, receipt, and
approval logic stays where it is.

## Shape: disposable compute, persistent memory

```text
Company OS host (authority)                     Sandbox (disposable)
---------------------------                     ---------------------
CommandRunner: admit -> receipt                 company-os-remote-execd
  RemoteExecutor                                  verifies every request's grant
    prepare: build, upload by digest  ── PUT ──▶  artifacts/<sha256>  (0555)
    execute: run digest               ── POST ─▶  exec: no shell, env cleared,
                                                    own process group, timeout kill
  memory projection (read-only)  ── at boot ──▶   memory/projection.json  (0444)
  memory admission  ◀── proposals at teardown ──  proposals/*.json
  SandboxProvider: provision / destroy            exits on shutdown or lifetime
```

The provider owns only lifecycle: provision, address, destroy. Everything
else goes through one exec-server protocol, so the server binary, client,
and lane executor stay the same whichever provider is used.

## E2B versus self-hosted Firecracker

All facts below were read 2026-09-30. E2B is itself one Firecracker microVM
per sandbox ([e2b-dev/infra](https://github.com/e2b-dev/infra), Apache-2.0),
so the real choice is who operates the Firecracker fleet.

| | E2B (managed) | Self-hosted Firecracker |
|---|---|---|
| Isolation | Firecracker microVM per sandbox | Same; you also own the jailer, seccomp, and host hardening ([prod-host-setup](https://github.com/firecracker-microvm/firecracker/blob/main/docs/prod-host-setup.md)) |
| Start | Resume from snapshot with lazy memory loading. E2B publishes no first-party cold-start figure. | ≤125 ms to guest `/sbin/init` with a minimal kernel; ≤5 MiB VMM overhead per microVM ([SPECIFICATION.md](https://github.com/firecracker-microvm/firecracker/blob/main/SPECIFICATION.md)) |
| Lifetime | REST `timeout` defaults to 300 s; maximum 1 h on Hobby, 24 h on Pro; pause and resume keep memory ([persistence](https://e2b.dev/docs/sandbox/persistence)) | Whatever you build |
| Concurrency | 20 Hobby / 100 Pro / 600–1,100 with add-ons ([pricing](https://e2b.dev/pricing)) | Bounded by your hosts |
| Host requirements | None | Linux with KVM. Use `.metal` instances, or nested virtualization, which AWS supports on M7i/C7i/R7i/M8i/C8i/R8i since Feb 2026 ([AWS](https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/amazon-ec2-nested-virtualization.html)). The Firecracker project has not stated support for running nested. |
| What you build | A provider: REST create/kill, plus a file upload and a process start through envd | Orchestration and scheduling, tap/netns networking and egress policy, the rootfs and kernel image pipeline, an in-guest agent, snapshot storage, autoscaling. Firecracker's own FAQ calls it nothing more than a VMM. |
| Data residency | US/EU/APAC regions on the managed service; BYOC (AWS/GCP/Azure) is Enterprise-only | Anywhere you run hosts |
| Auth surface | One team API key on the host; a per-sandbox `envdAccessToken` in secure mode ([secured access](https://e2b.dev/docs/sandbox/secured-access)) | Yours |

There is a third option already in the tree: **Agent Substrate**, an
opt-in remote environment backend (`--features agent-substrate`). It has
environment lifecycle, files, and processes, and it records intent and
settlement on the ledger. It could become a provider behind the same seam.
Today it is exposed as a model-facing tool, not as a lane backend.

**Recommendation.** Ship the E2B provider first, behind `SandboxProvider`.
Revisit self-hosting when either of these holds:

- sustained fleet utilization would exceed roughly two thirds (see cost);
- a customer requires residency that E2B's regions or Enterprise BYOC cannot meet.

When that happens, run e2b-dev/infra yourself rather than raw Firecracker.
It already contains the orchestrator, the in-guest daemon (envd), and the
template pipeline you would otherwise write.

## How a sandbox gets its copy of memory

Use a **projection, not a sync.** Instinct-style designs sync a `/memory`
directory to object storage. Here, company memory has one authority, Postgres,
with admission, conflict detection, and quarantine (`memory_arbitrator`). A
sandbox that wrote back by file sync would bypass all of it.

1. **Selection happens on the host.** The host picks entries with the same
   logic that builds the worker context today (`build_worker_context_prefix_with_report`
   → `append_worker_memory_section`): scoped, byte-budgeted, and tagged with
   provenance. The result is a `MemoryProjection { company_id, run_id, entries[{id, scope, content, provenance}] }`.
   Secrets are never part of memory, and the projection inherits the same
   redaction rules.
2. **The projection is mounted read-only, and its digest is checked.** The
   provider writes `memory/projection.json` before the exec server boots. The
   server reports the digest of the file it actually sees. `RemoteExecutor::connect`
   refuses to proceed unless that digest equals the digest of the projection
   the host built.
3. **It is a snapshot.** Host memory written after provisioning is not
   visible to a running sandbox. Runs are minutes long. A run that needs fresher
   memory gets a new sandbox, not a live mount.
4. **Writes come back as proposals.** Commands drop `MemoryProposal { kind, content, cites[] }`
   JSON files in `proposals/`. At teardown the host collects them. The server
   refuses symlinks (`O_NOFOLLOW`), oversized files (more than 64 KiB),
   malformed JSON, and anything past 256 files. The host then submits each one
   through memory admission (`write_memory_tx` → `admit_and_insert_memory_tx`),
   which may accept, reject, or quarantine it. The sandbox never holds a
   database URL.

## Capability tokens

**Reuse the existing run-capability grant. Do not invent a new token.**
`company-os-run-capability` already issues Ed25519-signed claims that last at
most an hour (`MAX_LIFETIME_SECONDS = 3600`) and carry `company_id`, `run_id`,
`workspace_roots`, `command_prefixes`, `egress_domains`, `risk_ceiling`, and
budget. The host already issues them per run (`run_capability_grant.rs`).

- **Only the verifying key enters the sandbox.** A compromised sandbox cannot
  mint or widen a grant. Provider credentials (the E2B API key, the envd access
  token) and the signing key stay on the host.
- **The grant is bound to the sandbox.** The exec server refuses any grant that:
  - fails `verify_encoded(..., ActiveAt(now))`, meaning it is expired or signed by another key (401);
  - names another `run_id` or `company_id` (403);
  - has no `workspace_roots` entry covering the sandbox workspace (403).

  The host provisions first, then issues the grant for that sandbox's workspace.
- **No shell, no free-form commands.** The lane runs only digest-pinned
  artifacts that the host uploaded after the runner admitted the operation.
  Free-form shell (a future `BashTool` remote branch) would be checked against
  the grant's signed `command_prefixes`, using the same shell classifier
  (`shell_effect.rs`).
- **Egress comes from the grant.** For E2B, map `egress_domains` onto the
  sandbox network policy (`allow_internet_access` / `network` on create). For
  self-hosted Firecracker, map it onto per-VM netns firewall rules.
- **Revocation is by expiry and destruction.** A grant is a bearer token until
  it expires, so keep its lifetime close to the run timeout. Destroying the
  sandbox revokes it in practice. Subagents get attenuated child grants
  (`issue_child`), never the parent's.
- **Calls back into Company OS go through the host.** Sandboxes call no
  Company OS API directly. Tool calls flow back through the host's tool
  router (`ToolReentry`), where approvals and the tool-cycle journal already apply.

## Cost per run

Worked example: a 10-minute run at 2 vCPU / 2 GiB.

| Option | Arithmetic | Per run |
|---|---|---|
| E2B usage ([pricing](https://e2b.dev/pricing): $0.000014 per vCPU-s, $0.0000045 per GiB-s) | 600 s × (2 × 0.000014 + 2 × 0.0000045) | **$0.0222** |
| E2B at its default 2 vCPU / 4 GiB | 600 s × (0.000028 + 0.000018) | $0.0276 |
| Self-hosted, c6i.metal ($5.44/h on-demand us-east-1; 128 vCPU / 256 GiB) | Assume 8 vCPU reserved for the host and no vCPU overcommit: 60 VMs. $5.44 / 60 = $0.0907 per VM-hour. | **$0.0151** at 100% utilization; $0.0302 at 50%; $0.0504 at 30% |

- **Plan fees.** E2B Pro adds a $150/month base fee, which is about $0.022 per
  run at 6,750 runs a month. Enterprise starts at $3,000/month.
- **Break-even.** At 1:1 packing, self-hosting beats E2B usage only above
  about 68% sustained utilization (0.0151 / 0.0222).
- **What the self-hosted figure leaves out.** EBS and snapshot storage,
  egress, warm-pool headroom, failover capacity, and the on-call and
  engineering time to run a VM fleet. All of these push break-even higher.
- **Where the prices come from.** The c6i.metal price is from AWS's public
  pricing JSON. Recheck all prices before using them commercially, and record
  them in `config/company-os-cost-model.v1.json`.
- **Bill on lifetime, not exec time.** A per-second provider bills from create
  to kill. The prototype therefore records two numbers:
  - per command, `CommandCost { amount_microunits, unit: "usd" }` on the
    receipt, priced from exec wall time;
  - per sandbox, `RemoteRunReport.estimated_cost_micro_usd`, priced from
    lifetime.

  The gap between them is idle time paid for. Tear down promptly, and rely on
  the server's own lifetime limit when the host dies.

## Prototype

`crates/company-os-remote-exec` adds no code to the root crate and needs no
changes to the lane. It plugs into the typed command lane through that lane's
existing `CommandExecutor` trait.

| Piece | File |
|---|---|
| Exec server (in-sandbox): grant check, artifact upload, exec, proposals, shutdown | `src/server.rs`, `src/bin/company-os-remote-execd.rs` |
| Blocking client | `src/client.rs` |
| `SandboxProvider` / `Sandbox`, `RateCard::E2B_2026_09`, `LocalProcessProvider` | `src/provider.rs` |
| `VibemonProvider`: one microVM per run on this machine | `src/vibemon.rs` (host), `src/guest.rs` (init process), `src/serial.rs` (framing) |
| `RemoteExecutor` (`impl CommandExecutor`) and `RemoteRunReport` | `src/executor.rs` |
| Tests | `tests/typed_lane.rs` (end to end through `CommandRunner`), `tests/exec_server.rs` (boundary) |

```bash
CARGO_BUILD_RUSTC_WRAPPER='' RUSTC_WRAPPER='' cargo test -p company-os-remote-exec
```

`LocalProcessProvider` is a protocol stand-in, **not isolation**:

- commands run as the host user;
- the memory directory is read-only by file mode only;
- there is no network policy.

It exists so the protocol, the grant binding, and the lane integration can be
tested on a Mac without KVM.

The exec server speaks a deliberately small HTTP/1.1 subset: one request per
connection, `Content-Length` only, and bounded headers and bodies. It
authenticates on headers before reading any body. A remote provider must put
TLS in front of it, for example E2B's per-port HTTPS host.

### Local microVMs (`VibemonProvider`)

[vibemon](https://github.com/stencil-hq/vibemon) v0.4.1 (`4023d599`) supplies the
monitor and the guest kernel. The provider starts `vmon vmm` directly, one
process per sandbox. It does not use vibemon's server, templates, or registry
pulls.

- **The guest's filesystem is built per run, in memory.** It holds the exec
  server as `/init` and the memory projection. There is no shell and no package
  manager, so commands must be static Linux binaries.
- **No network card, no disk.** Requests travel over one virtio-console port,
  one at a time. A loopback listener on the host keeps the client unchanged.
- **Commands run as an unprivileged user.** The server is root in the guest, so
  file ownership protects the projection, the artifacts, and the server.
- **One optional opening:** an ovnfs checkout as the workspace
  (`SharedCheckout`). Guest writes stay in the checkout. The host decides
  whether it is writable.
- **The clock comes from the host.** The guest has no real-time clock, so every
  request carries the host's time. Grant expiry depends on it.
- **`vmon` itself is not sandboxed on macOS.** It runs as you and logs that its
  host sandbox is unavailable. A flaw in the monitor would expose your account.
- **Teardown kills the process.** If the host dies instead, the VM stops at
  `max_lifetime`.

```bash
HSM_VMON_BIN=/path/to/vmon HSM_VMON_KERNEL=/path/to/vmon-kernel-aarch64 bash scripts/vibemon-sandbox-check.sh
```

On macOS sign the binary first, from the vibemon checkout:
`codesign --sign - --entitlements hvf.entitlements --force /path/to/vmon`.
The tests are ignored by default because they need these files.

`RemoteExecutor` still builds the typed target for the host. Running that lane
in a microVM needs a Linux build of the target.

## Next steps, in order

1. **E2B provider.** REST `POST /v2/sandboxes` (template with the execd binary,
   `timeout`, `allow_internet_access` from the grant), then write the
   projection through envd `/files`, then start execd through envd
   `process.Process/Start`. Reach it over HTTPS through the sandbox port host,
   and `DELETE /sandboxes/{id}` on teardown. This needs a TLS client, and the
   typed target must be built for Linux (`--target x86_64-unknown-linux-musl`).
   Test it against a real key in a gated smoke, as with Agent Substrate.
2. **Run commands as another user.** Done for microVMs (`--command-uid`); the
   E2B provider must pass it too.
3. **Lifecycle on the ledger.** Record provision and destroy as intent and
   settlement events, as the Agent Substrate backend already does, so a
   crashed host can find and kill orphaned sandboxes.
4. **Host wiring.** In the root crate:
   - build `MemoryProjection` from the memory arbitrator;
   - submit `RemoteRunReport.proposals` through memory admission;
   - choose the executor per operation, for example an
     `execution_backend: remote` field in the command registry.
5. **Streaming stdio.** The remote executor refuses `StdioMode::Streaming`
   operations today.

## When to build this for real

When any trigger from the problem section is true for a paying customer:
hosted tenants without a device, more concurrent runs than one host can take,
untrusted tenant code, or runs that must outlive a laptop. Until then, keep
the prototype as the seam and the protocol.

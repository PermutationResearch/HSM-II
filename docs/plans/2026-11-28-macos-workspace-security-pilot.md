# First native macOS workspace security pilot

Plan change, 2026-11-28: the user selected this Mac instead of a Linux VM.
This plan supersedes the Linux plan for active work. Linux tooling and evidence
remain historical, with its acceptance gate unsatisfied. No Linux gate is waived.

Goal: an opt-in native Company OS run can execute an approved command in a
disposable project copy on this Mac, with downloads through a constrained proxy,
credentials outside the child, and evidence tied to the existing task/run.
Runtime integration remains blocked until the native macOS feasibility gate.

Beads epic: `hsm-09l2`; package 0: `hsm-09l2.1`. Package 1 (`hsm-09l2.2`)
depends on that gate and the completed contracts task
`hsm-linux-workspace-security-pilot-1aqy.7`. Stable Linux-era IDs are historical.

## Platform decisions

- Reuse the existing native runtime, ToolRegistry, approvals, model gateway,
  staging/publication rules, cancellation, and terminal settlement. Keep provider
  credentials in the trusted gateway/runtime, outside shell children.
- Use process-scoped Seatbelt through `/usr/bin/sandbox-exec` for the initial
  feasibility investigation, matching the repository's existing macOS support.
  It is deprecated (local macOS manual); pin and test the actual OS build.
  No promise of compatibility with another macOS build follows from this proof.
- Default-deny profile: synthetic staged tree writable; system/toolchain reads
  explicitly listed; no home, real workspace, credential sockets, arbitrary temp
  tree, Mach service access, inbound listeners, Unix sockets, or direct egress.
  Only the loopback TCP proxy port is a candidate exception. The tested parser
  requires `localhost:port`, encompassing IPv4 and IPv6; it rejects numeric
  `127.0.0.1:port` syntax. Own and test both loopback listeners at this port.
- Reuse a maintained CONNECT proxy such as Squid after verifying the Mac build.
  Do not implement a new HTTP proxy. Proxy environment variables are convenience,
  not enforcement. Proxy-side resolution must reject private/mixed answers and
  pin the connected address. Reuse Linux DNS fixture semantics where applicable;
  Linux firewall success is not Mac evidence.
- Keep host PF rules, system proxy settings, SIP, TCC, launch services, and network
  interfaces unchanged. No Docker installation or Linux VM is needed for this
  native path. Trust the host administrator, kernel, and other unsandboxed host
  applications. This is a child-process boundary, not multi-user host isolation.
- Do not substitute Tetragon with fictional Mac telemetry. Start with owned
  process lifecycle, proxy decisions, and explicit observation gaps. Endpoint
  Security is a separate entitlement/deployment decision if later required.
- Reuse pure policy validation, identity types, and event redaction concepts.
  The current grant's container/image/client-IP binding and firewall/observer
  readiness fields are Linux-oriented. Preserve v1; design a separately versioned
  Mac process/artifact/profile binding before admission integration. PID alone
  is insufficient authority. Never populate container fields with invented IDs.

Apple's [App Sandbox configuration](https://developer.apple.com/documentation/xcode/configuring-the-macos-app-sandbox)
describes broad outgoing/incoming network capabilities. Those entitlements alone
do not establish a destination allowlist; the native probe must test the exact
process policy. Apple's [Endpoint Security entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.endpoint-security.client)
is the reference for any later system observation capability.

## Current evidence and constraints

Observed: macOS 26.5.1 build 25F80, arm64, `/usr/bin/sandbox-exec` present;
Squid absent. A trivial sandboxed `/usr/bin/true` succeeds outside Codex's outer
sandbox. Nested application inside the outer sandbox fails with
`sandbox_apply: Operation not permitted`; this is not a containment pass.
Available disk was about 206 MiB during discovery. No dependency installation
or Rust build is part of the initial small Python proof; the Cargo disk floor
remains unchanged. These are observations, not reviewed deployment pins.

Update: user-requested Mole cleanup removed 432.1 MiB; native Homebrew Squid 7.8
was installed for the proof without starting a persistent service. The public
TLS reference is `example.com`; scripted test DNS maps synthetic names to its
captured public IPv4 or to owned loopback private fixtures. No private-address
ACL exception is used. Administrator authorization is limited to binding fixture
ports 53/443; the helper drops back to the operator UID before serving requests.

### 0 Establish the native Mac feasibility proof

Status: in progress. Implement `scripts/macos-workspace-pilot/` using standard
library Python and owned temporary/loopback fixtures. Record OS/build/architecture,
interpreter and sandbox binary hashes, profile and harness hashes, and paired
unrestricted/sandboxed results. Save private evidence without overwriting files.

First slice: prove proxy-port TCP reachability on both loopback families, denial to another
live IPv4 and IPv6 endpoint, controlled direct UDP denial, Unix socket denial,
child inheritance, staged write success, and outside-stage read/write denial.
Errors, refusal, timeout, missing controls, and invalid profiles cannot pass as
kernel denials. Join owned servers and child processes. The loopback echo
fixture is not a CONNECT proxy or approved internet download.

Implemented entry point: [`scripts/macos-workspace-pilot/README.md`](../../scripts/macos-workspace-pilot/README.md).
On macOS 26.5.1/25F80 arm64, the first native proof passed all 22 paired probes,
including descendant execution and owned-resource cleanup. Evidence still says
`package_0_gate: pending`. Interpreter startup/profile syntax errors from earlier
attempts were classified as failures, not denied-path success.

The separate native Squid proof now covers real authenticated CONNECT downloads,
bad credentials/targets, both mixed-A orders, mixed A/AAAA, lookup/connect race,
and cache-expiry rebinding. Live private IPv4/IPv6 controls precede unchanged
accept counters, including readback after the owned proxy group stops. Source,
binary, profile/config hashes and actual DNS queries are included in the report.

Remaining acceptance is tracked by the fail-closed
[`bundle.py`](../../scripts/macos-workspace-pilot/bundle.py) and reviewed
[`manifest.json`](../../infrastructure/macos-workspace-pilot/manifest.json).
Current local progress:

| Check                                    | Evidence and status                                                                                                                                                                                                                                                                                                                     |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Native boundary                          | Refreshed 22 paired probes passed on the pinned Mac build.                                                                                                                                                                                                                                                                              |
| Revocation/restart/proxy loss            | Live established TLS tunnel closed; staged workload joined; retired generation refused; old credential rejected after restart and fresh credential accepted. A SIGTERM-ignoring child required and received SIGKILL. Timings must remain below 10 seconds.                                                                              |
| Resolver/Mach/IPC/FD/environment         | All 16 paired checks passed, including both live loopback:443 controls and public same-port denial. Cleanup confirmed; the complete escape role is verified.                                                                                                                                                                            |
| Shell/package/no-publication feasibility | Exact Bash, pip's explicitly selected certificate-verifying certifi backend, and SHA-pinned idna 3.20 wheel passed download/install/compile/run in a disposable stage. Publication to the synthetic original was denied; original digest unchanged; owned groups joined. This is local feasibility evidence, not a server tool receipt. |
| Proxy/DNS                                | Current-source combined run passed all 15 cases with unchanged private TCP accept counts after proxy shutdown. The helper served as the operator UID and exited cleanly. Earlier authentication-timeout attempts are retained separately.                                                                                               |
| Release pins/bundle                      | All five local roles and their report/source/binary/CA/package hashes are reviewed, pinned and verified. Only the missing canonical server baseline/scope blocks the bundle; the validator cannot enable runtime.                                                                                                                       |
| Existing native server baseline          | Unauthenticated smoke returned 401. Existing local bearer/platform principal created an isolated fixture company, but task creation returned 401; no task/run receipt is claimed.                                                                                                                                                       |

**Server baseline contract (operator-approved, 2026-11-28):** the normal
company-scoped shell path is Docker-only. Package 0 therefore adds one separate
operator-only diagnostic, `hsm_operator_workspace_baseline_v1`, rather than
claiming native worker execution. Its route is disabled by default and requires
a company owner/admin, normal mutation admission, task authority and a fenced
run. It accepts only a non-nil request UUID. The server selects the fixed embedded
fixture and pinned interpreter from trusted startup configuration; callers cannot
supply commands, paths, environment, executable pins or network grants.

The diagnostic executes through a private ToolRegistry, unavailable to model
registries. It writes only a synthetic disposable stage, measures staged output
and unchanged original-tree hashes, observes actual publication and network
permission denial against a live positive control, joins the owned child and
confirms cleanup. Its closed versioned receipt binds company/task/run/dispatch
generation/call identifiers and fixture/profile/interpreter digests. Reserved
server-only event kinds prevent generic client appends from manufacturing
baseline receipts. The actual server executable digest binds captures to the
reviewed binary. Real task, run, tool-start/tool-complete and terminal run-story
captures are required; a local probe or generic successful tool event cannot
satisfy this role.

This narrowly scoped diagnostic is authorized solely to establish the package 0
server baseline. It does not route general Company OS shell execution through
Seatbelt or the proxy. All five independent local feasibility roles remain
required, and runtime integration remains blocked until acceptance. The Linux
acceptance gate remains unsatisfied. Earlier 401 attempts are historical; the
bootstrap owner credential has since been recovered into private storage and
redacted from evidence. The diagnostic proof uses its own isolated database and
generated credentials instead of those operating credentials.

Gate: reviewed, reproducible native Mac evidence for all above; security gaps
are resolved or explicitly narrow the supported workload before runtime work.

### 1 Adapt contracts and admission for native Mac execution

Depends on package 0 and the completed local pure-core task from the Linux epic.
Define v2 artifact/profile/process identity and readiness contracts. Keep v1
unchanged. Bind approval, source snapshot, exact executable/toolchain, policy,
and short-lived grant to trusted launcher facts. Persist authority/receipts;
reserve capacity atomically through existing Company OS governance.

Gate: public-seam tests reject stale/mismatched/cross-company requests and
unapproved artifacts; v1 fixture suite remains passing. No dispatch fallback.

### 2 Add proxy authorization and readiness supervision

Depends on package 1. Configure reviewed Mac proxy with short-lived grant-bound
credentials and exact HTTPS hosts/443. Keep resolution/check/connect coupled.
Use an owned service lifecycle and exact endpoint; refuse admission after proxy
loss, policy mismatch, or stale readiness. Drain before policy replacement.
Terminate owned active work/tunnels on revocation within the measured bound.

Gate: actual CONNECT download works; bypass, mixed answers, rebinding, bad
credentials, private destinations, and loss/restart cases fail closed.

### 3 Integrate admitted staged shell execution

Depends on package 2. Add a narrow native Mac launcher seam alongside existing
isolation support. Preserve staged source, approved commands, timeout/output
bounds, clean environment, closed descriptors, process-group cancellation, and
confirmed cleanup. Allow only reviewed toolchain paths and private scratch.
Real workspace edits continue through governed file tools. No executable or
network escape flag becomes a publication grant.

Gate: approved package/build task succeeds through ToolRegistry; alternate argv,
host-shell fallback, home/credential access, and real workspace writes fail;
failure/cancel/restart retires the grant and joins owned processes.

### 4 Attribute security evidence to the existing run story

Depends on package 3. Collect launcher lifecycle and proxy decisions with scoped
execution identity and bounded closed metadata. Keep auth tokens, argv/env,
headers/bodies, and personal file paths out. Display evidence completeness and
observation gaps in the existing run story; no claim of Tetragon-equivalent
system-wide process/file/network observation.

Gate: tenant/run isolation, redaction, duplicate events, collector loss, and
explicit incomplete evidence are verified through existing public APIs/UI.

### 5 Accept and document the opt-in Mac pilot

Depends on package 4. Run the complete native task, download/build, denied-path,
revocation, cancellation, and restart suite. Archive the source/artifact-bound
bundle, commands, limitations, and rollback. Opt-in remains off by default.

Gate: bundle validator and operator acceptance pass on the pinned Mac build.
Rollback disables the pilot, retires grants, joins owned processes, and removes
only owned temporary artifacts. No host security setting needs restoration.

## Execution control

Active next step: compile the approved fixed diagnostic, execute it through the
real isolated server on fresh and upgrade databases, and validate its scoped
receipts with all five verified local feasibility roles. Do not
install dependencies while disk is below the normal build/storage guards.
Keep the Linux plan deferred, its acceptance unsatisfied, and Mac runtime work
blocked behind Mac acceptance. Record changed assumptions and measured limits
in this plan rather than silently relaxing checks.

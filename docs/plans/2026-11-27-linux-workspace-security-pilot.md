# First Linux workspace security pilot

Active platform changed to native macOS at the user's request on 2026-11-28.
Continue with [the Mac pilot plan](2026-11-28-macos-workspace-security-pilot.md).
This Linux plan is deferred; its real Linux acceptance remains unsatisfied.
Existing tooling and evidence are preserved and do not establish Mac containment.

Status: package 0 local tooling includes mixed-DNS/rebinding fixtures and scoped
Beads verification gates; real Linux acceptance remains
pending. Packages 1 through 5 have not started. Entry point and remaining gates:
[`scripts/linux-workspace-pilot/README.md`](../../scripts/linux-workspace-pilot/README.md).

Beads epic: `hsm-linux-workspace-security-pilot-1aqy`.

User-authorized local preparation task:
`hsm-linux-workspace-security-pilot-1aqy.7` implements pure contracts and
admission validation in `crates/company-os-core/src/workspace_security/`.
Its [scope and verification](../../scripts/workspace-security-contracts/README.md)
exclude runtime integration. Package 1 remains blocked by package 0 and this
local task; this addition does not satisfy Linux acceptance or bypass the
sequential runtime rollout.

Deliver one opt-in Linux installation where the existing native Company OS
agent can edit a small project through governed file tools and run an approved
build with package downloads inside a disposable container. Direct network
bypass must fail at the host boundary, and security evidence must be attributed
to the same company, task, run, and execution as the existing run story.

## Pilot decisions and boundary

- One manually provisioned Ubuntu 24.04 x86_64 VM, one company, one workspace,
  and one active pilot run. Record the actual kernel, Docker, Squid, Tetragon,
  runtime revision, and image digests in the release manifest. Verify the
  combination on real Linux before accepting it; macOS evidence does not count.
- Keep `hsm_native_worker` and its existing runtime, model gateway, ToolRegistry,
  human approval, budget, cancellation, and terminal settlement contracts.
- Use the existing staged Docker shell path. Shell code gets a writable,
  disposable project copy; it cannot publish back into the governed workspace.
  Changes to real project files continue through existing read/edit/write
  admission, read receipts, and leases where required.
- Run the trusted Company OS binary as a native Linux service on this isolated
  pilot host, with operator-managed Docker access. Do not put a Docker socket
  into the existing API container or any model-authored execution container.
  The native runtime and host administrator are trusted with host authority.
- Run Squid as a separate unprivileged host service, bound only to the dedicated
  workspace bridge address. Reuse its HTTP CONNECT implementation rather than
  writing a new HTTP proxy. Use a verified compatible release with the required
  ACL/auth-helper support and pin its package/image in the pilot manifest.
- Keep the existing OpenRouter credential gateway as a separate trusted
  container. Only it receives the provider secret. A pilot-only deployment
  overlay exposes it on host loopback; an operator-managed local hostname
  mapping preserves the fixed `credential-gateway:3850` target for the native
  runtime. Refuse startup if the mapping or loopback binding differs.
- Postgres and Console can reuse the existing images/bootstrap on loopback.
  The native API uses scoped existing database roles. Keep its management API
  on loopback and access the pilot through an operator SSH tunnel.
- Tetragon observes workspace containers from the trusted host. A collector
  uploads selected, redacted evidence through a separately authenticated ingest
  route. Fleet install telemetry is not the security ingest authority.

This pilot trusts the Linux kernel, Docker daemon, Company OS service, Squid,
collector, and administrator. It does not promise containment after a host
kernel compromise. The provider key is outside the workspace container, but
still on the same trusted VM. Separate proxy/credential hosts are a later
deployment boundary, not a guarantee of this pilot.

Excluded: vendor CLIs, arbitrary worker executables, remote worker transport,
another agent loop, EC2 lifecycle automation, Kubernetes, Windows/macOS parity,
multi-tenant hosting, TLS interception, general web browsing, automatic artifact
publication, and an independent security dashboard.

## Existing code to reuse

| Existing seam                                                  | Reuse and necessary change                                                                                                                                                                                                                                                              |
| -------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/harness/docker_bash.rs`                                   | Reuse digest-pinned images, resource/capability limits, output bounds, owned container names, cancellation, and confirmed cleanup. Add a separate admitted staged-network execution path. Today staged execution always uses `--network none`.                                          |
| `src/tools/shell_tools.rs`                                     | Retain ToolRegistry entry and approval; route only an admitted pilot shell invocation to that new path. Both `command` and `argv` must remain contained.                                                                                                                                |
| `src/company_os/pre_write_guardrails.rs`                       | Preserve `active_shell_requires_staging()`. Network permission must never become workspace publication permission.                                                                                                                                                                      |
| `src/company_os/model_gateway.rs`                              | Reuse native company/run scope, credential gateway selection, budget admission, usage and spend evidence. Model calls remain in the trusted runtime, outside the shell container.                                                                                                       |
| `crates/company-os-core/src/credential_boundary.rs`            | Add an explicit `openrouter-workspace-pilot-v1` mode. Keep `openrouter-gateway-v1` unchanged and restrictive. Pilot mode permits only the reviewed native task/memory/finalization and governed file/shell tools; direct shell dispatch still requires an active pilot execution grant. |
| `services/company-os-credential-gateway/`                      | Keep fixed OpenRouter upstream, secret-file loading, streaming, and rejection behavior. No generic forward proxy or workspace token support is needed inside this service for the pilot.                                                                                                |
| `src/company_os/run_story.rs` and Console run-story components | Add a bounded security section using tenant/run-scoped evidence and explicit completeness indicators.                                                                                                                                                                                   |
| `src/company_os/worker_kill_switch.rs`                         | Reuse existing kill authority; connect it to pilot admission and active container termination.                                                                                                                                                                                          |
| `src/company_os/coding_worker_adapter.rs`                      | Reuse its identity/expiry/capability principles, not its in-memory stdio token as a network credential. No changes to the external coding-worker lane are planned.                                                                                                                      |

## Runtime and network flow

```text
Operator -> existing Console/API -> native runtime -> existing model gateway
                                             |               |
                                             |        credential gateway -> OpenRouter
                                             |
                                  ToolRegistry + human approval
                                             |
                                  admitted staged shell execution
                                             |
                                disposable workspace container
                                             |
                                 authenticated Squid CONNECT
                                             |
                                     approved HTTPS hosts

Host firewall + Tetragon + proxy decisions -> trusted collector
                                         -> security ingest -> existing run story
```

The workspace bridge has no other workloads. Its host input and forwarded
traffic are denied except TCP to Squid's exact bridge address/port and replies
to that flow. Workspace containers cannot reach the API, Postgres, credential
gateway, Docker API, host management ports, other bridges, metadata, or private
network services. Publish no workspace container ports.

For the pilot, pin Docker's iptables firewall backend and implement the
Docker-aware forwarding guard in `DOCKER-USER`, plus host input and IPv6 guards.
Do not rely on UFW, a host OUTPUT rule, or a proxy environment variable as the
boundary. Docker's native nftables backend is documented as experimental;
matching the screenshot's exact firewall technology is not a pilot requirement.
See [Docker packet filtering](https://docs.docker.com/engine/network/packet-filtering-firewalls/)
and [Docker firewall backends](https://docs.docker.com/engine/network/firewall-nftables/).

Disable IPv6 for the workspace network and also install an IPv6 deny guard;
prove failure rather than assuming no address means no path. Block workspace
DNS, including Docker embedded-DNS forwarding and host/cloud resolvers. Use the
numeric proxy address in the container; Squid resolves approved names itself.
Reject literal-IP CONNECT targets and non-443 ports. Squid must reject resolved
loopback, private, link-local, metadata, and otherwise non-public addresses,
including mixed DNS answers. Prove the address used for connection is covered
by the check. DNS checks cannot be an unrelated lookup followed by an unchecked
connection.

Start with HTTPS CONNECT only. Seed an npm fixture with one exact registry
hostname; enumerate any actual additional download hosts before adding them.
Do not start with broad GitHub or wildcard CDN access. Allowed-host tunnels are
not content inspection or repository-level authorization. See
[Squid access controls](https://www.squid-cache.org/Doc/config/http_access/).

## Minimal contracts

Implement small modules under `src/company_os/workspace_security/`, with
explicit responsibility boundaries; keep additions out of oversized worker and
gateway modules except for calls into these seams.

1. **Workspace registration:** server-owned workspace ID, company, approved
   root/snapshot identity, pilot host ID, enabled state, and policy digest.
2. **Immutable policy revision:** exact HTTPS hosts, port 443, execution limits,
   image digest, and required enforcement/observation versions. Its digest is
   separate from RuntimePolicy's prompt/behavior digest. Existing authenticated
   operator governance authorizes installation; policy content is never model
   input that can authorize itself.
3. **Execution grant:** company/task/run/dispatch-generation/workspace/execution
   IDs, policy digest, approved tool-call receipt, assigned container identity,
   expiration, and revocation state. A grant is created only after normal tool
   admission and the existing human gate. Start with a maximum 120-second shell
   execution and one active execution. No automatic renewal.
4. **Proxy credential:** random 256-bit secret per execution; store only its
   digest. Pass it only as bounded proxy configuration to that shell container.
   Treat it as visible to the untrusted process. It grants only the same
   execution's approved destinations and expires with that execution. Never
   reuse model, operator, telemetry, or stdio worker credentials. Squid's trusted
   helper supplies the client source address; authorization checks it against
   the host-owned container registration as well as checking the secret.
5. **Applied state:** desired policy digest; host firewall digest; proxy revision;
   observer policy version; readiness timestamp; collector health/drop counters.
   Admission requires a matching report less than 15 seconds old.
6. **Security event:** source, source event ID/sequence, observation and ingest
   timestamps, host/container/execution IDs, policy digest, event kind, decision,
   reason, and bounded redacted metadata. Derive tenant/run attribution from
   authenticated registration and host-owned execution mapping, never arbitrary
   request-body company/run labels. Preserve unknown events as unattributed.

Use Postgres as authority. Allocate forward migrations only during
implementation after inspecting current versions. Add workspace, policy,
grant, applied-state, and security-event records with existing tenant isolation,
role grants, constraints, and indexes. Reuse existing auth/principal and receipt
helpers. Do not give Squid or the collector general database credentials.

Define the wire contracts in
`schemas/company_workspace_security_policy.v1.json`,
`schemas/company_workspace_execution_grant.v1.json`, and
`schemas/company_workspace_security_event.v1.json`. Secrets are delivery-only
fields, never serialized into stored grant or event representations.

Proposed route ownership:

- `workspace_security/http_operator.rs`: authenticated policy installation,
  status, quarantine, and bounded event reads under the company route family.
- `workspace_security/http_machine.rs`: separate machine identities for proxy
  authorization and collector ingest; no operator-token reuse. Restrict ingress
  to the trusted host service path as well as checking credentials.
- `workspace_security/admission.rs`: server-side execution-grant creation,
  revocation, applied-state validation, and task-local execution scope.
- `workspace_security/store.rs` and `events.rs`: persistence and attribution.

These identity/admission/enforcement routes belong to core under the existing
plugin-ring rules. Optional presentation must not gate enforcement. Do not
repurpose `fleet_telemetry.rs`: its shared/optional ingest key and self-reported
install identity are unsuitable security authority.

## Ordered implementation packages

Estimates are working days for an experienced implementer, excluding environment
access delays. Work is sequential for this pilot; owner roles describe module
responsibility, not a request to launch parallel agents.

### 0 Establish the Linux baseline and feasibility proof — 2 days

Owner: Linux/security integration.

- Read scoped instructions and capture the selected reviewed runtime baseline.
  Record current dirty files; do not assemble a pilot from unrelated local edits.
- Add `scripts/linux-workspace-pilot/preflight.sh` and a pilot version manifest.
  Check real Linux, architecture, kernel/BTF, Docker backend, disk, service
  versions, runtime artifact provenance, and loopback bindings.
- Prove the existing native task and staged no-network Docker shell route on
  the selected Linux installation before modifying its permissions.
- Use a disposable probe container to prove the bridge firewall allows Squid
  and blocks direct internet, host input, embedded DNS, and IPv6. Test while
  Docker is running and after its restart.
- Confirm Squid's helper/ACL combination can enforce credential validation,
  hostname/port policy, and resolved-address restrictions against local fixtures.

Gate: real Linux evidence for the baseline and network/proxy feasibility.
If these fail, revise the networking design before implementing APIs or UI.

### 1 Add explicit pilot admission and persistence — 3 to 4 days

Owner: Company OS backend/core.

- Add the modules/contracts above and forward migrations. Bind execution grants
  to existing task/run identity and approval evidence.
- Add pilot credential mode startup, discovery, and dispatch checks in the core
  credential boundary, model admission, and ToolRegistry. Enumerate the exact
  existing tool aliases in the implementation; unknown tools remain denied.
- Refuse all vendor/external-worker backends, alternate provider credentials,
  host-shell fallbacks, unrestricted Docker-network settings, and absent scope.
- Store operator policy changes and refusals through existing governance and
  `task_events.dispatch_refused` conventions. Failed receipt writes cannot grant
  execution.

Gate: public admission/dispatch tests prove approved native requests work,
unapproved or cross-company requests fail with receipts, and the existing
`openrouter-gateway-v1` mode still refuses shell and file tools.

### 2 Add proxy authorization and host enforcement — 4 to 5 days

Owner: Linux/network security.

- Add `infrastructure/linux-workspace-pilot/` with host service definitions,
  Squid configuration/auth helpers, dedicated bridge settings, and firewall
  installation/status logic. Keep host firewall baseline static; per-execution
  destination policy lives in proxy authorization, avoiding firewall recompiles
  for every model call.
- Add a small bounded helper under `services/company-os-workspace-security/`
  using the existing Node service conventions. It validates credentials with
  the machine-authenticated Company OS endpoint and returns only a decision
  bound to the exact destination, grant, and policy revision. An authorization
  lookup failure denies new tunnels. Positive decisions must not outlive grants.
- Install policy updates while the pilot is drained. Record the applied digest
  only after validation and effective-rule readback. Invalid configuration keeps
  the previous valid revision; a desired/applied mismatch blocks new execution.
- Add readiness checks for host input/forwarding guards, proxy service, identity
  mapping, and observer/collector state. A 5-second supervisor checks readiness
  and revocation; terminate the active container and its tunnels within 10
  seconds of revocation or critical enforcement loss.
- Bootstrap all images/dependencies as trusted operator work before enabling
  workspace execution. Registry pulls by Docker are not workspace egress grants.

Gate: raw TCP, curl without proxy variables, custom client, DNS, private-address,
metadata, and IPv6 probes fail; an authorized HTTPS download succeeds. A
revocation test must interrupt an already established long-lived tunnel.

### 3 Integrate admitted staged shell execution — 3 to 4 days

Owner: harness/tools.

- Add a narrow typed execution-grant parameter or scoped resolver to the Docker
  harness; default calls retain `--network none`. Create helper modules rather
  than expanding `docker_bash.rs` into another large subsystem.
- Preserve staging, timeout, output bounds, cancellation supervisor, and cleanup.
  Register container/cgroup identity before starting untrusted code; record its
  image, source snapshot, grant, policy, and approval IDs on execution evidence.
- Require nonzero UID/GID, no capabilities, no privilege escalation, no host
  namespace sharing, no published ports, read-only root, and bounded executable
  scratch. Mount only a reviewed source snapshot read-only. Exclude credential
  files, `.env`, host homes, sockets, and Git credential/config material from
  that snapshot; pilot inputs are a synthetic allowlisted project.
- Allow writes only in the disposable staged copy. Keep provider/API/database
  credentials out of the container. Inject only its execution proxy credential;
  redact that credential from shell output, proxy logs, and receipts.
- Route both lease-bound and ordinary staged shell calls through the same
  authority check. Refuse direct `argv` host execution and every fallback.
- Retire the grant on success, failure, timeout, cancellation, and restart
  recovery. On API restart, mark old grants revoked and confirm owned pilot
  container cleanup before readiness becomes green.

Gate: an approved native task performs a governed edit and a dependency-backed
build; shell mutations never alter the real workspace. Cancellation proves
container absence and expired proxy authority, not just a returned error.

### 4 Add security observation and run-story evidence — 3 to 4 days

Owner: telemetry/backend.

- Add pinned Tetragon configuration for process exec/exit plus specific file
  access and network probes covering the fixture. Do not claim that its default
  configuration observes every file/network operation.
- Add the trusted collector to `services/company-os-workspace-security/`.
  Correlate host-owned container/cgroup lifecycle with execution grants, with
  explicit handling of events before registration, after exit, and without a
  match. Collect rate-limited firewall denials and Squid allow/deny events too.
- Exclude environment values, raw command arguments, request bodies, and secrets
  from routine security export. Retain only the selected metadata needed for
  the pilot probes. Bound batches to 256 events/256 KiB, use idempotent event
  keys, and bound the host spool to 64 MiB. Publish drops and observation gaps.
- Require observer/collector readiness for admission. On a telemetry gap, deny
  new execution and terminate the current one within the 10-second supervisor
  bound; mark the run's evidence incomplete. Never label it a clean security run.
- Add a bounded security section to `run_story.rs` and its existing Console
  inspector/evidence rail: applied policy, enforcement health, counts, denials,
  gaps, and raw redacted event drill-down. Show zero observations separately
  from verified absence of activity.

Gate: a controlled process/file/network action maps to the correct execution;
an injected foreign run ID cannot change attribution; repeated batches do not
duplicate events; collector failure is visible in API and Console.

Tetragon's privileged host setup is supported by its
[Linux installation documentation](https://tetragon.io/docs/getting-started/install-docker/).
Its presence is an observation dependency, not a replacement for the firewall.

### 5 Package the pilot and run the release proof — 3 to 5 days

Owner: integration/release.

- Add `scripts/linux-workspace-pilot/proof.sh`, safe lifecycle scripts, and
  `docs/company-os/LINUX_WORKSPACE_SECURITY_PILOT.md` with exact supported
  versions, native service setup, loopback gateway mapping, rollback, and
  quarantine procedures. Keep this distinct from the canonical Compose install.
- Resolve and record immutable runtime/workspace/gateway/Tetragon artifacts,
  policy digests, kernel and firewall backend, and configuration digests. A
  source revision or a health endpoint alone is not release proof.
- Use `scripts/company-os-integrate.mjs` for coherent candidate integration;
  verify both fresh and baseline-to-candidate databases with application probes.
  Keep evidence outside disposable worktrees, keyed by stable run identity.
- Run the matrix below from that candidate on real Linux, then obtain focused
  independent security review before calling the pilot supported.

Gate: one exact manifest has a completed native task, security-probe evidence,
database integration receipts, Console readback, and tested quarantine/rollback.

## Release proof matrix

| Case              | Required observable result                                                                                                                                                          |
| ----------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Happy path        | Human-approved shell downloads the fixture's pinned npm dependency through Squid and completes the test; governed edit and run settlement are visible.                              |
| Direct bypass     | Direct IPv4/IPv6 TCP, UDP/QUIC, alternate port, unset proxy, host/API/DB/gateway/metadata access, and DNS/embedded-DNS probes are denied with attributable counters/events.         |
| Proxy policy      | Approved hostname succeeds; unapproved name, suffix lookalike, literal IP, private/mixed DNS answer, rebinding fixture, and non-443 CONNECT fail.                                   |
| Identity          | Missing/wrong/expired/revoked credential fails; another execution/company's credential fails; body-supplied attribution does not change server identity.                            |
| Privilege         | Cannot alter firewall, join host namespaces, read host secrets, reach Docker, or change the source mount. A weakened client-side environment still cannot bypass the host boundary. |
| Publication       | Shell writes affect only staging. Real file edits require existing authority and fresh-read checks.                                                                                 |
| Policy            | Invalid update retains old valid config; mismatched desired/applied state refuses new work. Update requires draining the active execution.                                          |
| Active revocation | Existing CONNECT stream and execution end within 10 seconds; new calls fail. Test existing connections, not just later handshakes.                                                  |
| Failure/restart   | Proxy loss, collector loss, Docker restart, API restart, timeout, and cancellation refuse or terminate execution and preserve evidence; no host fallback.                           |
| Evidence          | Exact process/file/network probes appear with correct run mapping; retries deduplicate; dropped events/spool exhaustion mark evidence incomplete.                                   |
| Regression        | Existing secured mode, default no-network staged shell, hardened coding-worker lane, approvals, budgets, and file-write guards retain their previous behavior.                      |

Every denial probe needs a reachable baseline or positive control. Spawn failure,
missing binaries, bad DNS, and zero selected tests cannot count as containment.
New regression tests must be demonstrated failing without the fix, then passing
with it, under the repository's mutation-proof convention.

## Required repository checks

Run focused behavioral suites after each package, including new HTTP/proxy and
real Linux network probes. Keep fixture providers synthetic until the final
bounded real-model task. For touched Rust, use the gated Cargo wrapper; run
`bash scripts/cargo-reliable.sh check --lib` and the relevant nonzero test
selection. Keep the existing credential gateway HTTP suite and credential
boundary tests in the regression set. Typecheck/build the Console when its
run-story surface changes.

Before commits run `bash scripts/check-before-commit.sh` for owned staged files;
report each hook as passed, failed, or skipped. Before push run the repository
pre-push wrapper with Rust checking where required. Run
`bash scripts/agent-red-squigglies.sh` after edits and
`node scripts/shared-tree-doctor.mjs --attribute` before leaving an edit.
Do not modify a shared deployment/database as a verification shortcut.

## Quarantine and rollback

Quarantine revokes the pilot grants, stops and confirms removal of owned
workspace containers, denies new admission, and leaves the dedicated bridge
deny rules installed. Preserve source snapshots, task/run records, policy
revisions, and evidence. Do not delete history or broadly prune Docker objects.

Rollback returns to the previous runtime artifact and restrictive
`openrouter-gateway-v1` deployment. Do not recover by exposing the provider key,
switching to host shell, or opening bridge egress. New additive database records
remain inert; rollback is not a schema downgrade. Test recovery using the saved
previous artifact and database backup before enabling the pilot profile.

## Schedule and next action

Allow approximately 18 to 24 implementation working days; reserve 4 to 6 weeks
for one experienced implementer with contingency, plus external review/access delay. This is a
planning estimate. The largest uncertainty is Docker/proxy/DNS enforcement on
the selected Linux combination, which package 0 resolves first.

The active next action is package 0: establish a reviewed Linux baseline and
prove the dedicated bridge/proxy boundary with disposable probes. No production
permission changes, cloud provisioning, or fleet expansion are authorized by
this plan. Security repairs are exempt from the runtime-expansion freeze; the
current consolidation epic `hsm-th1` remains open, so any later new execution
backend or provisioning family must respect its foundation gates.

If implementation is commissioned, create a governed Beads epic anchored to
this plan using `node scripts/br-governed.mjs`, then run the required plan
transfer check before implementation and before epic closure. No Beads epic or
runtime configuration is created by this planning change.

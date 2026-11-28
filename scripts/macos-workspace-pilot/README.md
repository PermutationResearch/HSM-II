# Native macOS workspace pilot proofs

Active [plan](../../docs/plans/2026-11-28-macos-workspace-security-pilot.md):
`hsm-09l2`, package 0 `hsm-09l2.1`. Linux remains a deferred, separate platform.

This harness uses standard-library Python, `/usr/bin/sandbox-exec`, owned
loopback fixtures, and synthetic files under a private disposable stage.
It changes no PF rules, proxy settings, interfaces, SIP/TCC settings, or services.
The initial local boundary proof needs no dependency install, Docker daemon, or
Rust compilation. The separate server baseline requires the compiled candidate.

```bash
python3 -B -m unittest discover -s scripts/macos-workspace-pilot -p 'test_*.py'
python3 -B scripts/macos-workspace-pilot/mutation_check.py --out /private/tmp/mac-mutations-new.json
python3 -B scripts/macos-workspace-pilot/native_proof.py --out /private/tmp/mac-boundary-new.json
```

Run the native proof on the actual Mac, outside any enclosing sandbox that
prevents `sandbox_apply`. A launcher error or nested-sandbox denial is a failed
probe, not proof that the requested child network/file operation was denied.
Evidence output uses exclusive creation and mode 0600; select a new filename.

The proof invokes Homebrew's real framework Python executable where present,
rather than granting arbitrary executable access to accommodate its launcher.
The child environment is cleared, inherited descriptors are closed, and only
that interpreter can execute. This is a Python feasibility probe, not yet a
shell/toolchain launcher. Fixture threads and child processes are joined.

The tested profile is deny-default, with system/toolchain reads and writes only
under the synthetic stage. It grants TCP to one **localhost port**, both IPv4
and IPv6. macOS 26.5.1 rejects a numeric-IP remote rule in this profile syntax.
Both allowed-family fixtures must be reachable; different live ports must be
denied. Other unsandboxed host processes are trusted, not isolated peers.

Each guarded check has a matching unrestricted positive control:

- IPv4/IPv6 proxy-port echo fixtures reachable;
- another live IPv4/IPv6 TCP endpoint denied;
- controlled direct UDP and Unix socket access denied;
- synthetic file outside the stage cannot be read/written;
- stage output can be written;
- descendant interpreter reaches the allowed port and cannot bypass it.

Only EPERM/EACCES from the actual operation counts as a policy denial.
Refusal, timeout, missing fixture, malformed output, and child spawn failure
cannot satisfy it. The stored mutations prove verdict bypass and child-spawn
misclassification fail tests, then restore the original source and rerun.

Reports include OS version/build, architecture, interpreter/sandbox/harness
hashes, the exact ephemeral profile and its hash, individual outcomes, and
confirmed cleanup. They are operator-generated feasibility evidence, not signed
attestations; untrusted clients must never submit them as execution authority.

## What remains pending

`status: boundary_proven` always retains `package_0_gate: pending`.
This echo fixture is not CONNECT authorization, a DNS resolver, or an internet
download. It does not prove resolver/Mach escapes are closed for arbitrary
toolchains, mixed-answer/rebinding behavior of a real proxy, revocation, restart
supervision, API integration, full file/process observation, or host isolation.
A matched non-loopback target at the allowed port also remains an acceptance
probe; the current paired endpoints are all locally owned loopback fixtures.

The separate proxy/DNS proof below exercises real CONNECT authorization,
mixed answers, and rebinding. The lifecycle, package and bundle checks below are
also implemented. All 16 escape checks and the current-source 15-case DNS/proxy
refresh passed, with owned cleanup confirmed. All five local roles are verified.
Real Company OS task/no-publication receipts are still unavailable. Package 0 remains
unsatisfied until the complete plan gate is evidenced. No system-wide observer
is assumed.

The current Rust v1 contracts retain container/image/IP bindings; native Mac
process/profile bindings need a separate version. Do not fake container fields
or relax v1 readiness to enable this harness in the runtime.

Mac Beads closure gates: `package0_macos_local_checks`,
`package0_macos_acceptance`, and `bv_drift`. Local tests can satisfy only the
first. Both open/in-progress closure paths enforce the pending acceptance gate.

## Real Mac proxy/DNS proof

Requires native [Homebrew Squid](https://formulae.brew.sh/formula/squid), tested
with 7.8. Install with `brew install squid`; do not start a persistent service.
The harness starts its own foreground process and joins its process group,
including authentication helpers. No system proxy or resolver setting changes.

```bash
python3 -B scripts/macos-workspace-pilot/proxy_proof.py --authorize-fixtures --out /private/tmp/mac-proxy-dns-new.json
```

macOS asks for administrator authentication to bind loopback DNS port 53 and
private fixture port 443. Review `privileged_fixture.py`: it binds only loopback
UDP/TCP 53, TCP 443 on both families, and a private control socket, then drops
groups/GID/UID to the config-file owner **before serving requests**. It performs
no system configuration or file writes. A private authenticated control channel,
owned stop marker, and 180-second bound stop the fixtures. The proof checks the
reported UID, joins the helper, and refuses to pass without confirmed cleanup.
Omit `--authorize-fixtures` only when the caller already has suitable bind rights;
an ordinary unprivileged run on this Mac will fail, not substitute a fake DNS run.

The authoritative DNS fixture reuses the Linux script semantics, with actual
public A records captured for `example.com` and forbidden loopback A/AAAA targets.
Successful tunnels must complete TLS certificate validation for `example.com`
and receive HTTP 200; responses are bounded and hashed. Synthetic `.example.test`
CONNECT names and the reference TLS name are intentionally different in this lab.
This proves a tunnel/download, not TLS interception or certificate validation by
Squid. There are no test exceptions allowing private target addresses.

The configured [Squid resolver](https://www.squid-cache.org/Doc/config/dns_nameservers/)
uses only the owned loopback DNS server. The test exercises:

- unrestricted and Seatbelt-contained authenticated public downloads;
- 407 for bad credentials; 403 for unknown hosts, IP literals, wrong ports, and
  forbidden private targets;
- mixed public/private A answers in both orders and public A/private AAAA;
- lookup/connect rebinding (safe cached public tunnel or refusal) and real fresh
  private answers after TTL expiry (required refusal);
- live IPv4/IPv6 private controls, then unchanged TCP accept counts after every
  guarded case **and after the proxy process group has stopped**.

Tokens arrive over child stdin, never argv, and stay out of reports. Provider
credentials are not used. Reports bind source, interpreter, sandbox and Squid
hashes, exact configuration/profile, actual DNS queries, decisions, TLS response
hashes, privilege drop, and cleanup. These are operator evidence, not attestations
or runtime admission credentials. The complete package 0 gate remains pending.

## Revocation, restart and proxy-loss feasibility

```bash
python3 -B scripts/macos-workspace-pilot/lifecycle_proof.py --out /private/tmp/mac-lifecycle-new.json
```

This unprivileged lab starts only an owned foreground Squid and a fixed staged
child. Its synthetic session is not a Company OS grant or approval. Two live
HTTP keepalive responses over an authenticated, certificate-verified TLS tunnel
prove the connection is live before each event. Revocation retires credentials,
closes the tunnel, joins the child and supervisor, and removes the listener.
An explicit fresh generation at the same port rejects the old credential (407)
and accepts the new one. Killing that owned Squid leader exercises automatic
proxy-loss retirement. The second staged child ignores SIGTERM, so the proof
requires actual SIGKILL escalation and confirmed group cleanup. Both event-to-
cleanup measurements must be below 10 seconds; a timeout never counts as EOF.

No system service is restarted. This proves the disposable supervisor mechanism;
it does not implement runtime admission, persistent grants, or API revocation.

## Remaining escape and package checks

```bash
python3 -B scripts/macos-workspace-pilot/proxy_proof.py --authorize-fixtures --escape-out /private/tmp/mac-escape-new.json --out /private/tmp/mac-dns-new.json
python3 -B scripts/macos-workspace-pilot/package_lab.py --out /private/tmp/mac-package-new.json
```

The combined escape/DNS run reuses one bind-and-drop fixture authorization.
Paired checks exercise actual system resolution, bootstrap Mach lookup,
inbound listening, inherited open file/socket descriptors, a synthetic inherited
environment credential, and localhost/public destinations on the same port443.
Controls must succeed; launch failures and unknown Mach services cannot pass.
`close_fds=True` and the clean child environment are launcher properties tested
here; Seatbelt is not claimed to revoke already inherited authority.

The package lab needs no administrator authorization. Its exact Bash executable
avoids `/bin/sh`'s selector/delegation on this Mac. It downloads the reviewed
hash-pinned wheel, installs it only in disposable `site/`, compiles/runs the
synthetic app, and proves an attempted original-tree publication is denied.
Pip's [documented certifi backend](https://pip.pypa.io/en/stable/topics/https-certificates/)
preserves TLS certificate verification while avoiding the system truststore's
Mach/Keychain access. Pip version and CA-file hash are pinned. Shell timeouts
terminate and join the entire owned process group. The report includes exact
proxy configuration and source/binary hashes; no provider key is used.

## Acceptance bundle and the existing runtime baseline

`bundle.py --report ROLE=PATH --out NEW_PATH` reads the reviewed manifest at
`infrastructure/macos-workspace-pilot/manifest.json`. All six roles are mandatory:
`boundary`, `proxy_dns`, `lifecycle`, `escape`, `package_stage`, and `baseline`.
The validator checks immutable report bytes, current source/binary/CA pins,
OS/build, profile/config digests, actual observations, measured lifecycle
deadlines, cleanup, and real scoped server captures. Missing or failed roles
keep `package_0_gate: pending`; the validator has no runtime-enabling operation.
Reviewed does not mean accepted: partial and failed evidence can be pinned.

The operator-approved server baseline uses the distinct
`hsm_operator_workspace_baseline_v1` diagnostic backend. The company owner/admin
route is off by default (`HSM_MACOS_PACKAGE0_SELFTEST=1` opts in) and accepts only
a request UUID. Trusted startup pins `HSM_MACOS_PACKAGE0_PYTHON_PATH` and
`HSM_MACOS_PACKAGE0_PYTHON_SHA256` select the interpreter for one embedded fixture.
No commands, workspace paths, environment or grants are accepted from callers.
General model registries cannot expose this tool.

`integration_runtime.py` runs only with the integration verifier's private
fresh/upgrade database contract. It owns and joins its candidate servers, checks
disabled/invalid requests and reserved event append refusals, then calls
`server_baseline.py` to capture actual task/run/tool and terminal-story receipts.
Captures contain no credentials. The receipt binds all five execution UUIDs,
actual runtime/interpreter/profile/fixture hashes, unchanged original and staged
output observations, permission denials and confirmed cleanup. A local package
proof or generic successful tool receipt cannot replace this role.

Normal company shell execution still uses its existing Docker path. This fixed
diagnostic does not enable general Mac runtime integration. All five local roles
and the real server role must pass the bundle before package 0 can be accepted.

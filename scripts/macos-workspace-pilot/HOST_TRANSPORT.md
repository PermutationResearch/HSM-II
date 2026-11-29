# Authenticated Mac host transport

The foreground client connects desired-policy reporting and redacted host
observations. It caches configuration and reports locally measured artifact
hashes. It does not install profiles, start a proxy, dispatch workspace commands,
change PF/system proxy settings, issue network grants or enable runtime integration.

Both server switches must be explicitly set to `1`:

```text
HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE
HSM_MACOS_WORKSPACE_HOST_TRANSPORT
```

They default off. Responses continue to return `runtimeIntegration: "blocked"`
and `activationAvailable: false`, including after a successful acknowledgement.

## Enrollment and credential lifetime

An authenticated company owner/admin uses normal policy admission to call:

```text
POST /api/company/companies/<company>/workspace-security/hosts/credentials
{"request_id":"<new UUID>","workspace_id":"<workspace UUID>",
 "host_id":"<host UUID>","expires_in_seconds":3600}
```

The response includes a show-once `token`, `credentialId` and expiration. Save
the token directly into a private file, without printing it or placing it in
command arguments. The database stores its hash. A credential lasts 60–3600
seconds and is bound to exactly one company, workspace and host.

The owner/admin can revoke it through:

```text
POST /api/company/companies/<company>/workspace-security/hosts/credentials/revoke
{"credential_id":"<issued credential UUID>"}
```

Host requests require the shared API transport bearer and the independently
authenticated `x-hsm-macos-host-token`. Neither an ordinary company principal nor
a body-supplied scope substitutes for the host credential. Revocation and host
ingress use the existing company mutation lock, so reports cannot commit past
the serialized revocation decision.

## Private client configuration

Use an owner-controlled directory with mode `0700`. The configuration and both
credential files must be regular, owner-only files with mode `0600`; direct
symlinks are refused. Create a separate private state directory with mode `0700`.
Keep this configuration outside the staged workspace and any child environment.

The following shape is illustrative; replace every identity and path with the
actual enrollment and configured local artifacts:

```json
{
  "schema": "company_os.macos_workspace_host_client.v1",
  "origin": "http://127.0.0.1:20201",
  "company_id": "00000000-0000-0000-0000-000000000001",
  "workspace_id": "00000000-0000-0000-0000-000000000002",
  "host_id": "00000000-0000-0000-0000-000000000003",
  "credential_id": "00000000-0000-0000-0000-000000000004",
  "credential_file": "/private/path/host-token",
  "transport_bearer_file": "/private/path/api-bearer",
  "artifact_path": "/absolute/path/reviewed-artifact",
  "profile_path": "/absolute/path/reviewed-profile",
  "proxy_path": "/absolute/path/reviewed-proxy-binary",
  "state_dir": "/private/path/state"
}
```

`profile_path` and `proxy_path` can be `null`, in which case their observed pins
remain unknown and cannot produce a matching report. Non-loopback API origins
require certificate-verified HTTPS. Redirects and ambient HTTP proxies are refused.

```bash
python3 -B scripts/macos-workspace-pilot/host_agent.py --config /private/path/config.json --once
python3 -B scripts/macos-workspace-pilot/host_agent.py --config /private/path/config.json --iterations 360 --interval-seconds 5
```

The client owns no background service. A single state writer retains pending
requests and their original identities across a lost response or restart.
Authorization failure stops reuse of that credential. After re-enrollment,
select the new credential and a new private state directory; preserve the old
pending state for inspection rather than deleting it as cleanup.

## Report semantics and verification

Policy acknowledgement means reported configuration, not enforced configuration.
The client emits actual collector heartbeats and policy-cache observations plus
explicit process/proxy observation gaps. It does not measure arbitrary process,
file or network activity. Host reports cannot use the canonical server-diagnostic
receipt namespace.

The member-only `GET .../workspace-security/host-status` projection is separate
from the existing v1 server-receipt snapshot. It assesses the latest report
against current desired policy and credential standing; stale, mismatched and
inactive-credential reports remain visible without claiming readiness.

`host_transport_runtime.py` exercises the actual client and public API on the
integration verifier's owned loopback server and temporary fresh/upgrade
databases. Supply it as a runtime check to `scripts/company-os-integrate.mjs`,
with the exact built candidate binary and a new durable evidence directory.
It refuses operating database/environment bindings. Its throwaway company,
workspace folder, credentials, client state and owned server are cleaned up.
The report and redacted captures remain. No operating binding is installed.

## Optional owned observers

Add an absolute `observer_journal_path` to the private client configuration to
deliver the separate closed observer stream to `POST .../hosts/<host>/observer-events`.
Without that field, configuration, v1 state and wire behavior remain unchanged.
The client neither launches a workload nor attaches to arbitrary processes.

The disposable fixed supervisor can attach the producer explicitly:

```python
from owned_observer import OwnedObserver
from lifecycle import Session

observer = OwnedObserver(private_journal_path, company_workspace_host_scope)
session = Session(private_session_root, observer=observer)
try:
    session.start()
    # Existing fixed feasibility session only; no general command dispatch.
finally:
    session.close()  # Stops owned leaders and joins both workers.
    observer.close() # Idempotent, also covers constructor/start failures.
```

Use a new private journal file for each observer generation. Its parent must be
owner-controlled mode `0700`; the producer creates the file exclusively with
mode `0600`. It refuses to replace an existing file. Observer and process-instance
UUIDs identify that generation and its held `Popen` leaders. Executable hashes
measure the file passed to the initial spawn, including `sandbox-exec` for the
workspace leader. They do not identify later descendant execution.

Proxy decisions come only from the owned Squid instance's literal metadata format
and [stdio completion log](https://www.squid-cache.org/Doc/config/access_log/).
The format uses [request-domain, port, status and byte-count fields](https://www.squid-cache.org/Doc/config/logformat/),
with no URL, headers, credentials or body fields. Unsupported destination values
become null rather than freeform strings. A source-line digest binds each report
to the local completion record. An idle healthy owned proxy still reports source
heartbeats; a lost, replaced, truncated or malformed source reports an explicit
gap. Stopped sources remain stopped. This covers owned leaders and completed
requests through that instance, excluding system-wide process/file/network
coverage and enforcement attestation.

Journals are append-only and bounded to 8 MiB, with 4096-byte record limits.
The producer reserves room for a terminal limit-gap report. Heartbeats use
monotonic-in-generation millisecond stamps, at most five seconds apart. The
client reads a stable complete-line prefix and sends at most 32 FIFO records per
iteration; a backlog can therefore require multiple iterations. Freshness still
uses the original observation timestamps. Only fresh, successfully uploaded
observing sources suppress the corresponding generic v1 observation gaps.

`observer-state.json` is independent of the existing v1 state. It saves exact
pending event IDs and bodies before upload and advances the consumed cursor only
after a valid acknowledgement. Retries occur before new journal intake and new
policy work. Missing or stale sources produce unavailable reports rather than
synthetic observing heartbeats. Scope mismatch, replacement, truncation,
malformed records and size violations latch a source fault. Preserve that journal
and state for inspection; bind an operator-selected new private journal and new
state directory to recover. The client never silently resets or deletes history.

Run the real producer proof separately from the API acceptance proof:

```bash
python3 -B scripts/macos-workspace-pilot/owned_observer_proof.py --out /private/new-observer-proof.json
```

It uses only owned temporary high loopback ports and the existing fixed
`example.com:443` CONNECT policy, verifies actual Squid 200/403/407 completion
metadata, and joins all owned work. Successful observation leaves runtime
integration blocked and activation unavailable.

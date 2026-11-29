# Owned Mac observer contract

This is a host-authenticated metadata reporting stream. Runtime integration and
activation remain blocked. Existing host event/status v1 contracts remain intact.

POST `…/workspace-security/hosts/:host_id/observer-events` uses the same mandatory
API bearer and scoped host token as policy/telemetry. Its closed body is
`{schema, scope, events}` with schema
`company_os.macos_workspace_host_observer_events.v1`, the existing company,
workspace and host scope, and 1–32 events. Each event has exactly `event_id`,
`observed_at_ms` and `observation`. IDs are non-nil canonical UUIDs; timestamps
are positive portable integers. Ingress rejects observations more than 15 seconds
in the future. Exact retries retain IDs and bodies; conflicts are refused.

The closed observation variants are:

- `owned_process_lifecycle`: `observer_id`, `process_instance_id`, `role`
  (`workspace_leader` or `proxy_leader`), `phase` (`spawned` or `exited`),
  positive `pid` at most 2³¹−1, `spawned_executable_sha256`, and nullable
  `exit_code`. Spawn requires a null exit code; exit requires an integer in
  −255…255. The digest identifies the measured executable passed to the owned
  spawn, not subsequent descendant exec activity.
- `proxy_decision`: `observer_id`, `proxy_instance_id`, `source_event_sha256`,
  nullable `destination_host` and `destination_port`, `outcome`, `http_status`,
  `request_bytes` and `reply_bytes`. Destination fields are both present or both
  null; a present host uses the existing canonical ExactHost contract and port
  1…65535. Outcome is `connect_completed` (200), `policy_denied` (403),
  `authentication_denied` (407), or `proxy_failed` (400…599). Byte counts are
  nonnegative portable integers. Unsupported targets are omitted, never copied
  as arbitrary strings. Only the fixed safe Squid metadata format is accepted.
- `observer_status`: `observer_id`, `source` (`owned_process_lifecycle` or
  `explicit_proxy_decisions`), `state` (`observing`, `stopped`, `unavailable`),
  and nullable `reason`. Unavailable requires one of `source_missing`,
  `source_stale`, `source_scope_mismatch`, `source_replaced`, `source_truncated`,
  `source_malformed`, `source_limit_exceeded`, `observer_failed`. Other states
  require a null reason.

All digests use the existing lowercase `sha256:` contract. Unknown fields,
unsupported enum values, duplicate event IDs and invalid state combinations are
refused. No observation accepts commands, argv, environment, cwd, file paths,
usernames, credentials, URL paths, headers or bodies. Ingress returns exactly
`{accepted, replayed, runtimeIntegration: "blocked", activationAvailable: false}`.

GET `…/workspace-security/host-observer-status` has the closed schema
`company_os.macos_workspace_host_observer_status.v1` and top-level fields:
`schema`, `companyId`, `runtimeIntegration`, `activationAvailable`, `sources`,
`events`, `completeness`.

Each source row contains `workspaceId`, `hostId`, `credentialId`,
`credentialActive`, `observerId`, `observerSource`, `reportedState`, `status`,
`reason`, `observedAtMs`, `receivedAt`, `source`. Its provenance `source` is
always `authenticated_host_report`. Status is `reported`, `stale`, `unavailable`,
`stopped` or `credential_inactive`. A reporting assessment requires an active
credential and both observation and server receipt within 15 seconds. Latest
source status is selected independently of the event page, per workspace,
host and observer source. A replay cannot refresh receipt time.

Each event row contains `eventId`, `workspaceId`, `hostId`, `credentialId`,
`credentialActive`, `observedAtMs`, `receivedAt`, `source` and `observation`.
Completeness is exactly `{limit: 100, sourceStatesReturned, eventsReturned,
sourceStatesTruncated, eventsTruncated}`. Empty source rows mean no current
observer report; event history alone does not establish coverage.

The optional client field is `observer_journal_path`. Without it, legacy
configuration, state and wire behavior remain unchanged. Journal lines contain
exactly `{schema, scope, event}`, schema
`company_os.macos_workspace_host_observer_record.v1`, and the same closed event.
The journal is private, append-only and bounded to 8 MiB; records are bounded to
4096 bytes. Producer heartbeats use monotonic-in-generation millisecond stamps.
Read a stable complete-line prefix; retain exact event IDs in pending delivery
before committing its consumed position. Use a separate observer state file so
existing pending v1 acknowledgements/telemetry remain replayable. Source loss
does not produce an observing heartbeat. A stopped source stays visibly stopped.

Coverage is owned leader lifecycle and completed requests through the owned
Squid instance. It excludes descendant exec/fork, system-wide process/file/network
coverage and enforcement attestation. No new general command dispatch or
persistent service is introduced.

Squid metadata references: [logformat](https://www.squid-cache.org/Doc/config/logformat/)
and [access_log](https://www.squid-cache.org/Doc/config/access_log/). Use request
domain/port fields, not a raw request URL, and the stdio completion log. The real
Mac/Squid fixture must prove the pinned binary emits the configured format.

## Running the owned checks

The producer attaches to `lifecycle.Session` with an `OwnedObserver` instance.
It receives that session's held process handles and private Squid completion
file. It exposes no command-dispatch interface. The host client reads its journal
only when the private client configuration explicitly sets
`observer_journal_path`; its separate `observer-state.json` retains pending
events and consumed positions. Keep the journal parent mode 0700 and files 0600.

```bash
python3 -B -m unittest discover -s scripts/macos-workspace-pilot -p 'test_*.py'
python3 -B scripts/macos-workspace-pilot/owned_observer_proof.py --out /private/tmp/mac-observers-new.json
npm --prefix web/company-console run test:macos-workspace-host-observers
```

Run the real producer proof on the Mac outside an enclosing sandbox that blocks
native `sandbox-exec`. It starts only an owned high-port proxy and the existing
fixed feasibility child. It does not need administrator authentication or change
system network settings. The allowed CONNECT check needs `example.com:443`;
connection failures cannot substitute for a policy refusal.

For a committed integration candidate, use the repository's private fresh/upgrade
workflow and `config/macos-workspace-observer-integration-checks.json`. The
`observer_runtime.py` driver refuses operating database URLs and creates its own
throwaway companies, credentials and workspace. Local resource overrides and the
full reviewed acceptance check list belong in an external evidence directory.
Keep the existing package 0 and host-transport acceptance evidence unchanged.

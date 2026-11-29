# Disabled Mac runtime integration

Runtime preparation is connected to authenticated policy sync and owned observers.
It is not native execution authority. Production preparation/reconciliation cannot
start a workspace command. The canonical selected Mac shell lane remains blocked;
the only process launch exercised here is the separately admitted fixed diagnostic.
Linux v1 grants, package0 baseline receipts, host status v1 and observer status v1
retain their original meaning and closed wire formats.

## Real prepared material

`Session.prepare()` finalizes the fixed script, actual stage-specific SBPL profile
and strict Squid configuration before any `Popen`. Start verifies those bytes.
The policy acknowledgement measures that real script/profile/Squid binary. The
generated proxy configuration also gets its own digest and binds the policy's
canonical exact hosts and port443. No synthetic file can substitute for applied
material. Preparation may precede publication of the exact desired revision;
missing/mismatched pins never establish readiness or permit execution.

Fresh authenticated reconciliation binds scope, immutable revision/digest and
actual local pins. Cached policy alone is insufficient. Revision change,
credential refusal, stale sync, required-source loss and proxy loss retire an
active **fixed integration fixture**, join owned groups and prevent automatic
restart. Revoked credentials cannot upload final stop events: preserve the
journal/pending state and show inactive provenance instead of inventing receipt.

## Fixed driver protocol

The server selects and hashes the interpreter and controller. The HTTP caller
cannot select commands, paths, environment, grants, executable pins or tool names.
Driver `runtime_fixture_controller.py` receives exactly one JSON document on
stdin with these fields:

```text
schema: company_os.macos_runtime_integration_driver_input.v1
scope: {company_id, task_id, run_id, dispatch_generation, call_id}
host_config_path: trusted private absolute path
principal_token: authenticated operator credential
transport_bearer: API transport credential
runtime_execution: disabled
```

The trusted controller verifies the bearer against the protected host config.
Only this fixed diagnostic may publish a desired revision for its configured
throwaway fixture host, using normal authenticated policy APIs. Provider/host/API
credentials remain outside the sandboxed workspace child's environment, argv
and inherited descriptors. There is no general command-launch interface.

Stdout is exactly one bounded JSON result (at most 8 KiB):

```text
schema: company_os.macos_runtime_integration_driver_result.v1
scope: same five identities
passed: boolean
checks: {
  prepared_before_spawn, actual_policy_pins_matched, fixed_session_observed,
  clean_child_environment, owned_workers_joined, default_execution_disabled
}
policy_revision_id, policy_sha256, observer_id, coordinator_sha256,
profile_sha256, proxy_sha256, artifact_sha256, config_sha256
failure_code: null | integration_failed
runtimeIntegration: blocked
activationAvailable: false
```

All six check values are booleans. On success every value is true, all identities
and digests are present, and `failure_code` is null. IDs/digests may be null only
on failure. UUIDs are canonical non-nil values and digests use lowercase
`sha256:` plus 64 hexadecimal characters. Unknown fields, unsupported values, scope/pin mismatch and
oversized/multiple stdout documents fail the diagnostic. No arbitrary error,
path, token, URL, command, argv, environment, header or body is returned.

The operator route is separate from package0's baseline and defaults off. Its
typed private registry admits this exact diagnostic and fixed canonical Bash
argv and command probes (`/usr/bin/true`) whose **expected result is execution refusal**. Both
`dispatch_refused` and normal tool completion evidence must exist. The diagnostic
does not resolve general Bash approvals or introduce model-accessible recipes.

The fixed server controller must own its dedicated Rust-supervised process group.
Its proxy/workload inherit that group so cancellation, timeout and residual-child
cleanup stay under the existing Rust supervisor. Python orderly shutdown joins
its held leaders and workers without signalling its own controller group. The
standalone feasibility fixture keeps its original separate group ownership.
Squid's fixed authentication helper creates a separate session. It is not covered
by the controller-group membership claim: its fixed stdin loop exits on proxy
pipe closure. The native proof identifies the actual owned helper by parent and
kernel executable identity, then separately requires its bounded exit after both
orderly shutdown and forced controller-group termination. This is a measured
fixed-helper lifetime, not general descendant containment.

Acceptance means the disabled control wiring passed its checks. It does not
enable general native shell execution, issue a Mac grant or install a service.
System-wide/descendant process, file and network observation remain outside scope.

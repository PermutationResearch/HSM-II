# Local workspace security contracts and admission core

Task `hsm-linux-workspace-security-pilot-1aqy.7` is an independently authorized
local preparation task. Package 1 still depends on both this task and package 0.
Package 0's real Linux acceptance gate remains pending.

Active platform changed to native macOS on 2026-11-28: see the
[Mac pilot plan](../../docs/plans/2026-11-28-macos-workspace-security-pilot.md).
These completed v1 contracts remain intact. Container/image/client-IP bindings
and Linux readiness cannot authorize native Mac children; package 1 must add a
separate Mac contract version after its native feasibility acceptance.

The Rust library lives in `crates/company-os-core/src/workspace_security/`.
Exporting a pure library module does not mount a route, enable a credential
profile, mint a token, reserve capacity, or dispatch a tool. The existing secured
mode and runtime wiring are untouched. This location keeps product-domain
validation in the existing product crate rather than the root runtime.

## Contracts

The three schemas are:

- `schemas/company_workspace_security_policy.v1.json`
- `schemas/company_workspace_execution_grant.v1.json`
- `schemas/company_workspace_security_event.v1.json`

They use JSON Schema Draft 7, closed objects, canonical non-nil UUIDs, lowercase
SHA-256 digests, exact ASCII hostnames, and bounded numeric fields. Policies
allow HTTPS port 443, one active execution, one to 64 distinct hosts, and up to
120 seconds per execution. Parsing a hostname does not resolve it or prove its
destination is safe; that remains a Linux/proxy integration requirement.

The grant binds company/task/run/dispatch/workspace/execution identity, policy,
image, approved tool-call and source-snapshot digests, approval receipt, host,
container and client IPv4 assignment, and issue/expiry times. It contains no
bearer secret, approval flag, revocation flag, or trusted-context object.

Security events have fixed source/decision/reason values and bounded metadata.
Raw headers, bodies, environment values, command arguments, paths, arbitrary
metadata, and credentials are excluded by their closed shape. This does not
claim content-loss prevention or detection of secrets encoded into identifiers.
Unknown execution attribution remains null; identity and policy attribution
must either both be present or both be absent.

The Rust wrappers additionally enforce relational grant lifetime: expiry must
follow issuance by no more than 120 seconds. Draft 7 does not express this
cross-field arithmetic. Shared fixtures therefore record `schema_valid` and
`contract_valid` separately rather than pretending both layers enforce the same
set of assertions. Timestamps use milliseconds and JSON-safe nonnegative integers.

## Pure admission checks

`validate_admission(policy, grant, trusted, now_ms)` is deterministic and does no
I/O. `TrustedContext`, `ApprovedTool`, and `AppliedState` deliberately have no
Serde deserializer. The future runtime adapter must obtain them from
authenticated authoritative records, not from the request or grant.

The validator refuses disabled/revoked workspaces or grants, occupied capacity,
identity/policy/image/invocation/assignment mismatches, grants outside their
time window or policy duration, absent/mismatched/short-lived approvals, missing
or mismatched applied revisions, future/stale readiness reports, and unhealthy
firewall/proxy/observer/collector state. At the exact expiry instant the grant
is invalid. A readiness report must be strictly less than 15 seconds old.

The success value is an inert decision with private fields and read-only
accessors. It is not a persisted approval, authenticated token, or reservation.
The future runtime must atomically reserve capacity, recheck current authority,
write the required refusal/approval receipts, and enforce cleanup and cancellation
at its execution boundary. None of that integration is implemented by this task.

Policy digests hash compact serde JSON in the declared struct field order with
the host list sorted. Other fields are already bounded scalar/newtype data.
This is a specifically defined wire encoding, not a claim to implement RFC 8785.
The shared fixture stores its exact digest as a cross-language test vector.

## Verification

Install the test-only Python validator in a virtual environment, then run:

```sh
python3 -m pip install -r scripts/workspace-security-contracts/requirements.txt
python3 -m unittest discover -s scripts/workspace-security-contracts -p 'test_*.py' -v
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= HSM_CARGO_ENGINE=cargo \
  bash scripts/cargo-reliable.sh test -p company-os-core --test workspace_security
RUSTC_WORKSPACE_WRAPPER= CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER= HSM_CARGO_ENGINE=cargo \
  bash scripts/cargo-reliable.sh check -p company-os-core --lib
python3 scripts/workspace-security-contracts/mutation_check.py --out /absolute/new/rust-mutations.json
```

Python validates the three schemas against shared positive/negative contract
fixtures and verifies the admission scenarios remain valid wire inputs. It does
not execute or replace the Rust admission logic. Rust tests consume those same
fixtures through the public contract and admission APIs and verify the policy
digest test vector. No database, network, wall clock, or real Linux host is used.

Mutation definitions for `workspace-contract-unknown-fields`,
`workspace-admission-identity`, and `workspace-admission-freshness` are stored
under `tests/mutations/`. After committing, replay them on a clean checkout with
the repository's `scripts/regression-mutation-check.sh`. Never patch another
session's dirty source to obtain a proof. Missing Cargo verification is not a
passing mutation proof.

The local Rust mutation runner requires Python 3.11 or later. It copies the
exact pure module and shared public-API tests into a standalone temporary crate
using the production lockfile's serde/serde_json/sha2/uuid versions. It applies
the stored defect patches only there, requires the expected failing assertion,
restores the copy, and reruns all three tests. All compilation goes through the
repository's machine queue and unchanged disk guard with global JIT workspace
wrappers disabled. This isolates mutation edits; it does not substitute for the
owning `company-os-core` package checks above.

The repository's Cargo disk guard applies even to focused tests. If its safety
floor is not met, retain the failed command/output and leave Rust verification
pending; do not lower the floor or substitute an ungated compiler invocation.

## Runtime integration remains blocked

There are no SQL migrations, HTTP routes, machine-auth endpoints, ToolRegistry
changes, network-enabled shell paths, or changes to `openrouter-gateway-v1`.
Future runtime integration stays behind package 0's real Linux proof and this
task's verification. The local module must never be treated as evidence that
the deployed runtime enforces these rules.

Contract vocabulary follows the official
[JSON Schema Draft 7 validation specification](https://json-schema.org/draft-07/draft-handrews-json-schema-validation-01).
The test-only validator is the pinned
[jsonschema 4.25.1 package](https://pypi.org/project/jsonschema/4.25.1/).

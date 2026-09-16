# Credential boundary and supported local deployment

## Completion condition

Provide one local Docker Compose path for governed native Company OS tasks.
The upstream OpenRouter credential is mounted only into a separate credential
gateway. The API receives a local gateway credential and cannot select an
arbitrary upstream through the gateway. Unsupported execution paths fail
closed rather than silently falling back to direct credentials.

This work does not declare the packaged desktop or unattended multi-tenant
hosting released. Existing task, tool, approval, spend, and receipt authorities
remain in Company OS.

## Implementation sequence

1. Implement a bounded fixed-target HTTP credential gateway with adversarial
   tests at its HTTP interface. Keep secrets out of returned bodies, headers,
   errors, and logs; preserve streaming and cancellation.
2. Enforce the supported runtime's credential and execution contract at
   startup, model admission, and tool dispatch. Reject provider overrides and
   execution paths that cannot satisfy the contract.
3. Integrate the gateway into the existing image, installer, and Compose path.
   Separate secret mounts and private networks, retain loopback-only exposure,
   and preserve existing installations without automatic credential migration.
4. Publish one operational runbook with explicit scope, setup, proof, upgrade,
   recovery, and rollback instructions. Gate readiness on actual evidence.
5. Run focused behavioral tests, the resolved Compose contract, proportionate
   Rust checks, and the repository drift/shared-tree guards. Exercise the
   deployment on an isolated stack if a Docker daemon is available. Report
   unavailable live evidence explicitly.

## Design constraints

- Use a fixed OpenRouter reverse gateway, not a general HTTP proxy or TLS
  interception layer. Only explicitly supported methods and paths are routed.
- Provider grants cannot authorize an arbitrary destination, redirect, header
  name, credential lookup, or filesystem path.
- Treat the local gateway credential as authority: private networking and
  existing task budgets remain necessary even though it is not an upstream key.
- No host Docker socket, host home, or shared credential directory is mounted
  into model-authored execution.
- Preserve unrelated dirty files. Existing Compose and Dockerfile changes from
  other sessions are part of the working baseline, not cleanup targets.

## Verification status

Gateway, runtime admission, installer/Compose integration, the deployment
runbook, and release CI checks are implemented. Local gateway, installer,
companion, and resolved infrastructure checks passed. Core configuration tests
passed and an earlier binary check passed; later root library checking failed
writing an artifact because the disk was full. The new root ToolRegistry
regression and Postgres-backed refusal/recovery verification remain unrun.

Live deployment is blocked by the absence of a running Docker daemon and the
isolated Colima VM startup failing with `No space left on device`. Only the
task-owned failed VM and download were cleaned up. No exact-image or real
provider task completion is claimed. See
`docs/company-os/SECURED_LOCAL_DEPLOYMENT.md` for the remaining release proof.

Shared-tree checks report zero fatal findings, three pre-existing migration
warnings, and the expected warning that the new credential CI workflow does
not gate the default branch until it lands there. Unrelated edits are retained.

# Company OS Governance

**GENERATED — do not edit outside the human-owned block.** This document is
a projection of the enforcement tables in code; regenerate with
`HSM_REGENERATE_GOVERNANCE_MD=1 cargo test --lib governance_doc`. A hand edit
anywhere else fails the `governance_md_is_current` drift test.

<!-- human:begin -->
## Intent and non-goals (human-owned)

_Edit this section between the markers; everything else is generated._

Company OS is a governed control plane: the model proposes, the harness
enforces, and a human or a narrow policy gate commands. Non-goals: this
document grants nothing — it describes what the code refuses.
<!-- human:end -->

## Operator verb dispositions

Source: `crates/company-os-api/src/operator.rs` (`hsm.company_os.operator_vocabulary.v1` v1). Dispositions: `read_only` observes, `governed` mutates under
governance receipts, `preview_only` never executes, `unsupported` refuses.

| Verb | Disposition | Authority | Evidence family |
|---|---|---|---|
| `ps` | read_only | run_read | run_story |
| `inspect` | read_only | run_read | run_story |
| `what` | read_only | run_read | run_story |
| `why` | read_only | run_read | run_story |
| `pause` | unsupported | none | run_story |
| `resume` | preview_only | task_run_governance | workflow_frame |
| `signal` | unsupported | none | run_story |
| `steer` | governed | task_run_governance | run_execution_events |
| `attach` | unsupported | none | run_story |
| `timeline` | read_only | run_read | workflow_frame |
| `diff` | read_only | run_read | workflow_frame |
| `rewind` | preview_only | task_run_governance | workflow_frame |
| `fork` | preview_only | task_run_governance | run_fork |
| `replay` | preview_only | task_run_governance | workflow_frame |

## Tool effect classes

Source: `crates/hsm-api-contract/src/extension.rs`. Every extension tool call declares an effect class; approval is
`policy_controlled` by default, and an authoritative policy decision of
`require_human_approval` or `deny` cannot be overridden by the model.

| Effect class | Receipt required | Verification required | Idempotency required |
|---|---|---|---|
| `pure` | no | no | no |
| `read_only` | yes | no | no |
| `local_artifact` | yes | no | no |
| `database_mutation` | yes | no | no |
| `workspace_mutation` | yes | no | no |
| `external_mutation` | yes | yes | yes |
| `financial_effect` | yes | yes | yes |
| `communication_effect` | yes | yes | yes |
| `identity_or_permission_change` | yes | yes | yes |
| `destructive_effect` | yes | yes | yes |

## Subagent role lanes

Source: `src/company_os/subagent_delegation.rs`. The lane, not the charter prose, is the authority boundary; a read-only role whose close block
declares mutation is a checkable contract violation at settlement.

| Role | Worker lane | Close-contract authority |
|---|---|---|
| `scout` | lite (read-only) | mutation claim = contract violation |
| `researcher` | lite (read-only) | mutation claim = contract violation |
| `reviewer` | lite (read-only) | mutation claim = contract violation |
| `oracle` | lite (read-only) | mutation claim = contract violation |
| `worker` | full (mutating) | may declare mutation |

## Risk posture and CCIR halt registry

Sources: `src/company_os/risk_posture.rs`, `src/company_os/ccir_registry.rs`,
`docs/company-os/CCIR_REGISTRY.md`.

Posture levels (floors, never relaxations): `normal` → `elevated` → `lockdown`. An unknown
stored level reads as `lockdown` (fail closed). Under `elevated`, HITL `auto` is
treated as `ask`; under `lockdown`, every HITL decision surfaces to a human
and worker dispatch refuses with HTTP 423 `posture_lockdown`, receipted.

CCIR conditions match escalation envelopes and act with `advise`, `raise_posture_elevated`, or `raise_posture_lockdown`;
a trip may only raise posture, and lowering is always a human act on the
governed posture endpoint. Arming, disarming, and trips are receipted
governance events.

## Standing fail-closed defaults

- Delegation enforcement is ON by default (`enforce_delegation`); a live
principal token is not authority on its own — it needs a scoped delegation
from an owner/admin (see `require_governed_principal_tx`).
- `company_agents.role` is a job title; only `owner`/`admin` carry authority.
- Refusals are receipted, never silent (`hsm-refusal-receipts-g3ki`).
- Task evidence is class-typed; `repo_grounded` citations are validated
against the workspace at record time (`src/company_os/task_evidence.rs`).
- The three operating rules (`docs/company-os/OPERATING_RULES.md`) are enforced
at admission:
  - **Adversarial-client spiral**: a customer with any failed task gets no new
    task started (`counterparty_failure_history`) until an operator releases
    that task.
  - **Memory loss**: after a reported context wipe, an agent's governed tool
    calls are refused (`state_readback_required`) until it reads the task state
    back.
  - **Split staffing**: an agent holding `max_active_tasks_per_agent` live
    leases (default 1) is refused another task (`agent_at_task_limit`).

## Related documents

- `docs/company-os/OPERATING_RULES.md`
- `docs/company-os/CCIR_REGISTRY.md`
- `docs/company-os/COMPANY_OS_GOVERNANCE_LEDGER_RUNTIME_AND_RESILIENCE.md`
- `docs/company-os/MODEL_GOVERNANCE.md`
- `docs/company-os/LLM_GOVERNANCE_BOUNDARY_CONTRACT.md`

# Flywheel choice-class contracts

Status: canonical contract for
`hsm-agent-flywheel-operator-rollout-bat.1.2.6`.

Task choice is not a universal bandit template. Memory retrieval, skill
injection, agent assignment, model choice, tool choice, and decomposition have
different action identities, delayed outcomes, censoring, interference,
safety, and budgets. Company OS therefore stores one common audit shape while
giving every class a distinct versioned contract and promotion decision.

## Constitutional boundary

- Policies are company- and choice-class-scoped. Cross-company pooling is
  prohibited; cross-class pooling is not represented.
- Proposal and approval are advisory governance records. They cannot claim a
  task, acquire a lease, grant capability, change a budget, invoke a tool,
  promote a skill, select a run-fork winner, or settle work.
- The proposer and approver are authenticated owner/admin principals and must
  have different immutable `company_agent` UUIDs.
- Approvals expire within seven days and are revoked by an append-only control.
  A global, company, or exact-policy exploration kill also makes a policy
  unavailable.
- Missing evidence is refusal, never zero reward or inferred success.
- Decomposition is always consequential. Any other consequential class variant
  follows the same rule: promotion requires a tenant-local `run_fork` with at
  least two branches. Every branch must bind a successful, definitively settled
  child run, an exact canonical terminal receipt, and a broker-ledgered isolated
  workspace cloned from the same completed parent-run publication, repository
  generation, workspace, and content baseline. The fork point and tenant-local
  parent run are part of the evidence digest. Winner selection uses an
  authenticated owner/admin principal and an exact system Gate receipt;
  free-text selectors and empty branch rows are not promotion evidence.

## Versioned contracts

| Class | Action identity | Context | Reward | Censoring | Safety / authority | Budget |
|---|---|---|---|---|---|---|
| memory retrieval | memory entry + version | query, provenance, altitude | verified downstream use | missing use explicit | scoped read-only memory advice | context-token budget |
| skill injection | promoted skill + content hash | task/skill evidence | verified task outcome | missing exposure explicit | no self-promotion or capability mutation | context-token budget |
| agent assignment | immutable company-agent UUID | eligible agents, capacity, evidence | definitive quality/cost settlement | unsettled run explicit | admission, capability, hold and claim remain canonical | company and agent spend budgets |
| model choice | provider/model/policy version | classification and task policy | verified quality/latency/cost | missing provider receipt explicit | allowlist and quality floor; routing advice only | run and company model budget |
| tool choice | tool descriptor/schema/policy version | capability, sandbox, effect class | verified result/cost/latency | ambiguous side effect explicit | `ToolRegistry` remains authoritative | tool and run budget |
| decomposition | run-fork branch UUID | parent run and fork evidence | Gate-selected branch outcome | unsettled branch explicit | isolated workspaces and Gate-only selection | isolated branch budget scopes |

The executable catalog is
`company_flywheel_choice_class_contract(choice_class)`. Rust and PostgreSQL
tests compare the complete six contracts byte-for-structure so a version cannot
drift on only one side.

## Ledger and controls

`company_flywheel_choice_class_policies` stores the server-normalized contract,
policy, evidence, immutable proposer identity, optional `run_fork`, and exact
system receipt. Rows are append-only and tenant-RLS protected.

`company_flywheel_choice_run_fork_gates` binds the selected branch to the
authenticated selector principal/token, exact system receipt, and a digest of
the parent run/fork point/common publication baseline plus every child run's
terminal receipt and broker workspace-clone evidence. The digest is re-derived
both at proposal and approval, so a stale, cross-tenant, mixed-parent,
unsettled, or unisolated fork cannot be promoted.

`company_flywheel_choice_class_controls` stores one class-specific approval or
revocation per row. Its composite foreign keys bind tenant, class, policy,
superseded control, token, and immutable principal. A control receipt is
validated against the exact system-origin governance event before insertion.

The runtime query
`company_flywheel_choice_class_allowed(company, class, policy, as_of)` answers
only whether the exact artifact has a current approval and no applicable kill.
It does not execute the policy. A future class-specific consumer must still
recheck its existing authority and budget boundary transactionally.

## Operator API

- `GET /api/company/flywheel/choice-class-contracts`
- `POST /api/company/companies/:company_id/flywheel/choice-class-policies`
- `GET /api/company/companies/:company_id/flywheel/choice-class-policies`
- `POST /api/company/companies/:company_id/flywheel/choice-class-controls`
- `GET /api/company/companies/:company_id/flywheel/choice-class-controls`

The status projection always reports all six classes plus
`universalBandit=false` and `crossTenantPooling=false`. An inactive class has a
null active policy instead of borrowing another class's approval.

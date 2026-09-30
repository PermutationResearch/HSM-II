export const SNAPSHOT = {
  companyOs: "2026-09-30",
  external: "2026-09-19",
  externalCredit: "Wolfgang Schoenberger · @wolfie_",
};

export const SYSTEMS = [
  { id: "hsm", label: "Company OS", sublabel: "HSM-II", featured: true },
  { id: "omp", label: "Oh My Pi" },
  { id: "opencode", label: "OpenCode" },
  { id: "codex", label: "Codex" },
  { id: "pi", label: "Pi" },
  { id: "gemini", label: "Gemini CLI" },
  { id: "goose", label: "Goose" },
  { id: "aider", label: "Aider" },
  { id: "cline", label: "Cline" },
  { id: "kilo", label: "Kilo Code" },
  { id: "qwen", label: "Qwen Code" },
  { id: "openhands", label: "OpenHands", sublabel: "SDK" },
];

const B = "builtin";
const P = "partial";
const E = "extension";
const U = "unsupported";
const Q = "unknown";
const G = (state) => `${state}:gated`;

export const GROUPS = [
  {
    id: "models",
    label: "Models",
    rows: [
      {
        id: "multi-provider",
        label: "Multi-provider model choice",
        hsm: P,
        evidence: {
          note: "The provider broker binds harness and provider-qualified model independently under one Company OS admission and receipt contract. Partial: its capability matrix lives in the separately versioned desktop repository, and the broker's shell tests do not run in CI.",
          paths: ["scripts/provider-broker-implementation", "crates/company-os-provider-broker-cli/src/main.rs"],
        },
        other: [B, B, G(P), B, P, B, B, B, B, B, B],
      },
    ],
  },
  {
    id: "editing",
    label: "Editing",
    rows: [
      {
        id: "file-edit",
        label: "Integrated file-edit workflow",
        hsm: B,
        evidence: {
          note: "Workspace tools, governed file leases, and Hashline edits share the native tool and receipt path.",
          paths: ["src/company_os/workspace_hashline.rs", "crates/hsm-hashline/src/lib.rs"],
        },
        other: [B, B, B, B, B, B, B, B, B, B, B],
      },
      {
        id: "snapshot-anchor",
        label: "Native snapshot / anchor edit contract",
        hsm: B,
        evidence: {
          note: "Hashline provides snapshot-bound edit anchors; Company OS also retains versioned workflow snapshots and replay envelopes.",
          paths: ["crates/hsm-hashline/src/snapshot.rs", "src/company_os/snapshot_service.rs"],
        },
        other: [B, U, U, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "model-edit-format",
        label: "Model-specific edit-format selection",
        hsm: B,
        evidence: {
          note: "The immutable HostModelBinding deterministically selects a Codex, Claude, or safe fallback edit profile; the worker manifest carries a digest-bound receipt and the vendor shim refuses to run without the selected contract, while every mutation still publishes through governed Hashline. Applies to the governed coding-worker lane.",
          paths: ["src/company_os/edit_format_selection.rs", "src/company_os/coding_worker_runtime.rs", "services/vendor-cli-shim/src/index.ts", "tests/model_specific_edit_format.rs"],
        },
        other: [P, B, U, Q, Q, Q, B, Q, B, Q, Q],
      },
    ],
  },
  {
    id: "code-intelligence",
    label: "Code intelligence",
    rows: [
      {
        id: "ast-semantic",
        label: "AST / semantic tool integration",
        hsm: P,
        evidence: {
          note: "Shell admission uses a wired tree-sitter AST classifier. Partial: the LSP tool manages language-server processes and prepares requests, but does not yet exchange LSP messages.",
          paths: ["crates/company-os-run-capability/src/shell_effect.rs", "src/tools/coding_primitives_tools.rs"],
        },
        other: [B, G(B), Q, Q, Q, Q, B, P, G(B), G(B), Q],
      },
      {
        id: "dap",
        label: "Structured DAP debugger tool",
        hsm: P,
        evidence: {
          note: "A registered DAP tool starts, checks, and stops LLDB, Node, and Python debug adapters. Partial: every other debugger action returns a prepared request; there is no debug-protocol I/O yet.",
          paths: ["src/tools/coding_primitives_tools.rs"],
        },
        other: [B, Q, Q, Q, Q, Q, Q, Q, Q, Q, Q],
      },
    ],
  },
  {
    id: "execution",
    label: "Execution",
    rows: [
      {
        id: "python",
        label: "Persistent Python execution",
        hsm: P,
        evidence: {
          note: "The executor serves Python sessions that retain globals across serialized cells, bound output, tear down when idle, and run under a zero-network, read-only-workspace kernel profile. Partial: no agent tool or console surface calls these routes yet.",
          paths: ["services/executor/src/python-sessions.ts", "docs/company-os/PERSISTENT_PYTHON_SESSIONS.md"],
        },
        other: [B, Q, Q, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "javascript",
        label: "Persistent JavaScript execution",
        hsm: G(P),
        evidence: {
          note: "Governed Code Mode runs model-authored TypeScript/JavaScript in the executor sandbox with durable dispatch receipts. Gated: a per-company macOS measurement pilot that no company has enabled; it is not a general worker backend.",
          paths: ["src/company_os/code_mode_session.rs", "docs/company-os/EXECUTOR_KERNEL_SANDBOX.md"],
        },
        other: [B, U, G(B), Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "code-mode",
        label: "Code Mode / programmatic tool calls",
        hsm: G(P),
        evidence: {
          note: "Code Mode replaces the full tool catalog with a compact three-tool surface, per-call capability checks, an enforced sandbox, and deferred tool discovery. Gated: behind the same per-company pilot, which no company has enabled.",
          paths: ["src/company_os/code_mode_session.rs", "docs/company-os/EMBEDDABLE_AGENT_CORE_ADOPTION.md"],
        },
        other: [B, G(B), B, Q, Q, Q, Q, Q, G(B), Q, Q],
      },
    ],
  },
  {
    id: "context",
    label: "Context",
    rows: [
      {
        id: "bounded-output",
        label: "Bounded output + retained artifact path",
        hsm: B,
        evidence: {
          note: "Outputs are bounded and may spill to retained artifacts with previews, receipts, and typed terminal outcomes.",
          paths: ["docs/company-os/RTK_OUTPUT_PROJECTION.md", "src/company_os/agent_transport_adapter.rs"],
        },
        other: [B, B, P, B, B, Q, Q, P, B, Q, P],
      },
      {
        id: "repo-map",
        label: "Ranked, token-budgeted repository map",
        hsm: G(P),
        evidence: {
          note: "The repository-map module ranks entries deterministically by query, prunes generated trees and symlinks, and admits entries only while the complete serialized response fits the hard token budget. Gated: it serves the research-tools investigate binary and is not yet registered as an agent tool.",
          paths: ["src/repository_map.rs", "docs/company-os/RANKED_REPOSITORY_MAP.md"],
        },
        other: [Q, Q, Q, Q, Q, Q, B, Q, Q, Q, Q],
      },
    ],
  },
  {
    id: "agents",
    label: "Agents",
    rows: [
      {
        id: "child-agent",
        label: "First-party child-agent integration",
        hsm: B,
        evidence: {
          note: "Subagents are admitted through native Company OS delegation with parent/root lineage and non-delegable child grants.",
          paths: ["src/company_os/subagent_delegation.rs", "crates/company-os-run-capability/src/lib.rs"],
        },
        other: [B, B, B, U, B, Q, G(P), B, B, B, B],
      },
      {
        id: "child-model",
        label: "Per-child model selection",
        hsm: B,
        evidence: {
          note: "Each child grant carries its own provider and model, bound to the parent authority and run-tree budget.",
          paths: ["crates/company-os-run-capability/src/lib.rs", "src/company_os/subagent_delegation.rs"],
        },
        other: [B, B, B, Q, B, Q, G(B), B, B, B, B],
      },
      {
        id: "child-tools",
        label: "Per-child tool restrictions",
        hsm: B,
        evidence: {
          note: "Child grants carry bounded MCP/native tool lists, workspace roots, command prefixes, egress domains, and role-specific read-only constraints.",
          paths: ["crates/company-os-run-capability/src/lib.rs", "src/company_os/http_worker/subagent_admission.rs"],
        },
        other: [B, B, B, Q, B, Q, Q, B, B, B, B],
      },
      {
        id: "batch-child",
        label: "Batch child-agent dispatch",
        hsm: B,
        evidence: {
          note: "Governed spawn-subagents and fan-out/synthesize workflow plans provide explicit batch dispatch rather than hidden swarms.",
          paths: ["src/company_os/http_tasks.rs", "src/company_os/dynamic_workflow.rs"],
        },
        other: [B, U, U, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "child-output",
        label: "Structured child outputs",
        hsm: P,
        evidence: {
          note: "The tool registry validates every tool's output against its declared schema before it counts as typed evidence. Partial: child-agent results are artifact-shaped by instruction, not validated against a schema.",
          paths: ["src/tools/registry.rs", "config/company-os-truth.json"],
        },
        other: [B, U, U, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "child-async",
        label: "Asynchronous child completion pathway",
        hsm: B,
        evidence: {
          note: "Detached tools, background jobs, run events, and agent-channel delivery let child work complete and land after the initiating turn.",
          paths: ["docs/company-os/native-sdk-agent-runtime-contract.md", "src/company_os/run_execution_events.rs"],
        },
        other: [B, G(B), B, Q, Q, Q, Q, G(B), Q, B, Q],
      },
      {
        id: "child-approval",
        label: "Child-scoped approvals / restrictions",
        hsm: B,
        evidence: {
          note: "Signed child grants narrow authority and every governed action remains subject to the same approval and receipt boundary.",
          paths: ["crates/company-os-run-capability/src/lib.rs", "src/company_os/run_capability_actions.rs"],
        },
        other: [B, B, B, Q, B, Q, Q, B, B, B, B],
      },
      {
        id: "worktree",
        label: "Worktree / isolated workspace workflow",
        hsm: B,
        evidence: {
          note: "The VCS broker creates governed copy-on-write workspaces and child grants are pinned to one broker-verified root.",
          paths: ["src/company_os/vcs_broker/workspace_clone.rs", "crates/company-os-run-capability/src/lib.rs"],
        },
        other: [B, B, B, Q, B, Q, Q, Q, Q, B, Q],
      },
    ],
  },
  {
    id: "sessions",
    label: "Sessions",
    rows: [
      {
        id: "resume",
        label: "Resume / persisted session API",
        hsm: P,
        evidence: {
          note: "Runs are claimed, completed, and reconciled through the run API, and dialogue history persists. Partial: the replayable session kernel is implemented and tested but not yet wired into AgentChat, so a chat turn does not resume across requests.",
          paths: ["src/company_os/agent_runs.rs", "src/company_os/session_kernel.rs"],
        },
        other: [B, B, B, B, B, B, P, B, B, B, B],
      },
      {
        id: "branching",
        label: "Session branching",
        hsm: P,
        evidence: {
          note: "Runs fork onto copy-on-write workspaces with branch comparison, and the dialogue store supports rewind and fork for coder sessions. Partial: AgentChat session branching waits on the unwired session kernel.",
          paths: ["src/company_os/run_fork.rs", "src/company_os/dialogue_store.rs"],
        },
        other: [B, B, B, B, B, B, Q, Q, Q, B, B],
      },
      {
        id: "live-steering",
        label: "Live steering / follow-up semantics",
        hsm: P,
        evidence: {
          note: "Authenticated runtime controls steer, cancel, detach, and reattach runs through one idempotent control path. Partial: steering reaches coding-worker runs; native chat runs accept cancel only.",
          paths: ["src/company_os/runtime_control_protocol.rs", "src/company_os/run_steer.rs"],
        },
        other: [B, B, B, B, P, B, Q, P, Q, B, Q],
      },
      {
        id: "stream-rules",
        label: "Stream-time rule intervention",
        hsm: P,
        evidence: {
          note: "Authenticated runtime controls append or replace bounded rules on an active stream with optimistic revision fencing, durable receipts, and no capability expansion. Partial: only coding-worker runs accept rules today.",
          paths: ["src/company_os/runtime_control_protocol.rs", "src/company_os/run_steer.rs", "tests/stream_rule_intervention.rs"],
        },
        other: [B, Q, Q, Q, Q, Q, Q, Q, Q, Q, Q],
      },
    ],
  },
  {
    id: "extensions",
    label: "Extensions",
    rows: [
      {
        id: "runtime-tools",
        label: "Custom runtime tools / hooks",
        hsm: B,
        evidence: {
          note: "A validated native tool registry, agent hooks, and a universal extension contract expose governed customization seams. WASI extensions are an optional build feature.",
          paths: ["src/tools/registry.rs", "crates/hsm-extension-sdk/src/lib.rs"],
        },
        other: [B, B, B, B, B, B, Q, B, B, B, B],
      },
      {
        id: "mcp",
        label: "MCP integration",
        hsm: B,
        evidence: {
          note: "Company OS supplies a native MCP server, governed lifecycle projection, scoped discovery, and deferred Code Mode activation.",
          paths: ["docs/company-os/COMPANY_OS_MCP_SERVER.md", "src/company_os/mcp_registry.rs"],
        },
        other: [B, B, B, E, B, B, Q, B, B, B, B],
      },
    ],
  },
  {
    id: "integration",
    label: "Integration",
    rows: [
      {
        id: "sdk",
        label: "SDK / headless programmable boundary",
        hsm: P,
        evidence: {
          note: "TypeScript and Python SDKs, an OpenAPI spec, Node/Python bindings, and a headless runtime core exist. Partial: the SDK lives in a private submodule and the packages are not published.",
          paths: ["company-os-sdk/", "crates/hsm-agent-bindings/"],
        },
        other: [B, B, B, B, B, B, P, B, P, B, B],
      },
      {
        id: "protocol-negotiation",
        label: "Protocol version negotiation surface",
        hsm: B,
        evidence: {
          note: "Adapter and extension contracts carry explicit schema/protocol versions with validation and negotiation.",
          paths: ["src/company_os/adapter_protocol.rs", "crates/hsm-extension-sdk/src/lib.rs"],
        },
        other: [B, Q, P, Q, Q, Q, Q, B, Q, Q, Q],
      },
      {
        id: "host-tools",
        label: "Host-contributed tools / capabilities",
        hsm: B,
        evidence: {
          note: "Host tools are admitted through signed grants and the shared registry rather than becoming ambient model authority.",
          paths: ["src/tools/registry.rs", "crates/company-os-run-capability/src/lib.rs"],
        },
        other: [B, B, B, Q, B, B, Q, B, B, B, B],
      },
    ],
  },
  {
    id: "boundaries",
    label: "Boundaries",
    rows: [
      {
        id: "permissions",
        label: "Tool-level permission / approval system",
        hsm: B,
        evidence: {
          note: "Tool scopes, risk ceilings, approval previews, signed action intents, and durable receipts form a deny-first permission boundary.",
          paths: ["crates/company-os-run-capability/src/lib.rs", "src/company_os/runtime_control_protocol.rs"],
        },
        other: [B, B, B, G(P), B, B, Q, B, B, B, B],
      },
      {
        id: "os-boundary",
        label: "First-party OS / container boundary",
        hsm: B,
        evidence: {
          note: "Model-authored Code Mode is kernel-sandboxed; workspace execution also has first-party Seatbelt, Linux isolation, and container lanes.",
          paths: ["docs/company-os/EXECUTOR_KERNEL_SANDBOX.md", "src/harness/posix_sandbox.rs"],
        },
        other: [Q, Q, B, U, G(B), Q, Q, G(P), G(B), G(B), G(B)],
      },
    ],
  },
  {
    id: "workflows",
    label: "Workflows",
    rows: [
      {
        id: "scheduled-work",
        label: "Scheduled / reusable unattended work",
        hsm: B,
        evidence: {
          note: "Routines, trigger subscriptions, scheduler admission, worker supervision, and durable routine-run receipts are first-party Company OS primitives.",
          paths: ["src/company_os/work_package_api.rs", "src/company_os/http_api/auto_dispatch/"],
        },
        other: [Q, Q, Q, Q, Q, G(B), Q, B, Q, Q, E],
      },
      {
        id: "non-terminal-oss",
        label: "Packaged non-terminal OSS surfaces",
        hsm: P,
        evidence: {
          note: "The Company Console builds a self-contained browser package with Apache-2.0 source provenance, deterministic per-file hashes, startup instructions, and an independent verifier. Partial: packaging is not in CI and there is no public download yet; desktop signing remains a separate gate.",
          paths: ["web/company-console/scripts/package-oss-surface.mjs", "docs/company-os/OSS_BROWSER_SURFACE.md"],
        },
        other: [Q, B, U, Q, Q, B, G(B), B, B, B, E],
      },
    ],
  },
];

export const ROWS = GROUPS.flatMap((group) =>
  group.rows.map((row) => ({ ...row, groupId: group.id, groupLabel: group.label })),
);

export const STATUS = {
  builtin: { label: "Native", symbol: "●", score: 3 },
  partial: { label: "Partial", symbol: "◐", score: 2 },
  extension: { label: "Extension", symbol: "○", score: 1 },
  unsupported: { label: "Unsupported", symbol: "—", score: 0 },
  unknown: { label: "Not proven", symbol: "?", score: 0 },
};

function parseState(raw) {
  const [state, modifier] = raw.split(":");
  return { state, gated: modifier === "gated" };
}

export const COMPANY_OS_EDGE = ROWS.map((row) => {
  const nativePeers = row.other
    .map((raw, index) => (parseState(raw).state === "builtin" ? SYSTEMS[index + 1].label : null))
    .filter(Boolean);
  return {
    id: row.id,
    label: row.label,
    groupLabel: row.groupLabel,
    note: row.evidence.note,
    companyOsStatus: parseState(row.hsm).state,
    peerNativeCount: nativePeers.length,
    peerNonNativeCount: row.other.length - nativePeers.length,
    nativePeers,
  };
}).filter((item) => item.companyOsStatus === "builtin" && item.peerNativeCount <= 1);

// Status for capabilities outside the 32-row harness matrix. "source" says
// where the evidence lives: "repo" paths are tracked in this repository;
// anything else is labelled as such and can never be marked native.
export const CAPABILITY_STATUS = {
  native: { label: "Native", description: "Wired into the product path in this repository, with tests." },
  partial: { label: "Partial", description: "Core pieces are wired; the note names what is missing." },
  lab: { label: "Lab", description: "Implemented for evaluation or an advanced lane; not the default product path." },
  preview: { label: "Preview", description: "Built and tested outside this repository's release tree." },
};

export const OPERATING_LAYER_CAPABILITIES = [
  {
    id: "tenant-truth",
    label: "Tenant-bound operational truth",
    status: "partial",
    note: "Tasks, goals, runs, memory, governance, and spend resolve through one company-scoped authority boundary instead of fragmenting across agent-local histories. Partial: 189 tables are RLS-enforced; 261 are still scoped structurally only.",
    evidence: ["src/company_os/tenant.rs", "tests/tenant_helper_signed_context.rs"],
  },
  {
    id: "task-ledger",
    label: "Event-sourced work state",
    status: "native",
    note: "Task state and metadata carry immutable versions, optimistic write fences, replay functions, tombstones, and projection-drift checks for historical reconstruction.",
    evidence: ["src/company_os/task_state.rs", "migrations/20260809100000__task_state_event_sourcing_foundation.sql"],
  },
  {
    id: "dri-circuit-breakers",
    label: "DRI ownership + human circuit breakers",
    status: "native",
    note: "Work can resolve to accountable outcome owners while requires-human and decision-mode controls keep people at the edge of consequential automation.",
    evidence: ["docs/company-os/intelligence-layer-dri-alignment.md", "migrations/20260404180000__task_requires_human.sql"],
  },
  {
    id: "budget-control",
    label: "Hierarchical budget control",
    status: "native",
    note: "Run trees enforce inherited spend ceilings and bind cost to company, task, agent, model, and branch identities rather than treating tokens as unowned telemetry. An agent with no monthly cap set is not capped at the agent level.",
    evidence: ["src/company_os/run_tree_budget.rs", "src/company_os/spend_identity.rs"],
  },
  {
    id: "cross-ledger-provenance",
    label: "Cross-ledger provenance + receipts",
    status: "native",
    note: "Governed mutations bind actor, authority, idempotency, source evidence, and ordered receipts so operators can reconstruct why an effect was admitted.",
    evidence: ["src/company_os/event_provenance.rs", "src/company_os/run_story.rs"],
  },
  {
    id: "institutional-memory",
    label: "Durable institutional memory",
    status: "native",
    note: "Company-wide and agent-scoped memory passes through admission, provenance, retention, and retrieval contracts before becoming reusable operating context.",
    evidence: ["src/company_os/company_memory.rs", "src/company_os/memory_admission.rs"],
  },
  {
    id: "enterprise-context",
    label: "Governed enterprise context",
    status: "partial",
    note: "Append-only source snapshots, lineage, canonical mappings, versioned metric definitions, access policies, and reconciliation events ground business context. Partial: the data plane is mounted, but integration tests are still thin.",
    evidence: ["src/company_os/enterprise_context.rs", "migrations/20260918010000__enterprise_context_data_plane.sql"],
  },
  {
    id: "workflow-economics",
    label: "Workflow economics + human effort",
    status: "native",
    note: "Accepted outcomes can be evaluated against spend, human supervision, rework, latency, and evidence instead of optimizing agent activity as a proxy for value.",
    evidence: ["src/company_os/workflow_economics/human_effort.rs", "docs/company-os/workflow-economics-contract.md"],
  },
];

export const ADDITIONAL_GROUPS = [
  {
    id: "authority",
    label: "Authority and trust",
    items: [
      {
        id: "separation-of-duties",
        label: "The agent that asks can never approve",
        status: "native",
        note: "Approval grants bind the exact payload digest, are consumed once, and must be decided by someone other than the requesting run. The same core now gates outbound sends.",
        evidence: ["src/company_os/tool_call_approvals.rs", "src/company_os/gateway.rs"],
      },
      {
        id: "memory-review",
        label: "Memory is reviewed before it counts",
        status: "native",
        note: "New memory lands in quarantine. An author cannot review their own memory, and forged or unattested sources stay candidates.",
        evidence: ["src/company_os/memory_arbitrator.rs", "src/company_os/memory_review_tests.rs"],
      },
      {
        id: "signed-ledger",
        label: "Signed, append-only governance ledger",
        status: "native",
        note: "A database trigger refuses updates and deletes on governance events. Ed25519 signatures with per-class domain separation cover human overrides, channel messages, task decisions, and ledger checkpoints. The ledger is not hash-chained.",
        evidence: ["src/company_os/event_signatures.rs", "migrations/20260726020000__linked_task_terminal_settlement_guard.sql"],
      },
      {
        id: "model-swap-gate",
        label: "Model changes gated on your own evals",
        status: "native",
        note: "A candidate model without evaluation evidence is blocked. A swap must hold parity on the company's own suite before it is promoted.",
        evidence: ["src/company_os/model_governance.rs", "docs/company-os/eval-pack-and-scoring-contract.md"],
      },
      {
        id: "privileged-role-guard",
        label: "Agents cannot hold owner or admin",
        status: "native",
        note: "A database trigger refuses owner or admin standing for any model-backed agent, whatever path the write comes from.",
        evidence: ["tests/company_agents_privileged_role_guard.rs", "src/company_os/agent_oversight.rs"],
      },
      {
        id: "member-reserved",
        label: "Member-reserved authority + agent auto-suspension",
        status: "native",
        note: "Only an active human owner can expand authority: grant admin, rebind an agent's model, mint owner credentials, or lift a malfunction flag. Agents hold no authority while no human owner is active or while a malfunction flag names them.",
        evidence: ["src/company_os/agent_oversight.rs", "migrations/20261001020000__member_reserved_tier_and_agent_auto_suspend.sql"],
      },
      {
        id: "settlement-guard",
        label: "Work cannot close past a required human",
        status: "native",
        note: "Terminal settlement refuses to close a task that still requires human approval, and records the refusal.",
        evidence: ["src/company_os/task_terminal_settlement.rs", "tests/task_operational_event_sourcing.rs"],
      },
      {
        id: "kill-switch",
        label: "Autonomy kill switch + live cancel",
        status: "partial",
        note: "An owner-set kill switch with a receipt stops new admissions, and a durable cancel stops a live native run within a 15-second grace period. Partial: neither drains child runs already in flight.",
        evidence: ["src/company_os/admission_control.rs", "src/company_os/runtime_control_http.rs"],
      },
    ],
  },
  {
    id: "organization",
    label: "Organization and work",
    items: [
      {
        id: "goal-ancestry",
        label: "Every task traces to a goal",
        status: "native",
        note: "Goals, projects, and tasks form one graph with ancestry and replay, so work can be read from the company goal down.",
        evidence: ["src/company_os/goal_graph.rs", "src/company_os/http_goals.rs"],
      },
      {
        id: "org-roster",
        label: "Agents join the org chart and report to people",
        status: "native",
        note: "Roster, reporting lines, squads, and personas are event-sourced data, and company context is injected into agent prompts.",
        evidence: ["tests/agent_org_event_sourcing.rs", "src/company_os/http_goals.rs"],
      },
      {
        id: "company-passport",
        label: "Company Passport commissioning",
        status: "native",
        note: "Durable commissioning sessions extract evidence from uploaded company documents, then bind an immutable receipt chain to the new company.",
        evidence: ["src/company_os/http_company_passport.rs"],
      },
      {
        id: "task-leases",
        label: "Checkout leases, handoffs, and SLA escalation",
        status: "native",
        note: "Tasks carry dependencies, exclusive checkout leases, handoffs, subtasks, fork lineage, and SLA escalation, all replayable.",
        evidence: ["src/company_os/http_tasks.rs", "tests/task_run_snapshot_event_sourcing.rs"],
      },
      {
        id: "task-templates",
        label: "40 task templates in 10 categories",
        status: "native",
        note: "A starter library of recurring company work, each template declaring its effect class so risk is known before it runs.",
        evidence: ["config/company-os-task-templates.v1.json"],
      },
      {
        id: "company-navigator",
        label: "Company Navigator",
        status: "native",
        note: "A read-only projection of the whole company with a governed action lifecycle, so an operator sees state before acting on it.",
        evidence: ["src/company_os/company_navigator/mod.rs", "docs/company-os/COMPANY_NAVIGATOR.md"],
      },
      {
        id: "agent-channels",
        label: "Agent coordination channels",
        status: "native",
        note: "Append-only direct, group, thread, and broadcast messaging between agents, with idempotent send, a durable delivery cursor, and acknowledgement.",
        evidence: ["src/company_os/agent_channel.rs"],
      },
    ],
  },
  {
    id: "work",
    label: "Agents at work",
    items: [
      {
        id: "run-fork",
        label: "Fork a run, compare branches, keep the winner",
        status: "native",
        note: "A run forks onto copy-on-write workspaces; branches are compared and one is selected, with the fork recorded in the ledger.",
        evidence: ["src/company_os/run_fork.rs", "tests/run_fork_execution.rs"],
      },
      {
        id: "dynamic-workflows",
        label: "Tournament and adversarial-verification workflows",
        status: "native",
        note: "Declared workflow patterns beyond fan-out: tournaments between candidate outputs and adversarial verification of a result.",
        evidence: ["src/company_os/dynamic_workflow.rs"],
      },
      {
        id: "vendor-lanes",
        label: "Claude Code, Codex, and Gemini as governed children",
        status: "lab",
        note: "Vendor CLIs run in read-only clone lanes behind the same admission, edit contract, and receipts. No successful live lane run is recorded yet.",
        evidence: ["src/company_os/vendor_cli_lane.rs", "services/vendor-cli-shim/src/index.ts"],
      },
      {
        id: "decision-engine",
        label: "Decision engine for operational choices",
        status: "partial",
        note: "Agents call solvers instead of guessing: inventory and rolling-horizon engines are implemented and tested. Partial: 2 of 18 catalogued problem classes.",
        evidence: ["crates/company-os-decision-engine", "src/tools/decision_engine_tools.rs"],
      },
      {
        id: "scenario-lab",
        label: "Scenario Lab",
        status: "partial",
        note: "Governed what-if scenarios with workflow economics, run before committing real work. Partial: no dedicated test suite.",
        evidence: ["src/company_os/scenario_lab.rs"],
      },
    ],
  },
  {
    id: "learning",
    label: "Knowledge and learning",
    items: [
      {
        id: "adaptive-retrieval",
        label: "Bounded retrieval programs",
        status: "native",
        note: "Retrieval runs as bounded programs over code and documents, and what it finds is persisted as evidence through memory admission.",
        evidence: ["src/company_os/adaptive_retrieval.rs", "docs/company-os/evidence/RETRIEVAL_BENCHMARK.md"],
      },
      {
        id: "skill-versions",
        label: "Versioned skills with rollback",
        status: "native",
        note: "Company skills load with progressive disclosure, are validated, and keep a version history that can be rolled back.",
        evidence: ["src/company_os/company_skills.rs", "src/company_os/skill_version_history.rs"],
      },
      {
        id: "trace-to-skill",
        label: "Successful runs become reviewed skills",
        status: "partial",
        note: "Traces can be proposed as skills, gated by a verifier and a human. Partial: automatic proposal is behind flags.",
        evidence: ["src/company_os/trace_skill_promotion", "docs/company-os/trace-to-skill-promotion-contract.md"],
      },
      {
        id: "quality-ratchet",
        label: "Eval packs and a quality ratchet",
        status: "native",
        note: "Eval packs, KPI assertions, and promotion thresholds score outcomes; the ratchet only moves when the evidence does.",
        evidence: ["src/company_os/quality_ratchet.rs", "src/company_os/outcome_quality.rs"],
      },
      {
        id: "news-digest",
        label: "AI news digest",
        status: "native",
        note: "On-demand, tenant-scoped digests of AI news with receipts. If model output fails the strict contract, a deterministic fallback digest is stored instead.",
        evidence: ["src/company_os/news_digest.rs", "src/company_os/news_digest_generation/tests.rs"],
      },
      {
        id: "optimization-lab",
        label: "GEPA optimization and trace routing",
        status: "lab",
        note: "Prompt optimization, trace-based routing with rollback, and benchmark lanes (LongMemEval, YC-Bench) for evaluation, not the default path.",
        evidence: ["src/company_os/trace_router.rs", "docs/company-os/native-snapshot-gepa-harness.md"],
      },
    ],
  },
  {
    id: "operations",
    label: "Observability and recovery",
    items: [
      {
        id: "run-ledger",
        label: "Run and span ledger",
        status: "partial",
        note: "Every run records typed action events and spans in Postgres, with run summaries. Partial: the OpenSearch projection is dormant and LLM metric counters do not increment yet.",
        evidence: ["src/company_os/trace_store.rs", "docs/company-os/OPENSEARCH_AGENT_TRACES.md"],
      },
      {
        id: "pitr",
        label: "Verified point-in-time recovery",
        status: "native",
        note: "WAL archiving is on with a five-minute recovery-point objective, and a restore drill recovered the database to a sentinel point in time with no failing checks.",
        evidence: ["docs/company-os/POSTGRES_PITR_PLAN.md", "docs/company-os/evidence/pitr-drill-2026-09-17/drill.json"],
      },
    ],
  },
  {
    id: "interfaces",
    label: "Interfaces",
    items: [
      {
        id: "console",
        label: "Operator console",
        status: "partial",
        note: "63 workspace areas: approvals, costs, governance, fleet, runs, trace, scenarios, promotion, quality, and more. Partial: not every area is verified end to end.",
        evidence: ["web/company-console/app/workspace"],
      },
      {
        id: "cli",
        label: "companyos CLI",
        status: "partial",
        note: "Log in, work tasks, debug runs, read receipts, and decide approvals from a terminal. Partial: the package is not published.",
        evidence: ["services/company-os-mcp-server/src/cli.ts", "docs/company-os/COMPANY_OS_MCP_SERVER.md"],
      },
      {
        id: "plugin-ring",
        label: "Plugin ring",
        status: "partial",
        note: "15 product families are declared as build features behind one full profile. Partial: the gate is at the surface; modules still compile in every build.",
        evidence: ["config/company-os-plugin-ring.v1.json", "docs/company-os/PLUGIN_RING.md"],
      },
      {
        id: "voice",
        label: "Voice to task",
        status: "partial",
        note: "Voice intake in the console, with a governed evaluation and release gate for voice. Partial: optional, and not release-evidenced.",
        evidence: ["web/company-console/app/workspace/voice", "config/FREEFLOW_COMPANY_OS.md"],
      },
      {
        id: "device-allowlist",
        label: "Employee-device harness allow-list",
        status: "lab",
        note: "A device agent that blocks disallowed harnesses is built and tested. Installer, enrolment, and console visibility are not.",
        evidence: ["crates/companyos-device/src/lib.rs", "docs/companyos-device/ARCHITECTURE.md"],
      },
      {
        id: "desktop",
        label: "Company OS Desktop",
        status: "preview",
        source: "desktop working tree",
        note: "A native desktop with a governed provider broker, a trace debugger with live spans, queue and steer controls, and offline command replay. It lives in a separate working tree and is not signed.",
        evidence: ["company-os-desktop · COMPANY_OS_FORK.md"],
      },
    ],
  },
  {
    id: "business",
    label: "Business operations",
    items: [
      {
        id: "mailops",
        label: "Shared inbox into cases and tasks",
        status: "preview",
        source: "separate MailOps package",
        note: "Triage mail into cases, tasks, and waiting states, with reply drafts. Sending, deleting, and moving wait for a person, approvals expire, and a CRM write never runs twice.",
        evidence: ["velora_mailops · tests/test_mailops.py (82 tests)", "velora_mailops · tests/test_approval_and_crm_settlement.py (12 tests)"],
      },
      {
        id: "sales",
        label: "Field sales and CRM",
        status: "preview",
        source: "separate MailOps package",
        note: "Deals, follow-ups, CRM operation plans, and sync-conflict reports, with every CRM write proposed before it runs.",
        evidence: ["velora_mailops · tests/test_sales_mcp.py (20 tests)", "velora_mailops · tests/test_crm_capabilities.py (14 tests)"],
      },
      {
        id: "calls",
        label: "Calls with consent",
        status: "preview",
        source: "separate MailOps package",
        note: "Call sessions, consent-recorded recordings, transcripts, and outcome proposals. Nothing calls anyone on its own.",
        evidence: ["velora_mailops · tests/test_callops.py (4 tests)"],
      },
      {
        id: "funding-radar",
        label: "Funding radar",
        status: "preview",
        source: "separate MailOps package",
        note: "A daily read-only radar over Québec, Canada, and Montréal grants, loans, tax credits, and public tenders (SEAO, CanadaBuys). It never applies or submits.",
        evidence: ["velora_mailops · tests/test_funding.py (31 tests)"],
      },
      {
        id: "obligations",
        label: "Obligations ledger",
        status: "preview",
        source: "separate MailOps package",
        note: "Every dated commitment with its owner, counterparty, evidence, and consequence, plus a daily at-risk brief of what to chase.",
        evidence: ["velora_mailops · tests/test_obligations.py (11 tests)"],
      },
      {
        id: "verification-packs",
        label: "Board verification packs",
        status: "preview",
        source: "separate MailOps package",
        note: "Monthly board verification packs and the annual general-meeting roll-up for property and condo boards.",
        evidence: ["velora_mailops · tests/test_verification.py (6 tests)"],
      },
      {
        id: "documents",
        label: "Branded invoices and board minutes",
        status: "preview",
        source: "uncommitted working tree",
        note: "Company-branded invoice and board-minutes PDFs rendered from structured data.",
        evidence: ["web/company-console · render-company-document-pdf.tsx"],
      },
    ],
  },
];

export const ADDITIONAL_CAPABILITIES = ADDITIONAL_GROUPS.flatMap((group) =>
  group.items.map((item) => ({ ...item, groupId: group.id, groupLabel: group.label })),
);

export const NOT_CLAIMED = [
  "A one-line public install: the image, npm package, and repository are not public yet.",
  "A signed, notarized desktop download.",
  "Slack or Discord notifications: subscriptions are stored disabled.",
  "Metrics and alerting: LLM counters do not increment and alerts have no sender.",
  "A stop that drains child runs already in flight.",
  "Agent-to-agent (A2A) protocol support: design only.",
  "Trigger actions beyond creating a task.",
  "Productized OAuth for every connector.",
  "Unsupervised outbound business autopilot.",
];

function mark(raw, options = {}) {
  const { state, gated } = parseState(raw);
  const meta = STATUS[state];
  const classes = ["status-mark", `is-${state}`, options.featured ? "is-featured" : ""]
    .filter(Boolean)
    .join(" ");
  const label = `${meta.label}${gated ? ", gated" : ""}`;
  return `<span class="${classes}" aria-hidden="true"><span>${meta.symbol}</span>${gated ? '<sup>g</sup>' : ""}</span><span class="sr-only">${label}</span>`;
}

function statusChip(status) {
  return `<span class="capability-chip is-${status}">${CAPABILITY_STATUS[status].label}</span>`;
}

function rowExternalMap(row) {
  return Object.fromEntries(SYSTEMS.slice(1).map((system, index) => [system.id, row.other[index]]));
}

function comparisonScore(row) {
  const average = row.other.reduce((total, raw) => total + STATUS[parseState(raw).state].score, 0) / row.other.length;
  return STATUS[parseState(row.hsm).state].score - average;
}

function shouldShow(row, filter, query) {
  const matchesQuery = !query || `${row.label} ${row.groupLabel}`.toLowerCase().includes(query);
  if (!matchesQuery) return false;
  if (filter === "gaps") return parseState(row.hsm).state !== "builtin";
  if (filter === "edge") return comparisonScore(row) >= 1.55;
  return true;
}

function statusCell(raw, system, row) {
  if (system.id === "hsm") {
    return `<td class="system-cell featured-cell" data-system="hsm">
      <button class="evidence-trigger" type="button" data-evidence-id="${row.id}" aria-label="View Company OS evidence for ${row.label}">
        ${mark(raw, { featured: true })}
      </button>
    </td>`;
  }
  return `<td class="system-cell" data-system="${system.id}">${mark(raw)}</td>`;
}

function renderTable(filter = "all", query = "") {
  const body = document.querySelector("[data-atlas-body]");
  const normalizedQuery = query.trim().toLowerCase();
  let html = "";
  let visible = 0;

  for (const group of GROUPS) {
    const rows = group.rows.filter((row) => shouldShow({ ...row, groupLabel: group.label }, filter, normalizedQuery));
    if (!rows.length) continue;
    html += `<tr class="group-row"><th colspan="${SYSTEMS.length + 1}" scope="colgroup"><span>${group.label}</span><span>${String(rows.length).padStart(2, "0")}</span></th></tr>`;
    for (const row of rows) {
      const external = rowExternalMap(row);
      html += `<tr class="capability-row" data-row-id="${row.id}">
        <th scope="row"><span>${row.label}</span></th>
        ${SYSTEMS.map((system) => statusCell(system.id === "hsm" ? row.hsm : external[system.id], system, row)).join("")}
      </tr>`;
      visible += 1;
    }
  }

  body.innerHTML = html || `<tr class="empty-row"><td colspan="${SYSTEMS.length + 1}">No capability matches this view.</td></tr>`;
  document.querySelector("[data-visible-count]").textContent = String(visible).padStart(2, "0");
  bindEvidenceTriggers();
}

function showEvidence(row) {
  const panel = document.querySelector("[data-evidence-panel]");
  const parsed = parseState(row.hsm);
  panel.innerHTML = `
    <div class="evidence-kicker">Evidence trace · ${row.groupLabel}</div>
    <div class="evidence-main">
      <div>
        <h2>${row.label}</h2>
        <p>${row.evidence.note}</p>
      </div>
      <div class="evidence-verdict">
        ${mark(row.hsm, { featured: true })}
        <span>${STATUS[parsed.state].label}${parsed.gated ? ", gated" : ""}</span>
      </div>
    </div>
    <div class="evidence-paths">
      ${row.evidence.paths.map((path) => `<code>${path}</code>`).join("")}
    </div>`;
  document.querySelectorAll(".capability-row.is-selected").forEach((element) => element.classList.remove("is-selected"));
  document.querySelector(`[data-row-id="${row.id}"]`)?.classList.add("is-selected");
}

function bindEvidenceTriggers() {
  document.querySelectorAll("[data-evidence-id]").forEach((button) => {
    button.addEventListener("click", () => {
      const row = ROWS.find((candidate) => candidate.id === button.dataset.evidenceId);
      if (row) showEvidence(row);
    });
  });
}

function renderCompanyEdge() {
  const list = document.querySelector("[data-company-edge-list]");
  if (!list) return;
  list.innerHTML = COMPANY_OS_EDGE.map((item, index) => `
    <li>
      <button class="edge-item" type="button" data-edge-id="${item.id}" aria-label="Inspect evidence for ${item.label}">
        <span class="edge-index">${String(index + 1).padStart(2, "0")}</span>
        <span class="edge-copy">
          <span class="edge-group">${item.groupLabel}</span>
          <strong>${item.label}</strong>
          <span>${item.note}</span>
        </span>
        <span class="edge-coverage">
          <strong>${item.peerNonNativeCount}<i>/11</i></strong>
          <span>peers lack native support</span>
          <small>Native peer: ${item.nativePeers.join(", ")}</small>
        </span>
      </button>
    </li>`).join("");
  document.querySelector("[data-company-edge-count]").textContent = String(COMPANY_OS_EDGE.length).padStart(2, "0");
  list.querySelectorAll("[data-edge-id]").forEach((button) => {
    button.addEventListener("click", () => {
      const row = ROWS.find((candidate) => candidate.id === button.dataset.edgeId);
      if (!row) return;
      showEvidence(row);
      document.querySelector("#atlas")?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  });
}

function renderOperatingLayer() {
  const list = document.querySelector("[data-operating-layer-list]");
  if (!list) return;
  list.innerHTML = OPERATING_LAYER_CAPABILITIES.map((item, index) => `
    <li class="operating-item">
      <span class="operating-index">${String(index + 1).padStart(2, "0")}</span>
      <div class="operating-copy">
        ${statusChip(item.status)}
        <strong>${item.label}</strong>
        <p>${item.note}</p>
      </div>
      <div class="operating-evidence" aria-label="Repository evidence">
        ${item.evidence.map((path) => `<code>${path}</code>`).join("")}
      </div>
    </li>`).join("");
  document.querySelector("[data-operating-layer-count]").textContent = String(OPERATING_LAYER_CAPABILITIES.length).padStart(2, "0");
}

function renderAdditional() {
  const container = document.querySelector("[data-additional-groups]");
  if (!container) return;
  container.innerHTML = ADDITIONAL_GROUPS.map((group) => `
    <section class="ledger-group" aria-labelledby="ledger-${group.id}">
      <h3 id="ledger-${group.id}"><span>${group.label}</span><span>${String(group.items.length).padStart(2, "0")}</span></h3>
      <ol class="ledger-list">
        ${group.items.map((item) => `
          <li class="ledger-item">
            <div class="ledger-copy">
              <strong>${item.label}</strong>
              <p>${item.note}</p>
            </div>
            <div class="ledger-status">
              ${statusChip(item.status)}
              ${item.source ? `<small>${item.source}</small>` : ""}
            </div>
            <div class="ledger-evidence" aria-label="Evidence">
              ${item.evidence.map((path) => `<code>${path}</code>`).join("")}
            </div>
          </li>`).join("")}
      </ol>
    </section>`).join("");

  const counts = { native: 0, partial: 0, lab: 0, preview: 0 };
  for (const item of ADDITIONAL_CAPABILITIES) counts[item.status] += 1;
  document.querySelector("[data-additional-count]").textContent = String(ADDITIONAL_CAPABILITIES.length).padStart(2, "0");
  for (const [status, count] of Object.entries(counts)) {
    const target = document.querySelector(`[data-additional-stat="${status}"]`);
    if (target) target.textContent = count;
  }

  const notClaimed = document.querySelector("[data-not-claimed]");
  if (notClaimed) notClaimed.innerHTML = NOT_CLAIMED.map((line) => `<li>${line}</li>`).join("");
}

function renderStats() {
  const counts = { builtin: 0, partial: 0, extension: 0, unsupported: 0, unknown: 0 };
  for (const row of ROWS) counts[parseState(row.hsm).state] += 1;
  document.querySelector("[data-native-stat]").textContent = counts.builtin;
  document.querySelector("[data-partial-stat]").textContent = counts.partial;
  document.querySelector("[data-unproven-stat]").textContent = counts.unknown + counts.unsupported;
  document.querySelector("[data-system-count]").textContent = SYSTEMS.length;
  document.querySelector("[data-capability-count]").textContent = ROWS.length;
  const gaps = ROWS.length - counts.builtin;
  const gapCount = document.querySelector("[data-gap-count]");
  if (gapCount) gapCount.textContent = String(gaps).padStart(2, "0");
}

function init() {
  renderStats();
  renderCompanyEdge();
  renderOperatingLayer();
  renderAdditional();
  renderTable();
  showEvidence(ROWS[0]);

  const search = document.querySelector("[data-search]");
  let activeFilter = "all";
  document.querySelectorAll("[data-filter]").forEach((button) => {
    button.addEventListener("click", () => {
      activeFilter = button.dataset.filter;
      document.querySelectorAll("[data-filter]").forEach((candidate) => {
        const active = candidate === button;
        candidate.classList.toggle("is-active", active);
        candidate.setAttribute("aria-pressed", String(active));
      });
      renderTable(activeFilter, search.value);
    });
  });
  search.addEventListener("input", () => renderTable(activeFilter, search.value));
}

if (typeof document !== "undefined") init();

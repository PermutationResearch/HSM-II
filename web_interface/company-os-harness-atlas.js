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
        hsm: B,
        evidence: {
          note: "The provider broker binds harness and provider-qualified model independently while preserving one Company OS admission and receipt contract.",
          paths: ["external/company-os-desktop/docs/runtime-capability-matrix.md", "scripts/provider-broker-implementation"],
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
          note: "Workspace edits publish through digest-checked, exactly-one-match writes with receipts; governed file leases and Hashline anchors add stronger edit fencing on the worker lane. The secondary edit_resolve_apply primitive still lacks the uniqueness check and atomic publish.",
          paths: ["src/tools/file_tools.rs", "src/company_os/workspace_hashline.rs", "crates/hsm-hashline/src/lib.rs"],
        },
        other: [B, B, B, B, B, B, B, B, B, B, B],
      },
      {
        id: "snapshot-anchor",
        label: "Native snapshot / anchor edit contract",
        hsm: B,
        evidence: {
          note: "Hashline provides snapshot-bound edit anchors on the governed worker lane (not yet the AgentChat edit tool); Company OS also retains versioned workflow snapshots and replay envelopes.",
          paths: ["crates/hsm-hashline/src/snapshot.rs", "src/company_os/snapshot_service.rs"],
        },
        other: [B, U, U, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "model-edit-format",
        label: "Model-specific edit-format selection",
        hsm: B,
        evidence: {
          note: "The immutable HostModelBinding deterministically selects a Codex, Claude, or safe fallback edit profile; the worker manifest carries a digest-bound receipt and the vendor shim injects the selected contract while every mutation still publishes through governed Hashline.",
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
        hsm: B,
        evidence: {
          note: "The native coding primitives expose managed LSP processes, while shell admission uses a tree-sitter AST classifier.",
          paths: ["src/tools/coding_primitives_tools.rs", "crates/company-os-run-capability/src/shell_effect.rs"],
        },
        other: [B, G(B), Q, Q, Q, Q, B, P, G(B), G(B), Q],
      },
      {
        id: "dap",
        label: "Structured DAP debugger tool",
        hsm: B,
        evidence: {
          note: "A typed DAP bridge manages LLDB, Node, and Python debug-adapter processes and prepares debugger protocol actions.",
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
        hsm: B,
        evidence: {
          note: "Executor-owned Python sessions retain globals across serialized cells, enforce bounded output and idle teardown, and run under a zero-network, read-only-workspace kernel profile.",
          paths: ["services/executor/src/python-sessions.ts", "docs/company-os/PERSISTENT_PYTHON_SESSIONS.md"],
        },
        other: [B, Q, Q, Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "javascript",
        label: "Persistent JavaScript execution",
        hsm: B,
        evidence: {
          note: "Governed Code Mode runs model-authored TypeScript/JavaScript in the executor sandbox with durable dispatch receipts.",
          paths: ["src/company_os/code_mode_session.rs", "docs/company-os/EXECUTOR_KERNEL_SANDBOX.md"],
        },
        other: [B, U, G(B), Q, Q, Q, Q, Q, Q, Q, Q],
      },
      {
        id: "code-mode",
        label: "Code Mode / programmatic tool calls",
        hsm: B,
        evidence: {
          note: "Code Mode uses a compact programmatic tool surface, per-call capability checks, an enforced sandbox, and deferred tool discovery.",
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
        hsm: B,
        evidence: {
          note: "The canonical repository-map module performs deterministic query ranking, prunes generated trees and symlinks, and admits entries only while the complete serialized response fits the hard token budget.",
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
          note: "Subagents are admitted through native Company OS delegation with parent/root lineage and non-delegable child grants. Cancellation does not yet cascade from a parent run to its children.",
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
        hsm: B,
        evidence: {
          note: "Artifact schemas and the tool registry validate structured outputs before they can be treated as typed evidence.",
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
          note: "Chat threads persist and continue, but each AgentChat turn is a fresh run rebuilt from the last 20 user/assistant messages; tool calls, tool results, and compaction state are not restored. The replayable session kernel exists but has no production caller, and durable-cursor resume is CLI-only.",
          paths: ["src/company_os/http_companies.rs", "crates/hsm-agent-runtime/src/session_kernel/aggregate.rs", "crates/hsm-agent-cli/src/lib.rs"],
        },
        other: [B, B, B, B, B, B, P, B, B, B, B],
      },
      {
        id: "branching",
        label: "Session branching",
        hsm: P,
        evidence: {
          note: "Durable dialogue sessions rewind and fork through receipted HTTP routes, but AgentChat turns are not stored as dialogue sessions, operator rewind and fork remain preview-only lineage records, and the session kernel's fork_at has no production caller.",
          paths: ["src/company_os/dialogue_api.rs", "crates/company-os-api/src/operator.rs", "crates/hsm-agent-runtime/src/session_kernel/aggregate.rs"],
        },
        other: [B, B, B, B, B, B, Q, Q, Q, B, B],
      },
      {
        id: "live-steering",
        label: "Live steering / follow-up semantics",
        hsm: P,
        evidence: {
          note: "Authenticated runtime controls, steering, cancellation, and detach/reattach share one idempotent control path for coding-worker and attended runs. AgentChat turns are not registered with run steering, so an operator interrupt reaches only already-detached tools, and live steer state is process-local.",
          paths: ["src/company_os/run_steer.rs", "src/company_os/coding_worker_runtime.rs", "src/company_os/http_companies.rs"],
        },
        other: [B, B, B, B, P, B, Q, P, Q, B, Q],
      },
      {
        id: "stream-rules",
        label: "Stream-time rule intervention",
        hsm: B,
        evidence: {
          note: "Authenticated runtime controls now append or replace bounded rules on an active stream through the ordered live-worker lane, with optimistic revision fencing, durable receipts, and no capability expansion.",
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
          note: "A validated native tool registry, extension SDK, agent hooks, and universal extension contract expose governed customization seams.",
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
        hsm: B,
        evidence: {
          note: "First-party TypeScript and Python SDKs, OpenAPI, Node/Python bindings, and a headless runtime core are present.",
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
        hsm: P,
        evidence: {
          note: "Tool scopes, risk ceilings, signed action intents, and durable receipts hold a deny-first boundary at admission. On the AgentChat path the route still advertises tools the sealed contract denies, a contract 'prompt' decision references an approval that no ledger issues, and repeated refused calls trip the loop guard and end the turn.",
          paths: ["src/company_os/effective_guardrails.rs", "crates/hsm-agent-transport/src/executor.rs", "crates/company-os-run-capability/src/lib.rs"],
        },
        other: [B, B, B, G(P), B, B, Q, B, B, B, B],
      },
      {
        id: "os-boundary",
        label: "First-party OS / container boundary",
        hsm: B,
        evidence: {
          note: "Model-authored Code Mode is kernel-sandboxed; workspace execution also has first-party Seatbelt, Linux isolation, and container lanes. Docker lanes now carry memory, PID, CPU, and no-new-privileges limits but still run as root on a writable workspace bind with a tag-pinned image.",
          paths: ["docs/company-os/EXECUTOR_KERNEL_SANDBOX.md", "src/harness/posix_sandbox.rs", "src/harness/docker_bash.rs"],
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
        hsm: B,
        evidence: {
          note: "The Company Console now builds a self-contained browser package with Apache-2.0 source provenance, deterministic per-file hashes, startup instructions, and an independent verifier; desktop signing remains a separate gate.",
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

export const OPERATING_LAYER_CAPABILITIES = [
  {
    id: "tenant-truth",
    label: "Tenant-bound operational truth",
    note: "Tasks, goals, runs, memory, governance, and spend resolve through one company-scoped authority boundary instead of fragmenting across agent-local histories. The global runtime event feed is the exception: it is authorised by the deployment transport bearer, not a company principal.",
    evidence: ["src/company_os/tenant.rs", "docs/company-os/world-model-and-intelligence.md"],
  },
  {
    id: "task-ledger",
    label: "Event-sourced work state",
    note: "Task state and metadata carry immutable versions, optimistic write fences, replay functions, tombstones, and projection-drift checks for historical reconstruction.",
    evidence: ["src/company_os/task_state.rs", "migrations/20260809100000__task_state_event_sourcing_foundation.sql"],
  },
  {
    id: "dri-circuit-breakers",
    label: "DRI ownership + human circuit breakers",
    note: "Work can resolve to accountable outcome owners while requires-human and decision-mode controls keep people at the edge of consequential automation.",
    evidence: ["docs/company-os/intelligence-layer-dri-alignment.md", "migrations/20260404180000__task_requires_human.sql"],
  },
  {
    id: "budget-control",
    label: "Hierarchical budget control",
    note: "Run trees enforce inherited spend ceilings and bind cost to company, task, agent, model, and branch identities rather than treating tokens as unowned telemetry.",
    evidence: ["src/company_os/run_tree_budget.rs", "src/company_os/spend_identity.rs"],
  },
  {
    id: "cross-ledger-provenance",
    label: "Cross-ledger provenance + receipts",
    note: "Governed mutations bind actor, authority, idempotency, source evidence, and ordered receipts so operators can reconstruct why an effect was admitted.",
    evidence: ["src/company_os/event_provenance.rs", "src/company_os/run_story.rs"],
  },
  {
    id: "institutional-memory",
    label: "Durable institutional memory",
    note: "Company-wide and agent-scoped memory passes through admission, provenance, retention, and retrieval contracts before becoming reusable operating context.",
    evidence: ["src/company_os/company_memory.rs", "src/company_os/memory_admission.rs"],
  },
  {
    id: "enterprise-context",
    label: "Governed enterprise context",
    note: "Append-only source snapshots, lineage, canonical mappings, versioned metric definitions, access policies, and reconciliation events ground business context.",
    evidence: ["src/company_os/enterprise_context.rs", "migrations/20260918010000__enterprise_context_data_plane.sql"],
  },
  {
    id: "workflow-economics",
    label: "Workflow economics + human effort",
    note: "Accepted outcomes can be evaluated against spend, human supervision, rework, latency, and evidence instead of optimizing agent activity as a proxy for value.",
    evidence: ["src/company_os/workflow_economics/human_effort.rs", "docs/company-os/workflow-economics-contract.md"],
  },
];

export const GAP_SEVERITY = {
  P0: { label: "P0", description: "breaks the canonical path" },
  P1: { label: "P1", description: "weakens a native claim" },
};

// Open gaps from the 2026-09-30 harness re-verification at main 9bbde2c6.
// Each entry names the missing property, not a workaround; remove an entry
// only when its fix has landed and been verified.
export const KNOWN_GAPS = [
  {
    id: "settle-on-drop",
    severity: "P0",
    label: "A dropped request can strand its chat thread",
    note: "AgentChat settlement and queue release run inline after the turn. If the request is dropped mid-turn, the run stays running and the thread refuses new turns until the stale-run reaper clears it about an hour later.",
    fix: "Run the turn, its settlement, and the queue release as one owned task.",
    evidence: ["src/company_os/http_companies.rs", "src/company_os/agent_chat_queue.rs"],
  },
  {
    id: "session-journal",
    severity: "P0",
    label: "Session state is not yet one replayable journal",
    note: "The replayable session kernel has no production caller. Each chat turn is a fresh run rebuilt from 20 text messages, and the typed agent event stream is discarded by the canonical route.",
    fix: "Make SessionEvent the production journal, keyed by thread, and restore turns by folding it.",
    evidence: ["crates/hsm-agent-runtime/src/session_kernel/aggregate.rs", "src/company_os/http_companies.rs"],
  },
  {
    id: "advertised-vs-executable",
    severity: "P1",
    label: "Advertised tools exceed what policy will run",
    note: "The chat route pins 22 tools while the default contract allows 8. A contract prompt decision references an approval no ledger issues, and the loop guard counts refusals as failures, so a third identical refused call ends the turn.",
    fix: "Advertise only contract-executable tools and exclude policy refusals from loop-failure counting.",
    evidence: ["src/company_os/effective_guardrails.rs", "crates/hsm-agent-transport/src/executor.rs"],
  },
  {
    id: "runtime-feed-scope",
    severity: "P1",
    label: "The global runtime event feed is not company-scoped",
    note: "The live runtime event stream is authorised by the deployment transport bearer rather than a company principal. Console human sessions are refused at the proxy, but multi-tenant hosting needs per-run, principal-scoped streams.",
    fix: "Replace the global feed with per-run event streams under company read authority.",
    evidence: ["src/company_os/http_ops.rs", "src/runtime_control.rs"],
  },
  {
    id: "container-hardening",
    severity: "P1",
    label: "Container lanes still run as root",
    note: "Docker workspace lanes gained memory, PID, CPU, and no-new-privileges limits, but still run as root on a writable workspace bind with a tag-pinned image; one container tool still defaults to a floating tag.",
    fix: "Run as a non-root, read-only user with all capabilities dropped and a digest-pinned image.",
    evidence: ["src/harness/docker_bash.rs", "src/tools/apple_container_tool.rs"],
  },
  {
    id: "cancellation-tree",
    severity: "P1",
    label: "No single cancellation tree",
    note: "Spawned tools now abort when a turn is dropped, but chat runs are not registered with run steering, subagent runs are not cancelled with their parent, tools receive no cancellation token, and an aborted mutating tool leaves an unreconciled claim.",
    fix: "One cancellation tree across chat runs, tools, and subagents, with cancellations journaled.",
    evidence: ["src/company_os/run_steer.rs", "crates/hsm-agent-tools/src/lib.rs", "src/tools/company_os_tools.rs"],
  },
  {
    id: "policy-arbiter",
    severity: "P1",
    label: "Policy is decided in more than ten places",
    note: "The sealed contract is evaluated in the transport and rechecked in the registry alongside firewall, scope, credential, reputation, and suspension checks; the worker lane adds hard-coded blocklists. The Director arbiter is built but unwired.",
    fix: "One arbiter between proposed tool calls and admitted effects.",
    evidence: ["crates/hsm-agent-runtime/src/session_kernel/director.rs", "src/tools/registry.rs", "src/personal/enhanced_agent.rs"],
  },
  {
    id: "provider-codec",
    severity: "P1",
    label: "Two provider codec stacks",
    note: "Production chat uses its own OpenAI-chat client, separate from the provider codec crate. It detects only length truncation, has no context-overflow recovery, and the provider capability registry is never populated.",
    fix: "One codec path that resolves provider capabilities before encoding and types every stop reason.",
    evidence: ["src/company_os/agent_transport_adapter.rs", "crates/hsm-agent-provider-http/src/lib.rs", "crates/hsm-agent-runtime/src/session_kernel/capability.rs"],
  },
  {
    id: "worker-loop",
    severity: "P1",
    label: "The worker lane is a second agent loop",
    note: "The busiest worker lane runs its own loop: it extracts tool calls from free text, including JSON quoted inside prose, and returns tool output to the model as user text.",
    fix: "Move the worker onto the main tool-execution loop.",
    evidence: ["src/personal/enhanced_agent.rs", "src/company_os/http_worker.rs"],
  },
  {
    id: "edit-and-schemas",
    severity: "P1",
    label: "Tool schemas and edit primitives disagree",
    note: "Built-in tool schemas declare every argument as a string and arguments are not validated before dispatch. A second edit primitive bypasses the exactly-one-match check and atomic publish.",
    fix: "One edit primitive and generated, validated argument schemas.",
    evidence: ["src/tools/mod.rs", "src/tools/coding_primitives_tools.rs"],
  },
  {
    id: "trust-as-data",
    severity: "P1",
    label: "Untrusted output is fenced text, not data",
    note: "Detached and retrieved tool output is wrapped in text fences, but no message carries a provenance or trust field and tool policy has no taint input.",
    fix: "Track provenance and trust on every observation and let policy consult it.",
    evidence: ["crates/hsm-agent-transport/src/detach.rs", "crates/hsm-agent-tools/src/tool_policy.rs"],
  },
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
        <span>${STATUS[parsed.state].label}</span>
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
        <strong>${item.label}</strong>
        <p>${item.note}</p>
      </div>
      <div class="operating-evidence" aria-label="Repository evidence">
        ${item.evidence.map((path) => `<code>${path}</code>`).join("")}
      </div>
    </li>`).join("");
  document.querySelector("[data-operating-layer-count]").textContent = String(OPERATING_LAYER_CAPABILITIES.length).padStart(2, "0");
}

function renderKnownGaps() {
  const list = document.querySelector("[data-known-gaps-list]");
  if (!list) return;
  list.innerHTML = KNOWN_GAPS.map((item, index) => `
    <li class="operating-item gap-item" data-severity="${item.severity}">
      <span class="operating-index">${String(index + 1).padStart(2, "0")}</span>
      <div class="operating-copy">
        <span class="gap-severity" title="${GAP_SEVERITY[item.severity].description}">${GAP_SEVERITY[item.severity].label}</span>
        <strong>${item.label}</strong>
        <p>${item.note}</p>
        <p class="gap-fix"><b>Fix</b> ${item.fix}</p>
      </div>
      <div class="operating-evidence" aria-label="Repository evidence">
        ${item.evidence.map((path) => `<code>${path}</code>`).join("")}
      </div>
    </li>`).join("");
  document.querySelector("[data-known-gaps-count]").textContent = String(KNOWN_GAPS.length).padStart(2, "0");
  const p0 = KNOWN_GAPS.filter((item) => item.severity === "P0").length;
  document.querySelector("[data-known-gaps-p0]").textContent = String(p0).padStart(2, "0");
}

function renderStats() {
  const counts = { builtin: 0, partial: 0, extension: 0, unsupported: 0, unknown: 0 };
  for (const row of ROWS) counts[parseState(row.hsm).state] += 1;
  document.querySelector("[data-native-stat]").textContent = counts.builtin;
  document.querySelector("[data-partial-stat]").textContent = counts.partial;
  document.querySelector("[data-unproven-stat]").textContent = counts.unknown + counts.unsupported;
  const gapCount = ROWS.length - counts.builtin;
  const gapBadge = document.querySelector('[data-filter="gaps"] span');
  if (gapBadge) gapBadge.textContent = String(gapCount).padStart(2, "0");
  document.querySelector("[data-system-count]").textContent = SYSTEMS.length;
  document.querySelector("[data-capability-count]").textContent = ROWS.length;
}

function init() {
  renderStats();
  renderCompanyEdge();
  renderOperatingLayer();
  renderKnownGaps();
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

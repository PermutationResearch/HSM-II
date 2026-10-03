/**
 * The authored half of the map.
 *
 * Everything in this file is a claim a person is making about the system:
 * which modules exist, what they are for, and which of them a request actually
 * travels through. The measured half — file counts, line totals, and the
 * geometry derived from them — comes from `measured.generated.ts` and is
 * merged in at the bottom. Editing prose here is safe; the numbers will not
 * move under you.
 *
 * Scope is the Company OS operating spine and reviewed supporting crates,
 * the `company_os` module inside the monolith, sidecar services, the Console,
 * and the schema. The standalone IDA broker, compaction-window benchmark, and
 * Phase-0 device scaffold are explicitly excluded. The research half of the
 * repository — the Kuramoto experiments, the paper, the eval sweeps — is also
 * outside `architecture.config.json` and is not counted as unmapped.
 *
 * Every edge below was traced to an import, UI link, or HTTP target in the source
 * before it was drawn. Several plausible-looking ones were checked and removed:
 * `executor_bridge.rs` is a connector for an unrelated third-party project
 * rather than a route to `services/executor`, and no handler in `http_*.rs`
 * imports `hsm-api-contract` — the extension modules are its real consumers.
 *
 * Every `howItsBuilt` was then checked a second time against the module it
 * describes. That pass corrected six: two were confidently wrong, and two
 * described a guarantee the code offers but does not yet apply everywhere. If a
 * sentence here still reads as a rationale rather than an observation, distrust
 * it — that is the shape the wrong ones had.
 *
 * The six flows are the system's main verbs, not a cover of every edge. Fifteen
 * edges sit outside them: dependency and read paths that are context rather than
 * steps, plus a few real entry points — a direct worker dispatch, the MCP route,
 * the runtime projector — that no single narrative passes through. An edge being
 * undrawn by a flow is not a claim that it does not matter.
 */

import type { Footprint } from './core/iso'
import { deriveArchetype, deriveHeight, deriveSize, packLayout } from './core/layout'
import type { ArchDynamicsLens, ArchEdge, ArchFlow, ArchNode, Group } from './core/types'
import type { ArchitectureData } from './components/ArchitectureMap'
import { MEASURED, UNCLAIMED } from './measured.generated'

/**
 * Seven neighborhoods, ordered the way a request moves: an operator acts in
 * the console, crosses the HTTP edge, is admitted or refused, executes, and
 * settles into the ledger.
 */
export const GROUPS: Group[] = [
  { id: 'console', label: 'The console' },
  { id: 'edge', label: 'Edge & contracts' },
  { id: 'governance', label: 'Admission & governance' },
  { id: 'execution', label: 'Execution lanes' },
  { id: 'agentstack', label: 'The agent stack' },
  { id: 'learning', label: 'Memory & learning' },
  { id: 'state', label: 'Durable state' },
]

/** The authored fields. Geometry and counts are added below. */
type Seed = Omit<ArchNode, 'archetype' | 'params' | 'footprint' | 'height' | 'count' | 'loc'> & {
  /** Keep a hand-tuned plot if someone has already placed this one. */
  footprint?: Footprint
}

const SEEDS: Seed[] = [
  /* ------------------------------------------------------------- console */
  {
    id: 'console-ui',
    code: 'CU',
    name: 'Console surfaces',
    role: 'what the operator sees',
    group: 'console',
    whatItDoes:
      'The operator-facing product: the workspace shell and every screen inside it — chat, runs, ' +
      'approvals, governance, costs, the agent roster. Nearly forty routes under one persistent shell.',
    howItsBuilt:
      'Screens are client components that talk only to the console\'s own route handlers, never ' +
      'to the Rust API directly. That indirection is what lets the browser stay credential-free: ' +
      'the operator token is a cookie the [[server]] reads, not a bearer the client holds.',
    files: [
      'web/company-console/app/workspace/layout.tsx',
      'web/company-console/app/components/console/ConsoleAppShell.tsx',
      'web/company-console/app/context/WorkspaceContext.tsx',
    ],
    stack: ['Next.js 16 app router', 'React 18', 'Tailwind', 'Radix'],
  },
  {
    id: 'financial-directory',
    code: 'FD',
    name: 'Financial connections directory',
    role: 'provider discovery',
    group: 'console',
    whatItDoes:
      'A public directory and JSON catalog for financial data, trading, on-chain, and agent interfaces. ' +
      'Its availability labels distinguish repository paths from documented third-party interfaces; ' +
      'a listing does not imply configured credentials or live connectivity.',
    howItsBuilt:
      'The directory, docs, and catalog endpoint share one typed catalog. Availability distinguishes ' +
      'repository-backed paths from documented interfaces, and the API disclaims configured credentials ' +
      'or live connectivity; this is discovery metadata, not a financial-agent execution surface.',
    files: [
      'web/company-console/app/financial-agents/page.tsx',
      'web/company-console/app/financial-agents/FinancialExplore.tsx',
      'web/company-console/app/financial-agents/docs/page.tsx',
    ],
    stack: ['Next.js app router', 'React'],
  },
  {
    id: 'console-server',
    code: 'CV',
    name: 'Console server',
    role: 'the credential boundary',
    group: 'console',
    whatItDoes:
      'The console\'s own server half: route handlers, the agent-chat orchestration, and the ' +
      'catch-all proxy that forwards a browser request to the Company OS API.',
    howItsBuilt:
      'The proxy is deliberately paranoid rather than transparent — it re-derives the principal\'s ' +
      'company, strips hop-by-hop headers both ways, refuses an upstream that does not share its ' +
      'origin, and reads bodies through a byte cap. A pass-through proxy here would hand the ' +
      'browser the API\'s whole surface with the operator\'s cookie attached.',
    files: [
      'web/company-console/app/api/company/[[...path]]/route.ts',
      'web/company-console/app/api/financial-connectors/route.ts',
      'web/company-console/app/lib/proxy-safety.ts',
      'web/company-console/app/lib/agent-chat-stream-server.ts',
      'web/company-console/app/lib/hsm-queries.ts',
    ],
    stack: ['Next route handlers', 'Node runtime'],
  },
  {
    id: 'arch-map',
    code: 'AM',
    name: 'This map',
    role: 'the page you are reading',
    group: 'console',
    whatItDoes:
      'Draws this city. Reads one authored graph and one generated measurement file, and refuses ' +
      'to let the two drift apart.',
    howItsBuilt:
      'The measurement is a pure function of the tree — no timestamp, no commit hash — so a run ' +
      'that finds nothing new rewrites the generated file byte for byte and leaves no diff. That ' +
      'is what makes `--check` usable as a gate rather than a source of noise.',
    files: [
      'web/company-console/architecture/graph.ts',
      'web/company-console/architecture/coverage.json',
      'scripts/architecture-sync.mjs',
    ],
    stack: ['inline SVG', 'no runtime dependencies'],
  },
  {
    id: 'attune',
    code: 'AT',
    name: 'Attune',
    role: 'the console re-skinner',
    group: 'console',
    whatItDoes:
      'A sidecar that attaches to the desktop console\'s Electron renderer over the Chrome ' +
      'DevTools Protocol and injects managed Company OS styling and behavior, plus a read-only ' +
      'data bridge the injected page can query.',
    howItsBuilt:
      'The injected renderer code never holds a credential: the sidecar installs a CDP binding, ' +
      'the page asks by query name, and the sidecar answers from an allowlist of fixed path ' +
      'templates. Because `encodeURIComponent` does not encode every character that can change a ' +
      'path, the bridge re-asserts the [[resolved pathname]] against the template before sending ' +
      '— a compromised renderer cannot steer a placeholder into a different route. Styling lands ' +
      'via `adoptedStyleSheets`, which survives a host that rebuilds its own DOM.',
    files: [
      'services/company-os-attune/src/bridge.ts',
      'services/company-os-attune/src/bootstrap.ts',
      'services/company-os-attune/src/cdp.ts',
    ],
    stack: ['Chrome DevTools Protocol'],
  },

  /* ---------------------------------------------------------------- edge */
  {
    id: 'http-surface',
    code: 'HT',
    name: 'HTTP surface',
    role: 'the front door',
    group: 'edge',
    whatItDoes:
      'Every REST route the Company OS answers on: companies, tasks, workers, goals, governance, ' +
      'onboarding, ops. This is the only way in from outside the process.',
    howItsBuilt:
      'Handlers are split by subject rather than by verb, and the split is load-bearing — ' +
      '`http_api.rs` is where admission, memory, promotion and the extension lifecycle are all ' +
      'reached from, so it is the file that tells you what the system will actually do for a caller.',
    files: [
      'src/company_os/http_api.rs',
      'src/company_os/http_ops.rs',
      'src/company_os/http_tasks.rs',
      'src/company_os/http_worker.rs',
      'src/company_os/http_companies.rs',
      'src/company_os/decision_episodes_http.rs',
      'src/company_os/model_escalation_http.rs',
    ],
    stack: ['axum', 'tower', 'sqlx'],
  },
  {
    id: 'api-layer',
    code: 'AC',
    name: 'API contracts',
    role: 'the shared vocabulary',
    group: 'edge',
    whatItDoes:
      'The request and response types both sides of a call agree on, plus the orchestration ' +
      'above them: worker lanes, the control plane, signed run-capability grants, authenticated ' +
      'runtime control, and workflow selection.',
    howItsBuilt:
      'The lane type is the clearest thing in the crate: `worker_lite` is a [[scout]] that ' +
      'investigates and cannot mutate, `worker_full` a [[ship]] that may. The operator labels are ' +
      'vocabulary only — enforcement is the same predicate applied twice, once at the lane and ' +
      'again in the worker\'s capability filter, so a scout is refused in two independent places.',
    files: [
      'crates/company-os-api/src/worker_lane.rs',
      'crates/company-os-api/src/control_plane.rs',
      'crates/company-os-run-capability/src/lib.rs',
      'crates/hsm-api-contract/src/tasks.rs',
      'crates/hsm-api-contract/src/extension.rs',
      'src/company_os/runtime_control_protocol.rs',
    ],
    stack: ['serde', 'axum extractors'],
  },
  {
    id: 'integrations',
    code: 'IG',
    name: 'Intake & integrations',
    role: 'the other doors in',
    group: 'edge',
    whatItDoes:
      'Everything that reaches the Company OS without being the console, and everything that ' +
      'turns an arriving artifact into rows: signed Slack, Discord and Telegram webhooks, a stdio ' +
      'MCP server, model-provider gateways, connectors, and PDF/document parsing.',
    howItsBuilt:
      'The transports verify each platform\'s native webhook signature before normalising, so a ' +
      'forged payload is rejected at the byte layer rather than after it has been turned into a ' +
      'domain object. The MCP server cannot reach the database even by accident — its only two ' +
      'dependencies are the MCP SDK and a validator, so it is an HTTP client against the same ' +
      'API the console proxies to and nothing more — the same routes, the same admission gate, no ' +
      'side door for agents.',
    files: [
      'services/company-os-gateway-transports/README.md',
      'services/company-os-mcp-server/src/client.ts',
      'src/company_os/connectors.rs',
      'src/company_os/account_connectors.rs',
      'src/company_os/connector_oauth.rs',
      'src/company_os/external_records.rs',
      'src/company_os/model_gateway.rs',
      'src/company_os/provider_recovery.rs',
    ],
    stack: ['Model Context Protocol', 'Slack / Discord / Telegram webhooks'],
  },

  /* ---------------------------------------------------------- governance */
  {
    id: 'identity',
    code: 'ID',
    name: 'Identity & tenancy',
    role: 'who is asking',
    group: 'governance',
    whatItDoes:
      'Turns whoever is calling — a Slack user, a GitHub account, an email address, a passkey — ' +
      'into one stable internal user, and pins every transaction to a single company.',
    howItsBuilt:
      'Resolution happens before anything touches threads, runs or tasks, so the same human ' +
      'cannot accumulate split histories across channels. Tenancy is two systems, verified against ' +
      'the live database: 117 tables — the event, receipt and analytics ledgers — carry ' +
      '[[row-level security]] comparing `company_id` to a signed context, and the runtime role is ' +
      'genuinely bound by it (it is not the table owner and cannot bypass). The paths that touch ' +
      'that cohort set the context; it fails closed to zero rows without it. The other 228 ' +
      'company-scoped tables — including `tasks`, `companies` and `company_agents` — have no RLS ' +
      'and rely on handler `WHERE` discipline. Expanding the cohort is tracked work; enabling RLS ' +
      'on a table before its code paths set the context would blank it.',
    files: [
      'src/company_os/identity.rs',
      'src/company_os/tenant.rs',
      'src/company_os/event_signatures.rs',
      'src/company_os/principal_presentation.rs',
      'src/company_os/human_preferences.rs',
      'crates/company-os-core/src/identity.rs',
      'crates/company-os-core/src/tenant.rs',
    ],
    stack: ['Postgres RLS', 'Ed25519', 'WebAuthn'],
  },
  {
    id: 'admission',
    code: 'AD',
    name: 'Admission control',
    role: 'the gate',
    group: 'governance',
    whatItDoes:
      'Decides whether a piece of work is allowed to execute at all. Every execution entry point ' +
      'passes through here, and a refusal is the normal outcome, not an error.',
    howItsBuilt:
      'The rule the crate states outright is that coordination, presence, assignment and a high ' +
      'scheduler score never grant execution authority — admission is a [[transaction]] over the ' +
      'task row and its dependencies. That is why the check cannot be satisfied by anything a ' +
      'scheduler believes; it has to be true in the database at the moment of the write.',
    files: [
      'src/company_os/admission_control.rs',
      'src/company_os/worker_kill_switch.rs',
      'src/company_os/agent_oversight.rs',
      'src/company_os/governed_execution_admission.rs',
      'src/company_os/tool_call_approvals.rs',
      'crates/company-os-core/src/task_admission.rs',
    ],
    stack: ['sqlx transactions'],
  },
  {
    id: 'policy',
    code: 'PO',
    name: 'Runtime policy',
    role: 'the rules of the house',
    group: 'governance',
    whatItDoes:
      'The configurable half of governance: runtime policy and its activation and deltas, model ' +
      'governance, the config contract, deployment profiles, and the quality ratchet.',
    howItsBuilt:
      'The delta inbox is deliberately inert — it records, reviews and verifies proposals from ' +
      'eval and meta-harness runs and changes no worker context itself. Activation is a separate ' +
      'module that will not act on a delta until `verified_at` is set, so proposing and taking ' +
      'effect are different code paths with an independent verifier between them. The quality ' +
      'ratchet is the counterpart — one absolute standard, because ' +
      'every other gate compares the system against its own recent self, and a composition of ' +
      'those drifts downward without any single step ever failing.',
    files: [
      'src/company_os/runtime_policy.rs',
      'src/company_os/runtime_policy_deltas.rs',
      'src/company_os/model_governance.rs',
      'src/company_os/quality_ratchet.rs',
      'src/company_os/governance_revisions.rs',
      'crates/company-os-core/src/migration_provenance.rs',
    ],
  },
  {
    id: 'review',
    code: 'RV',
    name: 'Review & validation',
    role: 'the second opinion',
    group: 'governance',
    whatItDoes:
      'Turns a produced diff into something a human or a verifier can judge: annotations, ' +
      'manifests, readiness and calibration stores, delivery, and the human-in-the-loop scheduler.',
    howItsBuilt:
      'Review state is split into a store per concern — calibration, readiness, delivery, ' +
      'annotations — each paired with the module that computes it, rather than pooled in one ' +
      'review table. The pairing is the pattern worth noticing; why it was chosen over a single ' +
      'table is not recorded in the code, and this sentence should not pretend otherwise.',
    files: [
      'src/company_os/validation_broker.rs',
      'src/company_os/governed_diff_review.rs',
      'src/company_os/review_annotation_store.rs',
      'src/company_os/hitl_scheduler.rs',
      'src/company_os/context_projection.rs',
      'src/company_os/diagnostics_store.rs',
    ],
  },

  /* ----------------------------------------------------------- execution */
  {
    id: 'run-lifecycle',
    code: 'RL',
    name: 'Run lifecycle',
    role: 'admitted to settled',
    group: 'execution',
    whatItDoes:
      'Owns a run from the moment it is admitted to the moment it settles: work packages, the ' +
      'worker supervisor, host-model binding, session projections, governed subagent lineage, ' +
      'run forks and steering, step events, parking and wake, and terminal settlement.',
    howItsBuilt:
      'A task is not complete because a runtime finished — settlement requires a receipt-backed ' +
      'close from the external work authority, takes the task row before reading outbox state ' +
      '(the repo-wide task-first lock order), and carries the expected run id so another ' +
      'run\'s close evidence cannot settle your transition. A database trigger sits underneath as ' +
      'the safety net. Parking is the same instinct: a waiting run is a row guarded by a ' +
      '[[generation]] counter, not a suspended task.',
    files: [
      'src/company_os/execution_controller.rs',
      'src/company_os/work_package_api.rs',
      'src/company_os/task_terminal_settlement.rs',
      'src/company_os/run_fork_execution.rs',
      'src/company_os/session_projection.rs',
      'src/company_os/subagent_delegation.rs',
      'src/company_os/wait_poller.rs',
      'src/company_os/agent_chat_completion.rs',
      'src/company_os/detached_work.rs',
      'src/company_os/executable_plan_runtime.rs',
      'src/company_os/process_instances.rs',
      'src/company_os/worker_environment_lease.rs',
    ],
  },
  {
    id: 'planning',
    code: 'PL',
    name: 'Planning & workflows',
    role: 'a goal, turned into rows',
    group: 'execution',
    whatItDoes:
      'Turns a goal into a plan the ledger can hold — task graphs and dependency edges, workflow ' +
      'definitions, frames and state, and the replanner that revises them when reality disagrees.',
    howItsBuilt:
      'The decomposition intelligence deliberately stays in the model: an agent or an operator ' +
      'produces the structured plan, and this module only stores it — atomically, as a goal ' +
      'plus `tasks` rows plus `task_dependencies` edges, returning the ready frontier. That is ' +
      'the [[plan is ledger state]] lane: once written, the plan is rows rather than something a ' +
      'process is holding, so nothing is lost when the process is not there.',
    files: [
      'src/company_os/goal_graph.rs',
      'src/company_os/replanner.rs',
      'src/company_os/workflow_frames.rs',
      'src/company_os/workflow_definitions.rs',
      'src/company_os/dynamic_workflow.rs',
      'src/company_os/executable_plan_store.rs',
    ],
  },
  {
    id: 'runtime-substrate',
    code: 'RS',
    name: 'Runtime substrate',
    role: 'what a run is made of',
    group: 'execution',
    whatItDoes:
      'The layer underneath a run: daemon scheduling, runtime mesh, the console projection of ' +
      'what is booted, opted-in fleet telemetry, ledger-backed OpenTelemetry export, and the ' +
      'swappable owned-region runtime.',
    howItsBuilt:
      'Runtime composition projects what is booted, and OpenTelemetry emits a lossy view of ledgered ' +
      'run events; neither becomes a second source of truth. The region runtime uses the same move ' +
      'that carried the nanocodex adoption — abstract behind a trait in stable code, port the shape, ' +
      'keep governance native.',
    files: [
      'src/company_os/runtime_composition.rs',
      'src/company_os/region_runtime.rs',
      'src/company_os/runtime_daemons.rs',
      'src/company_os/daemon_scheduler.rs',
      'src/company_os/runtime_mesh.rs',
      'src/company_os/agent_substrate_state.rs',
      'src/company_os/fleet_telemetry.rs',
      'src/company_os/otel_projection.rs',
    ],
  },
  {
    id: 'coding-worker',
    code: 'CW',
    name: 'Coding worker',
    role: 'the agent that writes code',
    group: 'execution',
    whatItDoes:
      'Runs a coding turn: drives the model, executes tools, keeps the transcript, and enforces ' +
      'the lane it was given. Code mode, the RLM REPL, and the vendor-CLI lane all live here.',
    howItsBuilt:
      'It never spawns a JavaScript host itself. Code mode is reached over HTTP to the executor\'s ' +
      'sandboxed host, because a raw `node` process outside the sandbox would be an ungoverned ' +
      'escape hatch with the worker\'s credentials attached. Worth knowing: dispatch reaches this ' +
      'module by two routes — through the run lifecycle via `run_fork_execution.rs`, and directly ' +
      'from `http_worker.rs`. Only the first is drawn as a flow.',
    files: [
      'src/company_os/coding_worker_runtime.rs',
      'src/company_os/code_mode_driver.rs',
      'src/company_os/code_mode_transport.rs',
      'src/company_os/rlm_repl.rs',
      'src/company_os/vendor_cli_lane.rs',
      'src/company_os/edit_format_selection.rs',
      'src/company_os/prompt_prefix.rs',
      'src/company_os/task_note_fence.rs',
    ],
  },
  {
    id: 'vcs-broker',
    code: 'VB',
    name: 'VCS broker',
    role: 'the hands on the repo',
    group: 'execution',
    whatItDoes:
      'The only thing allowed to touch a working tree. Clones workspaces, takes leases on files, ' +
      'applies and rewinds changes, and keeps a ledger of what happened to which workspace.',
    howItsBuilt:
      'It is a broker rather than a library so that agent-writable control files are read through ' +
      'a pinned path — opened with `O_NOFOLLOW` and stat-ed on the descriptor — instead of by ' +
      'name. Reading by name lets whoever can write the file swap it for a symlink between the ' +
      'check and the read.',
    files: [
      'src/company_os/vcs_broker.rs',
      'src/company_os/vcs_backend.rs',
      'src/company_os/workspace_catalog.rs',
      'src/company_os/agent_file_leases.rs',
      'src/company_os/cow_workspace.rs',
      'src/company_os/cow_shell_adapter.rs',
      'src/company_os/workspace_effect.rs',
      'src/company_os/workspace_publish_journal.rs',
    ],
  },
  {
    id: 'executor',
    code: 'EZ',
    name: 'Executor',
    role: 'the sandbox',
    group: 'execution',
    whatItDoes:
      'A Node sidecar that runs untrusted TypeScript on behalf of a worker, with tool discovery, ' +
      'elicitation, and a lifecycle per workspace.',
    howItsBuilt:
      'The hardening is the product: the runtime child is started under Node\'s permission model ' +
      'with add-ons off, filesystem reads scoped to the runtime file alone, and a mandatory ' +
      'zero-network posture. It speaks NDJSON with an 8 MiB line cap so a runaway program fails ' +
      'the frame instead of the host.',
    files: [
      'services/executor/src/code-mode-host.ts',
      'services/executor/src/kernel-sandbox.ts',
      'services/executor/src/execution-boundary.ts',
      'services/executor/src/elicitation.ts',
    ],
    stack: ['Node permission model', 'NDJSON'],
  },
  {
    id: 'sidecars',
    code: 'SC',
    name: 'Worker sidecars',
    role: 'adapters to other people\'s agents',
    group: 'execution',
    whatItDoes:
      'Wraps agent CLIs and harnesses the Company OS does not own — a vendor coding CLI, Claude ' +
      'Code, the agent-chat harness — so each runs as a governed child session.',
    howItsBuilt:
      'Each shim adapts a vendor\'s native stream into the typed worker frame protocol, so a ' +
      'third-party CLI runs as a governed child session rather than an unsupervised process. The ' +
      'two harnesses deliberately share one layout — `POST /run`, session history, health — so ' +
      'swapping the agent behind them does not reshape the callers.',
    files: [
      'services/vendor-cli-shim/README.md',
      'services/claude-harness/README.md',
      'services/agent-chat-harness/README.md',
    ],
    stack: ['NDJSON frames'],
  },

  /* ---------------------------------------------------------- agentstack */
  {
    id: 'agent-core',
    code: 'AG',
    name: 'Agent core',
    role: 'the embeddable agent',
    group: 'agentstack',
    whatItDoes:
      'A library-first agent lifecycle: a cheap cloneable handle, a typed turn, an ordered event ' +
      'stream, and the session and CLI surfaces built on it.',
    howItsBuilt:
      'It knows nothing about Postgres, tenancy or any provider — that is the whole point of the ' +
      'crate boundary. Product concepts live above it in `company-os-core`, which is what lets ' +
      'the same agent run inside the monolith, in a CLI, and behind foreign-language bindings.',
    files: [
      'crates/hsm-agent-core/src/agent.rs',
      'crates/hsm-agent-runtime/src/lib.rs',
      'crates/hsm-agent-cli/src/acp.rs',
      'crates/hsm-agent-context/src/lib.rs',
    ],
    stack: ['tokio', 'Agent Client Protocol'],
  },
  {
    id: 'agent-tools',
    code: 'TL',
    name: 'Typed tools',
    role: 'what the agent can do',
    group: 'agentstack',
    whatItDoes:
      'The tool trait and the heterogeneous registry behind it, plus the macro that turns an ' +
      'ordinary async Rust function into a tool.',
    howItsBuilt:
      'The `#[tool]` macro derives the JSON Schema from the function signature, so the schema a ' +
      'model sees cannot disagree with the arguments the function takes. Names are validated when ' +
      'the registry is built rather than when a tool is called.',
    files: [
      'crates/hsm-agent-tools/src/tool_search.rs',
      'crates/hsm-agent-tools-macros/src/lib.rs',
    ],
  },
  {
    id: 'agent-transport',
    code: 'TR',
    name: 'Transport',
    role: 'the retry layer',
    group: 'agentstack',
    whatItDoes:
      'Carries a turn to a provider and back, with retry that is bound to the provider-recovery ' +
      'contract rather than left to a generic backoff. Host-selectable HTTP codecs keep native, ' +
      'browser and WASI transports behind the same provider-neutral model seam.',
    howItsBuilt:
      'A Tower stack with the executor outermost, owning history and idempotency keys, and a ' +
      'retry policy as a layer beneath it. The decision worth knowing is a deliberate omission: ' +
      'upstream nanocodex\'s reconnect-and-replay durability was not ported, because recovery ' +
      'belongs to the tool-cycle journal rather than to the transport. Session continuity is ' +
      'retained history resent per call.',
    files: [
      'crates/hsm-agent-transport/src/executor.rs',
      'crates/hsm-agent-transport/src/attempt.rs',
      'crates/hsm-agent-provider-http/src/generic.rs',
    ],
    stack: ['tower'],
  },
  {
    id: 'extensions',
    code: 'EX',
    name: 'Extensions',
    role: 'third-party code, contained',
    group: 'agentstack',
    whatItDoes:
      'The governed lifecycle for extensions: registry, trust, policy, rollout, telemetry, and a ' +
      'WASI sandbox that actually runs them.',
    howItsBuilt:
      'The sandbox is fail-closed — a missing capability is a refusal, not a default — and the ' +
      'lifecycle types live in the shared contract crate so the host and the extension cannot ' +
      'disagree about what was granted. This is the one part of the spine where the contract ' +
      'crate is genuinely load-bearing rather than decorative.',
    files: [
      'crates/hsm-extension-wasi-runtime/src/lib.rs',
      'src/company_os/extension_host_dispatch.rs',
      'src/company_os/extension_trust.rs',
      'src/company_os/extension_wasi_broker.rs',
    ],
    stack: ['WASI Components'],
  },
  {
    id: 'hashline',
    code: 'HL',
    name: 'Hashline',
    role: 'the edit protocol',
    group: 'agentstack',
    whatItDoes:
      'Lets an agent edit a file by anchoring to content hashes rather than line numbers, and ' +
      'refuses the edit when the file has moved under it.',
    howItsBuilt:
      'Anchors are adaptive and collision-safe, and application is fail-closed: a proof that no ' +
      'longer matches is rejected rather than applied at a best-guess offset. Line numbers are ' +
      'the wrong handle for a concurrent editor, and a near-miss patch is worse than none.',
    files: [
      'crates/hsm-hashline/src/lib.rs',
      'src/company_os/workspace_hashline.rs',
    ],
  },

  /* ------------------------------------------------------------ learning */
  {
    id: 'memory',
    code: 'ME',
    name: 'Company memory',
    role: 'what the company remembers',
    group: 'learning',
    whatItDoes:
      'Stores and retrieves what a company knows: hybrid retrieval, personalised ranking, ' +
      'communities, summaries, context maps, and unified search across it.',
    howItsBuilt:
      'Retrieval is split across several modules — hybrid, personalised-ranking and community ' +
      'variants — while writes funnel through one path that enforces provenance and a byte ' +
      'budget. Reads may take many routes in; everything that lands has one door and a receipt.',
    files: [
      'src/company_os/memory_engine.rs',
      'src/company_os/company_memory_hybrid.rs',
      'src/company_os/memory_arbitrator.rs',
      'src/company_os/memory_ppr.rs',
      'src/company_os/adaptive_retrieval.rs',
      'src/company_os/dialogue_ingest.rs',
    ],
  },
  {
    id: 'flywheel',
    code: 'FW',
    name: 'Flywheel',
    role: 'the loop that improves the system',
    group: 'learning',
    whatItDoes:
      'Watches what runs did, turns successful traces into promotable skills, exposes a read-only ' +
      'portable-skill library as a separate import source, scores candidates, runs eval packs and ' +
      'scenario economics, selects what to try next, and exposes read-only ' +
      'stocks, flows, resilience state, capacity vectors, thresholds, resource lineage and ' +
      'receipt-backed outcome evidence.',
    howItsBuilt:
      'The selector states its own limit: a recommendation is deliberately not a claim, a ' +
      'checkout, a dispatch or an authorization, and the task-admission boundary remains the only ' +
      'execution authority. So the loop can be as opinionated as it likes without becoming a ' +
      'second way to start work. Promotion is gated on evidence — `trace_evidence_present` is a ' +
      'named invariant, and a candidate that cannot produce a trace does not advance. The ' +
      'portable-skill library does not create, trust, or promote a Company Skill. The ' +
      'resilience read model composes one database snapshot with durable operating definitions, episodes, ' +
      'provider observations, threshold crossings, response reviews and authoritative output attribution. ' +
      'Response activation can only append policy-bounded operator alerts; execution authority remains forbidden.',
    files: [
      'src/company_os/flywheel_selector.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/company_resilience/commands.rs',
      'src/company_os/company_resilience/records.rs',
      'src/company_os/company_resilience/producers/output_lineage.rs',
      'src/company_os/self_improvement.rs',
      'src/company_os/trace_skill_promotion.rs',
      'src/company_os/scenario_lab.rs',
      'src/company_os/workflow_economics.rs',
      'src/company_os/live_scoring.rs',
      'src/company_os/skill_library.rs',
    ],
  },
  {
    id: 'decision-engine',
    code: 'DE',
    name: 'Decision engine',
    role: 'reviewable policy solve',
    group: 'learning',
    whatItDoes:
      'Solves the available inventory and rolling-horizon decision problems from explicit caller inputs, ' +
      'then returns assumptions, every candidate, optional calibration, and proposed actions for review. ' +
      'The bounded inventory pilot remains a capability under evaluation.',
    howItsBuilt:
      'Sampling is deterministic from the input digest, and every proposed action stays unexecuted ' +
      'with its required approval type attached. The registered company_decision_solve tool is ' +
      'read-only and does not read company data; broader decision problems remain unshipped.',
    files: [
      'crates/company-os-decision-engine/src/lib.rs',
      'crates/company-os-decision-engine/src/inventory.rs',
      'crates/company-os-decision-engine/src/rolling.rs',
      'src/tools/decision_engine_tools.rs',
      'crates/company-os-core/src/inventory_pilot_episode.rs',
    ],
    stack: ['Rust', 'deterministic sampling'],
  },
  {
    id: 'company-roster',
    code: 'RO',
    name: 'Agents & roster',
    role: 'who works here',
    group: 'learning',
    whatItDoes:
      'The company\'s own org chart: agent definitions, capacity, reputation, spend, and the ' +
      'executive views built on them.',
    howItsBuilt:
      'An agent\'s `role` is a free-text job title, not an authority level — only `owner` and ' +
      '`admin` carry any permission, and everything else is description. Authority questions ' +
      'therefore have to be asked of the delegation and admission tables, never of the roster.',
    files: [
      'src/company_os/agents.rs',
      'src/company_os/agent_definitions.rs',
      'src/company_os/reputation.rs',
      'src/company_os/company_capacity.rs',
    ],
  },

  /* --------------------------------------------------------------- state */
  {
    id: 'beads',
    code: 'BD',
    name: 'Beads ledger',
    role: 'the work the company owes itself',
    group: 'state',
    whatItDoes:
      'The issue ledger the whole system plans against, and the outbox that projects changes into ' +
      'it from inside a transaction.',
    howItsBuilt:
      'Writes go through an outbox rather than a direct call, so a bead update commits with the ' +
      'work that caused it or not at all. The module offers a typed two-phase API — ' +
      '`begin_execution` then `settle_execution` — but only terminal settlement uses it: ' +
      '`admission_control`, `bead_correlation`, `flywheel_selector` and `runtime_mesh` write to ' +
      'the outbox table with their own INSERTs alongside it. The transaction guarantee holds ' +
      'either way; the invariants the typed API encodes only hold on one path.',
    files: [
      'src/company_os/bead_outbox.rs',
      'src/company_os/bead_correlation.rs',
      'src/company_os/board.rs',
    ],
  },
  {
    id: 'durable-state',
    code: 'DS',
    name: 'Schema & ledger',
    role: 'the ground truth',
    group: 'state',
    whatItDoes:
      'The Postgres schema — around 350 migrations — plus ledger checkpointing and the retention ' +
      'collector that decides what is kept forever and what ages out.',
    howItsBuilt:
      'Ledgers get owner and client roles in pairs — `hsm_vcs_ledger_owner` beside ' +
      '`hsm_vcs_ledger_client`, `hsm_review_ledger_owner` beside its readers — so the login that ' +
      'writes rows is never the role that can reshape them. Event ledgers are append-only by ' +
      'trigger rather than convention, and the subtlety is that such a trigger on a ' +
      'company-scoped table breaks erasure: the cascade is exempted by `pg_trigger_depth()` ' +
      'rather than by dropping the guard.',
    files: [
      'migrations/20260730090000__region_event_company_erasure_depth.sql',
      'src/company_os/ledger_checkpoints.rs',
      'src/company_os/retention_collector.rs',
      'src/company_os/company_journal.rs',
      'src/company_os/system_receipts.rs',
      'crates/company-os-core/src/database.rs',
    ],
    stack: ['PostgreSQL 16', 'sqlx migrations'],
  },
]

/* ------------------------------------------------------------------ edges */

/**
 * Real call and data paths only. Each was confirmed against an import or an
 * HTTP target before it was drawn; the comment on each is where to look.
 */
export const EDGES: ArchEdge[] = [
  { id: 'ui-server', from: 'console-ui', to: 'console-server', kind: 'call', label: 'operator action', flowIds: ['operator', 'plan'] },
  // ConsoleAppShell.tsx links to the top-level /financial-agents discovery route.
  { id: 'ui-financial-directory', from: 'console-ui', to: 'financial-directory', kind: 'call', label: 'directory navigation', flowIds: [] },
  // app/api/company/[[...path]]/route.ts → HSM_CONSOLE_URL (127.0.0.1:3847)
  { id: 'server-http', from: 'console-server', to: 'http-surface', kind: 'call', label: 'proxied request', flowIds: ['operator', 'plan', 'extension'] },
  // services/company-os-mcp-server/src/client.ts → the same 3847 API
  { id: 'mcp-http', from: 'integrations', to: 'http-surface', kind: 'call', label: 'MCP tool call', flowIds: [] },
  // http_companies.rs calls tenant_tx before touching RLS-protected tables
  { id: 'http-identity', from: 'http-surface', to: 'identity', kind: 'call', label: 'tenant context', flowIds: ['operator'] },
  // http_api.rs and http_ops.rs both reach admission_control
  { id: 'http-admission', from: 'http-surface', to: 'admission', kind: 'call', label: 'admission decision', flowIds: ['operator'] },
  // http_ops.rs / http_worker.rs / http_companies.rs use the company_os_api crate
  { id: 'http-api', from: 'http-surface', to: 'api-layer', kind: 'data', label: 'typed envelope', flowIds: [] },
  // http_api.rs calls execution_controller::, which extracts VerifiedMutationAdmission
  { id: 'http-run', from: 'http-surface', to: 'run-lifecycle', kind: 'call', label: 'verified admission', flowIds: ['operator'] },
  // http_api.rs / http_tasks.rs / http_worker.rs reach goal_graph:: and replanner::
  { id: 'http-planning', from: 'http-surface', to: 'planning', kind: 'call', label: 'goal + plan', flowIds: ['plan'] },
  // http_api.rs and mod.rs reach daemon_scheduler:: / runtime_daemons::
  { id: 'http-substrate', from: 'http-surface', to: 'runtime-substrate', kind: 'call', label: 'runtime inventory', flowIds: [] },
  // http_worker.rs reaches coding_worker_runtime::
  { id: 'http-coding', from: 'http-surface', to: 'coding-worker', kind: 'call', label: 'worker dispatch', flowIds: [] },
  // http_api.rs → agents:: (also http_companies, http_tasks, http_worker)
  { id: 'http-roster', from: 'http-surface', to: 'company-roster', kind: 'data', label: 'roster read', flowIds: [] },
  // http_api.rs → memory_engine:: / company_memory::
  { id: 'http-memory', from: 'http-surface', to: 'memory', kind: 'call', label: 'memory query', flowIds: [] },
  // http_api.rs / http_worker.rs → runtime_policy::, http_ops.rs → model_governance::
  { id: 'http-policy', from: 'http-surface', to: 'policy', kind: 'call', label: 'policy read', flowIds: [] },
  // http_api.rs → extension_registry:: / extension_rollout::
  { id: 'http-ext', from: 'http-surface', to: 'extensions', kind: 'call', label: 'extension lifecycle', flowIds: ['extension'] },
  // extension_*.rs are the real consumers of hsm-api-contract
  { id: 'ext-api', from: 'extensions', to: 'api-layer', kind: 'data', label: 'extension contract', flowIds: ['extension'] },
  // extension_registry.rs / extension_state.rs / extension_rollout.rs all hold a PgPool
  { id: 'ext-state', from: 'extensions', to: 'durable-state', kind: 'data', label: 'registry + rollout', flowIds: ['extension'] },
  // admission_control.rs imports work_package_governance::SCOPE_POLICY
  { id: 'admission-run', from: 'admission', to: 'run-lifecycle', kind: 'support', label: 'scope policy', flowIds: ['operator'] },
  // admission_control.rs → flywheel_selector::
  { id: 'admission-fw', from: 'admission', to: 'flywheel', kind: 'support', label: 'selector score', flowIds: [] },
  // company_capacity.rs and runtime-policy activation are hard constraints at admission.
  { id: 'policy-admission', from: 'policy', to: 'admission', kind: 'support', label: 'capacity + authority', flowIds: [] },
  { id: 'admission-state', from: 'admission', to: 'durable-state', kind: 'data', label: 'task row + receipt', flowIds: ['operator'] },
  { id: 'identity-state', from: 'identity', to: 'durable-state', kind: 'data', label: 'principal', flowIds: [] },
  // goal_graph.rs writes the goal, its tasks rows and their dependency edges in one transaction
  { id: 'planning-state', from: 'planning', to: 'durable-state', kind: 'data', label: 'goal + task rows', flowIds: ['plan'] },
  // workflow_frames.rs → execution_controller::
  { id: 'planning-run', from: 'planning', to: 'run-lifecycle', kind: 'call', label: 'workflow frame', flowIds: ['plan'] },
  // runtime_console.rs → execution_controller::
  { id: 'substrate-run', from: 'runtime-substrate', to: 'run-lifecycle', kind: 'call', label: 'daemon tick', flowIds: [] },
  // flywheel_dynamics and outcome attribution read receipt-backed run outcomes.
  { id: 'run-flywheel', from: 'run-lifecycle', to: 'flywheel', kind: 'data', label: 'outcome + receipt', flowIds: [] },
  // run_fork_execution.rs → coding_worker_runtime::
  { id: 'run-coding', from: 'run-lifecycle', to: 'coding-worker', kind: 'call', label: 'worker turn', flowIds: ['ship', 'codemode'] },
  // coding_worker_runtime.rs uses super::execution_log
  { id: 'coding-run', from: 'coding-worker', to: 'run-lifecycle', kind: 'data', label: 'step + log', flowIds: ['ship'] },
  // coding_worker_runtime.rs imports worker_lane and worker_kill_switch
  { id: 'coding-admission', from: 'coding-worker', to: 'admission', kind: 'support', label: 'lane + kill switch', flowIds: ['ship'] },
  // code_mode_session.rs → config_contract:: / env_flags::
  { id: 'coding-policy', from: 'coding-worker', to: 'policy', kind: 'support', label: 'config contract', flowIds: [] },
  // coding_worker_runtime.rs: use hsm_agent_core / hsm_agent_runtime
  { id: 'coding-agent', from: 'coding-worker', to: 'agent-core', kind: 'call', label: 'runtime session', flowIds: ['ship', 'codemode'] },
  // hsm-agent-cli/src/lib.rs pulls hsm_agent_tools
  { id: 'agent-tools-e', from: 'agent-core', to: 'agent-tools', kind: 'call', label: 'typed tool call', flowIds: ['ship', 'codemode'] },
  // decision_engine_tools.rs implements Tool and mod.rs registers it; it delegates to the crate.
  { id: 'tool-decision-engine', from: 'agent-tools', to: 'decision-engine', kind: 'call', label: 'company_decision_solve', flowIds: [] },
  // hsm-agent-cli/src/lib.rs pulls hsm_agent_transport
  { id: 'agent-transport-e', from: 'agent-core', to: 'agent-transport', kind: 'call', label: 'provider turn', flowIds: ['ship'] },
  // code_mode_transport.rs documents the seam to services/executor CodeModeHost
  { id: 'coding-executor', from: 'coding-worker', to: 'executor', kind: 'call', label: 'code-mode program', flowIds: ['codemode'] },
  // vendor_cli_lane.rs names services/vendor-cli-shim as the adapter owner
  { id: 'coding-sidecars', from: 'coding-worker', to: 'sidecars', kind: 'call', label: 'typed worker frames', flowIds: [] },
  // coding_worker_runtime.rs reaches workspace_catalog / vcs_broker
  { id: 'coding-vcs', from: 'coding-worker', to: 'vcs-broker', kind: 'call', label: 'workspace op', flowIds: ['ship'] },
  // workspace_hashline.rs: use hsm_hashline::{…}
  { id: 'vcs-hashline', from: 'vcs-broker', to: 'hashline', kind: 'call', label: 'changed-file proof', flowIds: ['ship'] },
  // vcs_broker.rs → validation_broker:: / governed_diff_review::
  { id: 'vcs-review', from: 'vcs-broker', to: 'review', kind: 'call', label: 'diff for validation', flowIds: ['ship'] },
  { id: 'vcs-state', from: 'vcs-broker', to: 'durable-state', kind: 'data', label: 'workspace ledger', flowIds: ['ship'] },
  { id: 'review-state', from: 'review', to: 'durable-state', kind: 'data', label: 'review artifacts', flowIds: ['ship'] },
  // verified eval/promotion evidence can propose a RuntimePolicy delta; activation is separate.
  { id: 'flywheel-policy', from: 'flywheel', to: 'policy', kind: 'support', label: 'verified policy delta', flowIds: [] },
  // task_terminal_settlement.rs writes bead_outbox
  { id: 'run-beads', from: 'run-lifecycle', to: 'beads', kind: 'data', label: 'settlement event', flowIds: ['settle'] },
  // flywheel_selector.rs writes bead_outbox
  { id: 'fw-beads', from: 'flywheel', to: 'beads', kind: 'data', label: 'selected work', flowIds: ['settle'] },
  { id: 'beads-state', from: 'beads', to: 'durable-state', kind: 'data', label: 'ledger row', flowIds: ['settle'] },
  { id: 'memory-state', from: 'memory', to: 'durable-state', kind: 'data', label: 'embeddings + summaries', flowIds: [] },
  // flywheel_dynamics reads stocks/outcomes; replanner reads failed-run and task-graph state.
  { id: 'state-flywheel', from: 'durable-state', to: 'flywheel', kind: 'data', label: 'stocks + outcomes', flowIds: [] },
  { id: 'state-planning', from: 'durable-state', to: 'planning', kind: 'data', label: 'failure + graph state', flowIds: [] },
  // memory_arbitrator.rs → runtime_policy:: and env_flags::
  { id: 'memory-policy', from: 'memory', to: 'policy', kind: 'support', label: 'budget + flags', flowIds: [] },
  { id: 'ui-archmap', from: 'console-ui', to: 'arch-map', kind: 'support', label: 'internal route', flowIds: [] },
  // services/company-os-attune/src/bridge.ts fetches allowlisted /api/company routes (apiBase 3847)
  { id: 'attune-http', from: 'attune', to: 'http-surface', kind: 'data', label: 'read-only bridge query', flowIds: [] },
]

/* ------------------------------------------------------------------ flows */

export const FLOWS: ArchFlow[] = [
  {
    id: 'operator',
    name: 'Operator acts',
    payload: 'operator turn',
    summary:
      'Someone clicks something in the console and the system decides whether they are allowed to.',
    route: ['ui-server', 'server-http', 'http-identity', 'http-admission', 'admission-state', 'admission-run', 'http-run'],
  },
  {
    id: 'plan',
    name: 'Plan a goal',
    payload: 'task graph',
    summary:
      'A goal is decomposed by a model, written to the ledger as tasks and dependency edges, and becomes a frontier the runtime can pick up.',
    route: ['ui-server', 'server-http', 'http-planning', 'planning-state', 'planning-run'],
  },
  {
    id: 'ship',
    name: 'Ship a change',
    payload: 'governed diff',
    summary:
      'An admitted task becomes a worker turn, which edits a real workspace and leaves a diff someone can review.',
    route: ['run-coding', 'coding-admission', 'coding-agent', 'agent-tools-e', 'agent-transport-e', 'coding-vcs', 'vcs-hashline', 'vcs-state', 'vcs-review', 'review-state', 'coding-run'],
  },
  {
    id: 'codemode',
    name: 'Code mode',
    payload: 'sandboxed program',
    summary:
      'The worker writes a program instead of calling tools one at a time, and the executor runs it behind Node\'s permission model with no network.',
    route: ['run-coding', 'coding-agent', 'agent-tools-e', 'coding-executor'],
  },
  {
    id: 'extension',
    name: 'Extension lands',
    payload: 'capability grant',
    summary:
      'A third-party extension is registered, trusted and rolled out — its lifecycle typed by the shared contract crate and its state written to the ledger.',
    route: ['server-http', 'http-ext', 'ext-api', 'ext-state'],
  },
  {
    id: 'settle',
    name: 'Settle & re-plan',
    payload: 'run receipt',
    summary:
      'A finished run writes its settlement into the bead ledger, and the flywheel selector writes back what to do next.',
    route: ['run-beads', 'beads-state', 'fw-beads'],
  },
]

/**
 * Organizational-system lenses over the architecture.
 *
 * Status is deliberately scoped to the named concept, not to the general
 * maturity of the modules it touches. `partial` means useful mechanisms exist
 * but the Company OS does not yet close or observe the full causal loop.
 */
export const DYNAMICS_LENSES: ArchDynamicsLens[] = [
  {
    id: 'state',
    name: 'State',
    status: 'implemented',
    definition: 'The observable configuration of the company at one moment: work, runs, policy, memory, capacity, spend and evidence.',
    assessment:
      'Postgres projections and append-only event streams are the operational truth. The resilience intelligence endpoint now reads cross-domain evidence inside one repeatable-read, read-only transaction and returns one database time, snapshot identifier, bounded source heads, freshness and explicit drift coverage.',
    gap:
      'The envelope is globally time-coherent for the sources it reads and includes the latest provider snapshot only when its declared observation count is complete. The grant-bound producer observes the selected run/provider; fleet-wide provider sampling and broader drift checking remain partial.',
    nodeIds: ['durable-state', 'run-lifecycle', 'runtime-substrate', 'flywheel', 'memory', 'company-roster'],
    edgeIds: ['state-flywheel', 'memory-state', 'coding-run', 'admission-state'],
    files: [
      'docs/company-os/world-model-and-intelligence.md',
      'src/company_os/flywheel_dynamics.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/runtime_composition.rs',
      'migrations/20260810174000__task_operational_event_sourcing.sql',
    ],
  },
  {
    id: 'forcing',
    name: 'Forcing',
    status: 'implemented',
    definition: 'An external or operator-originated event that perturbs the company and may create, reprioritize or halt work.',
    assessment:
      'Operator actions, MCP calls, signed channel webhooks, connectors, schedules and external adapters all cross the governed HTTP edge. Intelligence signals persist external, capability-degraded, stale-goal and budget-overrun forcing with task provenance.',
    gap:
      'Forcing is accepted through several typed doors, but there is no shared magnitude, duration or exogenous-versus-endogenous taxonomy for cross-source comparison.',
    nodeIds: ['console-ui', 'integrations', 'http-surface', 'planning', 'durable-state'],
    edgeIds: ['ui-server', 'server-http', 'mcp-http', 'http-planning', 'planning-state'],
    files: [
      'src/company_os/intelligence_signals.rs',
      'src/company_os/trigger_delivery.rs',
      'src/company_os/external_adapter.rs',
      'migrations/20260410200000__signals_and_task_provenance.sql',
    ],
  },
  {
    id: 'feedback',
    name: 'Feedback',
    status: 'implemented',
    definition: 'The company response to observed outcomes: reinforcing useful behavior or damping unsafe, failing or expensive behavior.',
    assessment:
      'Receipt-backed outcomes feed failure learning, human-gated replanning, skill promotion and a monotonic quality ratchet. Resilience responses now have a durable proposal, independent verification, approval, separately approved policy-bounded operator-alert activation and post-transition measurement ledger.',
    gap:
      'The first bounded adapter only creates durable operator alerts. Admission, budget, provider-routing, task, run and recovery mutations remain forbidden until separately governed adapters exist.',
    nodeIds: ['run-lifecycle', 'flywheel', 'policy', 'admission', 'planning', 'durable-state'],
    edgeIds: ['run-flywheel', 'state-flywheel', 'flywheel-policy', 'policy-admission', 'admission-state', 'state-planning', 'planning-state'],
    files: [
      'src/company_os/agent_runs/feedback_learning.rs',
      'src/company_os/replanner.rs',
      'src/company_os/quality_ratchet.rs',
      'src/company_os/flywheel_dynamics.rs',
      'src/company_os/company_resilience.rs',
    ],
  },
  {
    id: 'attractor',
    name: 'Attractor',
    status: 'implemented',
    definition: 'A stable operating regime the company tends toward after repeated decisions and perturbations.',
    assessment:
      'Companies can version descriptive v1 or measurable v2 attractors on the configuration aggregate. The supervised automation worker appends time-coherent distance, basin, convergence-velocity and stability measurements for v2 definitions, and the resilience read model exposes current plus historical dynamics without changing execution.',
    gap:
      'Measurement is periodically sampled and only applies to measurable v2 definitions. Missing source metrics stay partial, between-tick excursions can be missed, and measurements cannot open episodes or mutate authority.',
    nodeIds: ['planning', 'policy', 'review', 'flywheel', 'durable-state'],
    edgeIds: ['planning-state', 'flywheel-policy', 'policy-admission', 'review-state'],
    files: [
      'src/company_os/goal_graph.rs',
      'src/company_os/runtime_policy_activation.rs',
      'src/company_os/quality_ratchet.rs',
      'src/company_os/promotion_gates.rs',
      'src/company_os/company_resilience/definitions.rs',
      'src/company_os/company_resilience/attractor.rs',
      'scripts/company-os-attractor-dynamics-contract.test.mjs',
      'migrations/20260823030000__company_operating_definitions_and_resilience_episodes.sql',
      'migrations/20260824010000__automatic_attractor_dynamics.sql',
    ],
  },
  {
    id: 'homeostasis',
    name: 'Homeostasis',
    status: 'partial',
    definition: 'The ability to preserve governed service and recover truthful state when providers, workers, processes or projections fail.',
    assessment:
      'Supervision, leases, idempotency, retries, replayable event streams, projection repair, provider/VCS recovery and kill switches defend local invariants. The snapshot now consumes company-authored minimum operation/recovery definitions plus complete durable provider health and quota snapshots, and approved policy can surface bounded operator alerts.',
    gap:
      'The snapshot remains advisory. Automatic game-day evidence, non-alert response execution and recovery-objective attainment measurements still require separately governed producers and adapters.',
    nodeIds: ['runtime-substrate', 'run-lifecycle', 'admission', 'policy', 'durable-state', 'vcs-broker'],
    edgeIds: ['substrate-run', 'policy-admission', 'admission-state', 'coding-run', 'vcs-state'],
    files: [
      'src/company_os/worker_supervisor.rs',
      'src/company_os/provider_recovery.rs',
      'src/company_os/vcs_broker/reconciliation.rs',
      'src/company_os/worker_kill_switch.rs',
      'src/company_os/company_resilience.rs',
    ],
  },
  {
    id: 'carrying-capacity',
    name: 'Carrying capacity',
    status: 'implemented',
    definition: 'The bounded execution load the company can sustain without violating concurrency, budget, capability or authority constraints.',
    assessment:
      'A transaction-scoped company-capacity fence serializes canonical task-slot writers. A separate advisory capacity vector now keeps execution slots, daily budget, skill supply, human review, provider quota, queue age/SLA, memory growth and quality degradation as distinct dimensions with unknown limits left null.',
    gap:
      'Only execution and budget have hard authoritative ceilings today. Skill matching, review throughput, provider quota, SLA, context growth and current quality distance remain partial observations, never an opaque composite score.',
    nodeIds: ['company-roster', 'policy', 'admission', 'run-lifecycle', 'flywheel'],
    edgeIds: ['policy-admission', 'admission-run', 'run-flywheel', 'admission-fw'],
    files: [
      'src/company_os/company_capacity.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/flywheel_selector.rs',
      'crates/company-os-core/src/workflow_definition/parser.rs',
      'migrations/20260729010000__flywheel_near_tie_canary.sql',
    ],
  },
  {
    id: 'overshoot',
    name: 'Overshoot',
    status: 'implemented',
    definition: 'A transient excursion beyond sustainable load, spend, latency, memory or review capacity.',
    assessment:
      'Canonical task writers are fenced before concurrency and budget overshoot. Independently approved, versioned detector policies now evaluate catalog-backed capacity evidence under supervised persistence, freshness, cooldown and deduplication rules, then automatically append an evidence-bound overshoot episode in observed.',
    gap:
      'Detection is periodically sampled and only exists where a company has approved an explicit detector. It can miss between-tick excursions, cannot confirm its own diagnosis, and has no admission, budget, routing, task, run, pivot or recovery authority.',
    nodeIds: ['company-roster', 'admission', 'run-lifecycle', 'flywheel', 'review', 'durable-state'],
    edgeIds: ['policy-admission', 'admission-state', 'run-flywheel', 'state-flywheel'],
    files: [
      'src/company_os/company_capacity.rs',
      'src/company_os/flywheel_dynamics.rs',
      'src/company_os/hitl_scheduler.rs',
      'src/company_os/memory_admission.rs',
      'src/company_os/company_resilience/durable.rs',
      'src/company_os/company_resilience/detector.rs',
      'migrations/20260824020000__governed_overshoot_detector_policies.sql',
      'scripts/company-os-overshoot-detector-contract.test.mjs',
    ],
  },
  {
    id: 'phase-transition',
    name: 'Phase transition',
    status: 'partial',
    definition: 'A discrete change to a new operating regime with different rules, capabilities or organizational structure.',
    assessment:
      'RuntimePolicy, workflow/model/skill promotion and rollout retain domain transitions. A durable phase-transition episode can now bind old/new regimes, affected capabilities, company definition versions and one snapshot envelope.',
    gap:
      'Episode observation and confirmation are explicit governed records, not an automatic pivot executor. A measurable v2 attractor can verify the selected regime after configuration, but the transition cannot select or activate that attractor itself.',
    nodeIds: ['policy', 'flywheel', 'review', 'extensions', 'planning', 'durable-state'],
    edgeIds: ['flywheel-policy', 'ext-state', 'review-state', 'planning-state'],
    files: [
      'src/company_os/runtime_policy_activation.rs',
      'src/company_os/canonical_promotion.rs',
      'src/company_os/extension_rollout.rs',
      'migrations/20260808110000__workflow_definition_registry.sql',
      'migrations/20260823030000__company_operating_definitions_and_resilience_episodes.sql',
    ],
  },
  {
    id: 'tipping-point',
    name: 'Tipping point',
    status: 'partial',
    definition: 'A declared threshold whose crossing triggers refusal, escalation, promotion or a regime change.',
    assessment:
      'Capacity, budget, promotion, confidence, risk, deadline, review-SLA, provider-quota and quality thresholds remain authoritative in their owners. One supervised reconciler emits comparator-aware initial and side-change records, version-specific last crossings are not truncated by the 200-event summary, and every stored event is retrievable with stable keyset pagination.',
    gap:
      'The registry owns no threshold. Capture is supervised sampling and may miss a crossing that reverses between ticks; complete history still needs non-blocking owner-event cursors or equivalent hooks.',
    nodeIds: ['policy', 'admission', 'review', 'flywheel', 'run-lifecycle', 'durable-state'],
    edgeIds: ['policy-admission', 'admission-run', 'run-flywheel', 'flywheel-policy'],
    files: [
      'src/company_os/quality_ratchet.rs',
      'src/company_os/region_promotion_gate.rs',
      'src/company_os/flywheel_selector/promotion.rs',
      'src/company_os/company_capacity.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/company_resilience/producers.rs',
      'src/company_os/company_resilience/records.rs',
      'src/company_os/company_resilience/thresholds.rs',
      'src/company_os/company_resilience/threshold_semantics.rs',
    ],
  },
  {
    id: 'trophic-chain',
    name: 'Trophic chain',
    status: 'implemented',
    definition: 'The dependency chain through which attention, information, authority, compute, money and evidence move and are transformed.',
    assessment:
      'Forcing becomes work that consumes agent/tool/provider/human resources and produces evidence and reusable capability. A supervised reconciler derives normalized per-output links from exact terminal frame/run identity, traces, tool-result checkpoints, spend, human effort, provider quota, artifacts and exactly matched value evidence.',
    gap:
      'Sources without an exact run or output identity remain explicitly unattributed; Company OS never infers causality or monetary value from timing correlation.',
    nodeIds: ['integrations', 'planning', 'run-lifecycle', 'coding-worker', 'review', 'flywheel', 'memory', 'beads', 'durable-state'],
    edgeIds: ['http-planning', 'planning-run', 'run-coding', 'coding-run', 'vcs-review', 'review-state', 'run-flywheel', 'fw-beads', 'beads-state', 'memory-state'],
    files: [
      'src/company_os/goal_graph.rs',
      'src/company_os/task_terminal_settlement.rs',
      'src/company_os/flywheel_selector.rs',
      'src/company_os/workflow_economics.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/company_resilience/records.rs',
      'src/company_os/company_resilience/producers/output_lineage.rs',
    ],
  },
  {
    id: 'collapse',
    name: 'Collapse',
    status: 'partial',
    definition: 'A rapid loss of organizational capability, coordination or trustworthy state across several dependent subsystems.',
    assessment:
      'The versioned resilience contract combines company-specific minimum-operation evidence with durable collapse and recovery episodes. Metrics stop at collapse risk; only a confirmed episode can declare collapsed or recovering.',
    gap:
      'Approved policy can surface bounded operator alerts, but pausing admission, holding budgets, failing over providers or starting recovery still requires a separate governed adapter.',
    nodeIds: ['runtime-substrate', 'run-lifecycle', 'admission', 'policy', 'memory', 'company-roster', 'durable-state'],
    edgeIds: ['substrate-run', 'policy-admission', 'admission-state', 'coding-run', 'memory-state'],
    files: [
      'src/company_os/production_readiness.rs',
      'src/company_os/worker_kill_switch.rs',
      'src/company_os/flywheel_dynamics.rs',
      'src/company_os/ledger_checkpoints.rs',
      'src/company_os/company_resilience.rs',
      'src/company_os/company_resilience/commands.rs',
      'migrations/20260823031000__resilience_evidence_control_and_output_lineage.sql',
      'migrations/20260823033000__bounded_resilience_response_policies.sql',
    ],
  },
]

export const INTRO = {
  title: 'Company OS',
  lede:
    'A governed runtime for agent work: everything an agent does is admitted, executed, recorded and reviewable.',
  whatItDoes:
    'The Company OS takes work — from an operator in the console, or from an agent over MCP — and ' +
    'decides whether it may run, runs it in a contained lane, and leaves evidence behind. The ' +
    'unit of truth is a row in Postgres, not a message in a queue.',
  howItsBuilt:
    'The shape is a monolith with a governed edge. The `company_os` module inside the binary holds ' +
    'the domain, the workspace crates hold the parts that must be embeddable without a database, ' +
    'and the Node sidecars hold everything that has to run untrusted code. The flows are the main ' +
    'verbs, not the only doors: agents also enter over MCP, dispatch can go straight from the ' +
    'HTTP surface to the coding worker, and the thin unanimated lines — policy reads, memory ' +
    'queries, the runtime projector, Attune\'s bridge — are just as real. This map covers that ' +
    'spine. The systems-dynamics lenses distinguish implemented controls from partial loops and ' +
    'architectural gaps; they describe evidence and never grant authority. The research half of ' +
    'the repository is deliberately out of scope.',
}

/* --------------------------------------------------- derived geometry */

const measureFor = (id: string) => MEASURED[id] ?? { count: 0, loc: 0 }

const derived = SEEDS.map((seed) => {
  const measure = measureFor(seed.id)
  const { archetype, params } = deriveArchetype(measure)
  return { seed, measure, archetype, params, size: deriveSize(archetype, params, measure) }
})

const packed = packLayout(
  derived.map((d) => ({ item: d.seed.id, group: d.seed.group, size: d.size })),
  GROUPS.map((g) => g.id),
)

export const NODES: ArchNode[] = derived.map(({ seed, measure, archetype, params }) => {
  const { footprint: authored, ...rest } = seed
  return {
    ...rest,
    archetype,
    params,
    // An authored plot always wins, so a hand-tuned placement survives a re-sync.
    footprint: authored ?? packed.get(seed.id) ?? { gx: 0, gy: 0, w: 2, d: 2 },
    height: deriveHeight(measure),
    count: measure.count,
    loc: measure.loc,
  }
})

export const ARCHITECTURE: ArchitectureData = {
  groups: GROUPS,
  nodes: NODES,
  edges: EDGES,
  flows: FLOWS,
  dynamics: DYNAMICS_LENSES,
  intro: INTRO,
  unmapped: UNCLAIMED,
  repo: 'hyper-stigmergic-morphogenesisII',
}

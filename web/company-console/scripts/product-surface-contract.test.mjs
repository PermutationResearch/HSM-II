import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
}

function sourceFiles(path) {
  return readdirSync(resolve(REPO, path), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.(?:js|jsx|ts|tsx)$/.test(entry.name))
    .map((entry) => resolve(entry.parentPath, entry.name));
}

test("first-run onboarding exposes stable golden-path browser anchors", () => {
  const component = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const browserHarness = read("docs/company-os/BROWSER_HARNESS.md");

  [
    "first-run-title",
    "create-company",
    "choose-model",
    "run-proof-demo",
    "success-checklist",
    "trust-summary",
    "latest-proof-output",
  ].forEach((testId) => {
    assert.match(component, new RegExp(`data-testid=["']${testId}["']`), `missing ${testId}`);
    assert.match(
      browserHarness,
      new RegExp(`\\b${testId}\\b`),
      `browser harness missing ${testId}`,
    );
  });

  assert.match(
    component,
    /data-testid=\{`model-choice-\$\{id\}`\}/,
    "model choice test ids must be stable",
  );
  ["openrouter", "ollama"].forEach((id) => {
    assert.match(component, new RegExp(`["']${id}["']`), `model choice missing ${id}`);
    assert.match(
      browserHarness,
      new RegExp(`\\bmodel-choice-${id}\\b`),
      `browser harness missing model-choice-${id}`,
    );
  });

  assert.match(component, /forceWorkerDispatch:\s*true/, "proof demo must route worker-first");
  assert.match(
    component,
    /useCompanyAgents\(apiBase, companyId\)/,
    "Start must load the company-scoped employee roster",
  );
  assert.match(
    component,
    /data-testid="employee-agent-choice"/,
    "Start must expose an employee selector",
  );
  assert.match(
    component,
    /owner_persona:\s*selectedPersona/,
    "task ownership must follow the selected employee",
  );
  assert.match(
    component,
    /persona:\s*selectedPersona/,
    "worker dispatch must follow the selected employee",
  );
  assert.match(
    component,
    /projectWorkTrace\(events, \{ running: busy === "demo", error: authorizationRequired \? "" : error \}\)/,
    "authorization preflight must not render as a failed work trace",
  );
  assert.match(
    component,
    /principalAuthorizationRequired/,
    "principal authorization must have a dedicated recovery path",
  );
  assert.match(
    component,
    /operatorAuthorizationRequired/,
    "operator-token authorization must have a dedicated recovery path",
  );
  assert.match(
    component,
    /data-testid="create-governed-workspace-and-retry"/,
    "authorization recovery must offer a governed workspace retry",
  );
  assert.match(
    component,
    /parsed\.type === "error"[\s\S]*setError\(parsed\.message\)/,
    "streamed errors must reach the recovery panel",
  );
  assert.match(
    read("web/company-console/app/lib/agent-chat-stream-server.ts"),
    /forceWorkerDispatch:\s*forceWorkerDispatch === true/,
    "stream worker dispatch must preserve forceWorkerDispatch into the canonical turn plan",
  );
  const streamServer = read("web/company-console/app/lib/agent-chat-stream-server.ts");
  assert.match(
    streamServer,
    /const pureAnswerRequest = looksLikePureAnswerRequest\(lastOperatorText\);[\s\S]*const chatBackend = readCompanyRuntimeChatBackend\(companyId, hostModelBinding\);[\s\S]*if \(pureAnswerRequest\)/,
    "pure answer requests must stay on the conversational Company OS runtime path",
  );
  assert.doesNotMatch(
    streamServer,
    /readAgentChatBackend\s*\(|ollama_worker_only_no_chat_tools/,
    "stream chat must not restore a direct provider fallback",
  );
  const agentServer = read("web/company-console/app/lib/agent-chat-server.ts");
  assert.match(
    agentServer,
    /const effectiveForceWorkerDispatch =\s*forceWorkerDispatch \|\| externalSystem\.startsWith\(["']worker-dispatch["']\)/,
    "explicit worker-dispatch runs must force full worker dispatch even when the browser omits the flag",
  );
  assert.match(
    agentServer,
    /noteBeforeInviteM[\s\S]*kind:\s*["']add_note["'][\s\S]*invite specialist/,
    "add note commands must resolve before invite-specialist parsing",
  );
  assert.match(
    agentServer,
    /forceWorkerDispatch:\s*effectiveForceWorkerDispatch/,
    "dispatchSkillToWorker must pass effective forced dispatch into the canonical turn plan",
  );
  assert.doesNotMatch(
    agentServer,
    /handleCanonicalHarness|canonicalHandling/,
    "no inferred harness completion may settle a worker turn ahead of direct execute-worker",
  );
  assert.match(
    agentServer,
    /errorCode === ["']executor_unavailable["'][\s\S]{0,400}const directStart = await startDirectWorkerExecution\(/,
    "once the runtime is reachable, worker turns always start through direct execute-worker",
  );
  assert.match(
    read("web/company-console/app/lib/agent-chat-stream-server.ts"),
    /Worker run finished without verified tool evidence; refusing optimistic completion\./,
    "NDJSON stream must not emit done ok:true for unverified worker runs",
  );
  assert.match(component, /Why this answer is trustworthy/, "trust summary copy missing");

  const integrations = read("web/company-console/app/lib/agent-chat-integrations.ts");
  assert.match(
    integrations,
    /const explicitBackend = process\.env\.HSM_CONSOLE_CODE_AGENT \?\? process\.env\.HSM_EXECUTE_WORKER_BACKEND/,
    "console worker backend must only treat env-provided backend as explicit",
  );
  assert.match(
    integrations,
    /looksLikeSubstantiveWorkerWork\(skillSlug, prompt\)[\s\S]*return ["']rlm_repl["']/,
    "substantive repo/workspace/tool work must default to RLM REPL evidence mode",
  );
  assert.doesNotMatch(
    integrations,
    /agent-chat-continual-stack|resolveExecuteWorkerBackendForPrompt/,
    "worker backend policy must not transitively restore the legacy continual runtime",
  );
});

test("Beads Viewer mirrors upstream bv robot-mode workbench breadth", () => {
  const page = read("web/company-console/app/workspace/beads/page.tsx");
  const route = read("web/company-console/app/api/beads-viewer/route.ts");
  const flowGraph = read("web/company-console/app/components/workspace/BeadsFlowGraph.tsx");
  const layout = read("web/company-console/app/layout.tsx");
  const packageJson = read("web/company-console/package.json");

  assert.match(
    route,
    /COMMAND_SPECS/,
    "route must keep upstream bv robot commands in an explicit registry",
  );
  [
    "-robot-docs",
    "-robot-schema",
    "-robot-next",
    "-robot-triage",
    "-robot-triage-by-label",
    "-robot-triage-by-track",
    "-robot-graph",
    "-robot-insights",
    "-robot-plan",
    "-robot-priority",
    "-robot-suggest",
    "-robot-alerts",
    "-robot-label-health",
    "-robot-label-flow",
    "-robot-label-attention",
    "-robot-history",
    "-robot-orphans",
    "-robot-file-hotspots",
    "-robot-forecast",
    "-robot-capacity",
    "-robot-sprint-list",
    "-robot-metrics",
  ].forEach((flag) => {
    assert.match(
      route,
      new RegExp(flag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `route missing bv ${flag}`,
    );
  });

  [
    "overview",
    "ready",
    "planning",
    "graph",
    "labels",
    "history",
    "forecast",
    "alerts",
    "exports",
    "raw",
  ].forEach((tab) => {
    assert.match(page, new RegExp(tab), `page missing ${tab} tab surface`);
  });

  assert.match(page, /beads-viewer-tabs/, "page must expose stable tab test id");
  assert.match(page, /GraphPreview/, "page must render a graph preview instead of JSON only");
  assert.match(page, /CommandMatrix/, "page must expose command coverage matrix");
  assert.match(route, /projection/, "route must return graph projection data for UI rendering");
  assert.match(route, /renderGraphMermaid/, "route must render Mermaid graph output");
  assert.match(
    page,
    /\/api\/beads-viewer\?format=mermaid/,
    "page must expose Mermaid export action",
  );
  assert.match(
    route,
    /export async function POST/,
    "route must expose first-class Beads action POST endpoint",
  );
  [
    "create",
    "claim",
    "close",
    "reopen",
    "update",
    "add_dependency",
    "add_comment",
    "defer",
    "doctor",
    "sync_status",
    "sync_flush",
  ].forEach((action) => {
    assert.match(route, new RegExp(`"${action}"`), `route missing Beads action ${action}`);
  });
  assert.match(page, /BeadsActionPanel/, "page must expose the first-class Beads actions panel");
  assert.match(page, /actionBusy/, "page must show action execution state");
  assert.match(page, /actionResult/, "page must show action receipts");
  assert.match(
    packageJson,
    /"@xyflow\/react"/,
    "Company OS Beads must use mgalpert-style React Flow graph dependency",
  );
  assert.match(
    packageJson,
    /"@dnd-kit\/core"/,
    "Company OS Beads must use mgalpert-style drag board dependency",
  );
  assert.match(
    layout,
    /@xyflow\/react\/dist\/style\.css/,
    "React Flow global styles must be loaded",
  );
  assert.doesNotMatch(flowGraph, /@xyflow\/react/, "task graph renders as rows, not a canvas");
  assert.match(flowGraph, /<table/, "task graph must render one row per task");
  assert.match(
    flowGraph,
    /orderBeadRows\(/,
    "rows must be ordered so prerequisites sit above dependents",
  );
  assert.match(
    flowGraph,
    /onSelectNode\?\.\(node\.id\)/,
    "selecting a row must report the task id",
  );
  assert.match(page, /BeadsKanbanBoard/, "page must expose mgalpert-style Kanban board");
  assert.match(page, /DndContext/, "Kanban board must use dnd-kit drag-and-drop");
});

test("ReferenceAtlas context is wired into live AgentChat and worker prompts", () => {
  const streamContext = read("web/company-console/app/lib/agent-chat-stream-context.ts");
  const streamServer = read("web/company-console/app/lib/agent-chat-stream-server.ts");
  const agentServer = read("web/company-console/app/lib/agent-chat-server.ts");
  const envExample = read(".env.example");
  const integrationsDoc = read("config/COMPANY_OS_INTEGRATIONS.md");

  assert.match(
    streamContext,
    /emitReferenceAtlasContextForTurn/,
    "shared stream context must expose ReferenceAtlas retrieval",
  );
  assert.match(
    streamContext,
    /reference_atlas_context/,
    "ReferenceAtlas retrieval must emit a stream event",
  );
  assert.match(streamContext, /HSM_REFERENCE_ATLAS_URL/, "ReferenceAtlas URL must be configurable");
  assert.match(
    streamContext,
    /HSM_REFERENCE_ATLAS_ALLOW_REMOTE/,
    "remote ReferenceAtlas gateways must be explicit opt-in",
  );
  assert.match(
    streamContext,
    /readJsonCapped/,
    "ReferenceAtlas HTTP responses must use capped JSON parsing",
  );
  assert.match(
    streamContext,
    /ReferenceAtlas file and graph context/,
    "prompt block should identify file and graph context",
  );

  assert.match(
    streamServer,
    /emitReferenceAtlasContextForTurn/,
    "main stream server must fetch ReferenceAtlas context",
  );
  assert.match(
    streamServer,
    /reference_atlas_context:\s*referenceAtlasContextBlock/,
    "worker metadata must carry ReferenceAtlas context",
  );
  assert.match(
    streamServer,
    /reference_atlas_item_count:\s*referenceAtlasItems\.length/,
    "worker metadata must expose ReferenceAtlas item count",
  );
  assert.match(
    agentServer,
    /extraMeta\?\.reference_atlas_context/,
    "execute-worker prompt must consume ReferenceAtlas metadata",
  );
  assert.match(
    agentServer,
    /contextBlocks\.join/,
    "execute-worker prompt must join notebook and ReferenceAtlas context blocks",
  );

  assert.match(
    envExample,
    /HSM_REFERENCE_ATLAS_ENABLED/,
    "env example must document ReferenceAtlas enable flag",
  );
  assert.match(
    envExample,
    /HSM_REFERENCE_ATLAS_URL/,
    "env example must document ReferenceAtlas URL",
  );
  assert.match(integrationsDoc, /ReferenceAtlas/, "integration guide must document ReferenceAtlas");
  assert.match(
    integrationsDoc,
    /file context and graph knowledge/,
    "integration guide must describe file and graph context",
  );
});

test("task-aware quality evidence reaches every Company OS harness prompt without promotion", () => {
  const pack = JSON.parse(read("config/company-os-quality-pack.v1.json"));
  const selector = read("web/company-console/app/lib/company-os-quality-context.ts");
  const agentServer = read("web/company-console/app/lib/agent-chat-server.ts");
  const streamServer = read("web/company-console/app/lib/agent-chat-stream-server.ts");
  const turnEngine = read("web/company-console/app/lib/agent-chat-turn-engine.ts");

  assert.equal(pack.readOnly, true);
  assert.deepEqual(
    Object.fromEntries(
      Object.entries(pack.sections).map(([section, records]) => [section, records.length]),
    ),
    { memory: 25, skills: 25, evals: 6, documentation: 25 },
  );
  assert.match(selector, /score\(record, queryTerms\)/, "selector must require task relevance");
  assert.match(
    selector,
    /groups\.has\(record\.consolidationGroup\)/,
    "selector must consolidate overlaps",
  );
  assert.match(
    selector,
    /instruction_authority=none/,
    "injected evidence must be non-authoritative",
  );
  assert.match(
    selector,
    /selected\.length === 0\) return null/,
    "no match must produce no prompt context",
  );
  assert.match(
    agentServer,
    /selectCompanyOsQualityContextForPrompt/,
    "shared prompt builder must select quality context",
  );
  assert.match(agentServer, /quality_evidence/, "quality context must have prompt accounting");
  assert.match(
    agentServer,
    /quality\?\.rendered/,
    "worker-dispatch prompts must include the same selected evidence",
  );
  assert.match(
    agentServer,
    /quality_context:/,
    "worker runs must record the selected candidate receipt",
  );
  assert.match(
    agentServer,
    /candidate_ids:/,
    "quality receipts must identify the exact candidates",
  );
  assert.match(
    streamServer,
    /task: lastOperatorText/,
    "streaming chat must route on the current task",
  );
  assert.match(
    turnEngine,
    /executeAgentChatTurnImplementation/,
    "both transports must share the same prompt implementation",
  );
});

test("AgentChat runtime prompt carries epistemic discipline", () => {
  const promptPolicy = read("web/company-console/app/lib/agent-chat-prompt-policy.mjs");

  assert.match(
    promptPolicy,
    /AGENT_CHAT_EPISTEMIC_DISCIPLINE/,
    "prompt policy must define runtime epistemic discipline",
  );
  assert.match(
    promptPolicy,
    /Report outcomes faithfully/,
    "runtime prompt must require faithful outcome reporting",
  );
  assert.match(
    promptPolicy,
    /verification step was not run/,
    "runtime prompt must require disclosure of skipped verification",
  );
  assert.match(
    promptPolicy,
    /Never claim all tests pass when output shows failures/,
    "runtime prompt must forbid fake green test reports",
  );
  assert.match(
    promptPolicy,
    /never suppress failing checks/,
    "runtime prompt must forbid hiding failed checks",
  );
  assert.match(
    promptPolicy,
    /Never characterize incomplete or broken work as done/,
    "runtime prompt must forbid calling broken work done",
  );
  assert.match(
    promptPolicy,
    /When evidence is ambiguous/,
    "runtime prompt must require ambiguity disclosure",
  );
  assert.match(
    promptPolicy,
    /renderAgentChatEpistemicDiscipline\(\)/,
    "runtime discipline must be rendered into AgentChat prompts",
  );
});

test("integrations.sh-style discovery is exposed as Company OS integration intelligence", () => {
  const lib = read("web/company-console/app/lib/integration-discovery.ts");
  const route = read("web/company-console/app/api/integrations-discovery/route.ts");
  const doc = read("docs/company-os/INTEGRATIONS_DISCOVERY.md");
  const tools = read("src/tools/company_os_tools.rs");
  const mod = read("src/tools/mod.rs");
  const _registry = read("src/tools/registry.rs");

  assert.match(
    lib,
    /hsm\.company_os\.integration_discovery\.v1/,
    "integration discovery schema missing",
  );
  assert.match(
    route,
    /integration_discovery_response\.v1/,
    "integration discovery response schema missing",
  );
  assert.match(route, /MAX_REQUEST_BYTES/, "integration discovery route must cap request size");
  assert.match(route, /invalid JSON body/, "integration discovery route must handle invalid JSON");
  assert.match(lib, /toolBlueprints/, "integration discovery must emit tool blueprints");
  assert.match(
    lib,
    /routeThroughToolRegistry/,
    "integration discovery must route through ToolRegistry policy",
  );
  assert.match(
    lib,
    /routeThroughReputation/,
    "integration discovery must route through reputation",
  );
  assert.match(
    lib,
    /requireApprovalForMutations/,
    "integration discovery must mark risky mutations for approval",
  );
  assert.match(lib, /allowedHosts/, "integration discovery must include allowed hosts");
  assert.match(
    doc,
    /connector_accounts/,
    "integration discovery docs must map credentials to connector_accounts",
  );
  assert.match(
    doc,
    /company_tool_catalog/,
    "integration discovery docs must map surfaces to company_tool_catalog",
  );
  assert.match(
    doc,
    /external-adapter/,
    "integration discovery docs must map adapters to the external-adapter lane",
  );
  assert.match(
    tools,
    /CompanyIntegrationDiscoverTool/,
    "integration discovery must be exposed as a Rust tool",
  );
  assert.match(tools, /\/api\/integrations-discovery/, "Rust tool must call the discovery route");
  assert.match(
    mod,
    /CompanyIntegrationDiscoverTool/,
    "integration discovery tool must be registered/exported",
  );
  assert.match(
    mod,
    /company_integration_discover[\s\S]*network_request/,
    "integration discovery tool must be policy-classified",
  );

  [
    "github",
    "slack",
    "notion",
    "stripe",
    "linear",
    "google_workspace",
    "openai",
    "openrouter",
    "firecrawl",
    "searxng",
    "baselayer",
  ].forEach((provider) => {
    assert.match(lib, new RegExp(`key: "${provider}"`), `seed catalog missing ${provider}`);
  });
  ["http", "openapi", "graphql", "mcp", "cli", "webhook", "rss", "browser"].forEach((surface) => {
    assert.match(lib, new RegExp(`"${surface}"`), `surface kind missing ${surface}`);
  });
});

test("workspace health copy distinguishes API, Postgres, and OpenRouter failures", () => {
  const context = read("web/company-console/app/context/WorkspaceContext.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const queries = read("web/company-console/app/lib/hsm-queries.ts");

  [
    "api_unreachable",
    "postgres_missing",
    "postgres_down",
    "model_key_missing",
    "Rust API unreachable",
    "Postgres URL missing",
    "Postgres not responding",
    "OpenRouter key missing",
  ].forEach((needle) => {
    assert.match(context, new RegExp(needle), `health classifier missing ${needle}`);
  });

  assert.match(
    queries,
    /Object\.assign\(new Error\(message\), \{ health \}\)/,
    "health query must preserve diagnostic body on errors",
  );
  assert.match(shell, /healthLabel/, "workspace shell must render typed health label");
  assert.match(
    context,
    /healthRecoveryCommand/,
    "workspace health context must expose a runnable recovery command",
  );
  assert.match(
    context,
    /bash scripts\/company-os-up\.sh/,
    "API/model recovery should point at the canonical stack launcher",
  );
  assert.match(
    context,
    /bash scripts\/company_os_postgres\.sh up/,
    "Postgres recovery should point at the local Postgres launcher",
  );
  assert.match(
    shell,
    /healthRecoveryCommand/,
    "workspace shell must render typed recovery command",
  );
  assert.doesNotMatch(
    shell,
    /API health failed/,
    "workspace shell should not collapse all failures into generic API health copy",
  );
});

test("agent chat exposes explicit completion outcome states", () => {
  const server = read("web/company-console/app/lib/agent-chat-server.ts");
  const outcomeModule = read("web/company-console/app/lib/agent-chat-outcome.ts");
  const jsonRoute = read("web/company-console/app/api/agent-chat-reply/route.ts");
  const turnEngine = read("web/company-console/app/lib/agent-chat-turn-engine.ts");
  const streamServer = read("web/company-console/app/lib/agent-chat-stream-server.ts");
  const endpointGate = read("scripts/agent-chat-endpoint-check.sh");

  [
    "final_answer",
    "verified_worker_completion",
    "worker_handoff_pending",
    "worker_rejected_unverified",
  ].forEach((outcome) => {
    assert.match(outcomeModule, new RegExp(outcome), `outcome classifier missing ${outcome}`);
    assert.match(endpointGate, new RegExp(outcome), `endpoint gate missing ${outcome}`);
  });

  assert.match(server, /agent-chat-outcome/, "server must re-export the shared outcome classifier");
  assert.match(
    jsonRoute,
    /runAgentChatTurn/,
    "JSON route must delegate outcome semantics to the shared engine",
  );
  assert.match(
    turnEngine,
    /AgentChatTurnResult/,
    "shared engine must return a typed terminal result",
  );
  assert.match(
    streamServer,
    /outcome:\s*classifyAgentChatOutcome\(result\)/,
    "stream route must classify worker results",
  );
  assert.match(
    endpointGate,
    /worker handoff must not be execution verified/,
    "endpoint gate must reject verified pending handoffs",
  );
});

test("run story UI exposes durable server receipt classes", () => {
  const model = read("web/company-console/app/lib/run-story.ts");
  const timeline = read("web/company-console/app/components/console/VerifiedRunTimeline.tsx");

  assert.match(model, /receipts:/, "run story must carry ledger receipt collections");
  assert.match(timeline, /Ledger conclusions/, "run story must render server conclusions");

  ["snapshots", "rewind_points", "forks", "artifacts", "bead_correlations"].forEach((receipt) => {
    assert.match(model, new RegExp(receipt), `missing proof receipt ${receipt}`);
  });
});

test("agent chat routes bound request and note size", () => {
  const jsonRoute = read("web/company-console/app/api/agent-chat-reply/route.ts");
  const streamRoute = read("web/company-console/app/api/agent-chat-reply/stream/route.ts");
  const requestParser = read("web/company-console/app/lib/agent-chat-turn-request.ts");

  [jsonRoute, streamRoute].forEach((source) => {
    assert.match(
      source,
      /readAgentChatRequestBody/,
      "agent-chat route must use the capped body reader",
    );
    assert.match(
      source,
      /AgentChatRequestBodyTooLargeError/,
      "agent-chat route must handle oversized bodies",
    );
    assert.match(
      source,
      /parseAgentChatTurnRequest/,
      "agent-chat route must use the shared body parser",
    );
    assert.match(
      source,
      /413/,
      "agent-chat route must return payload-too-large for oversized requests",
    );
  });
  [
    "AGENT_CHAT_MAX_REQUEST_BYTES",
    "content-length",
    "getReader",
    "reader.cancel",
    "AGENT_CHAT_MAX_NOTE_TEXT_CHARS",
  ].forEach((needle) => {
    assert.match(
      requestParser,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `shared request parser missing ${needle}`,
    );
  });
});

test("Company OS proxy routes require operator authentication", () => {
  [
    "web/company-console/app/api/company-search/route.ts",
    "web/company-console/app/api/company/[[...path]]/route.ts",
    "web/company-console/app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts",
    "web/company-console/app/api/company/companies/[companyId]/workspace/file/delete/route.ts",
    "web/company-console/app/api/company/delete-workspace-file/route.ts",
  ].forEach((file) => {
    const source = read(file);
    assert.match(source, /verifyOperatorToken/, `${file} must verify operator token`);
    assert.match(source, /unauthorizedResponse\("json"\)/, `${file} must return standard JSON 401`);
  });
});

test("operational dashboard queries stay company-scoped and out of the Paperclip demo plane", () => {
  const queries = read("web/company-console/app/lib/hsm-queries.ts");
  assert.doesNotMatch(
    queries,
    /\/api\/paperclip\//,
    "operational Company OS query hooks must not read task/goal/agent state from the optional Paperclip plane",
  );

  const queryFunctions = queries
    .split(/(?=export function )/)
    .filter((chunk) => chunk.includes("useQuery({"));
  const scoped = queryFunctions.filter((chunk) =>
    chunk.includes("/api/company/companies/${companyId}"),
  );
  assert.ok(scoped.length >= 12, "expected the operational company-scoped query surface");
  for (const source of scoped) {
    const name = /^export function\s+(\w+)/.exec(source)?.[1] ?? "unknown hook";
    assert.match(
      source,
      /queryKey:\s*\[[^\]]*companyId/s,
      `${name} cache key must include companyId`,
    );
    assert.match(
      source,
      /enabled:\s*(?:!!|Boolean\()companyId/,
      `${name} must stay disabled without companyId`,
    );
  }

  // The Console has no Paperclip proxy at all: hsm_console never served
  // /api/paperclip (only the legacy hsm-api did), so any reappearance is a defect.
  for (const file of sourceFiles("web/company-console/app")) {
    const source = readFileSync(file, "utf8");
    assert.doesNotMatch(
      source,
      /\/api\/paperclip(?:\/|\?|`|["'])/,
      `${file} must not present optional Paperclip state as an operational Company OS surface`,
    );
  }
});

test("world-model red flags have fail-closed runtime contracts", () => {
  const agents = read("src/company_os/agents.rs");
  const grounding = read("src/company_os/grounded_answer.rs");
  const worker = read("src/company_os/http_worker.rs");
  const httpOps = read("src/company_os/http_ops.rs");
  const capabilities = read("src/company_os/capability_integrity.rs");
  const eligibility = read("src/company_os/claim_preparation/eligibility.rs");
  const terminalSettlement = read("src/company_os/task_terminal_settlement.rs");
  const runtimePolicy = read("src/company_os/runtime_policy_activation.rs");
  const registry = read("src/tools/registry.rs");

  assert.match(
    agents,
    /company_task_llm_context_manifest_with_(?:content|sections)\(/,
    "llm-context sections need exact digests",
  );
  assert.match(agents, /capability_resolution/, "llm-context must expose capability resolution");
  assert.match(
    grounding,
    /verify_high_risk_answer/,
    "high-risk answers need a provenance verifier",
  );
  assert.match(
    worker,
    /grounded_answer_refused/,
    "ungrounded high-risk answers must produce governance evidence",
  );
  assert.match(
    httpOps,
    /execution_mode":"auto_dispatch"/,
    "unattended model answers must use the grounding gate too",
  );
  assert.match(
    capabilities,
    /required_capability_resolution/,
    "required refs need canonical catalog resolution",
  );
  assert.match(
    eligibility,
    /required_capability_unresolved/,
    "unresolved required refs must refuse claims",
  );
  assert.match(
    terminalSettlement,
    /HumanApprovalRequired/,
    "terminal settlement must recheck human governance",
  );
  assert.match(
    terminalSettlement,
    /RequiredCapabilityUnresolved/,
    "terminal settlement must recheck required capabilities",
  );
  assert.match(
    runtimePolicy,
    /runtime_policy_mapping\.v1/,
    "eval imports need a field-mapping receipt",
  );
  assert.match(
    runtimePolicy,
    /pending_review_and_verification/,
    "eval imports must remain inert before gates",
  );
  assert.match(
    registry,
    /approval_required_for_effect/,
    "external side effects need server-derived approval",
  );
});

test("Sentinel reputation proxy fails fast when upstream is unavailable", () => {
  const source = read("web/company-console/app/api/sentinel/reputation/[[...path]]/route.ts");

  assert.match(
    source,
    /sentinelReputationRequest/,
    "Sentinel proxy uses authenticated native request adapter",
  );
  assert.match(
    source,
    /SENTINEL_REPUTATION_PROXY_TIMEOUT_MS/,
    "Sentinel proxy must declare an upstream timeout",
  );
  assert.match(source, /AbortController/, "Sentinel proxy must abort hung upstream requests");
  assert.match(source, /signal:\s*ctrl\.signal/, "Sentinel proxy fetch must use the abort signal");
  assert.match(source, /clearTimeout\(timer\)/, "Sentinel proxy must clear its timeout");
});

test("Company OS reputation is wired into task context, gates, events, and Beads triage", () => {
  const reputation = read("src/company_os/reputation.rs");
  const agents = read("src/company_os/agents.rs");
  const tasks = read("src/company_os/http_tasks.rs");
  const registry = read("src/tools/registry.rs");
  const runEvents = read("src/company_os/run_execution_events.rs");
  const worker = read("src/company_os/http_worker.rs");
  const beadsRoute = read("web/company-console/app/api/beads-viewer/route.ts");
  const beadsPage = read("web/company-console/app/workspace/beads/page.tsx");
  const agentsPage = read("web/company-console/app/workspace/agents/page.tsx");
  const policyQueue = read("web/company-console/app/components/PolicyQueuePanel.tsx");
  const runtimeDashboard = read(
    "web/company-console/app/components/console/RuntimeDashboardPanel.tsx",
  );
  const migration = read("migrations/20260623120000__company_reputation_events.sql");

  assert.match(
    reputation,
    /pub struct ReputationObservation/,
    "central reputation observation must exist",
  );
  assert.match(
    reputation,
    /## Reputation score/,
    "central reputation helper must render the llm-context block",
  );
  assert.match(
    agents,
    /reputation_score\.markdown_block/,
    "task llm-context must include a reputation_score block",
  );
  assert.match(
    tasks,
    /task_requires_human/,
    "human gate must include reputation-aware task escalation",
  );
  assert.match(
    tasks,
    /effective_requires_human/,
    "human gate must expose the effective reputation-aware decision",
  );
  assert.match(
    registry,
    /reputation_tool_gate_enabled/,
    "ToolRegistry must gate low reputation tools through approval",
  );
  assert.match(
    worker,
    /task_run_telemetry/,
    "terminal run telemetry must record reputation outcomes",
  );
  assert.match(
    runEvents,
    /reputation_event_kind/,
    "run execution stream must mirror approval/rejection/correction/rollback reputation events",
  );
  assert.match(
    migration,
    /company_reputation_events/,
    "reputation events must have durable storage",
  );
  assert.match(
    beadsRoute,
    /reputation_routing/,
    "Beads Viewer API must expose reputation-aware ready-work routing",
  );
  assert.match(beadsPage, /reputationLabel/, "Beads Viewer UI must show reputation badges");
  assert.match(
    agentsPage,
    /company:\$\{agent\.company_id\}:agent:\$\{agent\.id\}/,
    "workspace agent cards must show reputation",
  );
  assert.match(policyQueue, /task:\$\{t\.id\}/, "task decision queue must show reputation");
  assert.match(
    runtimeDashboard,
    /Agent evidence \/ Sentinel/,
    "security/Sentinel panel must show reputation",
  );
});

test("operator dictation bounds upload and transcript size", () => {
  const route = read("web/company-console/app/api/operator-dictation/route.ts");

  [
    "MAX_DICTATION_REQUEST_BYTES",
    "MAX_AUDIO_BYTES",
    "MAX_TRANSCRIPT_CHARS",
    "content-length",
    "audioEntry.size > MAX_AUDIO_BYTES",
    "transcript.length > MAX_TRANSCRIPT_CHARS",
  ].forEach((needle) => {
    assert.match(
      route,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `dictation route missing ${needle}`,
    );
  });
});

test("company component render paths avoid locale-dependent hydration output", () => {
  [
    "web/company-console/app/components/CompanyContextPanel.tsx",
    "web/company-console/app/components/CompanySkillsPanel.tsx",
    "web/company-console/app/components/PolicyQueuePanel.tsx",
    "web/company-console/app/components/console/AgentInstructionsSkillsPanel.tsx",
    "web/company-console/app/components/console/AgentRunsPanel.tsx",
    "web/company-console/app/components/console/AgentWorkspacePanel.tsx",
    "web/company-console/app/components/console/DeadStarPanel.tsx",
    "web/company-console/app/components/console/KanbanBoardPanel.tsx",
  ].forEach((file) => {
    const source = read(file);
    assert.doesNotMatch(
      source,
      /toLocale(?:String|DateString|TimeString)\(/,
      `${file} must not render locale-formatted values`,
    );
    assert.doesNotMatch(
      source,
      /Date\.now\(\)/,
      `${file} must not render current-time-derived values`,
    );
  });

  assert.match(
    read("web/company-console/app/components/CompanySkillsPanel.tsx"),
    /formatUtcTimestamp/,
    "skill timestamps should use deterministic UTC formatting",
  );
});

test("shared button primitive does not implicitly submit forms", () => {
  const button = read("web/company-console/app/components/ui/button.tsx");

  assert.match(
    button,
    /type:\s*type \?\? ["']button["']/,
    "plain Button must default to type=button",
  );
  assert.match(
    button,
    /renderProps\.type = ["']button["']/,
    "rendered native buttons must default to type=button",
  );
});

test("agent chat harness response reads stay bounded", () => {
  const server = read("web/company-console/app/lib/agent-chat-server.ts");
  assert.match(server, /readJsonCapped/, "agent-chat server must expose capped JSON reads");
  assert.match(server, /JSON response exceeded/, "capped JSON reads must reject oversized bodies");
  assert.match(
    read("web/company-console/app/lib/agent-chat-stream-server.ts"),
    /readJsonCapped/,
    "agent-chat stream server must use capped JSON reads for enrichment probes",
  );

  [
    "web/company-console/app/lib/agent-chat-temporal.ts",
    "web/company-console/app/lib/agent-chat-server.ts",
    "web/company-console/app/lib/agent-chat-stream-server.ts",
  ].forEach((file) => {
    const source = read(file);
    assert.match(source, /readTextCapped/, `${file} must use capped harness/body reads`);
    assert.doesNotMatch(
      source,
      /await res\.text\(\)/,
      `${file} must not read arbitrary response bodies directly`,
    );
    assert.doesNotMatch(
      source,
      /await \w+Res\.text\(\)/,
      `${file} must not read arbitrary named response bodies directly`,
    );
  });
});

test("the deleted Console observability loop stays out of the live stream", () => {
  const streamServer = read("web/company-console/app/lib/agent-chat-stream-server.ts");
  const runtime = read("web/company-console/app/lib/agent-chat-runtime.ts");
  const runtimeBadge = read("web/company-console/app/components/console/AgentChatRuntimeBadge.tsx");

  assert.doesNotMatch(
    streamServer,
    /finalizeAgentChatContinualStack|agent-chat-continual-stack|agent_observability/,
    "live AgentChat must not invoke the legacy Console-authored observability loop",
  );
  assert.doesNotMatch(runtime, /agent_chat_observability|HSM_CONTINUAL_HARNESS_LIVE/);
  assert.doesNotMatch(runtimeBadge, /past-run introspection|prompt\/skill proposals/);
});

test("agent chat intel context subprocess output stays bounded", () => {
  [
    {
      file: "web/company-console/app/lib/hsm-intel-context.ts",
      stdoutCap: "MAX_INTEL_CONTEXT_OUTPUT_CHARS",
      stderrCap: "MAX_INTEL_CONTEXT_STDERR_CHARS",
    },
    {
      file: "web/company-console/app/lib/opencode-escalation.ts",
      stdoutCap: "MAX_OPENCODE_OUTPUT_CHARS",
      stderrCap: "MAX_OPENCODE_STDERR_CHARS",
    },
  ].forEach(({ file, stdoutCap, stderrCap }) => {
    const source = read(file);
    assert.match(source, new RegExp(stdoutCap), `${file} stdout must have a cap`);
    assert.match(source, new RegExp(stderrCap), `${file} stderr must have a cap`);
    assert.match(source, /appendCapped/, `${file} chunks must be appended through capped helper`);
    assert.doesNotMatch(source, /out \+= String\(c\)/, `${file} stdout must not grow unbounded`);
    assert.doesNotMatch(source, /err \+= String\(c\)/, `${file} stderr must not grow unbounded`);
  });
});

test("dictation server error body reads stay bounded", () => {
  const source = read("web/company-console/app/lib/operator-dictation-server.ts");
  assert.match(source, /readTextCapped/, "dictation server must import/use capped response reads");
  assert.doesNotMatch(
    source,
    /await res\.text\(\)/,
    "dictation server must not read full error bodies",
  );
});

test("FluidVoice is wired into the live AgentChat composer", () => {
  const rail = read("web/company-console/app/components/console/WorkspaceRightRail.tsx");
  const composer = read(
    "web/company-console/app/components/console/WorkspaceAgentChatComposer.tsx",
  );
  const hook = read("web/company-console/app/lib/use-operator-dictation.ts");
  const route = read("web/company-console/app/api/operator-dictation/route.ts");
  const processor = read("web/company-console/app/lib/operator-dictation-server.ts");
  const nextConfig = read("web/company-console/next.config.mjs");
  const voicePage = read("web/company-console/app/workspace/voice/page.tsx");
  const docs = read("config/FREEFLOW_COMPANY_OS.md");

  assert.match(rail, /useOperatorDictation/, "AgentChat rail must own the dictation hook");
  assert.match(
    rail,
    /WorkspaceAgentChatComposer/,
    "AgentChat rail must render the focused composer",
  );
  assert.match(
    composer,
    /Dictate with FluidVoice/,
    "AgentChat mic must expose FluidVoice as a user-facing feature",
  );
  assert.match(
    composer,
    /FluidVoice voice input/,
    "AgentChat composer hint must explain the voice affordance",
  );
  assert.match(hook, /SpeechRecognition/, "FluidVoice must support browser speech recognition");
  assert.match(hook, /MediaRecorder/, "FluidVoice must support browser audio capture fallback");
  assert.match(hook, /\/api\/operator-dictation/, "FluidVoice hook must post to the dictation API");
  assert.match(route, /MAX_AUDIO_BYTES/, "Dictation API must bound uploaded audio");
  assert.match(route, /MAX_TRANSCRIPT_CHARS/, "Dictation API must bound browser transcripts");
  assert.match(processor, /transcribeAudioWithGroq/, "FluidVoice must support server STT fallback");
  assert.match(
    processor,
    /HSM_DICTATION_CLEANUP/,
    "FluidVoice cleanup must remain environment-controlled",
  );
  assert.match(
    nextConfig,
    /microphone=\(self\)/,
    "Console security headers must allow same-origin microphone capture",
  );
  assert.match(
    voicePage,
    /VoiceToVerifiedTaskPanel/,
    "Workspace must keep the reviewed voice-to-task surface",
  );
  assert.match(docs, /In-console dictation/, "FluidVoice docs must describe the AgentChat path");
  assert.match(
    docs,
    /Voice-to-Verified-Task/,
    "FluidVoice docs must describe the reviewed task path",
  );
});

test("memory source citation fallback ids are deterministic", () => {
  const source = read("web/company-console/app/lib/memory-source-citations.ts");
  assert.doesNotMatch(
    source,
    /Date\.now\(\)/,
    "citation fallback ids must not depend on current time",
  );
  assert.match(
    source,
    /`match-\$\{out\.length\}`/,
    "citation fallback ids should be stable by position",
  );
});

test("beginner onboarding copy does not leak lab/runtime implementation language", () => {
  const component = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const banned = [
    "lab runtime",
    "native_hermes",
    "claude-harness",
    "agent-chat-harness",
    "RLM",
    "GEPA",
    "sidecar",
    "3848",
    "3849",
    "3850",
  ];
  for (const term of banned) {
    assert.equal(component.includes(term), false, `beginner onboarding leaked ${term}`);
  }
});

test("workspace exposes Beads Viewer as the task ledger surface", () => {
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const page = read("web/company-console/app/workspace/beads/page.tsx");
  const route = read("web/company-console/app/api/beads-viewer/route.ts");

  assert.match(shell, /\/workspace\/beads/, "workspace nav must expose the beads ledger surface");
  assert.match(
    shell,
    /label: "Ledger"/,
    "workspace must name the beads surface as the Ledger view of Work",
  );
  assert.match(page, /Beads Viewer/, "workspace page must render Beads Viewer");
  assert.match(
    page,
    /Live `br` ledger rows and `bv` robot triage/,
    "page must explain the canonical ledger feeds",
  );
  assert.match(route, /br", \["ready", "--json"\]/, "route must read canonical br ready rows");
  assert.match(route, /bv", \["-robot-next"\]/, "route must expose bv robot-next");
  assert.match(route, /bv", \["-robot-triage"\]/, "route must expose bv robot-triage");
  assert.match(route, /bv", \["-robot-graph"\]/, "route must expose bv robot-graph");
  assert.match(route, /maxBuffer: MAX_OUTPUT_BYTES/, "route must bound robot command output");
  assert.match(route, /timeout: COMMAND_TIMEOUT_MS/, "route must timeout robot commands");
  assert.match(route, /format.*dot/s, "route must support DOT graph export");
  assert.match(route, /format.*csv/s, "route must support CSV graph export");
  assert.match(route, /format.*stats/s, "route must support graph stats export");
  assert.match(route, /renderGraphDot/, "route must render Graphviz DOT output");
  assert.match(route, /renderGraphCsv/, "route must render CSV graph output");
  assert.match(route, /buildGraphStats/, "route must expose graph stats");
  assert.match(
    route,
    /Content-Disposition.*beads-viewer-graph\.dot/s,
    "DOT export must download a named graph file",
  );
  assert.match(
    route,
    /Content-Disposition.*beads-viewer-graph\.csv/s,
    "CSV export must download a named graph file",
  );
  assert.match(page, /\/api\/beads-viewer\?format=dot/, "page must expose DOT export action");
  assert.match(page, /\/api\/beads-viewer\?format=csv/, "page must expose CSV export action");
  assert.match(page, /\/api\/beads-viewer\?format=stats/, "page must expose graph stats action");
  assert.match(page, /Graph export pack/, "page must render graph export stats panel");
  assert.match(page, /relation_counts/, "page must show relation-count evidence");
});

test("Starter and beginner routes keep Lab behind Power/System surfaces", () => {
  const startPage = read("web/company-console/app/workspace/start/page.tsx");
  const onboarding = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const primaryNav = /const WORKSPACE_NAV_PRIMARY[^=]*=\s*(\[[\s\S]*?\]);/.exec(shell)?.[1];
  assert.ok(primaryNav, "the primary navigation declaration must be found");

  [startPage, onboarding, primaryNav].forEach((source, index) => {
    for (const term of ["Lab", "GEPA", "RLM", "runtime mesh", "trace router", "frontier"]) {
      assert.equal(
        new RegExp(`\\b${term}\\b`).test(source),
        false,
        `beginner source ${index} leaked ${term}`,
      );
    }
  });

  assert.match(
    shell,
    /hydratedPowerNav\.length > 0/,
    "Lab navigation must be hydrated and opt-in gated",
  );
  assert.match(shell, />\s*Lab\s*</, "Lab label should exist only for the gated Power nav section");
});

test("Lab capability metadata declares badges, fallbacks, and promotion firewall copy", () => {
  const metadata = read("web/company-console/app/lib/lab-capabilities.ts");
  const settings = read("web/company-console/app/workspace/settings/page.tsx");
  const powerControl = read("web/company-console/app/components/console/PowerModeControl.tsx");

  assert.match(metadata, /LAB_CAPABILITY_LANES/);
  assert.match(metadata, /LOCAL_FIRST_FALLBACK_COPY/);
  assert.match(metadata, /PROMOTION_FIREWALL_COPY/);
  assert.match(metadata, /MUTATION_FIREWALL_COPY/);

  ["local", "env-gated", "provider-required", "disabled"].forEach((status) => {
    assert.match(metadata, new RegExp(`["']${status}["']`), `missing capability status ${status}`);
  });

  ["snapshots", "promotionExperiments", "gepa", "dynamicWorkflows", "runtimeMesh"].forEach(
    (feature) => {
      assert.match(
        metadata,
        new RegExp(`feature:\\s*["']${feature}["']`),
        `missing lane for ${feature}`,
      );
    },
  );

  assert.match(settings, /LabCapabilityStatusGrid/);
  assert.match(settings, /LOCAL_FIRST_FALLBACK_COPY/);
  assert.match(settings, /PROMOTION_FIREWALL_COPY/);
  assert.match(settings, /MUTATION_FIREWALL_COPY/);
  assert.match(powerControl, /LabCapabilitySummary/);
});

test("trace-to-skill promotion remains verifier and rerun gated", () => {
  const page = read("web/company-console/app/workspace/quality/reflex/page.tsx");
  const panel = read("web/company-console/app/components/workspace/ReflexQueuePanel.tsx");

  assert.match(page, /Re-run the originating task before approve/i);
  assert.match(panel, /useReRunTraceSkillPromotionMutation/);
  assert.match(panel, /useVerifyTraceSkillPromotionMutation/);
  assert.match(panel, /decision:\s*"approve"/);
  assert.match(panel, /decision:\s*"reject"/);
});

test("connector auth, routines, notifications, sync, and plugin config have product affordances", () => {
  const credentials = read(
    "web/company-console/app/components/workspace/CompanyCredentialsPanel.tsx",
  );
  const routines = read("web/company-console/app/components/workspace/RoutineEnginePanel.tsx");
  const agentLoops = read("web/company-console/app/lib/agent-loop-routines.ts");
  const notifications = read(
    "web/company-console/app/components/workspace/NotificationConnectorsPanel.tsx",
  );
  const sync = read("web/company-console/app/components/workspace/SyncActivationPanel.tsx");
  const plugin = read(
    "web/company-console/app/components/workspace/PluginConnectorConfigPanel.tsx",
  );
  const secrets = read("web/company-console/app/components/workspace/SecretBindingPicker.tsx");

  assert.match(credentials, /OAuthConnectorDrawer/);
  assert.match(credentials, /Connect .* via Executor/);
  assert.match(credentials, /connect-url/);
  assert.match(credentials, /executor\/sync/);

  ["create_task", "send_notification", "run_worker", "sync_connector"].forEach((action) => {
    assert.match(routines, new RegExp(action), `routine action missing ${action}`);
  });
  assert.match(routines, /Save definition/);
  assert.match(routines, /Run request history/);
  assert.match(routines, /Record run request/);
  assert.match(routines, /agentLoopRoutineTemplates/);
  assert.match(agentLoops, /compileAgentLoopWorkflow/);
  assert.match(agentLoops, /company_os\.company_workflow_plan\.v1/);
  assert.match(agentLoops, /company_workflow_plan/);
  ["Idea -> PRD", "PRD -> Execution", "Execution -> AI Self Verification", "Repeat"].forEach(
    (loop) => {
      assert.match(
        agentLoops,
        new RegExp(loop.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
        `agent loop routine missing ${loop}`,
      );
    },
  );
  [
    "business_daily_09_00",
    "business_daily_10_00",
    "business_hourly",
    "business_daily_16_00",
  ].forEach((schedule) => {
    assert.match(agentLoops, new RegExp(schedule), `agent loop schedule missing ${schedule}`);
  });

  assert.match(secrets, /agent &lt; project &lt; routine/);
  assert.match(secrets, /metadata only/);

  assert.match(notifications, /Slack/);
  assert.match(notifications, /Discord/);
  ["approval_required", "routine_completed", "worker_failed", "release_ready"].forEach((event) => {
    assert.match(notifications, new RegExp(event), `notification event missing ${event}`);
  });

  assert.match(sync, /GitHub shorthand or pack ref/);
  assert.match(sync, /Import/);
  assert.match(sync, /Export/);
  assert.match(sync, /Activation preview/);
  assert.match(plugin, /SecretBindingPicker/);
  assert.match(plugin, /Save plugin config/);
});

test("workspace files expose research-backed document provenance gates", () => {
  const files = read("web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx");
  const fileSystem = read("web/company-console/app/components/ui/file-system.tsx");
  const workspaceFilesApi = read("src/company_os/workspace_files.rs");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");

  ["Classificator", "Splitter", "Parser", "Extraction", "Validator"].forEach((stage) => {
    assert.match(files, new RegExp(stage), `document pipeline stage missing ${stage}`);
  });

  assert.match(files, /company_os\.document_evidence_provenance\.v1/);
  assert.match(files, /FileSystemBlock/);
  assert.match(files, /FileUpload/);
  assert.match(files, /getFileUrl=\{getWorkspaceFileUrl\}/);
  assert.match(files, /workspace\/file\/raw/);
  assert.doesNotMatch(files, /onFileOpen=\{handleFileSystemOpen\}/);
  assert.match(files, /workspace\/upload/);
  assert.match(files, /FormData/);
  assert.match(files, /Attach after evidence-pack backend/);
  assert.match(files, /Human verdict persistence pending/);
  assert.match(files, /TabsTrigger value="evidence"/);
  assert.match(files, /TabsTrigger value="pipeline"/);
  assert.match(files, /TabsTrigger value="pack"/);
  assert.match(files, /TabsTrigger value="assistant"/);
  assert.match(files, /searchValue=\{query\}/);
  assert.match(files, /onSearchValueChange=\{setQuery\}/);
  assert.match(fileSystem, /FileSystemSortKey/);
  assert.match(fileSystem, /entryMatchesSearch/);
  assert.match(fileSystem, /entryMatchesBuiltInFilter/);
  assert.match(fileSystem, /compareEntries/);
  assert.match(fileSystem, /Search current folder/);
  assert.match(fileSystem, /aria-label="Filter files"/);
  assert.match(fileSystem, /aria-label="Sort files by"/);
  assert.match(workspaceFilesApi, /workspace\/file\/raw/);
  assert.match(workspaceFilesApi, /CONTENT_DISPOSITION/);
  assert.match(workspaceFilesApi, /MAX_RAW_BYTES/);
  assert.match(
    shell,
    /\/workspace\/files/,
    "files surface must stay reachable from the workspace shell directory",
  );
  assert.match(files, /claim-to-source citation links/);
  assert.match(files, /field confidence and human verdict/);
  assert.match(files, /selective HITL/);
  assert.match(files, /evidence chains, confidence scores, and final verdict support/);
});

test("persona assistant contract adapts beads memory and async sidecars", () => {
  const readiness = read("src/company_os/production_readiness.rs");
  const onboarding = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const files = read("web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx");
  const docs = read("docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md");
  const manifest = read("docs-site/sync-manifest.json");
  const generator = read("scripts/generate-persona-evidence-pack.mjs");
  const sidecarDependencies = read("scripts/company-os-persona-sidecar-dependencies.mjs");
  const adaptation = read("web/company-console/app/lib/persona-assistant-adaptation.mjs");
  const runtime = read("web/company-console/app/lib/agent-chat-runtime.ts");
  const agentChatServer = read("web/company-console/app/lib/agent-chat-server.ts");
  const worker = read("src/company_os/http_worker.rs");
  // The worker's exec-identity prompt text lives in this module since 0bb8feb3.
  const workerSkillPrompt = read("src/company_os/http_worker/worker_skill_prompt.rs");
  const runtimeBadge = read("web/company-console/app/components/console/AgentChatRuntimeBadge.tsx");
  const trlPack = read("docs/pitch/TRL_EVIDENCE_PACK.md");
  const dependencyDoc = read("docs/company-os/PERSONA_SIDECAR_DEPENDENCY_INTEGRATION.md");

  ["beads_rust", "beads_viewer", "cass_memory_system", "asupersync"].forEach((source) => {
    assert.match(readiness, new RegExp(source), `readiness contract missing ${source}`);
    assert.match(files, new RegExp(source), `workspace assistant tab missing ${source}`);
    assert.match(docs, new RegExp(source), `operator doc missing ${source}`);
  });

  [
    "persona_context_uses_scoped_memory_not_global_prompt_stuffing",
    "context_cache_declares_l1_l2_l3_boundaries",
    "company_os.task_envelope.v1",
    "intake_channels_normalize_to_single_task_envelope",
    "graph_equivalence_runs_before_bead_routing",
    "beads_stay_flat_hierarchy_is_tags_edges_and_views",
    "swarms_are_for_execution_and_verification_not_ingestion",
    "same_customer_and_external_ref_is_equivalent",
    "beads_are_flat_nodes",
    "swarm_per_intake_channel",
    "task_envelope.json",
    "equivalence_report.json",
    "bead_routing_decision.json",
    "graph_unification_patch.json",
    "tag_edge_projection.json",
    "three_layer_orchestrator_declares_l1_l2_l3_roles",
    "mechanism_manager_routes_planners_and_worker_feedback",
    "planners_maintain_prd_rfc_epic_task_ac_edge_case_dag",
    "workers_declare_tool_builder_tool_user_and_verifier_roles",
    "single_powerful_execution_surface_is_preferred",
    "one_powerful_tool_over_many_ambient_tools",
    "l1_define_direct_l2_plan_adapt_l3_execute_report",
    "L1_mechanism_manager",
    "L2_planners",
    "L3_workers",
    "Mechanism Manager",
    "Tool Builder / Tool User / Verifier",
    "L2_on_demand_curated_specs",
    "memory_promotion_evidence.json",
    "anti_pattern_warning.json",
    "context_cache_snapshot.json",
    "bead_registry_snapshot.json",
    "dag_plan.json",
    "worker_outcome_report.json",
    "verifier_verdict.json",
    "single_tool_execution_plan.json",
    "cancellation_drain_report.json",
    "workspace_evidence_pack",
    "agent_cancellation_is_lossless",
  ].forEach((needle) => {
    assert.match(
      readiness,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `readiness missing ${needle}`,
    );
  });

  [
    "task_ledger",
    "task_envelope",
    "equivalence_report",
    "bead_routing_decision",
    "ready_work_snapshot",
    "context_cache_snapshot",
    "run_evidence",
    "memory_promotion_evidence",
    "region_run_report",
    "sidecar_dependency_status",
    "task_ledger.jsonl",
    ".beads/issues.jsonl",
    "company_os.task_ledger_ref.v1",
    "context_cache_snapshot.json",
    "run_evidence.json",
    "metrics.json",
    "README.md",
    "unavailable_reason",
  ].forEach((needle) => {
    assert.match(generator, new RegExp(needle), `evidence generator missing ${needle}`);
  });
  [
    "company_os.persona_sidecar_dependency_status.v1",
    "beads_rust",
    "legacy_bd_alias",
    "beads_viewer",
    "cass_memory_system",
    'source: "cass"',
    "cass is installed but health/status/capabilities/search did not all succeed",
    "asupersync",
    "br is installed but this repo has no .beads workspace yet",
    "cm executable not found",
    "cass executable not found",
    "stale_warning",
    "promotion_gate_note",
    "ready_available",
    "robot_triage_available",
  ].forEach((needle) => {
    assert.match(
      sidecarDependencies,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `sidecar dependency check missing ${needle}`,
    );
  });
  assert.doesNotMatch(
    sidecarDependencies,
    /\.filter\(\(dependency\) => dependency\.source !== "asupersync"\)/,
  );

  // The asupersync report must not be able to claim upstream promotion from
  // process state. Compiling the feature and requesting the candidate are
  // reported separately (`candidate_active`), while the default executor and
  // the promotion flag are constants — an env var cannot forge a promotion.
  assert.match(sidecarDependencies, /candidate_requested/);
  assert.match(sidecarDependencies, /candidate_active/);
  assert.match(sidecarDependencies, /default_executor:\s*"company_os_owned_regions"/);
  assert.match(sidecarDependencies, /upstream_promoted_to_default_executor:\s*false/);
  assert.doesNotMatch(
    sidecarDependencies,
    /(default_executor|upstream_promoted_to_default_executor):\s*process\.env/,
    "promotion state must not be derived from the environment",
  );
  assert.match(sidecarDependencies, /default_owned_region_with_optional_upstream_crate/);
  assert.match(sidecarDependencies, /company_os_owned_regions/);
  assert.match(sidecarDependencies, /cancellation_refuses_new_steps_and_reports_lossless_state/);
  assert.match(
    generator,
    /source: brReadyTasks\.length > 0 \? "beads_rust\.br_ready" : "local_endpoint_report"/,
  );
  assert.match(generator, /beadsViewerNext/);
  assert.match(generator, /beadsViewerTriage/);
  assert.doesNotMatch(
    runtime,
    /node:child_process|spawnSync|readSidecarRuntimeSnapshot|company-os-persona-sidecar-dependencies\.mjs/,
  );
  assert.match(
    sidecarDependencies,
    /effectiveStatusJson/,
    "cass probe must prefer verified proof status when live CLI is sandbox-limited",
  );
  assert.match(
    sidecarDependencies,
    /degraded: !searchOk \|\| messageCount <= 0/,
    "cass probe must not mark proof-backed search as degraded",
  );
  assert.match(runtime, /summarizeSidecarRuntimeSnapshot/);
  assert.match(runtime, /const sidecars = null/);
  assert.match(runtime, /const sidecarSummary = null/);
  assert.match(runtime, /return \{[\s\S]*sidecars,\s*sidecarSummary,?[\s\S]*\}/);
  assert.doesNotMatch(
    agentChatServer,
    /node:child_process|execFile\s*\(|collectPersonaSidecarRunEvidence/,
  );
  assert.match(agentChatServer, /company_persona_sidecar_status/);
  assert.match(
    worker,
    /company_worker_exec_identity_markdown_with_risk\(/,
    "worker must build its prompt from the exec-identity module",
  );
  assert.match(workerSkillPrompt, /company_persona_sidecar_status/);
  assert.match(
    workerSkillPrompt,
    /call this before claiming those sidecars are ready, degraded, linked, or unavailable/,
  );
  // 2b9b1323 stopped appending a hard-coded tool sequence (including company_persona_sidecar_status)
  // to the first-run note. Sidecar readiness is now gated by the worker exec-identity prompt asserted
  // above, so the onboarding must dispatch the operator's prompt verbatim instead of re-injecting tool names.
  assert.match(
    onboarding,
    /actor: "operator", text: prompt \}/,
    "first-run dispatch must send the operator prompt verbatim",
  );
  assert.doesNotMatch(
    onboarding,
    /company_persona_/,
    "first-run onboarding must not hard-code sidecar tool names into the prompt",
  );
  assert.match(read("src/personal/enhanced_agent.rs"), /company_persona_sidecar_status/);
  assert.match(read("src/tools/mod.rs"), /FinalizeResponseTool/);
  assert.match(read("src/tools/mod.rs"), /CompanyPersonaSidecarStatusTool/);
  assert.match(read("src/tools/finalize_tool.rs"), /company_os\.finalize_response\.v1/);
  assert.match(
    read("src/tools/company_os_tools.rs"),
    /company_os\.persona_sidecar_status_tool\.v1/,
  );
  assert.match(onboarding, /runtimeDependencySummary/);
  assert.match(onboarding, /\["side" \+ "carSummary"\]/);
  assert.doesNotMatch(onboarding, /br:\$\{/);
  assert.doesNotMatch(onboarding, /cm:/);
  assert.doesNotMatch(onboarding, /cass:/);
  assert.doesNotMatch(onboarding, /asupersync:/);
  assert.match(runtimeBadge, /snapshot\?\.sidecarSummary\?\.summary/);
  assert.match(runtimeBadge, /snapshot\?\.sidecarSummary\?\.allRequiredReady/);
  assert.doesNotMatch(runtimeBadge, /legacy_bd_alias/);
  [
    "normalizeTaskEnvelope",
    "resolveEnvelopeEquivalence",
    "routeFlatBead",
    "TASK_ENVELOPE_ALLOWED_SOURCES",
    "FLAT_BEAD_TYPED_EDGES",
    "FLAT_BEAD_SAVED_VIEWS",
    "swarms_only_after_bead_routing_for_execution_or_verification",
    "api",
    "blocks",
    "duplicates",
    "depends_on",
    "evidence_for",
    "follow_up_of",
    "Customer evidence",
    "Ready work",
    "Needs human",
    "TRL proof",
    "buildReadyWorkSnapshot",
    "buildMemoryPromotionEvidence",
    "buildRegionRunReport",
    "same_customer_and_external_ref_is_equivalent",
    "beads_are_flat_nodes",
    "swarm_per_intake_channel",
    "losslessCancellationClaimAllowed",
  ].forEach((needle) => {
    assert.match(adaptation, new RegExp(needle), `persona adaptation helper missing ${needle}`);
  });
  assert.match(generator, /persona-assistant-adaptation\.mjs/);

  assert.match(files, /Persona assistant operating contract/);
  assert.match(files, /Layered context cache/);
  assert.match(files, /Flat task envelope intake/);
  assert.match(files, /company_os\.task_envelope\.v1/);
  assert.match(files, /sourceRef/);
  assert.match(files, /dedupeKeys/);
  assert.match(files, /API event/);
  assert.match(files, /adapter -> TaskEnvelope/);
  assert.match(files, /equivalence resolver/);
  assert.match(files, /bead router/);
  assert.match(files, /Swarms only after routing/);
  assert.match(files, /typed edges/);
  assert.match(files, /blocks/);
  assert.match(files, /duplicates/);
  assert.match(files, /depends_on/);
  assert.match(files, /evidence_for/);
  assert.match(files, /follow_up_of/);
  assert.match(files, /Customer evidence/);
  assert.match(files, /Ready work/);
  assert.match(files, /Needs human/);
  assert.match(files, /TRL proof/);
  assert.match(files, /routing rules/);
  assert.match(files, /project assignment/);
  assert.match(files, /customer assignment/);
  assert.match(files, /intent assignment/);
  assert.match(files, /One ledger, one graph, many views/);
  assert.match(files, /Beads stay flat/);
  assert.match(files, /Graph equivalence handles duplicates/);
  assert.match(files, /Three-layer orchestrator/);
  assert.match(files, /Mechanism Manager/);
  assert.match(files, /PRD -> RFC -> Epics -> Tasks -> AC & Edge Cases/);
  assert.match(files, /Tool Builder \/ Tool User \/ Verifier/);
  assert.match(files, /bead_registry_snapshot\.json/);
  assert.match(files, /dag_plan\.json/);
  assert.match(files, /worker_outcome_report\.json/);
  assert.match(files, /Always resident/);
  assert.match(files, /Curated on demand/);
  assert.match(files, /Raw substrate/);
  assert.match(files, /one powerful execute\/dispatch plan/);
  assert.match(files, /Durable memory, highest-leverage triage, lossless cancellation/);
  assert.match(onboarding, /data-testid="agentchat-flat-bead-routing"/);
  assert.match(onboarding, /TaskEnvelope intake/);
  assert.match(onboarding, /agentchat\.operator/);
  assert.match(onboarding, /project_hint/);
  assert.match(onboarding, /dedupeKeys/);
  assert.match(onboarding, /equivalence resolver/);
  assert.match(onboarding, /bead router/);
  assert.match(onboarding, /beads stay flat/);
  assert.match(onboarding, /hierarchy lives in tags, typed edges, filters, and saved views/);
  assert.match(onboarding, /Subagents/);
  assert.match(onboarding, /Background processes/);
  assert.match(docs, /faithful compression of its task distribution/);
  assert.match(docs, /Flat Task Envelope Intake/);
  assert.match(docs, /type TaskEnvelope/);
  assert.match(docs, /"api"/);
  assert.match(
    docs,
    /adapter -> TaskEnvelope -> equivalence resolver -> bead router -> Swarms only after routing/,
  );
  assert.match(docs, /`blocks`, `duplicates`, `depends_on`, `evidence_for`, and\s+`follow_up_of`/);
  assert.match(docs, /`Customer evidence`, `Ready work`, `Needs human`,\s+and `TRL proof`/);
  assert.match(docs, /Routing rules assign project, customer, and intent/);
  assert.match(docs, /one ledger, one graph, and\s+many views/);
  assert.match(docs, /Beads stay flat/);
  assert.match(docs, /Swarms are reserved for execution and verification/);
  assert.match(docs, /Three-Layer Orchestrator Methodology/);
  assert.match(docs, /L1 Mechanism Manager/);
  assert.match(docs, /PRD -> RFC -> Epics -> Tasks -> AC & Edge Cases/);
  assert.match(docs, /Tool Builder \/ Tool User \/ Verifier/);
  assert.match(docs, /worker run\s+without evidence is an incomplete run/);
  assert.match(docs, /L1 always resident/);
  assert.match(docs, /L2 curated on demand/);
  assert.match(docs, /L3 raw substrate/);
  assert.match(docs, /one powerful `execute` \/ `dispatch_plan`/);
  assert.match(docs, /Claims Blocked Without Evidence/);
  assert.match(docs, /Dependency-Backed Adaptation/);
  assert.match(docs, /sidecar_dependency_status\.json/);
  assert.match(docs, /Do not claim real upstream sidecar operation/);
  assert.match(
    dependencyDoc,
    /Company OS should not permanently reimplement the external sidecars/,
  );
  assert.match(dependencyDoc, /Replace local ready-work snapshots with `br ready --json`/);
  assert.match(dependencyDoc, /Install or sidecar `cass_memory_system`/);
  assert.match(dependencyDoc, /asupersync-runtime/);
  // The upstream crate is a pinned-nightly candidate, never an implicit default.
  assert.match(dependencyDoc, /nightly/);
  assert.match(dependencyDoc, /Company OS uses owned-region structured execution by default/);
  assert.match(manifest, /AI_PERSONA_ASSISTANT_OPERATING_CONTRACT\.md/);
  assert.match(trlPack, /generate-persona-evidence-pack\.mjs/);
  assert.match(trlPack, /unavailable_reason/);
});

test("workspace files opens documents with inline Extend-style viewers", () => {
  const filesPanel = read("web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx");
  const fileSystem = read("web/company-console/app/components/ui/file-system.tsx");

  assert.match(filesPanel, /import \{ PDFViewer \}/, "workspace files must import the PDF viewer");
  assert.match(
    filesPanel,
    /import \{ DocxViewerPreview \}/,
    "workspace files must import the DOCX viewer",
  );
  assert.match(
    filesPanel,
    /selectedRawUrl/,
    "workspace files must derive a raw file URL for inline previews",
  );
  assert.match(
    filesPanel,
    /workspace\/file\/raw/,
    "inline previews must use the raw workspace file endpoint",
  );
  assert.match(
    filesPanel,
    /isPdfLike\(fileData\?\.mime_type, selectedPath\)/,
    "PDF files must route to the inline viewer",
  );
  assert.match(
    filesPanel,
    /<PDFViewer[\s\S]*file=\{selectedRawUrl\}/,
    "PDF preview must mount PDFViewer",
  );
  assert.match(
    filesPanel,
    /<DocxViewerPreview[\s\S]*src=\{selectedRawUrl\}/,
    "DOCX preview must mount DocxViewerPreview",
  );
  assert.match(
    filesPanel,
    /isWorkbookLike\(fileData\?\.mime_type, selectedPath\)/,
    "workbooks must route to an in-interface review state",
  );
  assert.match(filesPanel, /Open raw file/, "workbooks must still open from the raw workspace URL");
  assert.match(
    filesPanel,
    /WASM package is bundle-safe in dev/,
    "workbook fallback must explain why the rich viewer is gated",
  );
  assert.match(
    filesPanel,
    /src=\{selectedRawUrl\}/,
    "image previews should load from raw URLs instead of base64-only file reads",
  );
  assert.match(
    fileSystem,
    /setOpenedFile\(\{ file, kind, url \}\)/,
    "FileSystemBlock direct open must still use viewer dialogs",
  );
});

test("coding-agent primitives are exposed as Company OS tool contracts", () => {
  const primitives = read("src/company_os/coding_primitives.rs");
  const tools = read("src/tools/coding_primitives_tools.rs");
  const registry = read("src/tools/mod.rs");
  const registryTests = read("src/tools/registry.rs");

  [
    "company_os.uri_resolution.v1",
    "company_os.lsp_bridge_request.v1",
    "company_os.dap_bridge_request.v1",
    "company_os.worktree_swarm_plan.v1",
    "company_os.preview_edit.v1",
    "company_os.memory_checkpoint_action.v1",
    "task://",
    "run://",
    "trace://",
    "evidence://",
    "skill://",
    "customer://",
    "conflict://",
    "flat_bead_routes_first",
    "swarms_spawn_only_for_execution_or_verification",
  ].forEach((needle) => {
    assert.match(
      primitives,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `primitive missing ${needle}`,
    );
  });

  [
    "company_uri_resolve",
    "lsp_bridge_request",
    "dap_bridge_request",
    "worktree_swarm_plan",
    "edit_preview_create",
    "edit_resolve_apply",
    "memory_checkpoint_action",
  ].forEach((needle) => {
    assert.match(
      tools,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `tool contract missing ${needle}`,
    );
    assert.match(
      registry,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `registry missing ${needle}`,
    );
    assert.match(
      registryTests,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `registry test missing ${needle}`,
    );
  });

  [
    "company_os.live_process_manager.v1",
    "env_bridge_command",
    "known_lsp_command",
    "known_dap_command",
    "start_managed_process",
    "status_managed_process",
    "stop_managed_process",
    "expected_sha256",
    "stale edit anchor",
    "preview_only_until_edit_resolve_apply_receives_matching_expected_sha256",
  ].forEach((needle) => {
    assert.match(
      tools,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `tool contract missing ${needle}`,
    );
  });
});

test("external research and OCR adapters are Company OS governed tools", () => {
  const tools = read("src/tools/company_os_tools.rs");
  const mod = read("src/tools/mod.rs");
  const _registry = read("src/tools/registry.rs");
  const docs = read("docs/company-os/EXTERNAL_RESEARCH_AND_OCR_ADAPTERS.md");

  [
    "company_wideband_search",
    "CompanyWidebandSearchTool",
    "company_os.external_research.wideband.v1",
    "HSM_WIDEBAND_BIN",
    "wideband_mode",
    "caller_must_sanitize_company_private_context",
    "company_ocr_extract",
    "CompanyOcrExtractTool",
    "company_os.document_intelligence.franken_ocr.v1",
    "HSM_FOCR_BIN",
    "sandbox_preferred",
    "allow_external_path",
    "extract_figures requires output_path",
  ].forEach((needle) =>
    assert.match(
      tools,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `tool missing ${needle}`,
    ),
  );

  [
    "CompanyWidebandSearchTool::new()",
    "CompanyOcrExtractTool::new()",
    "CompanyWidebandSearchTool",
    "CompanyOcrExtractTool",
  ].forEach((needle) =>
    assert.match(
      mod,
      new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
      `tool export/register missing ${needle}`,
    ),
  );

  assert.match(mod, /company_wideband_search[\s\S]*network_request/);
  assert.match(mod, /company_ocr_extract[\s\S]*code_execution/);
  assert.match(docs, /Wideband/);
  assert.match(docs, /Franken OCR/);
  assert.match(docs, /SearXNG/);
  assert.match(docs, /focr pull/);
});

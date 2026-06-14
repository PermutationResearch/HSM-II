import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const REPO = resolve(ROOT, "..", "..");

function read(path) {
  return readFileSync(resolve(REPO, path), "utf8");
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
    assert.match(browserHarness, new RegExp(`\\b${testId}\\b`), `browser harness missing ${testId}`);
  });

  assert.match(component, /data-testid=\{`model-choice-\$\{id\}`\}/, "model choice test ids must be stable");
  ["openrouter", "ollama", "ui-only"].forEach((id) => {
    assert.match(component, new RegExp(`["']${id}["']`), `model choice missing ${id}`);
    assert.match(browserHarness, new RegExp(`\\bmodel-choice-${id}\\b`), `browser harness missing model-choice-${id}`);
  });

  assert.match(component, /forceWorkerDispatch:\s*true/, "proof demo must route worker-first");
  assert.match(
    read("web/company-console/app/lib/agent-chat-stream-server.ts"),
    /forceWorkerDispatch:\s*forceWorkerDispatch === true/,
    "stream worker dispatch must preserve forceWorkerDispatch into the canonical turn plan",
  );
  const agentServer = read("web/company-console/app/lib/agent-chat-server.ts");
  assert.match(
    agentServer,
    /const effectiveForceWorkerDispatch =\s*forceWorkerDispatch \|\| externalSystem\.startsWith\(["']worker-dispatch["']\)/,
    "explicit worker-dispatch runs must force full worker dispatch even when the browser omits the flag",
  );
  assert.match(
    agentServer,
    /forceWorkerDispatch:\s*effectiveForceWorkerDispatch/,
    "dispatchSkillToWorker must pass effective forced dispatch into the canonical turn plan",
  );
  assert.match(
    agentServer,
    /const shouldFallbackAfterNoEvidence =[\s\S]*turnPlan\.lane !== ["']chat["']/,
    "canonical worker runs without tool evidence must fall back to direct execute-worker even if canonical /run reports ok",
  );
  assert.match(
    agentServer,
    /turnPlan = withFallback\(turnPlan, ["']canonical_run_incomplete["']\)/,
    "no-evidence canonical worker fallback must preserve an explicit fallback reason",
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

  assert.match(queries, /Object\.assign\(new Error\(message\), \{ health \}\)/, "health query must preserve diagnostic body on errors");
  assert.match(shell, /healthLabel/, "workspace shell must render typed health label");
  assert.doesNotMatch(shell, /API health failed/, "workspace shell should not collapse all failures into generic API health copy");
});

test("agent chat exposes explicit completion outcome states", () => {
  const server = read("web/company-console/app/lib/agent-chat-server.ts");
  const outcomeModule = read("web/company-console/app/lib/agent-chat-outcome.ts");
  const jsonRoute = read("web/company-console/app/api/agent-chat-reply/route.ts");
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
  assert.match(jsonRoute, /outcome:\s*classifyAgentChatOutcome\(result\)/, "JSON route must classify worker results");
  assert.match(streamServer, /outcome:\s*classifyAgentChatOutcome\(result\)/, "stream route must classify worker results");
  assert.match(endpointGate, /worker handoff must not be execution verified/, "endpoint gate must reject verified pending handoffs");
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

test("Starter and beginner routes keep Lab behind Power/System surfaces", () => {
  const startPage = read("web/company-console/app/workspace/start/page.tsx");
  const onboarding = read("web/company-console/app/components/workspace/FirstRunOnboarding.tsx");
  const shell = read("web/company-console/app/components/console/ConsoleAppShell.tsx");
  const primaryNav = shell.slice(
    shell.indexOf("const WORKSPACE_NAV_PRIMARY"),
    shell.indexOf("const WORKSPACE_NAV_MORE"),
  );

  [startPage, onboarding, primaryNav].forEach((source, index) => {
    for (const term of ["Lab", "GEPA", "RLM", "runtime mesh", "trace router", "frontier"]) {
      assert.equal(source.includes(term), false, `beginner source ${index} leaked ${term}`);
    }
  });

  assert.match(shell, /hydratedPowerNav\.length > 0/, "Lab navigation must be hydrated and opt-in gated");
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

  ["snapshots", "promotionExperiments", "gepa", "dynamicWorkflows", "runtimeMesh"].forEach((feature) => {
    assert.match(metadata, new RegExp(`feature:\\s*["']${feature}["']`), `missing lane for ${feature}`);
  });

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
  const credentials = read("web/company-console/app/components/workspace/CompanyCredentialsPanel.tsx");
  const routines = read("web/company-console/app/components/workspace/RoutineEnginePanel.tsx");
  const agentLoops = read("web/company-console/app/lib/agent-loop-routines.ts");
  const notifications = read("web/company-console/app/components/workspace/NotificationConnectorsPanel.tsx");
  const sync = read("web/company-console/app/components/workspace/SyncActivationPanel.tsx");
  const plugin = read("web/company-console/app/components/workspace/PluginConnectorConfigPanel.tsx");
  const secrets = read("web/company-console/app/components/workspace/SecretBindingPicker.tsx");

  assert.match(credentials, /OAuthConnectorDrawer/);
  assert.match(credentials, /Connect via Google/);
  assert.match(credentials, /connect-url/);
  assert.match(credentials, /executor\/sync/);

  ["create_task", "send_notification", "run_worker", "sync_connector"].forEach((action) => {
    assert.match(routines, new RegExp(action), `routine action missing ${action}`);
  });
  assert.match(routines, /Persist revision/);
  assert.match(routines, /Run history/);
  assert.match(routines, /agentLoopRoutineTemplates/);
  assert.match(agentLoops, /compileAgentLoopWorkflow/);
  assert.match(agentLoops, /company_os\.company_workflow_plan\.v1/);
  assert.match(agentLoops, /company_workflow_plan/);
  ["Idea -> PRD", "PRD -> Execution", "Execution -> AI Self Verification", "Repeat"].forEach((loop) => {
    assert.match(agentLoops, new RegExp(loop.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), `agent loop routine missing ${loop}`);
  });
  ["business_daily_09_00", "business_daily_10_00", "business_hourly", "business_daily_16_00"].forEach((schedule) => {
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
  const primaryNav = shell.slice(
    shell.indexOf("const WORKSPACE_NAV_PRIMARY"),
    shell.indexOf("const WORKSPACE_NAV_MORE"),
  );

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
  assert.match(primaryNav, /\/workspace\/files/);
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
  const runtimeBadge = read("web/company-console/app/components/console/AgentChatRuntimeBadge.tsx");
  const trlPack = read("docs/pitch/TRL_EVIDENCE_PACK.md");
  const dependencyDoc = read("docs/company-os/PERSONA_SIDECAR_DEPENDENCY_INTEGRATION.md");

  [
    "beads_rust",
    "beads_viewer",
    "cass_memory_system",
    "asupersync",
  ].forEach((source) => {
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
    assert.match(readiness, new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), `readiness missing ${needle}`);
  });

  [
    "task_envelope",
    "equivalence_report",
    "bead_routing_decision",
    "ready_work_snapshot",
    "context_cache_snapshot",
    "run_evidence",
    "memory_promotion_evidence",
    "region_run_report",
    "sidecar_dependency_status",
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
    "source: \"cass\"",
    "cass is installed but health/status/capabilities/search did not all succeed",
    "asupersync",
    "br is installed but this repo has no .beads workspace yet",
    "cm executable not found",
    "cass executable not found",
    "stale_warning",
    "try_trait_v2 feature gates",
    "ready_available",
    "robot_triage_available",
  ].forEach((needle) => {
    assert.match(sidecarDependencies, new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")), `sidecar dependency check missing ${needle}`);
  });
  assert.match(sidecarDependencies, /\.filter\(\(dependency\) => dependency\.source !== "asupersync"\)/);
  assert.match(generator, /source: brReadyTasks\.length > 0 \? "beads_rust\.br_ready" : "local_endpoint_report"/);
  assert.match(generator, /beadsViewerNext/);
  assert.match(generator, /beadsViewerTriage/);
  assert.match(runtime, /readSidecarRuntimeSnapshot/);
  assert.match(runtime, /company-os-persona-sidecar-dependencies\.mjs/);
  assert.match(runtime, /sidecars: readSidecarRuntimeSnapshot\(\)/);
  assert.match(onboarding, /runtimeDependencySummary/);
  assert.match(onboarding, /cm:/);
  assert.match(onboarding, /cass:/);
  assert.match(onboarding, /asupersync:/);
  assert.match(runtimeBadge, /br:\$\{brReady \? "ready" : "blocked"\}/);
  assert.match(runtimeBadge, /bd:\$\{bdReady \? "ready" : "missing"\}/);
  assert.match(runtimeBadge, /bv:/);
  assert.match(runtimeBadge, /cm:/);
  assert.match(runtimeBadge, /cass:/);
  assert.match(runtimeBadge, /asupersync:/);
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
  assert.match(docs, /adapter -> TaskEnvelope -> equivalence resolver -> bead router -> Swarms only after routing/);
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
  assert.match(dependencyDoc, /Company OS should not permanently reimplement the external sidecars/);
  assert.match(dependencyDoc, /Replace local ready-work snapshots with `br ready --json`/);
  assert.match(dependencyDoc, /Install or sidecar `cass_memory_system`/);
  assert.match(dependencyDoc, /asupersync-runtime/);
  assert.match(dependencyDoc, /try_trait_v2/);
  assert.match(manifest, /AI_PERSONA_ASSISTANT_OPERATING_CONTRACT\.md/);
  assert.match(trlPack, /generate-persona-evidence-pack\.mjs/);
  assert.match(trlPack, /unavailable_reason/);
});

test("workspace files opens documents with inline Extend-style viewers", () => {
  const filesPanel = read("web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx");
  const fileSystem = read("web/company-console/app/components/ui/file-system.tsx");

  assert.match(filesPanel, /import \{ PDFViewer \}/, "workspace files must import the PDF viewer");
  assert.match(filesPanel, /import \{ DocxViewerPreview \}/, "workspace files must import the DOCX viewer");
  assert.match(filesPanel, /selectedRawUrl/, "workspace files must derive a raw file URL for inline previews");
  assert.match(filesPanel, /workspace\/file\/raw/, "inline previews must use the raw workspace file endpoint");
  assert.match(filesPanel, /isPdfLike\(fileData\?\.mime_type, selectedPath\)/, "PDF files must route to the inline viewer");
  assert.match(filesPanel, /<PDFViewer[\s\S]*file=\{selectedRawUrl\}/, "PDF preview must mount PDFViewer");
  assert.match(filesPanel, /<DocxViewerPreview[\s\S]*src=\{selectedRawUrl\}/, "DOCX preview must mount DocxViewerPreview");
  assert.match(filesPanel, /isWorkbookLike\(fileData\?\.mime_type, selectedPath\)/, "workbooks must route to an in-interface review state");
  assert.match(filesPanel, /Open raw file/, "workbooks must still open from the raw workspace URL");
  assert.match(filesPanel, /WASM package is bundle-safe in dev/, "workbook fallback must explain why the rich viewer is gated");
  assert.match(filesPanel, /src=\{selectedRawUrl\}/, "image previews should load from raw URLs instead of base64-only file reads");
  assert.match(fileSystem, /setOpenedFile\(\{ file, kind, url \}\)/, "FileSystemBlock direct open must still use viewer dialogs");
});

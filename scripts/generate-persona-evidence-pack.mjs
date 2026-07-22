#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import {
  buildMemoryPromotionEvidence,
  buildReadyWorkSnapshot,
  buildRegionRunReport,
  normalizeTaskEnvelope,
  resolveEnvelopeEquivalence,
  routeFlatBead,
} from "../web/company-console/app/lib/persona-assistant-adaptation.mjs";
import { collectPersonaSidecarDependencyStatus } from "./company-os-persona-sidecar-dependencies.mjs";
import { collectCassMemoryPromotionEvidence } from "./company-os-cass-memory-promotion.mjs";

const root = resolve(import.meta.dirname, "..");
const stamp = new Date().toISOString().replace(/[:.]/g, "-");
const outDir = resolve(process.env.HSM_EVIDENCE_PACK_DIR || join(root, "runs", "evidence-packs", stamp));
const webBase = (process.env.HSM_COMPANY_CONSOLE_URL || "http://127.0.0.1:3050").replace(/\/+$/, "");
const reportPath = process.env.HSM_E2E_REPORT_PATH || "";

const REQUIRED_SECTIONS = [
  "task_ledger",
  "task_envelope",
  "equivalence_report",
  "bead_routing_decision",
  "context_cache_snapshot",
  "run_evidence",
  "memory_promotion_evidence",
  "region_run_report",
  "sidecar_dependency_status",
];

function unavailable(reason) {
  return { available: false, unavailable_reason: reason };
}

function normalizeOutcome(outcome) {
  if (outcome === "verified_completion") return "verified_worker_completion";
  if (outcome === "worker_dispatch" || outcome === "worker_handoff_running") return "worker_handoff_pending";
  if (outcome === "direct_conversational") return "final_answer";
  return outcome ?? null;
}

async function fetchJson(path) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 2500);
  try {
    const res = await fetch(`${webBase}${path}`, { signal: controller.signal });
    const text = await res.text();
    try {
      return JSON.parse(text);
    } catch {
      return { error: "non_json_response", status: res.status, body_preview: text.slice(0, 500) };
    }
  } catch (error) {
    return unavailable(error instanceof Error ? error.message : String(error));
  } finally {
    clearTimeout(timer);
  }
}

async function readJsonIfPresent(path) {
  if (!path) return null;
  try {
    return JSON.parse(await readFile(path, "utf8"));
  } catch {
    return null;
  }
}

async function readTaskLedgerJsonl() {
  const sourcePath = join(root, ".beads", "issues.jsonl");
  try {
    const jsonl = await readFile(sourcePath, "utf8");
    return jsonl.trim() ? jsonl : "";
  } catch (error) {
    return `${JSON.stringify({
      schema: "company_os.task_ledger_unavailable.v1",
      source: "beads_rust.issues_jsonl",
      path: ".beads/issues.jsonl",
      available: false,
      unavailable_reason: error instanceof Error ? error.message : String(error),
    })}\n`;
  }
}

// Best-effort export of beads_viewer graph + agent-brief artifacts into the
// pack. bv writes files directly to the target paths; a missing bv binary or a
// failed export is recorded as unavailable_reason instead of a claim.
function exportBeadsViewerArtifacts(targetDir) {
  const bvProbe = spawnSync("which", ["bv"], { cwd: root, encoding: "utf8" });
  if (bvProbe.status !== 0) {
    return { available: false, unavailable_reason: "bv executable not found on PATH.", artifacts: [] };
  }
  const graphPath = join(targetDir, "beads-graph.json");
  const briefDir = join(targetDir, "agent-brief");
  const runs = [
    { key: "graph", args: ["-export-graph", graphPath, "-graph-format", "json"], path: graphPath },
    { key: "agent_brief", args: ["-agent-brief", briefDir], path: briefDir },
  ];
  const artifacts = runs.map((entry) => {
    const result = spawnSync("bv", entry.args, { cwd: root, encoding: "utf8", maxBuffer: 1024 * 1024 * 8 });
    return {
      key: entry.key,
      command: `bv ${entry.args.join(" ")}`,
      ok: result.status === 0,
      path: result.status === 0 ? entry.path : null,
      unavailable_reason: result.status === 0 ? null : (result.stderr || "bv export failed").trim().slice(0, 500),
    };
  });
  return {
    available: artifacts.every((artifact) => artifact.ok),
    unavailable_reason: artifacts.every((artifact) => artifact.ok)
      ? null
      : "One or more bv exports failed; see per-artifact unavailable_reason.",
    artifacts,
  };
}

function buildPersonaEvidencePack({ health, runtime, endpointReport }) {
  const reply = endpointReport?.reply ?? {};
  const stream = endpointReport?.stream ?? {};
  const companyId = endpointReport?.company_id ?? null;
  const taskId = endpointReport?.task_id ?? null;
  const runId = reply.run_id ?? null;
  const outcome = normalizeOutcome(
    stream.done_payload_outcome ?? stream.done_outcome ?? reply.payload_outcome ?? reply.outcome ?? null,
  );
  const taskEnvelope = normalizeTaskEnvelope({
    source: "manual",
    sourceRef: taskId,
    intent: "agentchat.operator",
    priority: "normal",
    customerHint: companyId,
    evidenceRefs: ["health.json", "runtime.json", "demo-task.ndjson", "trace.jsonl"],
    tags: ["agentchat", "trl-evidence"],
  });
  const equivalenceReport = resolveEnvelopeEquivalence(
    taskEnvelope,
    endpointReport?.equivalence_candidates ?? endpointReport?.equivalenceCandidates ?? [],
  );
  const beadRoutingDecision = routeFlatBead(taskEnvelope, equivalenceReport);
  const sidecarDependencyStatus = collectPersonaSidecarDependencyStatus();
  const brDependency = sidecarDependencyStatus.dependencies.find((dependency) => dependency.source === "beads_rust");
  const bvDependency = sidecarDependencyStatus.dependencies.find((dependency) => dependency.source === "beads_viewer");
  const brInfo = brDependency?.info ?? {};
  const taskLedger = {
    schema: "company_os.task_ledger_ref.v1",
    source: "beads_rust.issues_jsonl",
    artifact: "task_ledger.jsonl",
    path: ".beads/issues.jsonl",
    available: brDependency?.workspace_initialized === true && typeof brInfo.jsonl_path === "string",
    issue_count: Number.isFinite(brInfo.issue_count) ? brInfo.issue_count : null,
    jsonl_size: Number.isFinite(brInfo.jsonl_size) ? brInfo.jsonl_size : null,
    unavailable_reason:
      brDependency?.workspace_initialized === true && typeof brInfo.jsonl_path === "string"
        ? null
        : brDependency?.unavailable_reason ?? "beads_rust did not report an initialized .beads/issues.jsonl ledger.",
  };
  const brReadyTasks = Array.isArray(brDependency?.ready)
    ? brDependency.ready.map((task) => ({
        id: task.id,
        title: task.title,
        state: task.status,
        priority: Number(task.priority) <= 1 ? "high" : Number(task.priority) === 2 ? "normal" : "low",
        evidenceRefs: [".beads/issues.jsonl"],
      }))
    : [];
  const fallbackReadyTasks = taskId
    ? [
        {
          id: taskId,
          title: "AgentChat operator proof run",
          state: outcome === "verified_worker_completion" ? "verified" : "open",
          priority: "normal",
          evidenceRefs: ["demo-task.ndjson"],
        },
      ]
    : [];
  const readyWorkSnapshot = {
    ...buildReadyWorkSnapshot(brReadyTasks.length > 0 ? brReadyTasks : fallbackReadyTasks),
    source: brReadyTasks.length > 0 ? "beads_rust.br_ready" : "local_endpoint_report",
    beadsViewerNext: bvDependency?.robot_next_available ? bvDependency.robot_next : null,
    beadsViewerTriage: bvDependency?.robot_triage_available ? bvDependency.robot_triage : null,
    beadsViewerPlan: bvDependency?.robot_plan_available ? bvDependency.robot_plan : null,
  };
  const memoryPromotionCandidate =
    endpointReport?.memory_promotion_candidate ?? endpointReport?.memoryPromotionCandidate ?? {};
  const memoryPromotionEvidence = {
    ...buildMemoryPromotionEvidence(memoryPromotionCandidate),
    // Back the proposed-rule evidence with the real cass_memory_system (cm)
    // command contract instead of leaving it as a synthetic candidate only.
    cass_memory_contract: collectCassMemoryPromotionEvidence({
      query: `Company OS persona memory promotion: ${taskEnvelope.intent ?? "agentchat"}`,
      candidateRule: memoryPromotionCandidate.rule ?? memoryPromotionCandidate.summary ?? null,
    }),
  };
  const regionRunReport = buildRegionRunReport({
    parentRunId: runId,
    regionId: reply.region_id ?? stream.done_region_id ?? null,
    childWork: reply.child_work ?? reply.worker_child_work ?? stream.child_work ?? [],
    cancellation: reply.cancellation ?? stream.cancellation ?? {},
    rollbackEvidence: reply.rollback_evidence ?? stream.rollback_evidence ?? [],
  });

  return {
    schema: "company_os.persona_evidence_pack.v1",
    generated_at: new Date().toISOString(),
    source_report: reportPath || null,
    required_sections: REQUIRED_SECTIONS,
    task_ledger: taskLedger,
    task_envelope: taskEnvelope,
    equivalence_report: equivalenceReport,
    bead_routing_decision: {
      available: Boolean(taskId),
      ...beadRoutingDecision,
      unavailable_reason: taskId ? null : "No task id found in endpoint report.",
    },
    ready_work_snapshot: readyWorkSnapshot,
    context_cache_snapshot: {
      l1: "Evidence policy, tool discipline, health/runtime provider state.",
      l2: endpointReport ? "Endpoint report and run/task identifiers." : null,
      l3: "Raw NDJSON/trace files when attached.",
      runtime_provider: runtime?.chat?.provider ?? runtime?.worker?.primary_provider ?? null,
      runtime_model: runtime?.chat?.model ?? runtime?.worker?.default_llm_model ?? null,
      health,
    },
    run_evidence: {
      run_id: runId,
      company_id: companyId,
      task_id: taskId,
      outcome,
      execution_mode: stream.done_execution_mode ?? reply.execution_mode ?? null,
      execution_verified: stream.done_execution_verified ?? reply.execution_verified ?? false,
      worker_evidence: reply.worker_evidence ?? null,
      event_count: stream.event_count ?? null,
      files_touched: [],
      citations: [],
      verifier_verdict: stream.done_execution_verified === true ? "verified_by_endpoint_gate" : "not_verified",
    },
    memory_promotion_evidence: memoryPromotionEvidence,
    region_run_report: regionRunReport,
    sidecar_dependency_status: sidecarDependencyStatus,
  };
}

async function main() {
  await mkdir(outDir, { recursive: true });
  const [health, runtime, endpointReport] = await Promise.all([
    fetchJson("/api/company/health"),
    fetchJson("/api/agent-chat-runtime"),
    readJsonIfPresent(reportPath),
  ]);
  const pack = buildPersonaEvidencePack({ health, runtime, endpointReport });
  const taskLedgerJsonl = await readTaskLedgerJsonl();

  await writeFile(join(outDir, "health.json"), `${JSON.stringify(health, null, 2)}\n`);
  await writeFile(join(outDir, "runtime.json"), `${JSON.stringify(runtime, null, 2)}\n`);
  await writeFile(join(outDir, "persona-evidence-pack.json"), `${JSON.stringify(pack, null, 2)}\n`);
  await writeFile(join(outDir, "task_ledger.jsonl"), taskLedgerJsonl.endsWith("\n") ? taskLedgerJsonl : `${taskLedgerJsonl}\n`);
  await writeFile(join(outDir, "task_envelope.json"), `${JSON.stringify(pack.task_envelope, null, 2)}\n`);
  await writeFile(join(outDir, "equivalence_report.json"), `${JSON.stringify(pack.equivalence_report, null, 2)}\n`);
  await writeFile(join(outDir, "bead_routing_decision.json"), `${JSON.stringify(pack.bead_routing_decision, null, 2)}\n`);
  await writeFile(join(outDir, "ready_work_snapshot.json"), `${JSON.stringify(pack.ready_work_snapshot, null, 2)}\n`);
  await writeFile(join(outDir, "context_cache_snapshot.json"), `${JSON.stringify(pack.context_cache_snapshot, null, 2)}\n`);
  await writeFile(join(outDir, "run_evidence.json"), `${JSON.stringify(pack.run_evidence, null, 2)}\n`);
  await writeFile(join(outDir, "memory_promotion_evidence.json"), `${JSON.stringify(pack.memory_promotion_evidence, null, 2)}\n`);
  await writeFile(join(outDir, "region_run_report.json"), `${JSON.stringify(pack.region_run_report, null, 2)}\n`);
  await writeFile(join(outDir, "sidecar_dependency_status.json"), `${JSON.stringify(pack.sidecar_dependency_status, null, 2)}\n`);
  await writeFile(join(outDir, "demo-task.ndjson"), endpointReport ? `${JSON.stringify(endpointReport)}\n` : "");
  await writeFile(join(outDir, "trace.jsonl"), "");
  const beadsViewerExports = exportBeadsViewerArtifacts(outDir);
  await writeFile(join(outDir, "beads-viewer-exports.json"), `${JSON.stringify(beadsViewerExports, null, 2)}\n`);
  const metrics = {
    schema: "company_os.persona_evidence_pack_metrics.v1",
    generated_at: pack.generated_at,
    runtime_provider: pack.context_cache_snapshot.runtime_provider ?? null,
    runtime_model: pack.context_cache_snapshot.runtime_model ?? null,
    outcome: pack.run_evidence.outcome ?? null,
    execution_verified: pack.run_evidence.execution_verified === true,
    event_count: pack.run_evidence.event_count ?? null,
    all_required_sidecars_ready: pack.sidecar_dependency_status?.all_required_ready === true,
    required_sections_present: REQUIRED_SECTIONS.every((section) => pack[section] != null),
  };
  await writeFile(join(outDir, "metrics.json"), `${JSON.stringify(metrics, null, 2)}\n`);
  await writeFile(
    join(outDir, "metrics.md"),
    [
      "# Evidence Pack Metrics",
      "",
      `- Generated at: ${pack.generated_at}`,
      `- Runtime provider: ${pack.context_cache_snapshot.runtime_provider ?? "unavailable"}`,
      `- Runtime model: ${pack.context_cache_snapshot.runtime_model ?? "unavailable"}`,
      `- Outcome: ${pack.run_evidence.outcome ?? "unavailable"}`,
      `- Execution verified: ${pack.run_evidence.execution_verified === true ? "yes" : "no"}`,
      `- Event count: ${pack.run_evidence.event_count ?? "unavailable"}`,
      "",
    ].join("\n"),
  );
  await writeFile(
    join(outDir, "README.md"),
    [
      "# Company OS Persona Evidence Pack",
      "",
      "This folder is generated by `node scripts/generate-persona-evidence-pack.mjs`.",
      "Missing live inputs are represented as `unavailable_reason` fields instead of upgraded into readiness claims.",
      "",
      "## Core Files",
      "",
      "- `persona-evidence-pack.json` - complete structured evidence bundle.",
      "- `task_envelope.json`, `equivalence_report.json`, `bead_routing_decision.json` - flat-beads intake/routing proof.",
      "- `context_cache_snapshot.json`, `run_evidence.json`, `trace.jsonl` - AgentChat runtime proof inputs.",
      "- `sidecar_dependency_status.json` - br/bd/bv/cm/cass/asupersync runtime status.",
      "- `metrics.json` and `metrics.md` - compact review summary.",
      "",
    ].join("\n"),
  );
  console.log(`Wrote persona evidence pack: ${outDir}`);
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
});

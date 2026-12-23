#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

import { DependencyDag } from "./lib/dependency-dag.mjs";

const SCHEMA = "hsm.operator.decision-envelope.v1";
const ADMISSION_SCHEMA = "company_os.admission_control.v1";
const brBase = ["--no-auto-flush", "--no-auto-import"];

function run(command, args) {
  return execFileSync(command, args, {
    cwd: process.cwd(),
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  }).trim();
}

function runJson(command, args) {
  return JSON.parse(run(command, args));
}

function rows(value) {
  if (Array.isArray(value)) return value;
  return value?.issues ?? value?.items ?? [];
}

function parseGateEnvelope(value) {
  const results = value?.results ?? [];
  const failed = results.filter((result) => result.passed === false);
  const passed = results.filter((result) => result.passed === true);
  return {
    status: failed.length ? "failing" : results.length ? "passing" : "not_recorded",
    passed: passed.length,
    failed: failed.length,
    total: results.length,
    results: results.map((result) => ({
      gate: result.gate,
      provider: result.provider,
      passed: result.passed,
      note: result.note,
    })),
    gatedTransitions: value?.gated_transitions ?? [],
  };
}

function detailFields(detail) {
  return Object.fromEntries(
    String(detail ?? "")
      .split(";")
      .map((part) =>
        part
          .trim()
          .split("=")
          .map((value) => value.trim()),
      )
      .filter(([key, value]) => key && value),
  );
}

function numericField(value) {
  if (value == null || value === "" || value === "unavailable") return null;
  const number = Number(value);
  return Number.isFinite(number) ? number : null;
}

function capacityProjection(recommendation) {
  if (!recommendation) {
    return {
      status: "unavailable",
      reason: "No current Flywheel recommendation exposes an admitted agent/capacity snapshot.",
    };
  }
  const components = new Map(
    (recommendation.score_components ?? []).map((component) => [component.name, component]),
  );
  const company = detailFields(components.get("company_capacity")?.detail);
  const dailyBudget = detailFields(components.get("company_daily_budget_cents")?.detail);
  const agentBudget = detailFields(components.get("agent_monthly_budget_cents")?.detail);
  const autonomyPolicy = components.get("autonomy_policy")?.detail ?? "not_configured";
  const activeAgentRuns = components.get("agent_load")?.value ?? null;
  const status =
    autonomyPolicy === "not_configured" ||
    company.status === "not_configured" ||
    company.status === "unavailable"
      ? "policy_incomplete"
      : autonomyPolicy === "configured_enabled" && company.status === "available"
        ? "available"
        : "unavailable";
  return {
    status,
    agentRef: recommendation.agent_ref ?? null,
    activeAgentRuns,
    autonomyPolicy,
    company: {
      status: company.status ?? "unavailable",
      activeRuns: numericField(company.active),
      maxConcurrentRuns: numericField(company.limit),
    },
    budgets: {
      companyDaily: {
        status:
          dailyBudget.status === "not_configured"
            ? "unbounded"
            : (dailyBudget.status ?? "unavailable"),
        usedCents: numericField(dailyBudget.used),
        limitCents: numericField(dailyBudget.limit),
      },
      agentMonthly: {
        status:
          agentBudget.status === "not_configured"
            ? "unbounded"
            : (agentBudget.status ?? "unavailable"),
        usedCents: numericField(agentBudget.used),
        limitCents: numericField(agentBudget.limit),
      },
    },
    evidence: recommendation.bead_evidence?.capacity_summary ?? null,
    evaluatedAt: recommendation.evaluated_at ?? null,
    authority: "Flywheel admission snapshot; execution rechecks live capacity and budgets.",
  };
}

function executionProjection(outbox, issueStatus) {
  if (!outbox) {
    return {
      status: issueStatus === "in_progress" ? "active_without_outbox_receipt" : "not_started",
      operation: null,
      receiptId: null,
      runId: null,
      reconciliationRequired: false,
      authority: "Company OS receipts are authoritative; tldraw is a projection.",
    };
  }
  return {
    status: outbox.status ?? "unknown",
    operation: outbox.operation ?? null,
    receiptId: outbox.receipt_id ?? outbox.receiptId ?? null,
    runId: outbox.run_id ?? outbox.runId ?? null,
    createdAt: outbox.created_at ?? outbox.createdAt ?? null,
    reconciliationRequired: outbox.status === "reconciliation_required",
    authority: "Company OS receipts are authoritative; tldraw is a projection.",
  };
}

async function fetchOptionalJson(path, headers) {
  const base = process.env.HSM_CONSOLE_URL?.replace(/\/$/, "");
  if (!base) return { ok: false, reason: "HSM_CONSOLE_URL not configured" };
  try {
    const response = await fetch(`${base}${path}`, { headers, signal: AbortSignal.timeout(2_500) });
    if (!response.ok) return { ok: false, reason: `HTTP ${response.status}` };
    return { ok: true, value: await response.json() };
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : String(error) };
  }
}

async function loadFlywheel(companyId) {
  if (!companyId) {
    return {
      status: "unavailable",
      reason: "HSM_COMPANY_ID not configured",
      recommendations: [],
      operations: [],
      calibration: null,
      admissionControl: null,
    };
  }
  const headers = {};
  if (process.env.HSM_PRINCIPAL_TOKEN)
    headers["x-hsm-principal-token"] = process.env.HSM_PRINCIPAL_TOKEN;
  const prefix = `/api/company/companies/${encodeURIComponent(companyId)}`;
  const recommendationQuery = new URLSearchParams({ limit: "50" });
  if (process.env.HSM_FLYWHEEL_AGENT_REF?.trim()) {
    recommendationQuery.set("agent_ref", process.env.HSM_FLYWHEEL_AGENT_REF.trim());
  }
  const admissionQuery = new URLSearchParams(recommendationQuery);
  admissionQuery.set("linked_beads_only", "true");
  const [recommendations, operations, calibration, admissionControl] = await Promise.all([
    fetchOptionalJson(`${prefix}/flywheel/recommendations?${recommendationQuery}`, headers),
    fetchOptionalJson(`${prefix}/beads/outbox?limit=100`, headers),
    fetchOptionalJson(`${prefix}/flywheel/calibration-report?window_days=30`, headers),
    fetchOptionalJson(`${prefix}/admission-control?${admissionQuery}`, headers),
  ]);
  return {
    status: recommendations.ok
      ? operations.ok && calibration.ok && admissionControl.ok
        ? "connected"
        : "partial"
      : "unavailable",
    reason:
      [recommendations, operations, calibration, admissionControl]
        .filter((entry) => !entry.ok)
        .map((entry) => entry.reason)
        .join(" · ") || null,
    recommendations: recommendations.ok ? (recommendations.value.recommendations ?? []) : [],
    operations: operations.ok ? (operations.value.operations ?? []) : [],
    calibration: calibration.ok ? calibration.value : null,
    admissionControl: admissionControl.ok ? admissionControl.value : null,
  };
}

function fallbackOperatorState({ issue, ready, blockers, outbox, capacity, gates }) {
  if (outbox?.status === "reconciliation_required")
    return { state: "reconcile", primaryReasonCode: "receipt_outcome_ambiguous" };
  if (issue.status === "in_progress") return { state: "running", primaryReasonCode: "run_active" };
  if (blockers.length) return { state: "blocked", primaryReasonCode: "dependency_blocked" };
  if (gates?.status === "failing")
    return { state: "blocked", primaryReasonCode: "gates_not_passing" };
  if (ready && capacity?.status === "policy_incomplete")
    return { state: "needs_setup", primaryReasonCode: "capacity_policy_missing" };
  if (ready && capacity?.status === "available")
    return { state: "ready", primaryReasonCode: "admission_checks_current" };
  return { state: "blocked", primaryReasonCode: "not_currently_recommended" };
}

function verdictFor({
  issue,
  ready,
  blockers,
  impact,
  flywheel,
  flywheelStatus,
  outbox,
  capacity,
}) {
  const direct = impact?.what_if?.direct_unblocks ?? impact?.unblocks_ids?.length ?? 0;
  const total = impact?.what_if?.transitive_unblocks ?? direct;
  const impactText = `unlocks ${direct} direct / ${total} total`;
  if (outbox?.status === "reconciliation_required") {
    return {
      kind: "reconcile",
      label: `Reconcile ${issue.id}`,
      text: `Reconcile ${issue.id} — the governed ${outbox.operation} outcome is ambiguous; do not retry blindly.`,
    };
  }
  if (issue.status === "in_progress") {
    const flywheelText = flywheel
      ? "no current human gate in the recommendation set"
      : flywheelStatus === "unavailable"
        ? "Flywheel unavailable"
        : "not in the current Flywheel recommendation set";
    return {
      kind: "finish",
      label: `Finish ${issue.id}`,
      text: `Finish ${issue.id} — already active, ${impactText}, evidence ${flywheel?.bead_evidence?.status ?? "not linked"}, ${flywheelText}.`,
    };
  }
  if (blockers.length) {
    return {
      kind: "unblock",
      label: `Unblock ${issue.id}`,
      text: `Unblock ${issue.id} — waiting on ${blockers.join(", ")}; graph impact is not claim authority.`,
    };
  }
  if (ready && flywheel && capacity?.status === "policy_incomplete") {
    return {
      kind: "configure_capacity",
      label: `Configure capacity for ${issue.id}`,
      text: `Configure capacity for ${issue.id} — capability fit is ${flywheel.capability_fit}, but live concurrency or budget policy is incomplete; execution admission will fail closed.`,
    };
  }
  if (ready) {
    return {
      kind: "claim",
      label: `Claim ${issue.id}`,
      text: `Claim ${issue.id} — ready in br, ${impactText}; Flywheel admission must still be rechecked at handoff.`,
    };
  }
  return {
    kind: "inspect",
    label: `Inspect ${issue.id}`,
    text: `Inspect ${issue.id} — open but not currently claimable; verify ledger state and admission before acting.`,
  };
}

export async function buildDecisionEnvelope() {
  const generatedAt = new Date().toISOString();
  const stats = runJson("br", [...brBase, "stats", "--json"]).summary;
  const allIssues = rows(runJson("br", [...brBase, "list", "--all", "--json"]));
  const active = allIssues.filter((issue) => issue.status !== "closed");
  const readyIds = new Set(
    rows(runJson("br", [...brBase, "ready", "--json"])).map((issue) => issue.id),
  );
  const blockedIds = new Set(
    rows(runJson("br", [...brBase, "blocked", "--json"])).map((issue) => issue.id),
  );
  const triageEnvelope = runJson("bv", ["--robot-triage", "--format", "json"]);
  const triage = triageEnvelope.triage;
  const priorityEnvelope = runJson("bv", ["--robot-priority", "--format", "json"]);
  const planEnvelope = runJson("bv", ["--robot-plan", "--format", "json"]);
  const graphEnvelope = runJson("bv", ["--robot-graph", "--format", "json"]);
  const alertsEnvelope = runJson("bv", ["--robot-alerts", "--format", "json"]);
  const sourceRevision = run("git", ["rev-parse", "--short=12", "HEAD"]);
  const baseline = JSON.parse(readFileSync(".bv/baseline.json", "utf8"));
  const baselineCreatedAt = new Date(baseline.created_at);
  const baselineAgeHours = Math.max(
    0,
    (Date.parse(generatedAt) - baselineCreatedAt.getTime()) / 3_600_000,
  );
  const flywheel = await loadFlywheel(process.env.HSM_COMPANY_ID);

  const graphNodes = graphEnvelope.adjacency?.nodes ?? [];
  const graphIds = new Set(graphNodes.map((node) => node.id));
  const brIds = new Set(allIssues.map((issue) => issue.id));
  const brOnly = allIssues
    .filter((issue) => !graphIds.has(issue.id))
    .map((issue) => ({
      id: issue.id,
      status: issue.status,
      reason: "not present in current bv graph snapshot",
    }));
  const bvOnly = graphNodes
    .filter((node) => !brIds.has(node.id))
    .map((node) => ({
      id: node.id,
      status: node.status,
      reason: "present in bv graph but absent from current br ledger",
    }));

  const dependencies = new Map();
  const gates = new Map();
  for (const issue of active) {
    const deps = rows(runJson("br", [...brBase, "dep", "list", issue.id, "--json"])).filter(
      (dep) => dep.type === "blocks",
    );
    dependencies.set(issue.id, deps);
    gates.set(
      issue.id,
      parseGateEnvelope(runJson("br", [...brBase, "gate", "list", issue.id, "--json"])),
    );
  }

  const triageById = new Map((triage.recommendations ?? []).map((item) => [item.id, item]));
  const priorityById = new Map(
    (priorityEnvelope.recommendations ?? []).map((item) => [item.issue_id, item]),
  );
  const flywheelByBead = new Map(
    flywheel.recommendations
      .filter((item) => item.bead_evidence?.bead_id)
      .map((item) => [item.bead_evidence.bead_id, item]),
  );
  const outboxByBead = new Map();
  for (const operation of flywheel.operations) {
    if (!outboxByBead.has(operation.bead_id)) outboxByBead.set(operation.bead_id, operation);
  }
  const outcomesBySelection = new Map(
    flywheel.calibration?.points?.map((point) => [point.selectionDecisionId, point]),
  );
  const admissionByBead = new Map();
  const admissionByTask = new Map();
  for (const decision of flywheel.admissionControl?.decisions ?? []) {
    if (decision.beadId) admissionByBead.set(decision.beadId, decision);
    if (decision.taskId) admissionByTask.set(decision.taskId, decision);
  }

  const decisions = active.map((issue) => {
    const activeBlockers = (dependencies.get(issue.id) ?? [])
      .filter((dep) => dep.status !== "closed")
      .map((dep) => dep.depends_on_id);
    const graphImpact = priorityById.get(issue.id) ?? triageById.get(issue.id) ?? null;
    const flywheelRecommendation = flywheelByBead.get(issue.id) ?? null;
    const capacityFit = capacityProjection(flywheelRecommendation);
    const latestOutbox = outboxByBead.get(issue.id) ?? null;
    const ready = readyIds.has(issue.id);
    const admissionDecision =
      admissionByBead.get(issue.id) ??
      (flywheelRecommendation?.task_id
        ? admissionByTask.get(flywheelRecommendation.task_id)
        : null);
    const selection = admissionDecision?.identity;
    const point = selection?.selectionDecisionId
      ? outcomesBySelection.get(selection.selectionDecisionId)
      : null;
    const outcome =
      point?.beadId === issue.id &&
      selection?.beadId === issue.id &&
      point.taskId === selection.taskId
        ? point
        : null;
    const outcomeObserved = outcome?.scorable === true && outcome.censored === false;
    const operator = admissionDecision
      ? {
          state: admissionDecision.state,
          primaryReasonCode: admissionDecision.primaryReasonCode,
          nextAction: admissionDecision.nextAction,
          identity: admissionDecision.identity,
          authority: flywheel.admissionControl.authority,
          source: "company_os",
        }
      : {
          ...fallbackOperatorState({
            issue,
            ready,
            blockers: activeBlockers,
            outbox: latestOutbox,
            capacity: capacityFit,
            gates: gates.get(issue.id),
          }),
          nextAction: null,
          identity: null,
          authority: "Derived fallback; Company OS admission is rechecked at handoff.",
          source: "derived",
        };
    return {
      schema: SCHEMA,
      issue: {
        id: issue.id,
        title: issue.title,
        type: issue.issue_type ?? "task",
        status: issue.status,
        priority: issue.priority,
        labels: issue.labels ?? [],
        assignee: issue.assignee ?? null,
        updatedAt: issue.updated_at ?? null,
      },
      br: {
        ready,
        blocked: blockedIds.has(issue.id),
        blockers: activeBlockers,
        gates: gates.get(issue.id),
      },
      bv: {
        impactScore: graphImpact?.impact_score ?? graphImpact?.score ?? null,
        confidence: graphImpact?.confidence ?? null,
        reasons: graphImpact?.reasoning ?? graphImpact?.reasons ?? [],
        whatIf: graphImpact?.what_if ?? {
          direct_unblocks: graphImpact?.unblocks_ids?.length ?? 0,
          transitive_unblocks: graphImpact?.unblocks_ids?.length ?? 0,
          unblocked_issue_ids: graphImpact?.unblocks_ids ?? [],
        },
      },
      flywheel: flywheelRecommendation
        ? {
            status: "recommended",
            taskId: flywheelRecommendation.task_id,
            agentRef: flywheelRecommendation.agent_ref,
            score: flywheelRecommendation.score,
            scoreComponents: flywheelRecommendation.score_components,
            requiredSkills: flywheelRecommendation.required_skills ?? [],
            matchedSkills: flywheelRecommendation.matched_skills ?? [],
            capabilityFit: flywheelRecommendation.capability_fit,
            capacityFit,
            beadEvidence: flywheelRecommendation.bead_evidence,
            selectorVersion: flywheelRecommendation.selector_version,
            evaluatedAt: flywheelRecommendation.evaluated_at,
            advisoryOnly: flywheelRecommendation.advisory_only,
          }
        : {
            status: flywheel.status === "unavailable" ? "unavailable" : "not_recommended",
            capacityFit: capacityProjection(null),
          },
      outbox: latestOutbox,
      execution: executionProjection(latestOutbox, issue.status),
      outcomes: outcome
        ? {
            status: outcomeObserved ? "observed" : "not_observed",
            selectionDecisionId: outcome.selectionDecisionId,
            outcomeState: outcome.outcomeState,
            outcomeReason: outcome.outcomeReason,
            censored: outcome.censored,
            completionOutcome: outcomeObserved ? outcome.completionOutcome : null,
            verifiedQuality: outcome.verifiedQuality,
            leadTimeHours: outcome.leadTimeHours,
            latencyMs: outcome.latencyMs,
            costUsd: outcome.costUsd,
            gatePassed: outcome.gatePassed,
            claimStatus: outcome.claimStatus,
            reopened: outcome.reopened,
            downstreamUnlocked: outcome.downstreamUnlocked,
          }
        : {
            status: flywheel.calibration ? "not_observed" : "unavailable",
          },
      operator,
      claimability: {
        graphImportant: Boolean(graphImpact),
        brReady: ready,
        flywheelRecommended: Boolean(flywheelRecommendation),
        capabilityFit: flywheelRecommendation?.capability_fit ?? "not_evaluated",
        capacityStatus: capacityFit.status,
        executableNow: operator.state === "ready",
        authority: "canonical admission must be rechecked during governed handoff",
      },
      verdict: verdictFor({
        issue,
        ready,
        blockers: activeBlockers,
        impact: graphImpact,
        flywheel: flywheelRecommendation,
        flywheelStatus: flywheel.status,
        outbox: latestOutbox,
        capacity: capacityFit,
      }),
      handoffs: {
        inspect: `br --no-auto-flush --no-auto-import show ${issue.id} --json`,
        gates: `br --no-auto-flush --no-auto-import gate list ${issue.id} --json`,
        prepareClaim: flywheelRecommendation
          ? `${process.env.HSM_CONSOLE_URL ?? "$HSM_CONSOLE_URL"}/api/company/companies/${process.env.HSM_COMPANY_ID ?? "$HSM_COMPANY_ID"}/flywheel/selection-decisions/{decision_id}/prepare-claim`
          : null,
      },
    };
  });

  const operatorStateOrder = new Map(
    ["reconcile", "needs_human", "needs_setup", "ready", "running", "blocked"].map(
      (state, index) => [state, index],
    ),
  );
  const operatorOrdered = [...decisions].sort(
    (left, right) =>
      (operatorStateOrder.get(left.operator.state) ?? 99) -
        (operatorStateOrder.get(right.operator.state) ?? 99) ||
      left.issue.priority - right.issue.priority,
  );
  const nowIds = new Set(
    flywheel.admissionControl
      ? operatorOrdered
          .filter((decision) => decision.operator.source === "company_os")
          .slice(0, 7)
          .map((decision) => decision.issue.id)
      : [
          ...(triage.quick_ref?.top_picks ?? []).map((item) => item.id),
          ...(planEnvelope.plan?.tracks ?? [])
            .flatMap((track) => track.items ?? [])
            .filter((item) => item.status === "in_progress")
            .map((item) => item.id),
        ],
  );
  for (const decision of decisions) {
    if (
      decision.verdict.kind === "reconcile" &&
      (!flywheel.admissionControl || decision.operator.source === "company_os")
    ) {
      nowIds.add(decision.issue.id);
    }
  }

  const capacityAgents = new Map();
  for (const decision of decisions) {
    const capacity = decision.flywheel.capacityFit;
    const agentRef = capacity?.agentRef;
    if (!agentRef) continue;
    const current = capacityAgents.get(agentRef) ?? {
      agentRef,
      status: capacity.status,
      activeAgentRuns: capacity.activeAgentRuns,
      recommendedBeads: [],
      company: capacity.company,
      budgets: capacity.budgets,
      evaluatedAt: capacity.evaluatedAt,
    };
    current.recommendedBeads.push(decision.issue.id);
    current.activeAgentRuns = Math.max(current.activeAgentRuns ?? 0, capacity.activeAgentRuns ?? 0);
    capacityAgents.set(agentRef, current);
  }
  const capacity = {
    status:
      flywheel.status === "unavailable"
        ? "unavailable"
        : capacityAgents.size
          ? "observed"
          : "not_observed",
    advisoryOnly: true,
    recheckedAtExecution: true,
    agents: [...capacityAgents.values()],
    recommendedBeads: decisions.filter((decision) => decision.flywheel.status === "recommended")
      .length,
    exactCapabilityFits: decisions.filter((decision) => decision.flywheel.capabilityFit === "exact")
      .length,
    reason:
      flywheel.status === "unavailable"
        ? flywheel.reason
        : capacityAgents.size
          ? null
          : "Connected Flywheel returned no admitted agent/capacity snapshots.",
  };

  const learningIds = decisions
    .filter(
      (decision) =>
        decision.outcomes.status === "observed" ||
        decision.execution.receiptId ||
        decision.execution.reconciliationRequired,
    )
    .map((decision) => decision.issue.id);

  const edges = decisions.flatMap((decision) =>
    decision.br.blockers
      .filter((blocker) => decisions.some((candidate) => candidate.issue.id === blocker))
      .map((blocker) => ({ from: blocker, to: decision.issue.id, type: "active_prerequisite" })),
  );
  const visibleIds = new Set(decisions.map((decision) => decision.issue.id));
  const display = new DependencyDag({
    nodes: visibleIds,
    edges,
    causalTypes: ["active_prerequisite"],
  }).transitiveReduction({ visibleIds, edgeTypes: ["active_prerequisite"] });

  const derivedOperatorQueueCounts = Object.fromEntries(
    ["ready", "needs_setup", "running", "needs_human", "blocked", "reconcile"].map((state) => [
      state,
      decisions.filter((decision) => decision.operator.state === state).length,
    ]),
  );
  const canonicalCounts = flywheel.admissionControl?.summary?.counts;
  const operatorQueueCounts = canonicalCounts
    ? Object.fromEntries(
        ["ready", "needs_setup", "running", "needs_human", "blocked", "reconcile"].map((state) => [
          state,
          Number(canonicalCounts[state] ?? 0),
        ]),
      )
    : derivedOperatorQueueCounts;
  const unmappedBeads = decisions.filter(
    (decision) => decision.operator.source !== "company_os",
  ).length;

  return {
    schema: "hsm.operator.control-map.v1",
    generatedAt,
    sourceRevision,
    coverage: {
      br: {
        total: stats.total_issues,
        active: active.length,
        closed: stats.closed_issues,
        ready: stats.ready_issues,
        blocked: stats.blocked_issues,
      },
      bv: {
        dataHash: triageEnvelope.data_hash,
        generatedAt: triageEnvelope.generated_at,
        analyzedNodes: triage.project_health?.graph?.node_count ?? graphEnvelope.nodes,
        dependencyEdges: triage.project_health?.graph?.edge_count ?? graphEnvelope.edges,
      },
      brOnly,
      bvOnly,
      explanation: `${stats.total_issues} ledger records · ${triage.project_health?.graph?.node_count ?? graphEnvelope.nodes} graph-analyzed · ${brOnly.length} br-only · ${bvOnly.length} bv-only`,
    },
    freshness: {
      generatedAt,
      sourceRevision,
      bvDataHash: triageEnvelope.data_hash,
      bvGeneratedAt: triageEnvelope.generated_at,
      drift: {
        summary: alertsEnvelope.summary,
        alerts: alertsEnvelope.alerts ?? [],
      },
      baseline: {
        createdAt: baseline.created_at,
        ageHours: baselineAgeHours,
        commit: baseline.commit_sha,
        description: baseline.description,
      },
      staleEvidenceCount:
        flywheel.status === "unavailable"
          ? null
          : decisions.filter((decision) => decision.flywheel.beadEvidence?.status === "stale")
              .length,
      flywheel: { status: flywheel.status, reason: flywheel.reason },
    },
    calibration: flywheel.calibration ?? {
      schema: "hsm.flywheel.shadow-calibration.v1",
      status: "unavailable",
      advisoryOnly: true,
      changesSelectorScore: false,
      reason: flywheel.reason,
    },
    operatorQueue: {
      schema:
        flywheel.admissionControl?.schema === ADMISSION_SCHEMA
          ? ADMISSION_SCHEMA
          : "hsm.operator.queue-fallback.v1",
      authority:
        flywheel.admissionControl?.authority ??
        "Derived fallback; Company OS admission is rechecked at handoff.",
      generatedAt: flywheel.admissionControl?.generatedAt ?? generatedAt,
      counts: operatorQueueCounts,
      executableNow: flywheel.admissionControl?.summary?.executableNow ?? operatorQueueCounts.ready,
      unmappedBeads,
      policy: flywheel.admissionControl?.policy ?? null,
    },
    capacity,
    lenses: {
      now: (flywheel.admissionControl ? operatorOrdered : decisions)
        .filter((decision) => nowIds.has(decision.issue.id))
        .slice(0, 7)
        .map((decision) => decision.issue.id),
      criticalPath: (triage.recommendations ?? []).slice(0, 12).map((item) => item.id),
      portfolio: decisions.map((decision) => decision.issue.id),
      capacity: decisions
        .filter((decision) => decision.flywheel.status === "recommended")
        .sort(
          (left, right) =>
            (right.flywheel.capacityFit?.activeAgentRuns ?? 0) -
            (left.flywheel.capacityFit?.activeAgentRuns ?? 0),
        )
        .map((decision) => decision.issue.id),
      learning: learningIds,
    },
    edges,
    displayEdges: display.edges,
    displayReduction: {
      ...display.metadata,
      authority: "presentation_only",
      authoritativeEdges: edges.length,
    },
    decisions,
  };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.stdout.write(`${JSON.stringify(await buildDecisionEnvelope(), null, 2)}\n`);
}

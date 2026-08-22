export const TASK_ENVELOPE_SCHEMA = "company_os.task_envelope.v1";
export const EQUIVALENCE_REPORT_SCHEMA = "company_os.envelope_equivalence_report.v1";
export const BEAD_ROUTING_SCHEMA = "company_os.flat_bead_routing_decision.v1";
export const READY_WORK_SCHEMA = "company_os.ready_work_snapshot.v1";
export const MEMORY_PROMOTION_SCHEMA = "company_os.memory_promotion_evidence.v1";
export const REGION_RUN_SCHEMA = "company_os.asupersync_region_run_report.v1";

export const TASK_ENVELOPE_ALLOWED_SOURCES = ["email", "dm", "ticket", "browser", "file", "api", "manual"];
export const FLAT_BEAD_TYPED_EDGES = ["blocks", "duplicates", "depends_on", "evidence_for", "follow_up_of"];
export const FLAT_BEAD_SAVED_VIEWS = ["Customer evidence", "Ready work", "Needs human", "TRL proof"];
export const FLAT_BEAD_SWARM_POLICY = "swarms_only_after_bead_routing_for_execution_or_verification";

const ALLOWED_SOURCES = new Set(TASK_ENVELOPE_ALLOWED_SOURCES);
const PRIORITY_RANK = { urgent: 4, high: 3, normal: 2, low: 1 };

function cleanString(value) {
  return isStringValue(value) ? value.trim() : "";
}

function compactStrings(values) {
  return [...new Set((Array.isArray(values) ? values : []).map(cleanString).filter(Boolean))];
}

function normalizePriority(value) {
  const priority = cleanString(value).toLowerCase();
  return Object.hasOwn(PRIORITY_RANK, priority) ? priority : "normal";
}

function normalizeSource(value) {
  const source = cleanString(value).toLowerCase();
  return ALLOWED_SOURCES.has(source) ? source : "manual";
}

function slug(value) {
  return cleanString(value)
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 80);
}

function overlap(left, right) {
  const rightSet = new Set(compactStrings(right));
  return compactStrings(left).filter((value) => rightSet.has(value));
}

function externalRef(input) {
  return cleanString(input.sourceRef ?? input.source_ref ?? input.externalRef ?? input.external_ref ?? input.id);
}

function collectDedupeKeys(input, sourceRef) {
  const keys = compactStrings(input.dedupeKeys ?? input.dedupe_keys);
  const customer = cleanString(input.customerHint ?? input.customer_hint ?? input.customerId ?? input.company_id);
  const url = cleanString(input.url);
  const fileHash = cleanString(input.fileHash ?? input.file_hash);
  if (sourceRef) keys.push(`source:${sourceRef}`);
  if (customer && sourceRef) keys.push(`customer-ref:${customer}:${sourceRef}`);
  if (url) keys.push(`url:${url}`);
  if (fileHash) keys.push(`file-hash:${fileHash}`);
  return [...new Set(keys)];
}

export function normalizeTaskEnvelope(input = {}) {
  const source = normalizeSource(input.source ?? input.channel);
  const sourceRef = externalRef(input) || `${source}:${slug(input.intent ?? input.title ?? "operator-request") || "operator-request"}`;
  const intent = cleanString(input.intent ?? input.kind ?? input.title) || "agentchat.operator";
  const projectHint = cleanString(input.projectHint ?? input.project_hint ?? input.project);
  const customerHint = cleanString(input.customerHint ?? input.customer_hint ?? input.customerId ?? input.company_id);
  const tags = compactStrings([
    ...(input.tags ?? []),
    "persona-assistant",
    `source:${source}`,
    `surface:${source}`,
    `intent:${slug(intent) || "agentchat-operator"}`,
    projectHint ? `project:${projectHint}` : "",
    customerHint ? `customer:${customerHint}` : "",
  ]);

  return {
    schema: TASK_ENVELOPE_SCHEMA,
    source,
    sourceRef,
    intent,
    priority: normalizePriority(input.priority),
    projectHint: projectHint || null,
    customerHint: customerHint || null,
    evidenceRefs: compactStrings(input.evidenceRefs ?? input.evidence_refs),
    dedupeKeys: collectDedupeKeys(input, sourceRef),
    tags,
  };
}

export function resolveEnvelopeEquivalence(envelope, candidates = []) {
  const normalized = envelope?.schema === TASK_ENVELOPE_SCHEMA ? envelope : normalizeTaskEnvelope(envelope);
  const scored = (Array.isArray(candidates) ? candidates : []).map((candidate) => {
    const candidateKeys = compactStrings(candidate.dedupeKeys ?? candidate.dedupe_keys);
    const sharedKeys = overlap(normalized.dedupeKeys, candidateKeys);
    const sameCustomer = cleanString(candidate.customerHint ?? candidate.customer_hint) === cleanString(normalized.customerHint);
    const sameProject = cleanString(candidate.projectHint ?? candidate.project_hint) === cleanString(normalized.projectHint);
    const sameIntent = cleanString(candidate.intent) === cleanString(normalized.intent);
    const sameExternalRef =
      externalRef(candidate) && externalRef(candidate) === normalized.sourceRef;
    const similarity = Number(candidate.embeddingSimilarity ?? candidate.embedding_similarity ?? 0);
    const sameFailureSurface =
      cleanString(candidate.failureMode ?? candidate.failure_mode) &&
      cleanString(candidate.failureMode ?? candidate.failure_mode) === cleanString(normalized.failureMode ?? normalized.failure_mode) &&
      cleanString(candidate.surface) === cleanString(normalized.surface);

    let rule = "no_equivalence_signal";
    let confidence = 0;
    if (sameCustomer && sameExternalRef) {
      rule = "same_customer_and_external_ref_is_equivalent";
      confidence = 1;
    } else if (sharedKeys.some((key) => key.startsWith("url:") || key.startsWith("file-hash:"))) {
      rule = "same_url_or_file_hash_is_equivalent";
      confidence = 0.98;
    } else if (sharedKeys.length > 0) {
      rule = "shared_dedupe_key_is_equivalent";
      confidence = 0.95;
    } else if (sameIntent && sameProject && similarity >= 0.88) {
      rule = "same_intent_project_and_close_embedding_is_likely_equivalent";
      confidence = similarity;
    } else if (sameFailureSurface) {
      rule = "same_failure_mode_and_surface_is_related_incident_cluster";
      confidence = 0.72;
    }

    return {
      beadId: cleanString(candidate.beadId ?? candidate.bead_id ?? candidate.id) || null,
      rule,
      confidence,
      sharedKeys,
    };
  });

  scored.sort((a, b) => b.confidence - a.confidence);
  const best = scored[0] ?? null;
  const decision =
    !best || best.confidence <= 0
      ? "new_bead"
      : best.confidence >= 0.95
        ? "equivalent_existing_bead"
        : best.confidence >= 0.8
          ? "likely_equivalent_needs_review"
          : "related_cluster";

  return {
    schema: EQUIVALENCE_REPORT_SCHEMA,
    envelopeSchema: normalized.schema,
    decision,
    targetBeadId: decision === "new_bead" || decision === "related_cluster" ? null : best.beadId,
    winningRule: best?.rule ?? null,
    confidence: best?.confidence ?? 0,
    candidates: scored,
    routingMayProceed: decision !== "likely_equivalent_needs_review",
    humanOverrideAvailable: true,
  };
}

export function routeFlatBead(envelope, equivalenceReport = null) {
  const normalized = envelope?.schema === TASK_ENVELOPE_SCHEMA ? envelope : normalizeTaskEnvelope(envelope);
  const equivalence =
    equivalenceReport?.schema === EQUIVALENCE_REPORT_SCHEMA
      ? equivalenceReport
      : resolveEnvelopeEquivalence(normalized, []);
  const beadId =
    equivalence.targetBeadId ||
    `bead-${slug(normalized.customerHint || normalized.projectHint || "workspace")}-${slug(normalized.intent)}-${slug(normalized.sourceRef)}`;
  const routingRules = {
    project: normalized.projectHint || "workspace",
    customer: normalized.customerHint || null,
    intent: normalized.intent,
    priority: normalized.priority,
    savedViews: FLAT_BEAD_SAVED_VIEWS.filter((view) => {
      if (view === "Customer evidence") return Boolean(normalized.customerHint || normalized.evidenceRefs.length);
      if (view === "TRL proof") return normalized.tags.some((tag) => tag.toLowerCase().includes("trl")) || normalized.evidenceRefs.length > 0;
      if (view === "Needs human") return !equivalence.routingMayProceed;
      return true;
    }),
  };

  return {
    schema: BEAD_ROUTING_SCHEMA,
    beadId,
    mode: equivalence.targetBeadId ? "attach_to_existing_flat_bead" : "create_flat_bead",
    routeReason: equivalence.winningRule || "no_equivalent_bead_found",
    tags: [...new Set([...normalized.tags, "flat-bead"])],
    typedEdges: [
      equivalence.decision === "equivalent_existing_bead" && equivalence.targetBeadId
        ? { type: "duplicates", target: equivalence.targetBeadId }
        : null,
      equivalence.decision === "likely_equivalent_needs_review" && equivalence.targetBeadId
        ? { type: "follow_up_of", target: equivalence.targetBeadId }
        : null,
      normalized.projectHint ? { type: "depends_on", target: `project:${normalized.projectHint}` } : null,
      equivalence.decision === "related_cluster" ? { type: "related_to", target: "incident_cluster" } : null,
      normalized.evidenceRefs.length > 0 ? { type: "evidence_for", target: "workspace_evidence_pack" } : null,
      normalized.priority === "urgent" ? { type: "blocks", target: "ready_work_queue" } : null,
    ].filter(Boolean),
    routingRules,
    savedViews: FLAT_BEAD_SAVED_VIEWS,
    allowedTypedEdges: FLAT_BEAD_TYPED_EDGES,
    blockedPatternsRejected: ["swarm_per_intake_channel", "subtask_tree_as_source_of_truth"],
    hierarchyPolicy: "beads_are_flat_nodes; hierarchy_is_tags_typed_edges_filters_and_saved_views",
    swarmPolicy: FLAT_BEAD_SWARM_POLICY,
  };
}

export function buildReadyWorkSnapshot(tasks = []) {
  const byId = new Map((Array.isArray(tasks) ? tasks : []).map((task) => [cleanString(task.id), task]));
  const ready = [];
  const blocked = [];

  for (const task of Array.isArray(tasks) ? tasks : []) {
    const id = cleanString(task.id);
    const dependencies = compactStrings(task.dependencies ?? task.blockedBy ?? task.blocked_by);
    const openDependencies = dependencies.filter((depId) => {
      const dep = byId.get(depId);
      return !dep || !["done", "verified", "closed"].includes(cleanString(dep.state).toLowerCase());
    });
    const entry = {
      id,
      title: cleanString(task.title),
      priority: normalizePriority(task.priority),
      state: cleanString(task.state) || "open",
      dependencies,
      openDependencies,
      unblocks: compactStrings(task.unblocks),
      evidenceRefs: compactStrings(task.evidenceRefs ?? task.evidence_refs),
    };
    if (openDependencies.length > 0 || ["done", "verified", "closed"].includes(entry.state.toLowerCase())) {
      blocked.push({ ...entry, blockedReason: openDependencies.length ? "dependency_not_complete" : "already_complete" });
    } else {
      const score = PRIORITY_RANK[entry.priority] * 10 + entry.unblocks.length * 3 + entry.evidenceRefs.length;
      ready.push({ ...entry, score, whyNext: `${entry.priority} priority; unblocks ${entry.unblocks.length}; evidence refs ${entry.evidenceRefs.length}` });
    }
  }

  ready.sort((a, b) => b.score - a.score || a.title.localeCompare(b.title));
  return {
    schema: READY_WORK_SCHEMA,
    ready,
    blocked,
    recommendedNext: ready[0] ?? null,
  };
}

export function buildMemoryPromotionEvidence(candidate = {}) {
  const evidenceRefs = compactStrings(candidate.evidenceRefs ?? candidate.evidence_refs);
  const confidence = Number(candidate.confidence ?? 0);
  const antiPatternPath = cleanString(candidate.antiPatternPath ?? candidate.anti_pattern_path);
  const rule = cleanString(candidate.rule ?? candidate.summary);
  const missing = [];
  if (!rule) missing.push("rule_or_summary");
  if (evidenceRefs.length === 0) missing.push("evidence_refs");
  if (confidence < 0.7) missing.push("confidence_at_least_0_70");
  if (!antiPatternPath) missing.push("anti_pattern_path");

  return {
    schema: MEMORY_PROMOTION_SCHEMA,
    available: missing.length === 0,
    promoted: missing.length === 0,
    rule: rule || null,
    confidence,
    evidenceRefs,
    antiPatternPath: antiPatternPath || null,
    confidenceDecay: {
      policy: "decay_without_recent_confirming_evidence",
      halfLifeDays: Number(candidate.halfLifeDays ?? candidate.half_life_days ?? 45),
    },
    unavailable_reason: missing.length > 0 ? `Missing ${missing.join(", ")}.` : null,
  };
}

export function buildRegionRunReport(run = {}) {
  const childWork = (Array.isArray(run.childWork ?? run.child_work) ? run.childWork ?? run.child_work : []).map((child) => ({
    id: cleanString(child.id),
    status: cleanString(child.status) || "unknown",
    joined: child.joined === true,
    evidenceRefs: compactStrings(child.evidenceRefs ?? child.evidence_refs),
  }));
  const cancellation = run.cancellation ?? {};
  const rollbackEvidence = compactStrings(run.rollbackEvidence ?? run.rollback_evidence);
  const cancellationRequested = cancellation.requested === true;
  const cancellationDrained = cancellation.drained === true;
  const cancellationFinalized = cancellation.finalized === true;
  const allChildrenJoined = childWork.every((child) => child.joined || ["cancelled", "failed", "done"].includes(child.status));

  return {
    schema: REGION_RUN_SCHEMA,
    available: Boolean(cleanString(run.parentRunId ?? run.parent_run_id ?? run.runId ?? run.run_id)),
    parentRunId: cleanString(run.parentRunId ?? run.parent_run_id ?? run.runId ?? run.run_id) || null,
    regionId: cleanString(run.regionId ?? run.region_id) || null,
    runtimeSubstrate: "tokio_default_asupersync_style_owned_region_adapter",
    childWork,
    cancellation: {
      requested: cancellationRequested,
      drained: cancellationDrained,
      finalized: cancellationFinalized,
      cleanupBudgetMs: Number(cancellation.cleanupBudgetMs ?? cancellation.cleanup_budget_ms ?? 0),
    },
    rollbackEvidence,
    deterministicReplayReady: childWork.length > 0 && childWork.every((child) => child.evidenceRefs.length > 0),
    losslessCancellationClaimAllowed:
      cancellationRequested && cancellationDrained && cancellationFinalized && allChildrenJoined && rollbackEvidence.length > 0,
    unavailable_reason: cleanString(run.parentRunId ?? run.parent_run_id ?? run.runId ?? run.run_id)
      ? null
      : "No parent run or region id attached.",
  };
}
import { isStringValue } from "./runtime-value-predicates.mjs";

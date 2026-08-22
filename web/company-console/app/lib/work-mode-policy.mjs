import { isRecordValue, isStringValue } from "./runtime-value-predicates.mjs";

export const WORK_MODE_SCHEMA_VERSION = "1";

const DEFAULT_BUDGET = Object.freeze({
  maxContextChars: 6000,
  maxToolCalls: 6,
  maxEvidenceItems: 6,
  requireEvidenceArtifact: true,
});

export const WORK_MODE_POLICIES = Object.freeze({
  research_brief: Object.freeze({
    label: "Research brief",
    budget: { maxContextChars: 7000, maxToolCalls: 6, maxEvidenceItems: 8, requireEvidenceArtifact: true },
    artifactSchema: {
      kind: "research_brief",
      required: ["answer", "evidence", "citations", "confidence", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 2, requireCitations: true, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
  repo_diagnosis: Object.freeze({
    label: "Repo diagnosis",
    budget: { maxContextChars: 8000, maxToolCalls: 8, maxEvidenceItems: 8, requireEvidenceArtifact: true },
    artifactSchema: {
      kind: "repo_diagnosis",
      required: ["finding", "file_references", "evidence", "fix_status", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 2, requireFileReferences: true, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
  decision_memo: Object.freeze({
    label: "Decision memo",
    budget: { maxContextChars: 6500, maxToolCalls: 5, maxEvidenceItems: 6, requireEvidenceArtifact: true },
    artifactSchema: {
      kind: "decision_memo",
      required: ["recommendation", "options", "risks", "evidence", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 1, requireRecommendation: true, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
  document_extract: Object.freeze({
    label: "Document extract",
    budget: { maxContextChars: 9000, maxToolCalls: 6, maxEvidenceItems: 8, requireEvidenceArtifact: true },
    artifactSchema: {
      kind: "document_extract",
      required: ["extracted_fields", "source_spans", "uncertainties", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 1, requireSourceSpans: true, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
  task_plan: Object.freeze({
    label: "Task plan",
    budget: { maxContextChars: 5500, maxToolCalls: 4, maxEvidenceItems: 4, requireEvidenceArtifact: false },
    artifactSchema: {
      kind: "task_plan",
      required: ["goal", "steps", "risks", "verification", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 0, requireSteps: true, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
  direct_answer: Object.freeze({
    label: "Direct answer",
    budget: { maxContextChars: 2500, maxToolCalls: 1, maxEvidenceItems: 0, requireEvidenceArtifact: false },
    artifactSchema: {
      kind: "direct_answer",
      required: ["answer", "terminal_outcome"],
    },
    cheapGrader: { minEvidenceItems: 0, allowTerminal: ["success", "needs_human", "blocked"] },
  }),
});

function hasAny(text, needles) {
  const t = text.toLowerCase();
  return needles.some((n) => t.includes(n));
}

export function resolveWorkMode(text, signals = {}, skillSlug = "") {
  const t = String(text || "");
  const skill = String(skillSlug || "").toLowerCase();
  if (hasAny(t, ["extract", "parse document", "ocr", "pdf", "source span", "fields"])) {
    return "document_extract";
  }
  if (skill === "repo-intel" || signals.coding || hasAny(t, ["bug", "repo", "code", "file", "test", "build", "cargo", "typescript"])) {
    return "repo_diagnosis";
  }
  if (hasAny(t, ["recommend", "decision", "choose", "tradeoff", "should we", "option"])) {
    return "decision_memo";
  }
  // Research deliverables often include a recommended next-step plan. Do not
  // let that supporting phrase collapse the whole job into a low-budget
  // task_plan when the primary outcome is an evidence-backed brief or memo.
  if (
    hasAny(t, ["research", "compare", "competitor", "market"]) &&
    hasAny(t, ["memo", "brief", "evidence", "supporting evidence", "citations"])
  ) {
    return "research_brief";
  }
  if (signals.actionable || hasAny(t, ["plan", "todo", "steps", "roadmap", "implement"])) {
    return "task_plan";
  }
  if (signals.repoOrTech || hasAny(t, ["research", "brief", "compare", "find out", "look up"])) {
    return "research_brief";
  }
  return "direct_answer";
}

export function workModePolicy(mode) {
  return WORK_MODE_POLICIES[mode] || WORK_MODE_POLICIES.direct_answer;
}

export function contextBudgetForMode(mode) {
  const budget = workModePolicy(mode).budget;
  return budget ? { ...DEFAULT_BUDGET, ...budget } : { ...DEFAULT_BUDGET };
}

export function artifactSchemaForMode(mode) {
  return { schema_version: WORK_MODE_SCHEMA_VERSION, ...workModePolicy(mode).artifactSchema };
}

export function cheapGraderForMode(mode) {
  const grader = workModePolicy(mode).cheapGrader;
  return grader ? { mode, ...grader } : { mode };
}

/**
 * @param {{ mode?: string, successCount?: number, minSuccesses?: number, cheapGradePass?: boolean }} [params]
 */
export function repeatedSuccessPromotionGate({ mode, successCount = 0, minSuccesses = 3, cheapGradePass = false } = {}) {
  return {
    mode: mode || "direct_answer",
    promote_eligible: Boolean(cheapGradePass && successCount >= minSuccesses),
    min_successes: minSuccesses,
    observed_successes: successCount,
    reason: cheapGradePass
      ? successCount >= minSuccesses
        ? "repeated_success_gate_passed"
        : "needs_more_repeated_successes"
      : "cheap_grader_not_passed",
  };
}

function parsedJsonObjects(text) {
  const t = String(text || "").trim();
  if (!t) return [];
  const out = [];
  try {
    out.push(JSON.parse(t));
  } catch {
    let start = -1;
    let depth = 0;
    let inString = false;
    let escaped = false;
    for (let i = 0; i < t.length; i += 1) {
      const ch = t[i];
      if (inString) {
        if (escaped) escaped = false;
        else if (ch === "\\") escaped = true;
        else if (ch === '"') inString = false;
        continue;
      }
      if (ch === '"') {
        inString = true;
        continue;
      }
      if (ch === "{") {
        if (depth === 0) start = i;
        depth += 1;
      } else if (ch === "}" && depth > 0) {
        depth -= 1;
        if (depth === 0 && start >= 0) {
          try {
            out.push(JSON.parse(t.slice(start, i + 1)));
          } catch {
            // Ignore log fragments that merely resemble JSON.
          }
          start = -1;
        }
      }
    }
  }
  return out.filter(isRecordValue);
}

function parseJsonArtifact(text, requiredFields = []) {
  const candidates = parsedJsonObjects(text);
  if (candidates.length === 0) return null;
  let best = null;
  let bestScore = -1;
  for (const candidate of candidates) {
    let score = 0;
    for (const field of requiredFields) {
      if (Object.prototype.hasOwnProperty.call(candidate, field)) score += 2;
    }
    if (isStringValue(candidate.terminal_outcome)) score += 4;
    if (isStringValue(candidate.kind) || isStringValue(candidate.artifact_kind)) score += 1;
    if (score >= bestScore) {
      best = candidate;
      bestScore = score;
    }
  }
  return best;
}

function terminalOutcomeFrom(text, artifact) {
  if (isRecordValue(artifact) && isStringValue(artifact.terminal_outcome)) {
    return artifact.terminal_outcome;
  }
  const match = String(text || "").match(/\bterminal_outcome\s*[:=]\s*["']?(success|needs_human|blocked|tool_error|timeout)["']?/i);
  return match?.[1]?.toLowerCase() || null;
}

function estimateEvidenceItems(text, artifact, explicitCount) {
  if (Number.isFinite(explicitCount) && explicitCount > 0) return explicitCount;
  if (isRecordValue(artifact)) {
    const evidence = artifact.evidence;
    if (Array.isArray(evidence)) return evidence.length;
    if (isRecordValue(evidence)) return Object.keys(evidence).length;
    const citations = artifact.citations;
    if (Array.isArray(citations)) return citations.length;
  }
  const matches = String(text || "").match(/\b(evidence|citation|source|file|artifact)\b/gi);
  return matches ? Math.min(matches.length, 12) : 0;
}

function artifactHasRequiredField(text, artifact, field) {
  if (isRecordValue(artifact) && Object.prototype.hasOwnProperty.call(artifact, field)) {
    const value = artifact[field];
    if (Array.isArray(value)) return value.length > 0;
    if (isRecordValue(value)) return Object.keys(value).length > 0;
    return value != null && String(value).trim().length > 0;
  }
  return String(text || "").toLowerCase().includes(field.toLowerCase());
}

/**
 * @param {{ mode?: string, outputText?: string, status?: string, evidenceItemCount?: number, evidenceArtifactSeen?: boolean, fileReferencesSeen?: boolean }} [params]
 */
export function gradeArtifactOutput({
  mode,
  outputText = "",
  status = "success",
  evidenceItemCount = 0,
  evidenceArtifactSeen = false,
  fileReferencesSeen = false,
} = {}) {
  const policy = workModePolicy(mode);
  const schema = artifactSchemaForMode(mode);
  const grader = cheapGraderForMode(mode);
  const artifact = parseJsonArtifact(outputText, schema.required || []);
  const terminal = terminalOutcomeFrom(outputText, artifact);
  const estimatedEvidenceItems = estimateEvidenceItems(outputText, artifact, evidenceItemCount);
  const missingRequired = (schema.required || []).filter((field) => !artifactHasRequiredField(outputText, artifact, field));
  const reasons = [];

  if (status !== "success") reasons.push(`status_${status}`);
  if (!terminal) reasons.push("missing_terminal_outcome");
  if (terminal && !(grader.allowTerminal || []).includes(terminal)) reasons.push(`terminal_${terminal}_not_allowed`);
  if (missingRequired.length > 0) reasons.push(`missing_required:${missingRequired.join(",")}`);
  if (estimatedEvidenceItems < (grader.minEvidenceItems || 0)) reasons.push("insufficient_evidence");
  if (grader.requireCitations && !artifactHasRequiredField(outputText, artifact, "citations")) reasons.push("missing_citations");
  if (grader.requireFileReferences && !fileReferencesSeen && !artifactHasRequiredField(outputText, artifact, "file_references")) {
    reasons.push("missing_file_references");
  }
  if (policy.budget?.requireEvidenceArtifact && !evidenceArtifactSeen && estimatedEvidenceItems === 0) {
    reasons.push("missing_evidence_artifact");
  }

  const passed = reasons.length === 0;
  return {
    schema_version: WORK_MODE_SCHEMA_VERSION,
    mode: mode || "direct_answer",
    passed,
    score: passed ? 1 : Math.max(0, 1 - reasons.length * 0.15),
    reasons,
    artifact_kind: isRecordValue(artifact) && isStringValue(artifact.kind) ? artifact.kind : schema.kind,
    terminal_outcome: terminal,
    evidence_items: estimatedEvidenceItems,
    evidence_artifact_seen: Boolean(evidenceArtifactSeen),
    file_references_seen: Boolean(fileReferencesSeen),
    required_missing: missingRequired,
  };
}

export function renderWorkModeWorkerContract(mode) {
  const budget = contextBudgetForMode(mode);
  const schema = artifactSchemaForMode(mode);
  const grader = cheapGraderForMode(mode);
  return [
    "## Company OS work-mode contract",
    `work_mode: ${mode}`,
    `context_budget_chars: ${budget.maxContextChars}`,
    `tool_call_budget: ${budget.maxToolCalls}`,
    `evidence_item_budget: ${budget.maxEvidenceItems}`,
    budget.requireEvidenceArtifact
      ? "Before finalizing, prefer company_retrieval_program_run to create an evidence artifact when retrieval is needed."
      : "Use retrieval tools only when needed; do not add context for decoration.",
    "Use company_dynamic_workflow_run only when a task needs bounded fan-out, adversarial verification, tournament ranking, triage quarantine, loop-until-done, or lightweight eval planning.",
    "Use company_workspace_session_run when the task needs an isolated ephemeral scratch/session root for reproducible tool work.",
    "When the task needs reproducible eval/training state, use company_snapshot_session_run to capture or retrieve a workflow_snapshot artifact.",
    "The following schema is a verifier/receipt contract persisted by Company OS; do not print this JSON wrapper in the operator chat:",
    JSON.stringify(schema),
    "Cheap grader expectation:",
    JSON.stringify(grader),
    "Operator-facing completion: call finalize_response exactly once with a concise, human-readable Markdown message. Put the findings, evidence/citations, risks, confidence, and next steps in that message; never return the receipt schema as the chat answer.",
    "End with exactly one terminal_outcome: success, needs_human, blocked, tool_error, or timeout.",
  ].join("\n");
}

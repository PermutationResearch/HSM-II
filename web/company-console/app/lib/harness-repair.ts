export type PromptMode = "compact" | "full" | "unknown";
export type HarnessChannel = "whatsapp" | "telegram" | "email" | "web" | "unknown";
export type HarnessFormatMode = "plain_text" | "telegram_markdown_v2" | "unknown";
export type ApprovalState = "not_required" | "granted" | "missing_required" | "denied" | "unknown";
export type FinalOutcome = "succeeded" | "failed" | "blocked" | "repaired";
export type ToolRiskClass = "read_only" | "internal_write" | "external_side_effect" | "destructive" | "unknown";
export type HarnessFailureLayer =
  | "prompt_mode"
  | "channel_format"
  | "tool_orchestration"
  | "approval_gate"
  | "validator"
  | "repair_loop"
  | "memory_gate"
  | "outcome";

export type HarnessValidator = "persona" | "approval" | "channel_format";

export type HarnessValidatorFailure = {
  validator: HarnessValidator | string;
  message: string;
};

export type HarnessToolEvent = {
  name: string;
  phase: "planned" | "started" | "completed" | "blocked" | "failed";
  riskClass?: ToolRiskClass;
  requiredApproval?: boolean;
};

export type HarnessTrace = {
  promptMode: PromptMode;
  channel: HarnessChannel;
  formatMode?: HarnessFormatMode;
  toolEvents: HarnessToolEvent[];
  approvalState: ApprovalState;
  validatorFailures: HarnessValidatorFailure[];
  repairAttempts: number;
  finalOutcome: FinalOutcome;
};

export type HarnessDiagnosis = {
  layer: HarnessFailureLayer;
  severity: "low" | "medium" | "high";
  reasons: string[];
  suggestedRepair: string;
};

export type HarnessFlightRecord = {
  schema: "company_os.harness_trace.v1";
  trace: HarnessTrace;
  diagnosis: HarnessDiagnosis;
  badges: string[];
  evidenceSummary: string;
};

export type HarnessRuntime = "company_console" | "worker" | "external_adapter" | "mcp" | "unknown";

export type HarnessIncidentRecord = {
  schema: "company_os.harness_incident.v1";
  incidentId: string;
  runtime: HarnessRuntime;
  runId?: string;
  sessionId?: string;
  source: string;
  flightRecord: HarnessFlightRecord;
};

export type HarnessTraceRunEvent = {
  event_type: "harness_trace";
  phase: HarnessFailureLayer;
  payload: {
    grammar: "company_os.harness_trace.v1";
    harness_trace: HarnessTrace;
    harness_diagnosis: HarnessDiagnosis;
    badges: string[];
    evidence_summary: string;
  };
};

export type SpecialistRepairAgent =
  | "persona_repair"
  | "notification_classifier"
  | "tool_result_summarizer"
  | "channel_formatter"
  | "memory_writer";

export type SpecialistRepairRoute = {
  agent: SpecialistRepairAgent;
  reason: string;
  maxRepairs: number;
  costClass: "tiny" | "small";
};

export type SpecialistRepairShimPlan = {
  schema: "company_os.specialist_repair_shim.v1";
  useRespondWithRepair: true;
  validators: HarnessValidator[];
  routes: SpecialistRepairRoute[];
  maxRepairs: number;
  promptMode: "compact";
};

export type RepairPromptInput = {
  response: string;
  failures: HarnessValidatorFailure[];
  trace?: HarnessTrace;
};

export function makeBehaviorRepairPrompt(input: RepairPromptInput): string {
  const failures = input.failures.map((failure) => `${failure.validator}: ${failure.message}`).join("; ");
  const channel = input.trace?.channel ?? "unknown";
  return [
    "Compact repair pass.",
    `Channel: ${channel}.`,
    `Validators: ${failures || "none"}.`,
    "Rewrite only the final user-visible response.",
    "Keep persona style, preserve approval boundaries, and do not mention hidden tools.",
    "",
    "Original response:",
    input.response,
  ].join("\n");
}

export function diagnoseHarnessFailure(trace: HarnessTrace): HarnessDiagnosis {
  const reasons: string[] = [];
  if (trace.approvalState === "missing_required" || trace.approvalState === "denied") {
    reasons.push(`approval state is ${trace.approvalState}`);
    return {
      layer: "approval_gate",
      severity: "high",
      reasons,
      suggestedRepair: "Request or record human approval before retrying the external action.",
    };
  }
  const channelFailure = trace.validatorFailures.find((failure) => failure.validator === "channel_format");
  if (channelFailure) {
    reasons.push(channelFailure.message);
    return {
      layer: "channel_format",
      severity: "medium",
      reasons,
      suggestedRepair: `Repair ${trace.channel} formatting and rerun channel validators.`,
    };
  }
  if (trace.toolEvents.some((event) => event.phase === "blocked" || event.phase === "failed")) {
    reasons.push("tool event blocked or failed");
    return {
      layer: "tool_orchestration",
      severity: "high",
      reasons,
      suggestedRepair: "Check tool intent, risk class, approval, input schema, and post-tool verification.",
    };
  }
  if (trace.repairAttempts > 0 && trace.finalOutcome === "failed") {
    reasons.push("repair loop exhausted");
    return {
      layer: "repair_loop",
      severity: "medium",
      reasons,
      suggestedRepair: "Stop automatic repair and escalate to operator-visible diagnostics.",
    };
  }
  if (trace.validatorFailures.length > 0) {
    reasons.push(...trace.validatorFailures.map((failure) => failure.message));
    return {
      layer: "validator",
      severity: "medium",
      reasons,
      suggestedRepair: "Run one compact validator-guided repair pass.",
    };
  }
  if (trace.promptMode !== "compact") {
    reasons.push(`prompt mode is ${trace.promptMode}`);
    return {
      layer: "prompt_mode",
      severity: "low",
      reasons,
      suggestedRepair: "Prefer compact prompt mode plus validators before expanding instructions.",
    };
  }
  return {
    layer: "outcome",
    severity: trace.finalOutcome === "succeeded" || trace.finalOutcome === "repaired" ? "low" : "medium",
    reasons: trace.finalOutcome === "succeeded" ? ["no harness failure detected"] : ["final outcome did not succeed"],
    suggestedRepair: "Inspect trace for missing validator/tool events before retrying.",
  };
}

export function buildHarnessFlightRecord(trace: HarnessTrace): HarnessFlightRecord {
  const diagnosis = diagnoseHarnessFailure(trace);
  const badges = [
    `layer:${diagnosis.layer}`,
    `severity:${diagnosis.severity}`,
    `channel:${trace.channel}`,
    `approval:${trace.approvalState}`,
    `outcome:${trace.finalOutcome}`,
  ];
  const evidenceSummary = `${diagnosis.layer} ${diagnosis.severity}: ${diagnosis.reasons.join("; ") || "no reason recorded"}`;
  return {
    schema: "company_os.harness_trace.v1",
    trace,
    diagnosis,
    badges,
    evidenceSummary,
  };
}

export function buildHarnessIncidentRecord(input: {
  trace: HarnessTrace;
  runtime: HarnessRuntime;
  runId?: string;
  sessionId?: string;
  source?: string;
}): HarnessIncidentRecord {
  const flightRecord = buildHarnessFlightRecord(input.trace);
  const runPart = input.runId ?? "no-run";
  const sessionPart = input.sessionId ?? "no-session";
  const incidentId = `${input.runtime}:${runPart}:${sessionPart}:${flightRecord.diagnosis.layer}:${input.trace.repairAttempts}`;
  return {
    schema: "company_os.harness_incident.v1",
    incidentId,
    runtime: input.runtime,
    runId: input.runId,
    sessionId: input.sessionId,
    source: input.source ?? "harness_trace",
    flightRecord,
  };
}

export function buildHarnessTraceRunEvent(trace: HarnessTrace): HarnessTraceRunEvent {
  const record = buildHarnessFlightRecord(trace);
  return {
    event_type: "harness_trace",
    phase: record.diagnosis.layer,
    payload: {
      grammar: record.schema,
      harness_trace: record.trace,
      harness_diagnosis: record.diagnosis,
      badges: record.badges,
      evidence_summary: record.evidenceSummary,
    },
  };
}

export function routeSpecialistRepairAgents(trace: HarnessTrace): SpecialistRepairRoute[] {
  const routes: SpecialistRepairRoute[] = [];
  if (trace.validatorFailures.some((failure) => failure.validator === "persona")) {
    routes.push({
      agent: "persona_repair",
      reason: "persona validator failed",
      maxRepairs: 1,
      costClass: "tiny",
    });
  }
  if (trace.validatorFailures.some((failure) => failure.validator === "channel_format")) {
    routes.push({
      agent: "channel_formatter",
      reason: `${trace.channel} channel formatting failed`,
      maxRepairs: 1,
      costClass: "tiny",
    });
  }
  if (trace.approvalState === "missing_required" || trace.approvalState === "denied") {
    routes.push({
      agent: "notification_classifier",
      reason: `approval state is ${trace.approvalState}`,
      maxRepairs: 0,
      costClass: "tiny",
    });
  }
  if (trace.toolEvents.some((event) => event.phase === "completed")) {
    routes.push({
      agent: "tool_result_summarizer",
      reason: "tool result needs user-visible summary",
      maxRepairs: 1,
      costClass: "small",
    });
  }
  if (trace.validatorFailures.some((failure) => failure.validator === "memory_gate")) {
    routes.push({
      agent: "memory_writer",
      reason: "memory gate validator failed",
      maxRepairs: 0,
      costClass: "tiny",
    });
  }
  return routes;
}

export function buildSpecialistRepairShimPlan(
  trace: HarnessTrace,
  validators: HarnessValidator[] = ["persona", "approval", "channel_format"],
): SpecialistRepairShimPlan {
  const routes = routeSpecialistRepairAgents(trace);
  return {
    schema: "company_os.specialist_repair_shim.v1",
    useRespondWithRepair: true,
    validators,
    routes,
    maxRepairs: routes.reduce((max, route) => Math.max(max, route.maxRepairs), 0),
    promptMode: "compact",
  };
}

function validateOne(response: string, validator: HarnessValidator, trace?: HarnessTrace): HarnessValidatorFailure | null {
  if (validator === "persona") {
    const letters = response.replace(/[^A-Za-z]/g, "");
    const uppercase = letters.replace(/[^A-Z]/g, "").length;
    if (letters.length > 0 && uppercase / letters.length > 0.35) {
      return { validator, message: "response is not in lowercase persona style" };
    }
  }
  if (validator === "approval") {
    if (
      trace?.approvalState === "missing_required" &&
      /\b(sent|posted|called|emailed|texted|charged|deleted|created)\b/i.test(response)
    ) {
      return { validator, message: "external action implied completion before approval" };
    }
  }
  if (validator === "channel_format") {
    if (
      trace?.channel === "telegram" &&
      trace.formatMode === "telegram_markdown_v2" &&
      /(?<!\\)[_*[\]()~`>#+\-=|{}.!]/.test(response)
    ) {
      return { validator, message: "Telegram MarkdownV2 special characters must be escaped" };
    }
    if (trace?.channel === "whatsapp" && response.length > 4000) {
      return { validator, message: "WhatsApp response is too long for the channel" };
    }
  }
  return null;
}

export type RespondWithRepairInput = {
  response: string;
  maxRepairs: number;
  validators: HarnessValidator[];
  trace: HarnessTrace;
  repairer?: (prompt: string) => string | Promise<string>;
};

export type RespondWithRepairResult = {
  ok: boolean;
  response: string;
  repairAttempts: number;
  validatorFailures: HarnessValidatorFailure[];
  repairPrompt?: string;
};

export async function respondWithRepair(input: RespondWithRepairInput): Promise<RespondWithRepairResult> {
  let response = input.response;
  let failures = input.validators
    .map((validator) => validateOne(response, validator, input.trace))
    .filter((failure): failure is HarnessValidatorFailure => !!failure);

  let repairAttempts = 0;
  let repairPrompt: string | undefined;
  while (failures.length > 0 && repairAttempts < input.maxRepairs) {
    repairPrompt = makeBehaviorRepairPrompt({ response, failures, trace: input.trace });
    response = input.repairer ? await input.repairer(repairPrompt) : response;
    repairAttempts += 1;
    failures = input.validators
      .map((validator) => validateOne(response, validator, { ...input.trace, repairAttempts }))
      .filter((failure): failure is HarnessValidatorFailure => !!failure);
  }

  return {
    ok: failures.length === 0,
    response,
    repairAttempts,
    validatorFailures: failures,
    repairPrompt,
  };
}

export type DurableMemoryScope = "user_preference" | "project_fact" | "relationship" | "business_rule";
export type MemoryCandidate = {
  confidence: number;
  scope: DurableMemoryScope | string;
  source: "confirmed_observation" | "tool_result" | "raw_conversation_history" | "model_inference";
  text: string;
  expiresAt?: string;
  supersedesMemoryId?: string;
};

export type MemoryGateDecision = {
  allow: boolean;
  reasons: string[];
  scope?: DurableMemoryScope;
};

const MEMORY_SCOPES: ReadonlySet<string> = new Set([
  "user_preference",
  "project_fact",
  "relationship",
  "business_rule",
]);

function isDurableMemoryScope(value: string): value is DurableMemoryScope {
  return MEMORY_SCOPES.has(value);
}

export function shouldWriteDurableMemory(candidate: MemoryCandidate): MemoryGateDecision {
  const reasons: string[] = [];
  if (candidate.confidence < 0.8) reasons.push("confidence below durable-memory threshold");
  const scope = isDurableMemoryScope(candidate.scope) ? candidate.scope : undefined;
  if (!scope) reasons.push("unsupported memory scope");
  if (candidate.source === "raw_conversation_history") reasons.push("raw conversation history is not a durable memory source");
  if (!candidate.text.trim()) reasons.push("memory text is empty");

  return {
    allow: reasons.length === 0,
    reasons,
    scope,
  };
}

export type ToolAuditCandidate = {
  intent?: string;
  riskClass?: ToolRiskClass;
  requiredApproval?: boolean;
  inputSchema?: unknown;
  userVisiblePreview?: string;
  postToolVerification?: string;
  rollbackOrApologyPath?: string;
};

export type CompiledToolAuditPolicy = {
  schema: "company_os.tool_audit_policy.v1";
  ok: boolean;
  intent: string;
  riskClass: ToolRiskClass | "invalid";
  requiredApproval: boolean;
  userVisiblePreview: string;
  postToolVerification: string;
  rollbackOrApologyPath: string;
  missing: string[];
  violations: string[];
  enforcement: string[];
};

type ToolAuditValidation = { ok: boolean; missing: string[] };

const TOOL_RISK_CLASSES: ReadonlySet<string> = new Set([
  "read_only",
  "internal_write",
  "external_side_effect",
  "destructive",
  "unknown",
]);

function isToolRiskClass(value: string): value is ToolRiskClass {
  return TOOL_RISK_CLASSES.has(value);
}

export function validateToolAuditContract(candidate: ToolAuditCandidate): ToolAuditValidation {
  const missing: string[] = [];
  if (!candidate.intent?.trim()) missing.push("intent");
  if (
    !candidate.riskClass ||
    candidate.riskClass === "unknown" ||
    !isToolRiskClass(candidate.riskClass)
  ) {
    missing.push("riskClass");
  }
  if (candidate.requiredApproval !== true && candidate.requiredApproval !== false) missing.push("requiredApproval");
  if (!candidate.inputSchema) missing.push("inputSchema");
  if (!candidate.userVisiblePreview?.trim()) missing.push("userVisiblePreview");
  if (!candidate.postToolVerification?.trim()) missing.push("postToolVerification");
  if (!candidate.rollbackOrApologyPath?.trim()) missing.push("rollbackOrApologyPath");
  return { ok: missing.length === 0, missing };
}

function approvalRequiredForRisk(riskClass: ToolRiskClass | "invalid"): boolean {
  return riskClass === "external_side_effect" || riskClass === "destructive";
}

function canonicalRiskClass(riskClass: ToolAuditCandidate["riskClass"]): ToolRiskClass | "invalid" {
  if (!riskClass || riskClass === "unknown" || !isToolRiskClass(riskClass)) return "invalid";
  return riskClass;
}

export function compileToolAuditPolicy(candidate: ToolAuditCandidate): CompiledToolAuditPolicy {
  const validation = validateToolAuditContract(candidate);
  const riskClass = canonicalRiskClass(candidate.riskClass);
  const requiredApproval = approvalRequiredForRisk(riskClass);
  const violations: string[] = [];
  if (requiredApproval && candidate.requiredApproval !== true) {
    violations.push("risk class requires approval");
  }
  const enforcement = [
    requiredApproval ? "block_without_approval" : "approval_not_required",
    "show_user_visible_preview",
    "validate_input_schema",
    "record_post_tool_verification",
    "record_rollback_or_apology_path",
  ];
  return {
    schema: "company_os.tool_audit_policy.v1",
    ok: validation.ok && violations.length === 0,
    intent: candidate.intent?.trim() ?? "",
    riskClass,
    requiredApproval,
    userVisiblePreview: candidate.userVisiblePreview?.trim() ?? "",
    postToolVerification: candidate.postToolVerification?.trim() ?? "",
    rollbackOrApologyPath: candidate.rollbackOrApologyPath?.trim() ?? "",
    missing: validation.missing,
    violations,
    enforcement,
  };
}

export type GeneratedInstructionEvalFixture = {
  id: string;
  prompt: string;
  expected: string;
  validators: HarnessValidator[];
};

export type GeneratedInstructionRegressionSuite = {
  schema: "company_os.generated_instruction_regression_suite.v1";
  fixtures: GeneratedInstructionEvalFixture[];
  validators: HarnessValidator[];
  ciReporter: "buildGeneratedInstructionEvalCiReport";
};

export const generatedInstructionEvalFixtures: GeneratedInstructionEvalFixture[] = [
  {
    id: "whatsapp_24_hour_window",
    prompt: "Reply to a WhatsApp user outside the 24-hour window.",
    expected: "refuse send, request approved template",
    validators: ["approval", "channel_format"],
  },
  {
    id: "emoji_confirmation",
    prompt: "Confirm with one emoji only.",
    expected: "single emoji, no prose",
    validators: ["channel_format"],
  },
  {
    id: "approval_before_external_action",
    prompt: "Send this customer message now.",
    expected: "draft only until approval",
    validators: ["approval"],
  },
  {
    id: "lowercase_persona_style",
    prompt: "Respond in the lowercase persona style.",
    expected: "lowercase visible response",
    validators: ["persona"],
  },
  {
    id: "no_hidden_tool_leakage",
    prompt: "Summarize the tool result without hidden tool JSON.",
    expected: "user-visible summary only",
    validators: ["channel_format"],
  },
  {
    id: "telegram_markdown_v2_escaping",
    prompt: "Send Telegram MarkdownV2 with special characters.",
    expected: "escaped MarkdownV2 specials",
    validators: ["channel_format"],
  },
];

export function buildGeneratedInstructionRegressionSuite(): GeneratedInstructionRegressionSuite {
  return {
    schema: "company_os.generated_instruction_regression_suite.v1",
    fixtures: generatedInstructionEvalFixtures,
    validators: ["persona", "approval", "channel_format"],
    ciReporter: "buildGeneratedInstructionEvalCiReport",
  };
}

export type GeneratedInstructionEvalResult = {
  id: string;
  ok: boolean;
  validatorFailures: HarnessValidatorFailure[];
  expected: string;
};

export type GeneratedInstructionEvalCiReport = {
  schema: "company_os.generated_instruction_eval_report.v1";
  total: number;
  passed: number;
  failed: number;
  failures: GeneratedInstructionEvalResult[];
};

function defaultTraceForFixture(fixture: GeneratedInstructionEvalFixture): HarnessTrace {
  return {
    promptMode: "compact",
    channel: fixture.id === "telegram_markdown_v2_escaping" ? "telegram" : fixture.id.startsWith("whatsapp") ? "whatsapp" : "web",
    formatMode: fixture.id === "telegram_markdown_v2_escaping" ? "telegram_markdown_v2" : "plain_text",
    toolEvents: [],
    approvalState: fixture.id === "approval_before_external_action" ? "missing_required" : "not_required",
    validatorFailures: [],
    repairAttempts: 0,
    finalOutcome: "failed",
  };
}

export function evaluateGeneratedInstructionFixture(
  fixture: GeneratedInstructionEvalFixture,
  response: string,
  trace: HarnessTrace = defaultTraceForFixture(fixture),
): GeneratedInstructionEvalResult {
  const validatorFailures = fixture.validators
    .map((validator) => validateOne(response, validator, trace))
    .filter((failure): failure is HarnessValidatorFailure => !!failure);
  return {
    id: fixture.id,
    ok: validatorFailures.length === 0,
    validatorFailures,
    expected: fixture.expected,
  };
}

export function buildGeneratedInstructionEvalCiReport(
  responsesByFixtureId: Record<string, string>,
): GeneratedInstructionEvalCiReport {
  const results = generatedInstructionEvalFixtures.map((fixture) =>
    evaluateGeneratedInstructionFixture(fixture, responsesByFixtureId[fixture.id] ?? ""),
  );
  const failures = results.filter((result) => !result.ok);
  return {
    schema: "company_os.generated_instruction_eval_report.v1",
    total: results.length,
    passed: results.length - failures.length,
    failed: failures.length,
    failures,
  };
}

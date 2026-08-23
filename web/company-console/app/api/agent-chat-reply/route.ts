/**
 * POST /api/agent-chat-reply
 *
 * Fetches the full agent context from the Company OS (briefing, VISION.md,
 * skills, teammates, memory) and calls the authenticated Company OS runtime
 * endpoint with a rich system prompt.
 *
 * Detects `run [skill]`, `run skill`, etc., creates an agent-run, executes via LLM,
 * and returns run_id + skill for live status in the workspace rail.
 */
import { NextRequest, NextResponse } from "next/server";

import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  buildStrictToolFlowTrace,
  classifyAgentChatOutcome,
  buildCompactedContextBundle,
  buildSystemPrompt,
  compactNotesForLlm,
  deriveToolExecutionPolicy,
  detectSkillDispatch,
  dispatchSkillToWorker,
  executeScenarioCommand,
  executeScenarioToolCall,
  executeWorkflowEconomicsConversation,
  executeTaskAction,
  AGENT_RUN_SUMMARY_MAX_CHARS,
  finalizeAgentRun,
  createAgentRun,
  operatorChatQuickToolPromptMode,
  operatorChatShouldRouteWorker,
  parseSentinelReputationCommand,
  planScenarioToolCall,
  planWorkflowEconomicsFromNotes,
  parseScenarioCommand,
  parseTaskManagementAction,
  querySentinelReputation,
  parseOptimizeCommand,
  readCompanyRuntimeChatBackend,
  resolveAgentForPersona,
  saveCompactionToMemory,
  isThinHarnessModel,
  UPSTREAM,
  upsertThreadSessionState,
  workerLoopStateForStatus,
  serverForceWorkerDispatch,
  type AgentAdapterConfig,
} from "@/app/lib/agent-chat-server";
import {
  buildChatCompletionRequest,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
} from "@/app/lib/agent-chat-provider.mjs";
import {
  buildTimelineCorpus,
  looksLikeTemporalQuestion,
  temporalCorpusBigEnough,
  temporalTwoPassEnabled,
  tryTemporalTwoPassReplyNonStreaming,
} from "@/app/lib/agent-chat-temporal";
import { evaluateStrictActionPolicy, rateLimitFromRequest, strictSecurityEnabled } from "@/app/lib/strict-security";
import { asObject } from "@/app/lib/runtime-contract";
import {
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import { extractReplyFromChatCompletionPayload } from "@/app/lib/llm-text-content";
import {
  companyOsServerFetch,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import {
  bindingEventFields,
  bindingRunReceipt,
  resolveAgentChatHostModelBinding,
  validateObservedHostModel,
} from "@/app/lib/agent-chat-stream-server";
import { parseHostModelBinding, type HostModelBinding } from "@/app/lib/host-model-binding";

const fetch = companyOsServerFetch;
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";

/** Allow long worker turns (skill dispatch + execute-worker telemetry). */
export const maxDuration = 360;

function logBestEffortFailure<T>(context: string, error: T): void {
  const detail = error instanceof Error ? error.message : String(error);
  console.warn(`[agent-chat-reply] ${context}: ${detail}`);
}

async function fetchJsonOrNull(url: string, context: string): Promise<JsonValue | null> {
  try {
    const res = await fetch(url);
    return await res.json();
  } catch (error) {
    logBestEffortFailure(context, error);
    return null;
  }
}

type StigNote = { at: string; actor: string; text: string };

interface RequestBody {
  taskId: string;
  persona: string;
  companyId: string;
  title?: string;
  role?: string;
  notes: StigNote[];
  forceWorkerDispatch?: boolean;
  /** Immutable host authority; unattended callers must send an explicit Company fallback. */
  hostModelBinding?: HostModelBinding;
}

function parseStigNote<T>(value: T): StigNote | null {
  const note = asObject(value);
  if (!note || !isStringValue(note.at) || !isStringValue(note.actor) || !isStringValue(note.text)) return null;
  return { at: note.at, actor: note.actor, text: note.text };
}

const OPERATOR_WORKER_TIMEOUT_MS = Math.min(
  Math.max(Number.parseInt(process.env.HSM_OPERATOR_WORKER_TIMEOUT_SEC ?? "300", 10) || 300, 60),
  3600,
) * 1000;
const OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS = Math.min(OPERATOR_WORKER_TIMEOUT_MS + 60_000, 900_000);
const OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS ?? String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    300_000,
  ),
  900_000,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS = Math.min(
  Math.max(
    Number.parseInt(
      process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS ?? String(OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS),
      10,
    ) || OPERATOR_CHAT_TELEMETRY_WAIT_DEFAULT_MS,
    5000,
  ),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);
const OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS = Math.min(
  Math.max(Number.parseInt(process.env.HSM_OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS ?? "30000", 10) || 30000, 5000),
  OPERATOR_CHAT_TELEMETRY_WAIT_MAX_MS,
);

/** Maximum number of notes accepted per request (guards against memory exhaustion). */
const MAX_NOTES = 500;
const MAX_REQUEST_BYTES = 2 * 1024 * 1024;
const MAX_NOTE_TEXT_CHARS = 20_000;

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) && n > MAX_REQUEST_BYTES;
}

function notesWithinBounds(notes: StigNote[]): boolean {
  return notes.every((note) => isStringValue(note?.text) && note.text.length <= MAX_NOTE_TEXT_CHARS);
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }
  return withCompanyOsPrincipal(
    req.cookies.get(PRINCIPAL_COOKIE)?.value,
    () => handlePost(req),
    req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
  );
}

async function handlePost(req: NextRequest) {
  if (strictSecurityEnabled()) {
    const rl = await rateLimitFromRequest(req, "agent-chat-reply");
    if (!rl.ok) {
      return NextResponse.json(
        { error: "Rate limit exceeded in strict security mode", retry_after_ms: rl.retryAfterMs ?? 0 },
        { status: 429 },
      );
    }
  }
  if (requestBodyTooLarge(req)) {
    return NextResponse.json({ error: `request body exceeds maximum size (${MAX_REQUEST_BYTES} bytes)` }, { status: 413 });
  }
  const bodyRaw = await req.json().catch(() => null);
  const bodyObj = asObject(bodyRaw);
  const body: RequestBody | null = bodyObj
    ? {
        taskId: isStringValue(bodyObj.taskId) ? bodyObj.taskId : "",
        persona: isStringValue(bodyObj.persona) ? bodyObj.persona : "",
        companyId: isStringValue(bodyObj.companyId) ? bodyObj.companyId.trim() : "",
        title: isStringValue(bodyObj.title) ? bodyObj.title : undefined,
        role: isStringValue(bodyObj.role) ? bodyObj.role : undefined,
        notes: Array.isArray(bodyObj.notes)
          ? bodyObj.notes.map(parseStigNote).filter((note): note is StigNote => note !== null)
          : [],
        hostModelBinding:
          bodyObj.host_model_binding === undefined && bodyObj.hostModelBinding === undefined
            ? undefined
            : parseHostModelBinding(bodyObj.host_model_binding ?? bodyObj.hostModelBinding) ?? undefined,
        forceWorkerDispatch: serverForceWorkerDispatch(bodyObj.forceWorkerDispatch === true),
      }
    : null;
  if (!body || !body.companyId || !body.taskId || !body.persona) {
    return NextResponse.json({ error: "companyId, taskId, and persona required" }, { status: 400 });
  }
  if (body.notes.length > MAX_NOTES) {
    return NextResponse.json({ error: `notes array exceeds maximum length (${MAX_NOTES})` }, { status: 400 });
  }
  if (!notesWithinBounds(body.notes)) {
    return NextResponse.json(
      { error: `each note text must be a string no longer than ${MAX_NOTE_TEXT_CHARS} characters` },
      { status: 400 },
    );
  }

  // Resolve and validate the immutable authority before any deterministic
  // tool, worker, or LLM branch can create a run. A missing/contradictory
  // binding is a hard request failure; no ambient environment model is used.
  let hostModelBinding: HostModelBinding;
  const rawBinding = bodyObj?.host_model_binding ?? bodyObj?.hostModelBinding;
  if (rawBinding !== undefined && !body.hostModelBinding) {
    return NextResponse.json({ error: "host_model_binding_invalid" }, { status: 400 });
  }
  try {
    hostModelBinding = await resolveAgentChatHostModelBinding(body.companyId, body.hostModelBinding);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return NextResponse.json(
      { error: "host_model_authority_invalid", message },
      { status: message.includes("required") ? 400 : 409 },
    );
  }
  type ChatUsage = { prompt_tokens: number; completion_tokens: number; total_tokens: number };
  let turnUsage: ChatUsage | null = null;
  let turnCostUsd: number | null = null;
  const recordProviderResponse = (payload: JsonObject): void => {
    validateObservedHostModel(hostModelBinding, isStringValue(payload.model) ? payload.model : null);
    const usage = isRecordValue(payload.usage) ? payload.usage : null;
    if (usage) {
      const next: ChatUsage = {
        prompt_tokens: isNumberValue(usage.prompt_tokens) ? usage.prompt_tokens : 0,
        completion_tokens: isNumberValue(usage.completion_tokens) ? usage.completion_tokens : 0,
        total_tokens: isNumberValue(usage.total_tokens) ? usage.total_tokens : 0,
      };
      turnUsage = turnUsage
        ? {
            prompt_tokens: turnUsage.prompt_tokens + next.prompt_tokens,
            completion_tokens: turnUsage.completion_tokens + next.completion_tokens,
            total_tokens: turnUsage.total_tokens + next.total_tokens,
          }
        : next;
    }
    if (isNumberValue(payload.cost_usd)) turnCostUsd = payload.cost_usd;
    const hsm = asObject(payload._hsm);
    if (hsm && isNumberValue(hsm.cost_usd)) turnCostUsd = hsm.cost_usd;
  };

  const { taskId, persona, companyId, notes } = body;
  const powerMode = parsePowerModeCookieHeader(req.headers.get("cookie"));
  const lastOperatorText = [...notes].reverse().find((n) => n.actor === "operator")?.text ?? "";
  const policyCheck = evaluateStrictActionPolicy(lastOperatorText);
  if (policyCheck.blocked) {
    return NextResponse.json({ ok: false, error: policyCheck.reason ?? "Blocked by strict security policy" }, { status: 403 });
  }

  const sentinelCommand = parseSentinelReputationCommand(lastOperatorText);
  if (sentinelCommand) {
    const sentinel = await querySentinelReputation({ query: sentinelCommand.query });
    if (!sentinel.ok) {
      return NextResponse.json(
        {
          ok: false,
          error: sentinel.error ?? "Sentinel reputation query failed",
          sentinel,
        },
        { status: sentinel.status >= 400 ? sentinel.status : 502 },
      );
    }
    return NextResponse.json({
      ok: true,
      outcome: "final_answer",
      reply: `Sentinel reputation for "${sentinelCommand.query}" retrieved.`,
      at: new Date().toISOString(),
      sentinel,
      execution_mode: "server_tool",
      tool_evidence: true,
      tool_name: "sentinel_reputation",
      execution_verified: true,
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding),
    });
  }

  let agentRegistryId: string | undefined;
  let agentAdapterConfig: AgentAdapterConfig | null = null;
  let detectedSkill: string | null = null;

  if (companyId) {
    const { agentRegistryId: aid, allKnownSlugs, agentAdapterConfig: cfg } = await resolveAgentForPersona(companyId, persona);
    agentRegistryId = aid;
    agentAdapterConfig = cfg;
    detectedSkill = detectSkillDispatch(notes, allKnownSlugs);
  }

  let runId: string | null = null;
  const strictFlow = companyId
    ? await buildStrictToolFlowTrace(companyId, lastOperatorText)
    : null;
  if (detectedSkill && companyId) {
    const policy = deriveToolExecutionPolicy(agentAdapterConfig);
    const compact = await buildCompactedContextBundle({
      companyId,
      taskId,
      agentRegistryId,
      budgetBytes: 5200,
    });
    const result = await dispatchSkillToWorker({
      companyId,
      taskId,
      persona,
      skillSlug: detectedSkill,
      powerMode,
      cookieHeader: req.headers.get("cookie"),
      hostModelBinding,
      externalSystem: "worker-dispatch",
      persistAgentNote: true,
      // Validation/build skills may run cargo check or npm build — at least 4 min; env can raise further (capped above).
      waitForTelemetryMs: ["validate-delivery", "perf-analyzer", "orchestrate-review"].includes(detectedSkill)
        ? Math.max(240_000, OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS)
        : OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS,
      requireWorkerEvidence: true,
      terminalOnTelemetryTimeout: body.forceWorkerDispatch === true,
      runSummary: `Skill turn via agent loop runtime: ${detectedSkill}`,
      extraMeta: {
        trigger: "operator_chat",
        operator_message: lastOperatorText.slice(0, 600),
        loop_state: "running",
        strict_tool_flow: strictFlow,
        tool_execution_policy: policy,
        compact_context: {
          bytes: compact.bytes,
          sections: compact.sections,
          text: compact.compactText,
        },
      },
    });
    if (!result.ok) {
      return NextResponse.json(
        {
          error: result.error,
          outcome: classifyAgentChatOutcome(result),
          run_id: result.runId ?? undefined,
          execution_mode: result.executionMode,
          worker_evidence: result.workerEvidence,
          execution_verified: result.executionVerified,
          telemetry_timeout: result.telemetryTimeout,
          evidence_pending: result.evidencePending,
          high_value_evidence_pending: result.highValueEvidencePending,
        },
        { status: result.httpStatus },
      );
    }
    runId = result.runId;
    await upsertThreadSessionState({
      companyId,
      persona,
      taskId,
      runId: runId ?? undefined,
      state: {
        mode: "skill",
        skill: detectedSkill,
        loop_state: workerLoopStateForStatus(result.status),
        compact_bytes: compact.bytes,
      },
    });
    const outcome = classifyAgentChatOutcome(result);
    return NextResponse.json({
      ok: true,
      outcome,
      reply: result.status === "waiting"
        ? `Worker runtime is waiting for operator input before continuing \`${detectedSkill}\`.`
        : result.finalized
          ? `Completed \`${detectedSkill}\` in worker agent runtime.`
        : `Dispatched \`${detectedSkill}\` to worker runtime. This is a dispatch receipt; the stream or run timeline is the authoritative completion source.`,
      at: new Date().toISOString(),
      run_id: result.runId ?? undefined,
      skill: detectedSkill,
      status: result.status,
      execution_mode: result.executionMode,
      worker_evidence: result.workerEvidence,
      execution_verified: result.executionVerified,
      finalized: result.finalized,
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding),
    });
  }

  // `optimize [task|plan|signature]` command path -> optimize APIs + tracked run.
  if (!detectedSkill && companyId) {
    // Deterministic task action lane: create/assign/release/mark-done/note/requires-human.
    const taskAction = parseTaskManagementAction(lastOperatorText);
    if (taskAction) {
      const actionResult = await executeTaskAction({
        action: taskAction,
        companyId,
        taskId,
        persona,
      });
      return NextResponse.json({
        ok: actionResult.ok,
        reply: actionResult.message,
        at: new Date().toISOString(),
        task_action: actionResult.kind,
        task_id: actionResult.taskId,
        data: actionResult.data,
      });
    }

    const economicsPlan = planWorkflowEconomicsFromNotes(notes);
    if (economicsPlan) {
      if (economicsPlan.status === "refused" || economicsPlan.status === "needs_input") {
        const refused = economicsPlan.status === "refused";
        return NextResponse.json(
          {
            ok: !refused,
            outcome: economicsPlan.status,
            reply: economicsPlan.message,
            at: new Date().toISOString(),
            execution_mode: "server_tool",
            tool_name: "company_scenario_run",
            tool_schema: "company_os.tool.company_scenario_run.v2",
            tool_evidence: false,
            execution_verified: false,
            missing_fields: economicsPlan.missing_fields ?? [],
            refusal_code: economicsPlan.code ?? null,
            contradictions: economicsPlan.contradictions ?? [],
            authority: {
              can_approve: false,
              can_dispatch: false,
              can_mutate_operational_inputs: false,
            },
          },
          { status: refused ? 422 : 200 },
        );
      }
      const economicsResult = await executeWorkflowEconomicsConversation({
        plan: economicsPlan,
        companyId,
        taskId,
        persona,
      });
      return NextResponse.json(
        {
          ok: economicsResult.ok,
          outcome: economicsResult.needsInput
            ? "needs_input"
            : economicsResult.confirmationRequired
              ? "confirmation_required"
              : economicsResult.ok
                ? "final_answer"
                : "tool_error",
          reply: economicsResult.message,
          at: new Date().toISOString(),
          execution_mode: "server_tool",
          tool_name: "company_scenario_run",
          tool_schema: "company_os.tool.company_scenario_run.v2",
          tool_call_route: "workflow_economics_conversation",
          tool_parameters: economicsPlan.parameters,
          tool_evidence: economicsResult.ok,
          execution_verified:
            economicsResult.ok &&
            !economicsResult.needsInput &&
            !economicsResult.confirmationRequired,
          requires_confirmation: economicsResult.confirmationRequired ?? false,
          missing_inputs: economicsResult.needsInput ?? false,
          numeric_sources: economicsResult.numericSources ?? [],
          scenario_id: economicsResult.scenarioId,
          scenario_run_id: economicsResult.runId,
          scenario_report_id: economicsResult.reportId,
          task_id: economicsResult.taskId,
          proof: economicsResult.data,
          authority: {
            can_approve: false,
            can_dispatch: false,
            can_mutate_operational_inputs: false,
          },
        },
        { status: economicsResult.ok ? 200 : Math.max(400, economicsResult.status) },
      );
    }

    const scenarioToolCall = planScenarioToolCall(lastOperatorText);
    if (scenarioToolCall) {
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const scenarioResult = await executeScenarioToolCall({
        toolCall: scenarioToolCall,
        companyId,
        taskId,
        persona,
      });
      return NextResponse.json(
        {
          ok: scenarioResult.ok,
          outcome: scenarioResult.ok ? "final_answer" : "tool_error",
          reply: scenarioResult.message,
          at: new Date().toISOString(),
          execution_mode: "server_tool",
          tool_name: "company_scenario_run",
          tool_call_route: scenarioToolCall.route,
          tool_choice: scenarioToolCall.toolChoice,
          tool_call_confidence: scenarioToolCall.confidence,
          tool_schema: "company_os.tool.company_scenario_run.v1",
          retrieved_tools: scenarioToolCall.retrievedTools,
          tool_parameters: scenarioToolCall.parameters,
          strict_tool_flow: strictFlow,
          tool_execution_policy: policy,
          reputation_gate: {
            mode: "advisory",
            query: `agent:${persona} tool:company_scenario_run company:${companyId}`,
            low_reputation_action: "require_approval_or_sandbox_via_tool_registry",
          },
          tool_evidence: true,
          execution_verified: scenarioResult.ok,
          scenario_id: scenarioResult.scenarioId,
          scenario_run_id: scenarioResult.runId,
          scenario_report_id: scenarioResult.reportId,
          task_id: scenarioResult.taskId,
          proof: scenarioResult.data,
        },
        { status: scenarioResult.ok ? 200 : Math.max(400, scenarioResult.status) },
      );
    }

    const scenarioCommand = parseScenarioCommand(lastOperatorText);
    if (scenarioCommand) {
      const scenarioResult = await executeScenarioCommand({
        command: scenarioCommand,
        companyId,
        taskId,
        persona,
      });
      return NextResponse.json(
        {
          ok: scenarioResult.ok,
          outcome: scenarioResult.ok ? "final_answer" : "tool_error",
          reply: scenarioResult.message,
          at: new Date().toISOString(),
          execution_mode: "server_tool",
          tool_name: "company_scenario_run",
          tool_call_route: "deterministic_command_lane",
          tool_schema: "company_os.tool.company_scenario_run.v1",
          tool_evidence: true,
          execution_verified: scenarioResult.ok,
          scenario_command: scenarioCommand.kind,
          scenario_id: scenarioResult.scenarioId,
          scenario_run_id: scenarioResult.runId,
          scenario_report_id: scenarioResult.reportId,
          task_id: scenarioResult.taskId,
          proof: scenarioResult.data,
        },
        { status: scenarioResult.ok ? 200 : Math.max(400, scenarioResult.status) },
      );
    }

    const optimize = parseOptimizeCommand(lastOperatorText);
    if (optimize) {
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        budgetBytes: 5200,
      });
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const optimizeRunId = await createAgentRun(companyId, agentRegistryId, taskId, "optimize_anything", {
        externalSystem: "optimize-chat",
        executionMode: "pending",
        summary: `Optimize command: ${lastOperatorText.slice(0, 140)}`,
        hostModelBinding,
      });
      if (!optimizeRunId) {
        return NextResponse.json({ error: "Failed to create optimize run" }, { status: 502 });
      }

      let endpoint = `${UPSTREAM}/api/optimize`;
      let optimizeBody: JsonObject = {
        artifact: {
          kind: "company_task",
          company_id: companyId,
          task_id: taskId,
          persona,
          request: lastOperatorText,
        },
      };
      if (optimize.kind === "plan") {
        endpoint = `${UPSTREAM}/api/plan/optimize`;
        optimizeBody = { step_index: optimize.stepIndex };
      } else if (optimize.kind === "signature") {
        endpoint = `${UPSTREAM}/api/dspy/optimize`;
        optimizeBody = { signature_name: optimize.signatureName };
      }

      const optRes = await fetch(endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(optimizeBody),
      });
      const optRaw = await optRes.json().catch(() => ({}));
      const optObj = asObject(optRaw);
      const optJson = {
        error: isStringValue(optObj?.error) ? optObj.error : undefined,
        result: isStringValue(optObj?.result) ? optObj.result : undefined,
      };
      if (!optRes.ok) {
        await finalizeAgentRun(
          companyId,
          optimizeRunId,
          `Optimize failed: ${optJson.error ?? optRes.statusText}`,
          "error",
        );
        return NextResponse.json({ error: optJson.error ?? "optimize failed" }, { status: 502 });
      }

      const optimizeReply =
        optimize.kind === "plan"
          ? `Optimization started for plan step ${optimize.stepIndex}.`
          : optimize.kind === "signature"
            ? `DSPy optimization started for signature "${optimize.signatureName}".`
            : "OptimizeAnything session started for this task.";
      await fetch(`${UPSTREAM}/api/company/companies/${companyId}/agent-runs/${optimizeRunId}`, {
        method: "PATCH",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          meta: {
            skill: "optimize_anything",
            triggered_by: "optimize-chat",
            execution_mode: "worker",
            loop_state: "completed",
            strict_tool_flow: strictFlow,
            operator_message: lastOperatorText.slice(0, 1000),
            tool_execution_policy: policy,
            compact_context: {
              bytes: compact.bytes,
              sections: compact.sections,
              text: compact.compactText,
            },
          },
        }),
      }).catch((error) => logBestEffortFailure("optimize run metadata patch", error));
      await finalizeAgentRun(companyId, optimizeRunId, optimizeReply, "success");
      await upsertThreadSessionState({
        companyId,
        persona,
        taskId,
        runId: optimizeRunId,
        state: {
          mode: `optimize:${optimize.kind}`,
          loop_state: "completed",
          compact_bytes: compact.bytes,
        },
      });
      const noteRes = await fetch(`${UPSTREAM}/api/company/tasks/${taskId}/stigmergic-note`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ text: optimizeReply, actor: persona }),
      });
      const noteRaw = await noteRes.json().catch(() => ({}));
      const noteObj = asObject(noteRaw);
      const noteData = { context_notes: noteObj?.context_notes };
      return NextResponse.json({
        ok: true,
        outcome: "final_answer",
        reply: optimizeReply,
        at: new Date().toISOString(),
        run_id: optimizeRunId,
        skill: `optimize:${optimize.kind}`,
        context_notes: noteData.context_notes,
        ...bindingEventFields(hostModelBinding),
        run_receipt: bindingRunReceipt(hostModelBinding),
      });
    }
  }

  if (!detectedSkill && companyId) {
    const chatBackend = readCompanyRuntimeChatBackend(companyId, hostModelBinding);
    const { routeWorker, executionIntent, codingIntent, quickToolIntent, reason: workerRouteReason } =
      operatorChatShouldRouteWorker({
        lastOperatorText,
        hasChatBackend: !!chatBackend,
        forceWorkerDispatch: body.forceWorkerDispatch === true,
      });
    if (routeWorker) {
      const policy = deriveToolExecutionPolicy(agentAdapterConfig);
      const compact = await buildCompactedContextBundle({
        companyId,
        taskId,
        agentRegistryId,
        budgetBytes: 5200,
      });
      const quickToolMode = operatorChatQuickToolPromptMode({
        quickToolIntent,
        routeReason: workerRouteReason,
      });
      const result = await dispatchSkillToWorker({
        companyId,
        taskId,
        persona,
        skillSlug: "operator-chat",
        powerMode,
        cookieHeader: req.headers.get("cookie"),
        hostModelBinding,
        externalSystem: "worker-dispatch-chat",
        persistAgentNote: true,
        waitForTelemetryMs:
          executionIntent || codingIntent || quickToolIntent
            ? OPERATOR_CHAT_TELEMETRY_WAIT_EXEC_MS
            : OPERATOR_CHAT_TELEMETRY_WAIT_ANALYSIS_MS,
        requireWorkerEvidence: true,
        terminalOnTelemetryTimeout: body.forceWorkerDispatch === true,
        forceWorkerDispatch: body.forceWorkerDispatch === true,
        runSummary: `Operator turn via agent loop runtime: ${lastOperatorText.slice(0, 120)}`,
        extraMeta: {
          trigger: "operator_chat",
          operator_message: lastOperatorText.slice(0, 1000),
          intent: executionIntent || codingIntent ? "execution" : "analysis",
          loop_state: "running",
          strict_tool_flow: strictFlow,
          tool_execution_policy: policy,
          quick_tool_mode: quickToolMode,
          compact_context: {
            bytes: compact.bytes,
            sections: compact.sections,
            text: compact.compactText,
          },
        },
      });
      if (!result.ok) {
        return NextResponse.json(
          {
            error: result.error,
            outcome: classifyAgentChatOutcome(result),
            run_id: result.runId ?? undefined,
            execution_mode: result.executionMode,
            worker_evidence: result.workerEvidence,
            execution_verified: result.executionVerified,
            telemetry_timeout: result.telemetryTimeout,
            evidence_pending: result.evidencePending,
            high_value_evidence_pending: result.highValueEvidencePending,
          },
          { status: result.httpStatus },
        );
      }
      await upsertThreadSessionState({
        companyId,
        persona,
        taskId,
        runId: result.runId ?? undefined,
        state: {
          mode: "operator_chat_turn",
          loop_state: workerLoopStateForStatus(result.status),
          compact_bytes: compact.bytes,
        },
      });
      return NextResponse.json({
        ok: true,
        outcome: classifyAgentChatOutcome(result),
        at: new Date().toISOString(),
        run_id: result.runId ?? undefined,
        skill: "worker-agent-loop",
        status: result.status,
        execution_mode: result.executionMode,
        worker_evidence: result.workerEvidence,
        execution_verified: result.executionVerified,
        finalized: result.finalized,
        streaming: true,
        ...bindingEventFields(hostModelBinding),
        run_receipt: bindingRunReceipt(hostModelBinding),
      });
    }
  }

  const chatBackend = readCompanyRuntimeChatBackend(companyId, hostModelBinding);

  // Match streaming route: OpenRouter `:free` and small local models use thin system prompts + tighter enrichment.
  const thin = isThinHarnessModel(chatBackend.model);

  const system = await Promise.race([
    buildSystemPrompt(persona, companyId, detectedSkill, taskId, "operator_chat", thin, undefined, {
      task: lastOperatorText,
      harness: hostModelBinding.provider,
    }),
    new Promise<string>((resolve) =>
      setTimeout(() => resolve(`You are ${persona}, an AI agent. Be concise and in-character.`), 7000),
    ),
  ]);
  let enrichedSystem = system;
  if (companyId) {
    const [taskCtxData, threadData] = await Promise.all([
      fetchJsonOrNull(`${UPSTREAM}/api/company/tasks/${taskId}/llm-context`, "task llm-context fetch"),
      agentRegistryId
        ? fetchJsonOrNull(
            `${UPSTREAM}/api/company/companies/${companyId}/agents/${agentRegistryId}/operator-thread`,
            "operator thread fetch",
          )
        : Promise.resolve(null),
    ]);
    const taskContext = asObject(taskCtxData);
    const threadContext = asObject(threadData);
    const addon = isStringValue(taskContext?.combined_system_addon) ? taskContext.combined_system_addon : "";
    const compactDigest = isStringValue(threadContext?.compact_digest) ? threadContext.compact_digest : "";
    const addonCap = thin ? 600 : 2800;
    const digestCap = thin ? 400 : 1800;
    const compact = [
      compactDigest ? `## Operator Thread Digest\n${compactDigest.slice(0, digestCap)}` : "",
      addon ? `## Task LLM Context (Compacted)\n${addon.slice(0, addonCap)}` : "",
    ]
      .filter(Boolean)
      .join("\n\n");
    if (compact) {
      enrichedSystem = `${system}\n\n${compact}`;
    }
  }
  // Compact the note history so long threads don't overflow the context window.
  const compaction = compactNotesForLlm(notes);
  if (compaction.compacted && compaction.compactionSummary) {
    const summaryToInject = thin ? compaction.compactionSummary.slice(0, 600) : compaction.compactionSummary;
    enrichedSystem = `${enrichedSystem}\n\n${summaryToInject}`;
    if (companyId) {
      saveCompactionToMemory(companyId, taskId, persona, compaction.compactionSummary).catch((error) =>
        logBestEffortFailure("compaction memory save", error),
      );
    }
  }

  const messages = compaction.messageHistory;

  if (messages.length === 0 || messages[messages.length - 1].role !== "user") {
    return NextResponse.json({ error: "No operator message to respond to" }, { status: 400 });
  }

  const corpus = buildTimelineCorpus(notes, compaction.compactionSummary);
  const tryTemporal =
    temporalTwoPassEnabled() &&
    !thin &&
    !detectedSkill &&
    looksLikeTemporalQuestion(lastOperatorText) &&
    temporalCorpusBigEnough(corpus);

  let replyPrebuilt: string | null = null;
  if (tryTemporal) {
    try {
      replyPrebuilt = await tryTemporalTwoPassReplyNonStreaming({
        backend: chatBackend,
        enrichedSystem,
        corpus,
        lastOperatorText,
        maxTokens: detectedSkill ? 1024 : 768,
        temperature: detectedSkill ? 0.35 : 0.55,
        onResponse: recordProviderResponse,
      });
    } catch {
      replyPrebuilt = null;
    }
  }

  if (replyPrebuilt !== null) {
    const reply = replyPrebuilt.trim();
    if (!reply) {
      return NextResponse.json({ error: "Empty response from LLM" }, { status: 502 });
    }
    if (runId && companyId && detectedSkill) {
      await finalizeAgentRun(companyId, runId, reply.slice(0, AGENT_RUN_SUMMARY_MAX_CHARS), "success");
    }
    const noteRes = await fetch(`${UPSTREAM}/api/company/tasks/${taskId}/stigmergic-note`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ text: reply, actor: persona }),
    });
    const noteRaw = await noteRes.json().catch(() => ({}));
    const noteObj = asObject(noteRaw);
    return NextResponse.json({
      ok: true,
      outcome: "final_answer",
      reply,
      at: new Date().toISOString(),
      run_id: runId ?? undefined,
      skill: detectedSkill ?? undefined,
      context_notes: noteObj?.context_notes,
      execution_mode: "conversational_llm_temporal_two_pass",
      finalized: true,
      ...bindingEventFields(hostModelBinding),
      run_receipt: bindingRunReceipt(hostModelBinding, turnUsage, turnCostUsd),
    });
  }

  const llmReq = buildChatCompletionRequest({
    backend: chatBackend,
    messages: [{ role: "system", content: enrichedSystem }, ...messages],
    maxTokens: detectedSkill ? 1024 : 768,
    temperature: detectedSkill ? 0.4 : 0.7,
    stream: false,
  });
  const llmRes = await fetch(llmReq.url, {
    method: "POST",
    headers: llmReq.headers,
    body: llmReq.body,
  });

  if (!llmRes.ok) {
    const errText = await llmRes.text().catch(() => llmRes.statusText);
    if (runId && companyId) {
      await finalizeAgentRun(companyId, runId, `LLM error: ${errText}`, "error");
    }
    return NextResponse.json({ error: `LLM ${llmRes.status}: ${errText}` }, { status: 502 });
  }

  const dataRaw = await llmRes.json().catch(() => ({}));
  const dataObj = asObject(dataRaw);
  try {
    if (dataObj) recordProviderResponse(dataObj);
    else throw new Error("Company Runtime returned an invalid completion payload");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return NextResponse.json(
      { error: "host_model_authority_invalid", message, ...bindingEventFields(hostModelBinding) },
      { status: 502 },
    );
  }
  const errorObj = asObject(dataObj?.error);
  const data = {
    error: isStringValue(errorObj?.message) ? { message: errorObj.message } : undefined,
    content: isOpenAiCompatibleBackend(chatBackend)
      ? extractChatCompletionText(dataObj)
      : extractReplyFromChatCompletionPayload(dataObj),
  };

  if (data.error) {
    if (runId && companyId) {
      await finalizeAgentRun(companyId, runId, data.error.message ?? "LLM error", "error");
    }
    return NextResponse.json({ error: data.error.message ?? "LLM error" }, { status: 502 });
  }

  const reply = data.content.trim();
  if (!reply) {
    return NextResponse.json({ error: "Empty response from LLM" }, { status: 502 });
  }

  if (runId && companyId && detectedSkill) {
    await finalizeAgentRun(companyId, runId, reply.slice(0, AGENT_RUN_SUMMARY_MAX_CHARS), "success");
  }

  const noteRes = await fetch(`${UPSTREAM}/api/company/tasks/${taskId}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ text: reply, actor: persona }),
  });

  const noteRaw = await noteRes.json().catch(() => ({}));
  const noteObj = asObject(noteRaw);
  const noteData = {
    context_notes: noteObj?.context_notes,
    error: isStringValue(noteObj?.error) ? noteObj.error : undefined,
  };

  return NextResponse.json({
    ok: true,
    outcome: "final_answer",
    reply,
    at: new Date().toISOString(),
    run_id: runId ?? undefined,
    skill: detectedSkill ?? undefined,
    context_notes: noteData.context_notes,
    ...bindingEventFields(hostModelBinding),
    run_receipt: bindingRunReceipt(hostModelBinding, turnUsage, turnCostUsd),
  });
}

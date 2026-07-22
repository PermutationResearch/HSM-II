/**
 * Agent-chat ↔ extracted harnesses ↔ Continual Harness ↔ Fil One.
 *
 * Keeps small-model (Ollama) operator chat on execute-worker while layering:
 * - meta-harness active config → execute-worker prompt merge
 * - versioned harness policy (Continual Harness H = p slice)
 * - optional Ax Gate via claude-harness /run-ax (Ollama provider for local models)
 * - live turn JSONL for refiner passes (2605.09998 eval-side loop)
 * - Fil One blob persistence for turn artifacts
 */
import { access, appendFile, mkdir, open, readFile, stat } from "node:fs/promises";
import path from "node:path";
import { homedir } from "node:os";

import { isThinHarnessModel } from "@/app/lib/agent-chat-server";

export type ActiveHarnessConfig = {
  candidate_id?: string;
  prompt_addendum?: string;
  ralph_iterations?: number;
  risk_level?: string;
  hermes_max_turns?: number;
};

export type AxGateResult = {
  answer: string;
  confidence: number;
  ship: "approve" | "block";
  raw_message?: string;
};

export type ContinualTurnRecord = {
  ts: string;
  task_id: string;
  company_id?: string;
  persona: string;
  operator_text: string;
  reply?: string;
  score?: number;
  finalized?: boolean;
  tool_calls?: number;
  ship?: string;
};

export type AgentChatObservabilityProposal = {
  kind: "prompt_delta" | "skill_proposal" | "routing_context_policy" | "verification_checklist";
  title: string;
  body: string;
  target: string;
  evidence: string[];
  review: "review_required";
};

export type AgentChatObservabilityInsight = {
  schema: "agent_chat_observability.v1";
  generated_at: string;
  task_id: string;
  company_id?: string;
  window_turns: number;
  signals: Array<"redundant_tool_calls" | "tool_error_loop" | "missing_context" | "weak_finalization">;
  inefficiencies: string[];
  errors: string[];
  redundant_tool_calls: number;
  proposals: AgentChatObservabilityProposal[];
  review_required: true;
  evidence: string[];
};

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/$/, "");
const MAX_OBSERVABILITY_JSONL_BYTES = 512 * 1024;

export function resolveMetaHarnessDataDir(): string {
  const explicit = (process.env.HSM_META_HARNESS_DATA_DIR ?? "").trim();
  if (explicit) return path.resolve(explicit);
  const home = path.join(homedir(), ".hsm", "meta-harness");
  return home;
}

async function fileExists(p: string): Promise<boolean> {
  try {
    await access(p);
    return true;
  } catch {
    return false;
  }
}

async function readTextCapped(res: Response, maxChars = 128_000): Promise<string> {
  if (!res.body) return "";
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let out = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    out += decoder.decode(value, { stream: true });
    if (out.length > maxChars) {
      await reader.cancel().catch(() => undefined);
      return out.slice(0, maxChars);
    }
  }
  out += decoder.decode();
  return out.slice(0, maxChars);
}

/** Best-effort read of promoted meta-harness config (active_config.json or latest candidate). */
export async function loadActiveHarnessConfig(): Promise<ActiveHarnessConfig | null> {
  const root = resolveMetaHarnessDataDir();
  const activePath = path.join(root, "active_config.json");
  if (await fileExists(activePath)) {
    try {
      const raw = JSON.parse(await readFile(activePath, "utf8")) as ActiveHarnessConfig;
      return raw;
    } catch {
      /* fall through */
    }
  }
  const candidatesDir = path.join(root, "candidates");
  if (!(await fileExists(candidatesDir))) return null;
  try {
    const { readdir } = await import("node:fs/promises");
    const dirs = (await readdir(candidatesDir, { withFileTypes: true }))
      .filter((d) => d.isDirectory())
      .map((d) => d.name)
      .sort()
      .reverse();
    for (const id of dirs.slice(0, 5)) {
      const cfgPath = path.join(candidatesDir, id, "harness_config.json");
      if (await fileExists(cfgPath)) {
        const cfg = JSON.parse(await readFile(cfgPath, "utf8")) as ActiveHarnessConfig;
        return { ...cfg, candidate_id: id };
      }
    }
  } catch {
    return null;
  }
  return null;
}

/** Merge meta-harness active config + explicit policy path addendum. */
export async function resolveContinualPromptAddendum(
  policyAddendum?: string | null,
): Promise<string | null> {
  const parts: string[] = [];
  const active = await loadActiveHarnessConfig();
  const fromActive = active?.prompt_addendum?.trim();
  if (fromActive) parts.push(fromActive);
  const fromPolicy = policyAddendum?.trim();
  if (fromPolicy) parts.push(fromPolicy);
  return parts.length > 0 ? parts.join("\n\n") : null;
}

/** Thin operator turns → ReAct (`native_hermes`); substantive work → RLM REPL (OpenRouter/Claude). */
export function resolveExecuteWorkerBackendForPrompt(prompt: string): "rlm_repl" | "native_hermes" {
  if ((process.env.HSM_AGENT_CHAT_PROVIDER ?? "").trim().toLowerCase() === "ollama") {
    return "native_hermes";
  }
  const t = prompt.trim();
  if (!t) return "native_hermes";
  if (
    /what are you capable|what can you do|who are you|your capabilit/i.test(t) ||
    /plan for the week|weekly plan|help me plan|anything else we can plan/i.test(t)
  ) {
    return "native_hermes";
  }
  const lower = t.toLowerCase();
  if (
    t.length < 64 &&
    !/\b(bash|grep|implement|fix|build|company_|repo|workspace|task|deploy)\b/.test(lower)
  ) {
    return "native_hermes";
  }
  return "rlm_repl";
}

export function buildExecuteWorkerPayload(params: {
  actor: string;
  skillSlug: string;
  prompt: string;
  activeConfig?: ActiveHarnessConfig | null;
  /** `rlm_repl` = executor REPL + host tools; `native_hermes` = ReAct agent loop (thin chat). */
  backend?: "rlm_repl" | "native_hermes";
  workerLane?: "worker_lite" | "worker_full";
  ralphIterations?: number;
}): Record<string, unknown> {
  const body: Record<string, unknown> = {
    actor: params.actor,
    skill_slug: params.skillSlug,
    prompt: params.prompt,
  };
  if (params.workerLane) {
    body.worker_lane = params.workerLane;
  }
  const envBackend = process.env.HSM_EXECUTE_WORKER_BACKEND?.trim();
  const backend =
    params.backend?.trim() ||
    (envBackend === "rlm_repl" || envBackend === "native_hermes" ? envBackend : undefined) ||
    resolveExecuteWorkerBackendForPrompt(params.prompt);
  body.backend = backend;
  const cfg = params.activeConfig;
  const ralph =
    params.ralphIterations != null && params.ralphIterations > 0
      ? params.ralphIterations
      : cfg?.ralph_iterations;
  if (ralph != null && ralph > 0) {
    body.ralph_iterations = Math.min(5, ralph);
  }
  if (cfg?.risk_level?.trim()) {
    body.risk_level = cfg.risk_level.trim();
  }
  if (cfg?.hermes_max_turns != null && cfg.hermes_max_turns > 0) {
    body.hermes_max_turns = cfg.hermes_max_turns;
  }
  return body;
}

export function shouldUseAxGate(modelId: string): boolean {
  if (process.env.HSM_AGENT_CHAT_AX_GATE === "0") return false;
  if (process.env.HSM_AGENT_CHAT_AX_GATE === "1") return true;
  // Default: gate small local models when claude-harness is reachable.
  return (
    process.env.HSM_AGENT_CHAT_PROVIDER === "ollama" ||
    isThinHarnessModel(modelId)
  );
}

export function resolveClaudeHarnessUrl(): string | null {
  const raw =
    (process.env.HSM_CLAUDE_HARNESS_URL ?? "").trim() ||
    `http://127.0.0.1:${process.env.HSM_CLAUDE_HARNESS_PORT ?? "3848"}`;
  return raw || null;
}

/** Ax Interface gate — uses claude-harness /run-ax (supports provider=ollama for small models). */
export async function runAxGateTurn(params: {
  taskId: string;
  task: string;
  model?: string;
}): Promise<AxGateResult | null> {
  const harnessUrl = resolveClaudeHarnessUrl();
  if (!harnessUrl) return null;

  const provider =
    (process.env.HSM_AX_PROVIDER ?? "").trim() ||
    (process.env.HSM_AGENT_CHAT_PROVIDER === "ollama" ? "ollama" : "openrouter");
  const model =
    params.model?.trim() ||
    (process.env.HSM_AX_MODEL ?? "").trim() ||
    (process.env.HSM_AGENT_CHAT_MODEL ?? "").trim() ||
    (process.env.OLLAMA_MODEL ?? "").trim() ||
    undefined;

  const body: Record<string, unknown> = {
    task_id: params.taskId,
    task: params.task,
    provider,
    model,
  };
  if (provider === "ollama") {
    let ollamaBase = (process.env.HSM_AX_OLLAMA_URL ?? process.env.OLLAMA_URL ?? "http://127.0.0.1:11434").replace(/\/$/, "");
    if (!ollamaBase.endsWith("/v1")) ollamaBase = `${ollamaBase}/v1`;
    body.url = ollamaBase;
  } else {
    const key =
      (process.env.HSM_AX_API_KEY ?? "").trim() ||
      (process.env.OPENROUTER_API_KEY ?? "").trim() ||
      (process.env.HSM_OPENROUTER_API_KEY ?? "").trim();
    if (key) body.api_key = key;
  }

  try {
    const controlToken = process.env.HSM_EXECUTOR_CONTROL_TOKEN?.trim();
    if (!controlToken) return null;
    const res = await fetch(`${harnessUrl.replace(/\/$/, "")}/run-ax`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${controlToken}`,
      },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(120_000),
    });
    if (!res.ok) return null;
    const text = await readTextCapped(res);
    let answer = "";
    let confidence = 0;
    let ship: "approve" | "block" = "approve";
    for (const line of text.split("\n")) {
      const t = line.trim();
      if (!t) continue;
      try {
        const ev = JSON.parse(t) as Record<string, unknown>;
        if (ev.event_type === "ax_turn_complete" && ev.success === true) {
          const interaction = ev.interaction as Record<string, unknown> | undefined;
          if (typeof interaction?.answer === "string") answer = interaction.answer;
          if (typeof interaction?.confidence === "number") confidence = interaction.confidence;
          const s = String(interaction?.ship ?? "").toLowerCase();
          if (s === "block" || s === "approve") ship = s as "approve" | "block";
        }
        if (typeof ev.message === "string" && ev.message.includes("ship=")) {
          answer = ev.message;
        }
      } catch {
        /* skip bad line */
      }
    }
    if (!answer && !text.trim()) return null;
    return {
      answer: answer || text.slice(0, 2000),
      confidence,
      ship,
      raw_message: text.slice(0, 4000),
    };
  } catch {
    return null;
  }
}

export async function appendLiveContinualTurn(record: ContinualTurnRecord): Promise<string | null> {
  if (process.env.HSM_CONTINUAL_HARNESS_LIVE === "0") return null;
  const root = resolveMetaHarnessDataDir();
  const liveDir = path.join(root, "live");
  await mkdir(liveDir, { recursive: true });
  const outPath = path.join(liveDir, "agent_chat_turns.jsonl");
  await appendFile(outPath, `${JSON.stringify(record)}\n`, "utf8");
  return outPath;
}

async function readRecentContinualTurns(outPath: string, maxTurns = 24): Promise<ContinualTurnRecord[]> {
  try {
    const info = await stat(outPath);
    const readBytes = Math.min(info.size, MAX_OBSERVABILITY_JSONL_BYTES);
    let raw = "";
    if (info.size <= MAX_OBSERVABILITY_JSONL_BYTES) {
      raw = await readFile(outPath, "utf8");
    } else {
      const handle = await open(outPath, "r");
      try {
        const buffer = new Uint8Array(readBytes);
        await handle.read(buffer, 0, readBytes, info.size - readBytes);
        raw = Buffer.from(buffer).toString("utf8");
      } finally {
        await handle.close();
      }
    }
    return raw
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean)
      .slice(-maxTurns)
      .flatMap((line) => {
        try {
          const record = JSON.parse(line) as ContinualTurnRecord;
          return record?.task_id ? [record] : [];
        } catch {
          return [];
        }
      });
  } catch {
    return [];
  }
}

function containsToolError(text: string | undefined): boolean {
  return /\b(error|failed|failure|timeout|unavailable|refus|no tool calls|all tool calls failed|without verified tool evidence|max turns)\b/i.test(
    text ?? "",
  );
}

function repeatedOperatorIntent(turns: ContinualTurnRecord[], current: ContinualTurnRecord): boolean {
  const normalized = current.operator_text.trim().toLowerCase().slice(0, 160);
  if (!normalized) return false;
  return turns
    .filter((turn) => turn.task_id === current.task_id)
    .slice(0, -1)
    .some((turn) => turn.operator_text.trim().toLowerCase().slice(0, 160) === normalized);
}

export async function analyzeAgentChatPastRuns(params: {
  companyId: string;
  taskId: string;
  continualPath: string | null;
  current: ContinualTurnRecord;
}): Promise<AgentChatObservabilityInsight> {
  const turns = params.continualPath ? await readRecentContinualTurns(params.continualPath) : [params.current];
  const currentToolCalls = params.current.tool_calls ?? 0;
  const recentTaskTurns = turns.filter((turn) => turn.task_id === params.taskId);
  const repeatedIntent = repeatedOperatorIntent(turns, params.current);
  const errorTurns = recentTaskTurns.filter((turn) => containsToolError(turn.reply));
  const signals: AgentChatObservabilityInsight["signals"] = [];
  const inefficiencies: string[] = [];
  const errors: string[] = [];
  const evidence: string[] = [];

  if (currentToolCalls >= 4 || repeatedIntent) {
    signals.push("redundant_tool_calls");
    inefficiencies.push("Possible redundant tool calls or repeated operator intent in the recent AgentChat window.");
    evidence.push(`current_tool_calls=${currentToolCalls}`);
    if (repeatedIntent) evidence.push("same_task_repeated_operator_intent=true");
  }
  if (errorTurns.length >= 1 || containsToolError(params.current.reply)) {
    signals.push("tool_error_loop");
    errors.push("Recent AgentChat run text contains tool/runtime failure language.");
    evidence.push(`tool_error_turns=${errorTurns.length}`);
  }
  if (/missing context|not enough context|cannot find|unknown file|schema/i.test(params.current.reply ?? "")) {
    signals.push("missing_context");
    inefficiencies.push("Run appears to ask for context that was not available in the prompt bundle.");
  }
  if (params.current.finalized === false || /pending|handoff|not verified/i.test(params.current.reply ?? "")) {
    signals.push("weak_finalization");
    inefficiencies.push("Run did not produce a strong verified terminal outcome.");
  }

  const uniqueSignals = Array.from(new Set(signals));
  const proposals: AgentChatObservabilityProposal[] = [];
  if (uniqueSignals.includes("redundant_tool_calls") || uniqueSignals.includes("tool_error_loop")) {
    proposals.push({
      kind: "prompt_delta",
      title: "Tighten AgentChat tool-use budget and recovery language",
      target: "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
      body:
        "Add a review-gated prompt delta that asks the worker to batch related reads, avoid repeating failed tools, and finalize after evidence is attached.",
      evidence,
      review: "review_required",
    });
  }
  if (uniqueSignals.includes("missing_context") || uniqueSignals.includes("weak_finalization")) {
    proposals.push({
      kind: "skill_proposal",
      title: "Create an AgentChat run-repair skill",
      target: "skills/agentchat-run-repair/SKILL.md",
      body:
        "Draft a skill that teaches agents to inspect run artifacts, identify missing context, attach proof receipts, and rerun only the smallest failing slice.",
      evidence,
      review: "review_required",
    });
  }

  return {
    schema: "agent_chat_observability.v1",
    generated_at: new Date().toISOString(),
    task_id: params.taskId,
    company_id: params.companyId,
    window_turns: turns.length,
    signals: uniqueSignals,
    inefficiencies,
    errors,
    redundant_tool_calls: uniqueSignals.includes("redundant_tool_calls") ? Math.max(currentToolCalls - 3, 1) : 0,
    proposals,
    review_required: true,
    evidence,
  };
}

export async function persistTurnArtifactToFilOne(params: {
  companyId: string;
  taskId: string;
  runId?: string;
  payload: unknown;
}): Promise<{ ok: boolean; key?: string; error?: string }> {
  if (process.env.HSM_OBJECT_STORE !== "s3") {
    return { ok: false, error: "object store not enabled" };
  }
  try {
    const res = await fetch(`${UPSTREAM}/api/company/blob-store`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        company_id: params.companyId,
        task_id: params.taskId,
        run_id: params.runId,
        content_type: "application/json",
        artifact_type: "agent_chat_turn",
        host_id: process.env.HSM_HARNESS_HOST_ID ?? process.env.HOSTNAME,
        body: JSON.stringify(params.payload),
        label: "agent_chat_turn",
      }),
      signal: AbortSignal.timeout(30_000),
    });
    if (!res.ok) {
      const err = (await readTextCapped(res, 8_000)) || res.statusText;
      return { ok: false, error: err.slice(0, 500) };
    }
    const json = (await res.json()) as { key?: string };
    return { ok: true, key: json.key };
  } catch (e) {
    return { ok: false, error: String(e) };
  }
}

export function serverForceWorkerDispatch(clientFlag: boolean | undefined): boolean {
  if (process.env.HSM_FORCE_OPERATOR_WORKER_DISPATCH === "1") return true;
  if (clientFlag === true) {
    if (process.env.HSM_ALLOW_CLIENT_FORCE_WORKER_DISPATCH === "1") return true;
    if (process.env.HSM_META_HARNESS_FORCE_WORKER === "1") return true;
  }
  return false;
}

/** Post-turn: Continual Harness live JSONL, optional Ax Gate, Fil One artifact. */
export async function finalizeAgentChatContinualStack(params: {
  companyId: string;
  taskId: string;
  persona: string;
  operatorText: string;
  reply: string;
  runId?: string;
  modelId: string;
  finalized?: boolean;
  toolCalls?: number;
}): Promise<{
  axGate: AxGateResult | null;
  observability: AgentChatObservabilityInsight;
  continualPath: string | null;
  filOneKey: string | null;
  replySuffix: string;
}> {
  let replySuffix = "";
  let axGate: AxGateResult | null = null;
  if (shouldUseAxGate(params.modelId)) {
    axGate = await runAxGateTurn({
      taskId: params.taskId,
      task: `Operator: ${params.operatorText.slice(0, 1500)}\n\nWorker reply: ${params.reply.slice(0, 3000)}`,
      model: params.modelId,
    });
  }
  if (axGate) {
    replySuffix = `\n\n*Ax gate: ${axGate.ship} (confidence ${axGate.confidence.toFixed(2)})*`;
    if (axGate.ship === "block") {
      replySuffix += `\n${axGate.answer.slice(0, 800)}`;
    }
  }

  const turnRecord: ContinualTurnRecord = {
    ts: new Date().toISOString(),
    task_id: params.taskId,
    company_id: params.companyId,
    persona: params.persona,
    operator_text: params.operatorText.slice(0, 2000),
    reply: params.reply.slice(0, 4000),
    finalized: params.finalized,
    tool_calls: params.toolCalls,
    ship: axGate?.ship,
  };
  const continualPath = await appendLiveContinualTurn(turnRecord);
  const observability = await analyzeAgentChatPastRuns({
    companyId: params.companyId,
    taskId: params.taskId,
    continualPath,
    current: turnRecord,
  });
  if (observability.proposals.length > 0) {
    replySuffix += `\n\n*Agent observability: ${observability.proposals.length} review-gated improvement proposal(s) from past-run signals.*`;
  }

  const fil = await persistTurnArtifactToFilOne({
    companyId: params.companyId,
    taskId: params.taskId,
    runId: params.runId,
    payload: {
      operator_text: params.operatorText.slice(0, 2000),
      reply: params.reply.slice(0, 4000),
      ax_gate: axGate,
      continual_path: continualPath,
      observability: observability,
    },
  });

  return {
    axGate,
    observability,
    continualPath,
    filOneKey: fil.ok ? fil.key ?? null : null,
    replySuffix,
  };
}

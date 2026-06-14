/**
 * Agent-chat runtime snapshot for operator UI demos (local / small-model visibility).
 */

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";

import { integrationRuntimeLabel, resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import { isThinHarnessModel, readAgentChatBackend } from "@/app/lib/agent-chat-server";

/** Parse parameter size in billions from common model id patterns (`qwen2.5:1.5b`, `3b-instruct`, etc.). */
export function parseModelParamBillions(modelId: string): number | null {
  const m = modelId.trim().toLowerCase();
  if (!m) return null;
  const tagged = m.match(/:(\d+(?:\.\d+)?)b\b/);
  if (tagged) return parseFloat(tagged[1]);
  const inline = m.match(/(\d+(?:\.\d+)?)\s*b\b/);
  if (inline) return parseFloat(inline[1]);
  if (/qwen2\.5|qwen2_5/.test(m)) return 1.5;
  return null;
}

export function isSmallLocalModel(modelId: string, maxBillions = 3): boolean {
  const b = parseModelParamBillions(modelId);
  return b !== null && b <= maxBillions;
}

export type AgentChatRuntimeSnapshot = {
  chat: {
    provider: string;
    model: string;
    thinHarness: boolean;
    paramBillions: number | null;
    smallModel: boolean;
    decoding_mode?: string | null;
    console_backend?: string;
  } | null;
  integrations?: {
    rlm_repl: boolean;
    smol_code_harness: boolean;
    codegraph: boolean;
    graphjin: boolean;
    graphify: boolean;
    osiris: boolean;
    opencode_escalation: boolean;
    ax_sidecar: boolean;
  };
  /** OpenNeko-style stack: GraphJin/graphify intel + Ax + selected worker model */
  unifiedStack?: string;
  worker: {
    ollama_model: string;
    llm_providers: string[];
    primary_provider: string;
    paramBillions: number | null;
    smallModel: boolean;
  } | null;
  /** One-line label for the chat header strip */
  label: string;
  /** Secondary demo copy */
  demoLine: string;
  smallModelDemo: boolean;
  sidecars?: AgentChatSidecarRuntimeSnapshot | null;
};

export type AgentChatSidecarRuntimeSnapshot = {
  schema: string;
  cwd?: string;
  generated_at?: string;
  all_required_ready?: boolean;
  dependencies?: Array<{
    source?: string;
    mode?: string;
    installed?: boolean;
    linked?: boolean;
    unavailable_reason?: string | null;
    compatibility_warning?: string | null;
    [key: string]: unknown;
  }>;
  unavailable_reason?: string;
};

function formatProviderLabel(provider: string): string {
  if (provider === "ollama") return "Ollama (local)";
  if (provider === "openrouter") return "OpenRouter";
  if (provider === "sglang") return "SGLang (local)";
  return provider;
}

function buildLabel(parts: { worker?: string; chat?: string; model: string; paramB: number | null }): string {
  const size =
    parts.paramB != null && parts.paramB <= 3
      ? `~${parts.paramB}B`
      : parts.paramB != null
        ? `~${parts.paramB}B`
        : null;
  const route = parts.worker ? `Worker · ${parts.worker}` : parts.chat ? `Chat · ${parts.chat}` : "Agent";
  return [route, parts.model, size].filter(Boolean).join(" · ");
}

function readSidecarRuntimeSnapshot(): AgentChatSidecarRuntimeSnapshot | null {
  const cwd = process.cwd();
  const repoRoot = existsSync(resolve(cwd, "scripts", "company-os-persona-sidecar-dependencies.mjs"))
    ? cwd
    : resolve(cwd, "..", "..");
  const script = resolve(repoRoot, "scripts", "company-os-persona-sidecar-dependencies.mjs");
  const result = spawnSync(process.execPath, [script], {
    cwd: repoRoot,
    encoding: "utf8",
    env: { ...process.env, HSM_REPO_ROOT: repoRoot },
    maxBuffer: 1024 * 1024,
  });
  if (result.status !== 0) {
    return {
      schema: "company_os.persona_sidecar_dependency_status.v1",
      unavailable_reason: (result.stderr || result.stdout || `sidecar status failed with exit ${result.status}`).trim(),
    };
  }
  try {
    return JSON.parse(result.stdout) as AgentChatSidecarRuntimeSnapshot;
  } catch {
    return {
      schema: "company_os.persona_sidecar_dependency_status.v1",
      unavailable_reason: "sidecar status returned non-JSON output",
    };
  }
}

export async function buildAgentChatRuntimeSnapshot(upstreamBase: string): Promise<AgentChatRuntimeSnapshot> {
  const chatBackend = readAgentChatBackend();
  let workerRaw: Record<string, unknown> | null = null;
  const base = upstreamBase.replace(/\/+$/, "");
  try {
    const res = await fetch(`${base}/api/company/health`, { cache: "no-store" });
    if (res.ok) {
      const j = (await res.json()) as { agent_runtime?: { worker?: Record<string, unknown> } };
      workerRaw = j?.agent_runtime?.worker ?? null;
    }
  } catch {
    workerRaw = null;
  }

  const chat = chatBackend
    ? {
        provider: chatBackend.provider,
        model: chatBackend.model,
        thinHarness: isThinHarnessModel(chatBackend.model),
        paramBillions: parseModelParamBillions(chatBackend.model),
        smallModel: isSmallLocalModel(chatBackend.model),
        decoding_mode:
          chatBackend.provider === "sglang"
            ? process.env.HSM_NEMOTRON_DECODING_MODE ?? "linear_spec_lora"
            : null,
      }
    : null;

  const workerProviders = Array.isArray(workerRaw?.llm_providers)
    ? workerRaw.llm_providers.filter((p): p is string => typeof p === "string")
    : [];
  const workerPrimary =
    typeof workerRaw?.primary_provider === "string" ? workerRaw.primary_provider : workerProviders[0] ?? "ollama";
  const workerDefaultModel =
    typeof workerRaw?.default_llm_model === "string" && workerRaw.default_llm_model.trim()
      ? workerRaw.default_llm_model.trim()
      : null;
  const workerOllamaModel =
    typeof workerRaw?.ollama_model === "string" && workerRaw.ollama_model.trim()
      ? workerRaw.ollama_model.trim()
      : null;
  const workerModel = workerPrimary === "ollama" ? workerOllamaModel : workerDefaultModel ?? workerOllamaModel;

  const consoleBackend = resolveConsoleWorkerBackend("repo-intel", "");
  const chatModel =
    (chat?.model ?? process.env.HSM_AGENT_CHAT_MODEL ?? process.env.DEFAULT_LLM_MODEL ?? "openai/gpt-oss-120b:free").trim() ||
    "openai/gpt-oss-120b:free";
  const integrations = {
    rlm_repl: consoleBackend === "rlm_repl",
    smol_code_harness: (process.env.HSM_META_HARNESS_EXECUTE ?? "").trim().toLowerCase() === "smol_code",
    codegraph: process.env.HSM_CODEGRAPH_ENABLED !== "0",
    graphjin: process.env.HSM_GRAPHJIN_ENABLED === "1",
    graphify: process.env.HSM_GRAPHIFY_ENABLED !== "0",
    osiris: process.env.HSM_OSIRIS_ENABLED === "1",
    opencode_escalation: process.env.HSM_OPENCODE_ESCALATION === "1",
    ax_sidecar: process.env.HSM_CLAUDE_HARNESS === "1",
  };
  const intelLayers = [
    integrations.codegraph ? "codegraph" : null,
    integrations.graphjin ? "graphjin" : null,
    integrations.graphify ? "graphify" : null,
    integrations.osiris ? "osiris" : null,
  ].filter(Boolean);
  const unifiedStack = [
    `${chatModel} · ${integrationRuntimeLabel(consoleBackend)}`,
    intelLayers.length ? `intel: ${intelLayers.join("+")}` : "intel: ledger+tools",
    chat?.provider === "sglang" ? `decode: ${chat.decoding_mode ?? "linear_spec_lora"}` : null,
    integrations.ax_sidecar ? "Ax /run-ax" : null,
  ]
    .filter(Boolean)
    .join(" · ");

  const worker = workerModel
    ? {
        ollama_model: workerModel,
        llm_providers: workerProviders,
        primary_provider: workerPrimary,
        paramBillions: parseModelParamBillions(workerModel),
        smallModel: isSmallLocalModel(workerModel),
        console_backend: integrationRuntimeLabel(consoleBackend),
      }
    : null;

  const demoModel = worker?.ollama_model ?? chat?.model ?? "unknown";
  const demoParamB = worker?.paramBillions ?? chat?.paramBillions ?? null;
  const smallModelDemo = Boolean(worker?.smallModel || chat?.smallModel);

  const baseLabel = buildLabel({
    worker: worker ? formatProviderLabel(worker.primary_provider) : undefined,
    chat: chat && !worker ? formatProviderLabel(chat.provider) : undefined,
    model: demoModel,
    paramB: demoParamB,
  });
  const label = chat?.provider === "sglang" ? `${baseLabel} · ${chat.decoding_mode ?? "linear_spec_lora"}` : baseLabel;

  const demoLine = smallModelDemo
    ? `Unified Company OS on ${chatModel} · tools + intel prefixes · meta-harness smoke`
    : `Worker tools + Company OS memory · ${unifiedStack}`;

  return { chat, worker, label, demoLine, smallModelDemo, integrations, unifiedStack, sidecars: readSidecarRuntimeSnapshot() };
}

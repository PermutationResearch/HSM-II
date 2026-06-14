/**
 * Company OS worker backend resolver. The default one-command stack uses HSM-II's native
 * ReAct worker (`native_hermes` is the historical backend token, not an external runtime).
 *
 * `smol_code` is **not** a console protocol. Use `HSM_META_HARNESS_EXECUTE=smol_code` for meta-harness
 * Python turns only (`scripts/meta-harness/smol_code_turn.py`).
 */
import {
  looksLikeCodingToolIntent,
  looksLikeExecutionIntent,
} from "@/app/lib/agent-chat-server";
import { resolveExecuteWorkerBackendForPrompt } from "@/app/lib/agent-chat-continual-stack";

export type ConsoleWorkerBackend = "native_hermes" | "rlm_repl";

/** @deprecated Console no longer dispatches smol_code; kept for telemetry reads of old runs. */
export type LegacyConsoleWorkerBackend = ConsoleWorkerBackend | "smol_code";

export function isOllamaLocalChat(): boolean {
  return (process.env.HSM_AGENT_CHAT_PROVIDER ?? "").trim().toLowerCase() === "ollama";
}

/** Default chat model tag for integration docs and runtime strip. */
export function defaultOllamaChatModel(): string {
  return (
    (process.env.HSM_AGENT_CHAT_MODEL ?? "").trim() ||
    (process.env.OLLAMA_MODEL ?? "").trim() ||
    "qwen3.5:4b"
  );
}

function normalizeForcedBackend(raw: string): ConsoleWorkerBackend | null {
  const v = raw.trim().toLowerCase();
  if (!v || v === "auto") return "native_hermes";
  if (v === "rlm_repl" || v === "rlm") return "rlm_repl";
  if (v === "native_hermes" || v === "react" || v === "hermes" || v === "native") return "native_hermes";
  // Legacy smol_code / code_agent → rlm_repl (same tools via executor + tools.call; model via gateway/Ollama).
  if (v === "smol_code" || v === "code_agent") return "rlm_repl";
  return null;
}

function looksLikeSubstantiveWorkerWork(skillSlug: string, prompt: string): boolean {
  if (skillSlug === "repo-intel") return true;
  return looksLikeCodingToolIntent(prompt) || looksLikeExecutionIntent(prompt);
}

/**
 * Resolve how operator worker-dispatch runs substantive work.
 * Thin chat defaults to native ReAct; substantive repo/workspace/tool work defaults to RLM REPL
 * unless the operator explicitly pins HSM_CONSOLE_CODE_AGENT / HSM_EXECUTE_WORKER_BACKEND.
 */
export function resolveConsoleWorkerBackend(skillSlug: string, prompt: string): ConsoleWorkerBackend {
  const explicitBackend = process.env.HSM_CONSOLE_CODE_AGENT ?? process.env.HSM_EXECUTE_WORKER_BACKEND;
  const forced = explicitBackend ? normalizeForcedBackend(explicitBackend) : null;
  if (forced) return forced;

  const autoOff = process.env.HSM_CONSOLE_CODE_AGENT_AUTO === "0";
  if (!autoOff && looksLikeSubstantiveWorkerWork(skillSlug, prompt)) {
    return "rlm_repl";
  }

  if (!isOllamaLocalChat()) {
    const legacy = resolveExecuteWorkerBackendForPrompt(prompt);
    return legacy === "rlm_repl" ? "rlm_repl" : "native_hermes";
  }

  return "native_hermes";
}

export function integrationRuntimeLabel(backend: ConsoleWorkerBackend): string {
  if (backend === "rlm_repl") {
    const model = defaultOllamaChatModel();
    return `rlm_repl · ${model}`;
  }
  return `native ReAct · ${defaultOllamaChatModel()}`;
}

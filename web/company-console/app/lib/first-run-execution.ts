import { isJsonObject, type JsonObject } from "@/app/lib/json-value";

export type FirstRunExecutionMode = "openrouter" | "ollama" | "ui-only";

/** The `worker` object of a decoded runtime snapshot; only `primary_provider` is read here. */
type RuntimeWorker = JsonObject;

export type FirstRunExecutionDecision = {
  mode: FirstRunExecutionMode;
  canRun: boolean;
  nextAction: string | null;
};

function activeProvider(worker: RuntimeWorker): "openrouter" | "ollama" | null {
  if (worker.primary_provider === "openrouter" || worker.primary_provider === "ollama") {
    return worker.primary_provider;
  }
  return null;
}

function runtimeWorker(runtime: JsonObject | null): RuntimeWorker | null {
  if (!runtime) return null;
  const worker = runtime.worker;
  return worker !== undefined && isJsonObject(worker) ? worker : null;
}

export function resolveFirstRunExecution(
  choice: FirstRunExecutionMode,
  runtime: JsonObject | null,
): FirstRunExecutionDecision {
  if (choice === "ui-only") {
    return { mode: "ui-only", canRun: false, nextAction: null };
  }

  const worker = runtimeWorker(runtime);
  if (!worker) {
    return {
      mode: "ui-only",
      canRun: false,
      nextAction: "This install is running as a UI companion. Run the prepared request in Codex or Claude.",
    };
  }

  const provider = activeProvider(worker);
  if (provider === choice) {
    return { mode: choice, canRun: true, nextAction: null };
  }

  if (provider === "ollama") {
    return {
      mode: "ui-only",
      canRun: false,
      nextAction: "The active worker is Local. Choose Local and verify it before running.",
    };
  }

  if (provider === "openrouter") {
    return {
      mode: "ui-only",
      canRun: false,
      nextAction: "The active worker is Cloud. Choose Cloud and verify it before running.",
    };
  }

  return {
    mode: "ui-only",
    canRun: false,
    nextAction: "No supported worker provider is active. Run the prepared request in Codex or Claude.",
  };
}

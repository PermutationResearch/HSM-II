/**
 * Execution profiles — product packaging for worker backends (main console).
 *
 * Default **Auto** picks the lane from registry + harness health (like dynamic workflow:
 * when the harness is up, substantive work uses canonical `/run` without operator lane-picking).
 */

import { isRecordValue, isStringValue } from "./json-value";
import type { JsonObject, JsonValue } from "./json-value";

export type ExecutionProfileId =
  | "auto"
  | "standard"
  | "deep_code"
  | "review_loop"
  | "claude_lane"
  | "frontier";

export type ExecutionProfileTier = "operator" | "team_lead" | "platform";

export type ExecutionProfileDef = {
  id: ExecutionProfileId;
  label: string;
  description: string;
  useWhen: string;
  backendName: string;
  unavailableHelp?: string;
  tier: ExecutionProfileTier;
  requiresBackend?: string;
  workerBackend: "hsm_native_worker" | "rlm_repl" | null;
  ralphIterations: number;
  workerLane: "worker_lite" | "worker_full";
  useAutoRouting?: boolean;
  /** Auto profile: resolved at dispatch from infra health. */
  isAuto?: boolean;
};

export const EXECUTION_PROFILES: ExecutionProfileDef[] = [
  {
    id: "auto",
    label: "Auto",
    description:
      "Recommended. Company OS picks the best connected runner for each task.",
    useWhen: "Normal work, demos, and advanced features you want Company OS to handle automatically.",
    backendName: "Best online lane",
    tier: "operator",
    workerBackend: null,
    ralphIterations: 0,
    workerLane: "worker_full",
    isAuto: true,
  },
  {
    id: "standard",
    label: "Everyday agent work",
    description: "Runs tasks through the normal built-in Company OS worker.",
    useWhen: "Everyday work when you want the simplest, most predictable path.",
    backendName: "HSM native worker",
    tier: "operator",
    workerBackend: "hsm_native_worker",
    ralphIterations: 0,
    workerLane: "worker_full",
  },
  {
    id: "deep_code",
    label: "Large code changes",
    description: "Uses the connected deep-code runner for bigger repository edits.",
    useWhen: "Multi-file implementation work after the deep-code runner is connected.",
    backendName: "RLM REPL executor",
    unavailableHelp: "Connect the deep-code runner before choosing this lane. Auto will skip it until then.",
    tier: "team_lead",
    requiresBackend: "rlm_repl",
    workerBackend: "rlm_repl",
    ralphIterations: 0,
    workerLane: "worker_full",
  },
  {
    id: "review_loop",
    label: "Code + review cycle",
    description: "Adds reviewer passes before the result is treated as done.",
    useWhen: "Changes where you want Company OS to add extra critique before accepting the output.",
    backendName: "HSM native worker + reviewer",
    tier: "team_lead",
    workerBackend: "hsm_native_worker",
    ralphIterations: 2,
    workerLane: "worker_full",
  },
  {
    id: "claude_lane",
    label: "Legacy company harness",
    description: "Retained for saved-profile compatibility; isolated from supported Company execution.",
    useWhen: "Standalone protocol and eval compatibility only, outside Company task settlement.",
    backendName: "Isolated harness /run",
    unavailableHelp: "Use a native or deep-code runtime lane; the legacy harness cannot own Company execution.",
    tier: "team_lead",
    requiresBackend: "claude_harness",
    workerBackend: "hsm_native_worker",
    ralphIterations: 0,
    workerLane: "worker_full",
  },
  {
    id: "frontier",
    label: "Trace router",
    description: "Lets Company OS explain and choose between lighter and deeper execution paths.",
    useWhen: "Understanding or debugging why a task used a specific runner.",
    backendName: "Trace router",
    tier: "platform",
    workerBackend: null,
    ralphIterations: 0,
    workerLane: "worker_full",
    useAutoRouting: true,
  },
];

export const EXECUTION_PROFILE_STORAGE_KEY = "hsm.company-console.execution-profile.v1";
export const EXECUTION_PROFILE_COOKIE_KEY = "hsm_execution_profile";

/** Default for all operators — infra-aware routing. */
export const DEFAULT_EXECUTION_PROFILE: ExecutionProfileId = "auto";

export function profileById(id: string | null | undefined): ExecutionProfileDef {
  const hit = EXECUTION_PROFILES.find((p) => p.id === id);
  return hit ?? EXECUTION_PROFILES[0]!;
}

/** Profiles shown in the header dropdown (Frontier gated on trace router). */
export function profilesForConsole(
  powerMode: boolean,
  traceRouterOn: boolean,
): ExecutionProfileDef[] {
  return EXECUTION_PROFILES.filter((p) => {
    if (p.id === "frontier") return powerMode && traceRouterOn;
    return true;
  });
}

/** @deprecated use profilesForConsole */
export function profilesForTier(tier: ExecutionProfileTier): ExecutionProfileDef[] {
  const trace = tier === "platform";
  const power = tier !== "operator";
  return profilesForConsole(power, trace);
}

export function operatorTierFromPowerMode(powerMode: boolean, traceRouterOn: boolean): ExecutionProfileTier {
  if (powerMode && traceRouterOn) return "platform";
  if (powerMode) return "team_lead";
  return "operator";
}

export function normalizeExecutionProfileId(raw: string | undefined): ExecutionProfileId {
  if (!raw?.trim()) return DEFAULT_EXECUTION_PROFILE;
  const id = raw.trim();
  return EXECUTION_PROFILES.find((p) => p.id === id)?.id ?? DEFAULT_EXECUTION_PROFILE;
}

export function readExecutionProfileFromStorage(companyId: string | null): ExecutionProfileId {
  if (!globalThis.window || !companyId) return DEFAULT_EXECUTION_PROFILE;
  try {
    const raw = localStorage.getItem(EXECUTION_PROFILE_STORAGE_KEY);
    if (!raw) return DEFAULT_EXECUTION_PROFILE;
    const parsed: JsonValue = JSON.parse(raw);
    const map = isRecordValue(parsed) ? parsed : {};
    return normalizeExecutionProfileId(isStringValue(map[companyId]) ? map[companyId] : undefined);
  } catch {
    return DEFAULT_EXECUTION_PROFILE;
  }
}

export function writeExecutionProfileToStorage(companyId: string, profileId: ExecutionProfileId): void {
  if (!globalThis.window) return;
  try {
    const raw = localStorage.getItem(EXECUTION_PROFILE_STORAGE_KEY);
    let map: JsonObject = {};
    if (raw) {
      const parsed: JsonValue = JSON.parse(raw);
      if (isRecordValue(parsed)) map = parsed;
    }
    map[companyId] = profileId;
    localStorage.setItem(EXECUTION_PROFILE_STORAGE_KEY, JSON.stringify(map));
  } catch {
    /* ignore */
  }
}

export function serializeExecutionProfileCookie(profileId: ExecutionProfileId): string {
  return JSON.stringify({ profileId });
}

export function parseExecutionProfileCookie(cookieHeader: string | null | undefined): ExecutionProfileId {
  if (!cookieHeader?.trim()) return DEFAULT_EXECUTION_PROFILE;
  for (const part of cookieHeader.split(";")) {
    const eq = part.indexOf("=");
    if (eq <= 0) continue;
    if (part.slice(0, eq).trim() !== EXECUTION_PROFILE_COOKIE_KEY) continue;
    try {
      const decoded = decodeURIComponent(part.slice(eq + 1));
      const parsed: JsonValue = JSON.parse(decoded);
      const profileId = isRecordValue(parsed) && isStringValue(parsed.profileId) ? parsed.profileId : undefined;
      return normalizeExecutionProfileId(profileId);
    } catch {
      return DEFAULT_EXECUTION_PROFILE;
    }
  }
  return DEFAULT_EXECUTION_PROFILE;
}

export type RegistryBackendRow = { id: string; available: boolean };

export function registryRow(registry: RegistryBackendRow[], id: string): boolean {
  return registry.find((b) => b.id === id)?.available === true;
}

export function profileAvailability(
  profile: ExecutionProfileDef,
  registry: RegistryBackendRow[],
) {
  if (profile.isAuto) return { ok: true };
  if (!profile.requiresBackend) return { ok: true };
  if (registryRow(registry, profile.requiresBackend)) return { ok: true };
  return {
    ok: false,
    reason: profile.unavailableHelp ?? `${profile.requiresBackend} is offline.`,
  };
}

/** Client-side preview of what Auto will pick (no harness HTTP ping). */
export function previewAutoLaneLabel(registry: RegistryBackendRow[]): string {
  const harness = registryRow(registry, "claude_harness");
  const rlm = registryRow(registry, "rlm_repl");
  if (harness) return "Harness /run";
  if (rlm) return "RLM REPL";
  return "Native ReAct";
}

export type ExecutionProfileDispatch = {
  profileId: ExecutionProfileId;
  profileLabel: string;
  /** Human lane shown in chat rail, e.g. "Auto · Harness /run". */
  resolvedLane: string;
  workerBackend: "rlm_repl" | "hsm_native_worker";
  ralphIterations: number;
  workerLane: "worker_lite" | "worker_full";
  useAutoRouting: boolean;
  preferHarnessCanonical: boolean;
  blocked?: string;
};

export type AutoLaneInputs = {
  registry: RegistryBackendRow[];
  fallbackBackend: "rlm_repl" | "hsm_native_worker";
  harnessHealthy: boolean;
  executorHealthy: boolean;
  ralphIterationsFromPower: number;
  canonicalRunPreferred: boolean;
};

/** Infra-aware routing (server + client preview). */
export function resolveAutoExecutionLane(inputs: AutoLaneInputs): ExecutionProfileDispatch {
  if (inputs.ralphIterationsFromPower > 0) {
    return {
      profileId: "auto",
      profileLabel: "Auto",
      resolvedLane: `Ralph ×${Math.min(5, inputs.ralphIterationsFromPower)}`,
      workerBackend: "hsm_native_worker",
      ralphIterations: Math.min(5, inputs.ralphIterationsFromPower),
      workerLane: "worker_full",
      useAutoRouting: false,
      preferHarnessCanonical: false,
    };
  }

  const harnessOk =
    inputs.harnessHealthy ||
    registryRow(inputs.registry, "claude_harness");
  if (harnessOk && inputs.canonicalRunPreferred) {
    return {
      profileId: "auto",
      profileLabel: "Auto",
      resolvedLane: "Harness /run",
      workerBackend: inputs.fallbackBackend === "rlm_repl" ? "rlm_repl" : "hsm_native_worker",
      ralphIterations: 0,
      workerLane: "worker_full",
      useAutoRouting: false,
      preferHarnessCanonical: true,
    };
  }

  const rlmOk =
    inputs.executorHealthy || registryRow(inputs.registry, "rlm_repl");
  if (rlmOk && inputs.fallbackBackend === "rlm_repl") {
    return {
      profileId: "auto",
      profileLabel: "Auto",
      resolvedLane: "RLM REPL",
      workerBackend: "rlm_repl",
      ralphIterations: 0,
      workerLane: "worker_full",
      useAutoRouting: false,
      preferHarnessCanonical: false,
    };
  }

  return {
    profileId: "auto",
    profileLabel: "Auto",
    resolvedLane: "Native ReAct",
    workerBackend: "hsm_native_worker",
    ralphIterations: 0,
    workerLane: "worker_full",
    useAutoRouting: false,
    preferHarnessCanonical: false,
    blocked: harnessOk ? undefined : "Harness offline — using native worker",
  };
}

export function resolveExecutionProfileDispatch(params: {
  profileId: ExecutionProfileId;
  tier: ExecutionProfileTier;
  registry: RegistryBackendRow[];
  fallbackBackend: "rlm_repl" | "hsm_native_worker";
  harnessHealthy?: boolean;
  executorHealthy?: boolean;
  ralphIterationsFromPower?: number;
  canonicalRunPreferred?: boolean;
}): ExecutionProfileDispatch {
  const id = params.profileId;
  if (id === "auto") {
    return resolveAutoExecutionLane({
      registry: params.registry,
      fallbackBackend: params.fallbackBackend,
      harnessHealthy: params.harnessHealthy ?? registryRow(params.registry, "claude_harness"),
      executorHealthy: params.executorHealthy ?? registryRow(params.registry, "rlm_repl"),
      ralphIterationsFromPower: params.ralphIterationsFromPower ?? 0,
      canonicalRunPreferred: params.canonicalRunPreferred ?? true,
    });
  }

  const profile = profileById(id);
  if (profile.id === "frontier" && profile.useAutoRouting) {
    return {
      profileId: profile.id,
      profileLabel: profile.label,
      resolvedLane: "Trace router",
      workerBackend: params.fallbackBackend,
      ralphIterations: 0,
      workerLane: profile.workerLane,
      useAutoRouting: true,
      preferHarnessCanonical: false,
    };
  }

  const avail = profileAvailability(profile, params.registry);
  if (!avail.ok) {
    return resolveAutoExecutionLane({
      registry: params.registry,
      fallbackBackend: params.fallbackBackend,
      harnessHealthy: params.harnessHealthy ?? false,
      executorHealthy: params.executorHealthy ?? false,
      ralphIterationsFromPower: 0,
      canonicalRunPreferred: params.canonicalRunPreferred ?? true,
    });
  }

  const lane =
    profile.id === "claude_lane"
      ? "Harness /run"
      : profile.id === "deep_code"
        ? "RLM REPL"
        : profile.id === "review_loop"
          ? `Ralph ×${profile.ralphIterations}`
          : "Native ReAct";

  return {
    profileId: profile.id,
    profileLabel: profile.label,
    resolvedLane: lane,
    workerBackend: profile.workerBackend ?? params.fallbackBackend,
    ralphIterations: profile.ralphIterations,
    workerLane: profile.workerLane,
    useAutoRouting: false,
    preferHarnessCanonical: profile.id === "claude_lane",
  };
}

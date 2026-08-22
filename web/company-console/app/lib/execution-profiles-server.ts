import { executorReachable } from "@/app/lib/canonical-worker-dispatch";
import {
  parseExecutionProfileCookie,
  resolveExecutionProfileDispatch,
  type ExecutionProfileDispatch,
  type ExecutionProfileId,
  type ExecutionProfileTier,
  type RegistryBackendRow,
} from "@/app/lib/execution-profiles";
import type { PowerModeState } from "@/app/lib/power-mode";
import { parsePowerModeCookieHeader } from "@/app/lib/power-mode-server";

type ExecutionProfileReceiptValue = string | number | boolean | null;

export interface ExecutionProfileReceiptMeta {
  [key: string]: ExecutionProfileReceiptValue;
  execution_profile: ExecutionProfileId;
  execution_profile_label: string;
  execution_lane: string;
  operator_tier: ExecutionProfileTier;
  power_mode: boolean;
  ralph_iterations: number;
  prefer_harness_canonical: boolean;
  execution_profile_auto: boolean;
  execution_profile_blocked: string | null;
}

export function operatorTierFromRequest(cookieHeader: string | null | undefined): ExecutionProfileTier {
  const power = parsePowerModeCookieHeader(cookieHeader);
  const traceOn = Boolean(power?.powerMode && power.enabledFeatures.traceRouter);
  if (power?.powerMode && traceOn) return "platform";
  if (power?.powerMode) return "team_lead";
  return "operator";
}

function ralphIterationsFromPower(power: PowerModeState | null | undefined): number {
  if (!power?.powerMode || !power.enabledFeatures.ralphLoop) return 0;
  return Math.max(0, Math.min(5, power.ralphIterations ?? 0));
}

function canonicalRunPreferred(): boolean {
  return false;
}

export async function resolveProfileDispatchFromRequest(params: {
  cookieHeader: string | null | undefined;
  registry?: RegistryBackendRow[];
  fallbackBackend: "rlm_repl" | "hsm_native_worker";
  powerMode?: PowerModeState | null;
}): Promise<ExecutionProfileDispatch & { tier: ExecutionProfileTier }> {
  const tier = operatorTierFromRequest(params.cookieHeader);
  const power = params.powerMode ?? parsePowerModeCookieHeader(params.cookieHeader);
  const profileId = parseExecutionProfileCookie(params.cookieHeader);
  const executorHealthy = await executorReachable();

  const dispatch = resolveExecutionProfileDispatch({
    profileId,
    tier,
    registry: params.registry ?? [],
    fallbackBackend: params.fallbackBackend,
    harnessHealthy: false,
    executorHealthy,
    ralphIterationsFromPower: ralphIterationsFromPower(power),
    canonicalRunPreferred: canonicalRunPreferred(),
  });

  return { ...dispatch, tier };
}

export function executionProfileReceiptMeta(
  dispatch: ExecutionProfileDispatch,
  tier: ExecutionProfileTier,
  power: PowerModeState | null,
): ExecutionProfileReceiptMeta {
  return {
    execution_profile: dispatch.profileId,
    execution_profile_label: dispatch.profileLabel,
    execution_lane: dispatch.resolvedLane,
    operator_tier: tier,
    power_mode: Boolean(power?.powerMode),
    ralph_iterations: dispatch.ralphIterations,
    worker_backend: dispatch.workerBackend,
    prefer_harness_canonical: dispatch.preferHarnessCanonical,
    execution_profile_auto: dispatch.useAutoRouting || dispatch.profileId === "auto",
    execution_profile_blocked: dispatch.blocked ?? null,
  };
}

export type { ExecutionProfileId };

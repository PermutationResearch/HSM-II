import {
  POWER_MODE_COOKIE_KEY,
  type PowerFeatureKey,
  type PowerModeState,
  normalizePowerModeState,
} from "@/app/lib/power-mode";

export type PowerHarnessMergeTarget = {
  ralph_iterations?: number;
};

export function parsePowerModeCookieHeader(cookieHeader: string | null | undefined): PowerModeState | null {
  if (!cookieHeader?.trim()) return null;
  const parts = cookieHeader.split(";").map((p) => p.trim());
  for (const part of parts) {
    const eq = part.indexOf("=");
    if (eq <= 0) continue;
    const name = part.slice(0, eq).trim();
    if (name !== POWER_MODE_COOKIE_KEY) continue;
    try {
      const decoded = decodeURIComponent(part.slice(eq + 1));
      return normalizePowerModeState(JSON.parse(decoded));
    } catch {
      if (part.slice(eq + 1) === "1") {
        return normalizePowerModeState({ powerMode: true });
      }
    }
  }
  return null;
}

export function mergePowerModeHarness<T extends PowerHarnessMergeTarget>(
  active: T | null,
  power: PowerModeState | null,
): T | null {
  if (!power?.powerMode) return active;
  const merged = { ...(active ?? {}) } as T;
  if (power.enabledFeatures.ralphLoop && power.ralphIterations > 0) {
    (merged as PowerHarnessMergeTarget).ralph_iterations = power.ralphIterations;
  }
  return merged;
}

export function powerModeExecuteBackend(
  power: PowerModeState | null,
): "rlm_repl" | "native_hermes" | undefined {
  if (power?.powerMode && power.enabledFeatures.rlmRepl) return "rlm_repl";
  return undefined;
}

export function powerModeFeatureEnabled(
  power: PowerModeState | null,
  key: PowerFeatureKey,
): boolean {
  return Boolean(power?.powerMode && power.enabledFeatures[key]);
}

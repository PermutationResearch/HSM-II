/** Console-side Power Mode — surfaces safe features by default; dangerous lanes stay opt-in. */

import { isLabFeatureConfigurable, isLabFeatureDefaultEnabled } from "@/app/lib/lab-capabilities";

export type PowerFeatureKey =
  | "rlmRepl"
  | "traceRouter"
  | "ralphLoop"
  | "snapshots"
  | "promotionExperiments"
  | "gepa"
  | "browserSnapshots"
  | "dynamicWorkflows"
  | "colgrep"
  | "runtimeMesh";

export type PowerModeState = {
  powerMode: boolean;
  enabledFeatures: Record<PowerFeatureKey, boolean>;
  /** When ralphLoop is enabled and power mode is on (0 = visible but off). */
  ralphIterations: number;
};

export const POWER_MODE_STORAGE_KEY = "hsm.company-console.power-mode.v1";
export const POWER_MODE_COOKIE_KEY = "hsm_power_mode";

export const POWER_FEATURE_LABELS: Record<PowerFeatureKey, string> = {
  rlmRepl: "RLM REPL executor",
  traceRouter: "Trace router",
  ralphLoop: "Ralph refinement loop",
  snapshots: "Snapshots",
  promotionExperiments: "Promotion experiments",
  gepa: "GEPA optimizer",
  browserSnapshots: "Browser snapshots",
  dynamicWorkflows: "Dynamic workflow plans",
  colgrep: "ColGREP workspace search",
  runtimeMesh: "Runtime mesh status",
};

/** Safe-by-default feature map when Power Mode is on. */
export const POWER_MODE_ON_FEATURES: Record<PowerFeatureKey, boolean> = {
  rlmRepl: isLabFeatureDefaultEnabled("rlmRepl"),
  traceRouter: isLabFeatureDefaultEnabled("traceRouter"),
  ralphLoop: isLabFeatureDefaultEnabled("ralphLoop"),
  snapshots: isLabFeatureDefaultEnabled("snapshots"),
  promotionExperiments: isLabFeatureDefaultEnabled("promotionExperiments"),
  gepa: isLabFeatureDefaultEnabled("gepa"),
  browserSnapshots: isLabFeatureDefaultEnabled("browserSnapshots"),
  dynamicWorkflows: isLabFeatureDefaultEnabled("dynamicWorkflows"),
  colgrep: isLabFeatureDefaultEnabled("colgrep"),
  runtimeMesh: isLabFeatureDefaultEnabled("runtimeMesh"),
};

export const POWER_MODE_OFF_FEATURES: Record<PowerFeatureKey, boolean> = {
  rlmRepl: false,
  traceRouter: false,
  ralphLoop: false,
  snapshots: false,
  promotionExperiments: false,
  gepa: false,
  browserSnapshots: false,
  dynamicWorkflows: false,
  colgrep: false,
  runtimeMesh: false,
};

export function isLocalDevHost(): boolean {
  if (typeof window === "undefined") return false;
  const h = window.location.hostname;
  return h === "localhost" || h === "127.0.0.1" || h === "::1";
}

export function defaultPowerModeState(): PowerModeState {
  const devDefault = isLocalDevHost();
  return {
    powerMode: devDefault,
    enabledFeatures: devDefault ? { ...POWER_MODE_ON_FEATURES } : { ...POWER_MODE_OFF_FEATURES },
    ralphIterations: 0,
  };
}

export function normalizePowerModeState(raw: unknown): PowerModeState {
  const base = defaultPowerModeState();
  if (!raw || typeof raw !== "object") return base;
  const o = raw as Record<string, unknown>;
  const powerMode = o.powerMode === true;
  const enabledFeatures = { ...base.enabledFeatures };
  if (o.enabledFeatures && typeof o.enabledFeatures === "object") {
    for (const key of Object.keys(POWER_MODE_ON_FEATURES) as PowerFeatureKey[]) {
      const v = (o.enabledFeatures as Record<string, unknown>)[key];
      if (typeof v === "boolean") enabledFeatures[key] = v;
    }
  }
  for (const key of Object.keys(POWER_MODE_ON_FEATURES) as PowerFeatureKey[]) {
    if (!isLabFeatureConfigurable(key)) {
      enabledFeatures[key] = false;
    }
  }
  if (powerMode) {
    for (const key of Object.keys(POWER_MODE_ON_FEATURES) as PowerFeatureKey[]) {
      if (enabledFeatures[key] === false && POWER_MODE_ON_FEATURES[key]) {
        enabledFeatures[key] = true;
      }
    }
  }
  let ralphIterations = base.ralphIterations;
  if (typeof o.ralphIterations === "number" && Number.isFinite(o.ralphIterations)) {
    ralphIterations = Math.max(0, Math.min(5, Math.round(o.ralphIterations)));
  }
  return { powerMode, enabledFeatures, ralphIterations };
}

export function readPowerModeFromStorage(): PowerModeState {
  if (typeof window === "undefined") return defaultPowerModeState();
  try {
    const raw = window.localStorage.getItem(POWER_MODE_STORAGE_KEY);
    if (!raw) return defaultPowerModeState();
    return normalizePowerModeState(JSON.parse(raw));
  } catch {
    return defaultPowerModeState();
  }
}

export function writePowerModeToStorage(state: PowerModeState): void {
  if (typeof window === "undefined") return;
  window.localStorage.setItem(POWER_MODE_STORAGE_KEY, JSON.stringify(state));
}

export function serializePowerModeCookie(state: PowerModeState): string {
  return encodeURIComponent(
    JSON.stringify({
      powerMode: state.powerMode,
      ralphIterations: state.ralphIterations,
      enabledFeatures: state.enabledFeatures,
    }),
  );
}

export function isFeatureVisible(state: PowerModeState, key: PowerFeatureKey): boolean {
  return state.powerMode && state.enabledFeatures[key] === true;
}

export type PowerNavItem = {
  href: string;
  label: string;
  feature: PowerFeatureKey;
  title: string;
};

/** Console routes gated behind Power Mode feature flags. */
export const POWER_MODE_NAV: PowerNavItem[] = [
  {
    href: "/workspace/snapshots",
    label: "Snapshots",
    feature: "snapshots",
    title: "Frozen workflow state — replay, hash compare, golden labels",
  },
  {
    href: "/workspace/promotion",
    label: "Promotions",
    feature: "promotionExperiments",
    title: "A/B promotion experiments over held-out snapshots",
  },
  {
    href: "/workspace/gepa",
    label: "GEPA",
    feature: "gepa",
    title: "Prompt optimizer bridge — run on snapshots",
  },
  {
    href: "/workspace/dynamic-plans",
    label: "Dyn plans",
    feature: "dynamicWorkflows",
    title: "Dynamic workflow plans from goals and evidence",
  },
];

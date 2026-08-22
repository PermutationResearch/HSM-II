/** Console-side Power Mode — surfaces safe features by default; dangerous lanes stay opt-in. */

import { isLabFeatureConfigurable, isLabFeatureDefaultEnabled } from "@/app/lib/lab-capabilities";
import { isBooleanValue, isNumberValue, isRecordValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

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

export const POWER_FEATURE_LABELS = {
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
} satisfies Record<PowerFeatureKey, string>;

/** Safe-by-default feature map when Power Mode is on. */
export const POWER_MODE_ON_FEATURES = {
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
} satisfies Record<PowerFeatureKey, boolean>;

export const POWER_MODE_OFF_FEATURES = {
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
} satisfies Record<PowerFeatureKey, boolean>;

const POWER_FEATURE_KEYS: readonly PowerFeatureKey[] = [
  "rlmRepl",
  "traceRouter",
  "ralphLoop",
  "snapshots",
  "promotionExperiments",
  "gepa",
  "browserSnapshots",
  "dynamicWorkflows",
  "colgrep",
  "runtimeMesh",
];

export function defaultPowerModeState(): PowerModeState {
  return {
    powerMode: false,
    enabledFeatures: { ...POWER_MODE_OFF_FEATURES },
    ralphIterations: 0,
  };
}

export function normalizePowerModeState(raw: JsonValue): PowerModeState {
  const base = defaultPowerModeState();
  if (!isRecordValue(raw)) return base;
  const o: JsonObject = raw;
  const powerMode = o.powerMode === true;
  const enabledFeatures = { ...base.enabledFeatures };
  if (isRecordValue(o.enabledFeatures)) {
    for (const key of POWER_FEATURE_KEYS) {
      const v = o.enabledFeatures[key];
      if (isBooleanValue(v)) enabledFeatures[key] = v;
    }
  }
  for (const key of POWER_FEATURE_KEYS) {
    if (!isLabFeatureConfigurable(key)) {
      enabledFeatures[key] = false;
    }
  }
  if (powerMode) {
    for (const key of POWER_FEATURE_KEYS) {
      if (enabledFeatures[key] === false && POWER_MODE_ON_FEATURES[key]) {
        enabledFeatures[key] = true;
      }
    }
  }
  let ralphIterations = base.ralphIterations;
  if (isNumberValue(o.ralphIterations) && Number.isFinite(o.ralphIterations)) {
    ralphIterations = Math.max(0, Math.min(5, Math.round(o.ralphIterations)));
  }
  return { powerMode, enabledFeatures, ralphIterations };
}

export function readPowerModeFromStorage(): PowerModeState {
  const browserWindow = globalThis.window;
  if (!browserWindow) return defaultPowerModeState();
  try {
    const raw = browserWindow.localStorage.getItem(POWER_MODE_STORAGE_KEY);
    if (!raw) return defaultPowerModeState();
    return normalizePowerModeState(JSON.parse(raw));
  } catch {
    return defaultPowerModeState();
  }
}

export function writePowerModeToStorage(state: PowerModeState): void {
  const browserWindow = globalThis.window;
  if (!browserWindow) return;
  browserWindow.localStorage.setItem(POWER_MODE_STORAGE_KEY, JSON.stringify(state));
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

import type { PowerFeatureKey } from "@/app/lib/power-mode";

export type LabCapabilityStatus = "local" | "env-gated" | "provider-required" | "disabled";

export type LabCapabilityLane = {
  feature: PowerFeatureKey;
  label: string;
  status: LabCapabilityStatus;
  badge: string;
  route?: string;
  fallback: string;
  providerRequirement: string;
  defaultEnabledInLab: boolean;
};

export const LOCAL_FIRST_FALLBACK_COPY =
  "Advanced features are additive: Company OS keeps working locally, and richer runners/providers only become active after they are connected.";

export const PROMOTION_FIREWALL_COPY =
  "Promotion contract: Lab output is candidate evidence until verifier rerun plus explicit human approval promotes it.";

export const MUTATION_FIREWALL_COPY =
  "Mutation firewall: Lab lanes cannot change routing, promoted skills, or workspace state without an explicit approved action.";

export const LAB_CAPABILITY_LANES: LabCapabilityLane[] = [
  {
    feature: "traceRouter",
    label: "Trace router",
    status: "local",
    badge: "Local",
    fallback: "Falls back to standard native-worker dispatch and plain run evidence.",
    providerRequirement: "No cloud or frontier provider required.",
    defaultEnabledInLab: true,
  },
  {
    feature: "snapshots",
    label: "Snapshots",
    status: "local",
    badge: "Local",
    route: "/workspace/snapshots",
    fallback: "Falls back to local task/run history when snapshot tables are unavailable.",
    providerRequirement: "No cloud or frontier provider required.",
    defaultEnabledInLab: true,
  },
  {
    feature: "promotionExperiments",
    label: "Promotion experiments",
    status: "env-gated",
    badge: "Approval ready",
    route: "/workspace/promotion",
    fallback: "Falls back to human review; candidates remain inert until verified and approved.",
    providerRequirement: "Requires promotion tables, not a frontier model.",
    defaultEnabledInLab: true,
  },
  {
    feature: "gepa",
    label: "GEPA optimizer",
    status: "provider-required",
    badge: "Connect provider",
    route: "/workspace/gepa",
    fallback: "Falls back to local prompt edits, snapshots, and reviewer notes.",
    providerRequirement: "Requires explicit optimizer/provider configuration.",
    defaultEnabledInLab: false,
  },
  {
    feature: "dynamicWorkflows",
    label: "Dynamic workflow plans",
    status: "local",
    badge: "Local",
    route: "/workspace/dynamic-plans",
    fallback: "Falls back to saved workflows and ordinary task planning.",
    providerRequirement: "No cloud or frontier provider required.",
    defaultEnabledInLab: true,
  },
  {
    feature: "colgrep",
    label: "ColGREP workspace search",
    status: "local",
    badge: "Local",
    fallback: "Falls back to ordinary workspace search and file-backed context.",
    providerRequirement: "No cloud or frontier provider required.",
    defaultEnabledInLab: true,
  },
  {
    feature: "runtimeMesh",
    label: "Runtime mesh status",
    status: "local",
    badge: "Local",
    route: "/workspace/runtime",
    fallback: "Falls back to basic local service health checks.",
    providerRequirement: "No cloud or frontier provider required.",
    defaultEnabledInLab: true,
  },
  {
    feature: "browserSnapshots",
    label: "Browser snapshots",
    status: "env-gated",
    badge: "Connect harness",
    fallback: "Falls back to text proof output and operator browser verification.",
    providerRequirement: "Requires the browser harness; no frontier provider is implied.",
    defaultEnabledInLab: false,
  },
  {
    feature: "rlmRepl",
    label: "RLM REPL executor",
    status: "disabled",
    badge: "Connect runner",
    fallback: "Falls back to the normal Company OS runner until the deep-code runner is connected.",
    providerRequirement: "Connect the deep-code runner once; Company OS can route work to it after that.",
    defaultEnabledInLab: false,
  },
  {
    feature: "ralphLoop",
    label: "Ralph refinement loop",
    status: "disabled",
    badge: "Connect reviewer",
    fallback: "Falls back to single-pass execution plus the normal review surfaces.",
    providerRequirement: "Connect the reviewer loop once; Company OS can add review passes after that.",
    defaultEnabledInLab: false,
  },
];

// SAFETY: LAB_CAPABILITY_LANES contains one entry for every PowerFeatureKey before this index is consumed.
export const LAB_CAPABILITY_BY_FEATURE: Record<PowerFeatureKey, LabCapabilityLane> =
  LAB_CAPABILITY_LANES.reduce(
    (acc, lane) => {
      acc[lane.feature] = lane;
      return acc;
    },
    // SAFETY: every PowerFeatureKey is represented by a lane, so this accumulator is complete after reduce.
    {} as Record<PowerFeatureKey, LabCapabilityLane>,
  );

export function isLabFeatureConfigurable(feature: PowerFeatureKey): boolean {
  const lane = LAB_CAPABILITY_BY_FEATURE[feature];
  return lane.status === "local" || lane.status === "env-gated";
}

export function isLabFeatureDefaultEnabled(feature: PowerFeatureKey): boolean {
  return LAB_CAPABILITY_BY_FEATURE[feature]?.defaultEnabledInLab === true;
}

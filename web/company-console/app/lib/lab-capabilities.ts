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
  "Local/non-frontier users stay first-class: every Lab lane has a local read-only or review fallback, and providers never become the default route.";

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
    badge: "Review gate",
    route: "/workspace/promotion",
    fallback: "Falls back to manual review; candidates remain inert until verified and approved.",
    providerRequirement: "Requires promotion tables, not a frontier model.",
    defaultEnabledInLab: true,
  },
  {
    feature: "gepa",
    label: "GEPA optimizer",
    status: "provider-required",
    badge: "Provider required",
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
    badge: "Harness gate",
    fallback: "Falls back to text proof output and manual browser verification.",
    providerRequirement: "Requires the browser harness; no frontier provider is implied.",
    defaultEnabledInLab: false,
  },
  {
    feature: "rlmRepl",
    label: "RLM REPL executor",
    status: "disabled",
    badge: "Manual only",
    fallback: "Falls back to native-worker chat and explicit task runs.",
    providerRequirement: "Requires a deliberate operator enablement path.",
    defaultEnabledInLab: false,
  },
  {
    feature: "ralphLoop",
    label: "Ralph refinement loop",
    status: "disabled",
    badge: "Manual only",
    fallback: "Falls back to single-pass native-worker execution with review.",
    providerRequirement: "Requires a deliberate operator enablement path.",
    defaultEnabledInLab: false,
  },
];

export const LAB_CAPABILITY_BY_FEATURE: Record<PowerFeatureKey, LabCapabilityLane> =
  LAB_CAPABILITY_LANES.reduce(
    (acc, lane) => {
      acc[lane.feature] = lane;
      return acc;
    },
    {} as Record<PowerFeatureKey, LabCapabilityLane>,
  );

export function isLabFeatureConfigurable(feature: PowerFeatureKey): boolean {
  const lane = LAB_CAPABILITY_BY_FEATURE[feature];
  return lane.status === "local" || lane.status === "env-gated";
}

export function isLabFeatureDefaultEnabled(feature: PowerFeatureKey): boolean {
  return LAB_CAPABILITY_BY_FEATURE[feature]?.defaultEnabledInLab === true;
}

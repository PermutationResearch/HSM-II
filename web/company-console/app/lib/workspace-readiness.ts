/** Evidence-only projection shared by the cockpit, CLI and scenario harness. */
export type ReadinessStatus = "verified" | "failed" | "unknown";
export type ReadinessId = "service_health" | "company_login" | "selected_company" | "provider_account" | "model_access" | "worker_credentials";
export interface ReadinessEvidence { source: string; observedAt: string; runId?: string }
export interface ReadinessObservation {
  status: ReadinessStatus;
  message: string;
  evidence?: ReadinessEvidence;
}
export interface RecoveryDiagnostic {
  kind: "launcher_lock" | "migration_sources" | "renderer";
  status: ReadinessStatus;
  message: string;
  path?: string;
  ownerPid?: number;
  ownerAlive?: boolean;
  runId?: string;
  traceRef?: string;
  affectedServices: string[];
  permittedAction: "inspect" | "start_workspace" | "reconnect";
}
export interface WorkspaceReadinessInput {
  checkedAt: string;
  observations: Partial<Record<ReadinessId, ReadinessObservation>>;
  recovery?: RecoveryDiagnostic[];
  provider?: {
    expectedAccount?: string;
    actualAccount?: string;
    modelOutcome?: "reply" | "quota_exhausted" | "unsupported" | "not_observed";
    evidence: ReadinessEvidence;
  };
}
export interface WorkspaceReadinessSnapshot {
  schema: "hsm.company_os.workspace_readiness.v1";
  checkedAt: string;
  ready: boolean;
  runtimeReady: boolean;
  checks: (ReadinessObservation & { id: ReadinessId; label: string })[];
  recovery: RecoveryDiagnostic[];
}
const DIMENSIONS: [ReadinessId, string][] = [
  ["service_health", "Service health"],
  ["company_login", "Company login"],
  ["selected_company", "Selected company"],
  ["provider_account", "Provider account"],
  ["model_access", "Model access"],
  ["worker_credentials", "Worker credentials"],
];
export function projectWorkspaceReadiness(input: WorkspaceReadinessInput): WorkspaceReadinessSnapshot {
  const observations = { ...input.observations };
  if (input.provider) {
    const provider = input.provider;
    const normalize = (value: string) => value.trim().toLowerCase();
    const accountVerified = !!provider.actualAccount && !!provider.expectedAccount && normalize(provider.actualAccount) === normalize(provider.expectedAccount);
    observations.provider_account = {
      status: accountVerified ? "verified" : provider.actualAccount && provider.expectedAccount ? "failed" : "unknown",
      message: accountVerified ? "Provider account matches the selected account" : provider.actualAccount && provider.expectedAccount ? "Provider is connected to a different account; reconnect the selected account" : "Expected and active provider identity have not both been observed",
      evidence: provider.evidence,
    };
    observations.model_access = {
      status: provider.modelOutcome === "reply" ? "verified" : provider.modelOutcome === "quota_exhausted" || provider.modelOutcome === "unsupported" ? "failed" : "unknown",
      message: provider.modelOutcome === "reply" ? "Selected model produced a successful reply" : provider.modelOutcome === "quota_exhausted" ? "Selected provider account has exhausted its quota" : provider.modelOutcome === "unsupported" ? "Selected model is unsupported for this provider account" : "No successful reply from the selected model has been observed",
      evidence: provider.evidence,
    };
  }
  const checks = DIMENSIONS.map(([id, label]) => {
    const observed = observations[id];
    // A successful launcher/login exit without evidence is not verification.
    const age = observed?.evidence ? Date.parse(input.checkedAt) - Date.parse(observed.evidence.observedAt) : NaN;
    const fresh = Number.isFinite(age) && age >= -30_000 && age <= 300_000 && !!observed?.evidence?.source;
    const status = fresh ? observed!.status : "unknown";
    const check: ReadinessObservation & { id: ReadinessId; label: string } = { id, label, status, message: observed?.evidence && !fresh ? "Observation is stale or has an invalid timestamp; refresh this check" : observed?.message ?? "Not observed in this context" };
    if (observed?.evidence) check.evidence = observed.evidence;
    return check;
  });
  const recovery = input.recovery ?? [];
  const runtimeReady = checks[0].status === "verified" && !recovery.some((item) => item.status === "failed");
  return {
    schema: "hsm.company_os.workspace_readiness.v1",
    checkedAt: input.checkedAt,
    ready: runtimeReady && checks.every((check) => check.status === "verified"),
    runtimeReady,
    checks,
    recovery,
  };
}
/** The display and runtime decision use the same snapshot, including unknowns. */
export function workspaceReadinessView(snapshot: WorkspaceReadinessSnapshot) {
  return {
    title: snapshot.ready ? "Ready" : "Needs attention",
    services: snapshot.runtimeReady ? "Services available" : "Services need recovery",
    rows: snapshot.checks.map((check) => ({ id: check.id, label: check.label, result: check.status === "verified" ? "Verified" : check.status === "failed" ? "Failed" : "Unknown", detail: check.message })),
    canStartWork: snapshot.ready,
    recovery: snapshot.recovery,
  };
}

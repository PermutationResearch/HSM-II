export type WorkspaceRouteStateKind = "ready" | "needs_input" | "blocked" | "degraded";

export type WorkspaceRequirement = {
  label: string;
  met: boolean;
  detail?: string;
};

export type WorkspaceEvidenceItem = {
  label: string;
  available: boolean;
  detail?: string;
};

export type WorkspaceRecoveryAction = {
  label: string;
  href?: string;
  detail?: string;
};

export type WorkspacePrimaryAction = {
  label: string;
  href: string;
  disabledReason?: string;
};

export type WorkspaceRouteState = {
  kind: WorkspaceRouteStateKind;
  label: string;
  detail: string;
  primaryAction: WorkspacePrimaryAction;
  requirements: WorkspaceRequirement[];
  evidence: WorkspaceEvidenceItem[];
  recovery: WorkspaceRecoveryAction[];
};

export function createWorkspaceRouteState(input: WorkspaceRouteState): WorkspaceRouteState {
  return input;
}

export function routeStateVariant(kind: WorkspaceRouteStateKind): "default" | "secondary" | "destructive" | "outline" {
  if (kind === "ready") return "default";
  if (kind === "blocked") return "destructive";
  if (kind === "degraded") return "outline";
  return "secondary";
}

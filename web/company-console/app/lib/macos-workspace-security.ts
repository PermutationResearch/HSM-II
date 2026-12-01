import {
  isBooleanValue,
  isJsonValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "./json-value";

export type MacDesiredPolicy = {
  policyId: string;
  workspaceId: string;
  hostId: string;
  revisionId: string;
  policyDigest: string;
  profileDigest: string | null;
  proxyDigest: string | null;
  allowedHttpsHosts: string[];
  httpsPort: 443;
  createdAt: string;
};

export type MacSecurityEvent = {
  eventId: string;
  source: "server_diagnostic";
  kind:
    | "workspace_baseline_admitted"
    | "workspace_baseline_tool_start"
    | "workspace_baseline_tool_complete"
    | "workspace_baseline_terminal";
  decision: "observed" | "denied" | "error";
  reasonCode: string | null;
  observedAt: string;
  taskId: string;
  runId: string | null;
  callId: string | null;
  dispatchGeneration: string | null;
};

export type MacWorkspaceSecuritySnapshot = {
  schema: "company_os.macos_workspace_security_snapshot.v1";
  companyId: string;
  platform: "macos";
  runtimeIntegration: "blocked";
  activationAvailable: false;
  gate: { state: "pending" | "passed"; evidenceRef: string | null };
  desiredPolicies: MacDesiredPolicy[];
  sync: { status: "not_connected"; acks: never[] };
  telemetry: { status: "not_connected" | "server_receipts_only"; events: MacSecurityEvent[] };
  completeness: { limit: 100; returned: number; truncated: boolean };
};

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const SHA256 = /^sha256:[0-9a-f]{64}$/;
const POLICY_KEYS = [
  "policyId",
  "workspaceId",
  "hostId",
  "revisionId",
  "policyDigest",
  "profileDigest",
  "proxyDigest",
  "allowedHttpsHosts",
  "httpsPort",
  "createdAt",
];
const EVENT_KEYS = [
  "eventId",
  "source",
  "kind",
  "decision",
  "reasonCode",
  "observedAt",
  "taskId",
  "runId",
  "callId",
  "dispatchGeneration",
];

function invalid(): never {
  throw new Error("Mac security status uses an unsupported or malformed contract.");
}

function record(value: JsonValue | undefined, keys: string[]): JsonObject {
  if (
    !isRecordValue(value) ||
    Object.keys(value).length !== keys.length ||
    keys.some((key) => !(key in value))
  )
    invalid();
  return value;
}

function text(value: JsonValue | undefined, max = 512): string {
  if (
    !isStringValue(value) ||
    !value ||
    value.length > max ||
    [...value].some((char) => char.charCodeAt(0) < 32)
  )
    invalid();
  return value;
}

function nullableText(value: JsonValue | undefined): string | null {
  return value === null ? null : text(value);
}

function identity(value: JsonValue | undefined): string {
  const parsed = text(value, 36);
  if (!UUID.test(parsed) || parsed === "00000000-0000-0000-0000-000000000000") invalid();
  return parsed;
}

function nullableIdentity(value: JsonValue | undefined): string | null {
  return value === null ? null : identity(value);
}

function digest(value: JsonValue | undefined): string {
  const parsed = text(value, 71);
  if (!SHA256.test(parsed)) invalid();
  return parsed;
}

function timestamp(value: JsonValue | undefined): string {
  const parsed = text(value, 64);
  if (
    !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$/.test(parsed) ||
    !Number.isFinite(Date.parse(parsed))
  )
    invalid();
  return parsed;
}

function exactHost(value: JsonValue): string {
  const parsed = text(value, 253);
  if (
    !parsed.includes(".") ||
    /^[0-9.]+$/.test(parsed) ||
    !parsed
      .split(".")
      .every((label) => label.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))
  )
    invalid();
  return parsed;
}

function policy(value: JsonValue): MacDesiredPolicy {
  const row = record(value, POLICY_KEYS);
  if (
    !Array.isArray(row.allowedHttpsHosts) ||
    row.allowedHttpsHosts.length < 1 ||
    row.allowedHttpsHosts.length > 64 ||
    row.httpsPort !== 443
  )
    invalid();
  const hosts = row.allowedHttpsHosts.map(exactHost);
  if (new Set(hosts).size !== hosts.length) invalid();
  return {
    policyId: identity(row.policyId),
    workspaceId: identity(row.workspaceId),
    hostId: identity(row.hostId),
    revisionId: identity(row.revisionId),
    policyDigest: digest(row.policyDigest),
    profileDigest: row.profileDigest === null ? null : digest(row.profileDigest),
    proxyDigest: row.proxyDigest === null ? null : digest(row.proxyDigest),
    allowedHttpsHosts: hosts,
    httpsPort: 443,
    createdAt: timestamp(row.createdAt),
  };
}

function event(value: JsonValue): MacSecurityEvent {
  const row = record(value, EVENT_KEYS);
  const kind = row.kind;
  const decision = row.decision;
  if (
    row.source !== "server_diagnostic" ||
    (kind !== "workspace_baseline_admitted" &&
      kind !== "workspace_baseline_tool_start" &&
      kind !== "workspace_baseline_tool_complete" &&
      kind !== "workspace_baseline_terminal") ||
    (decision !== "observed" && decision !== "denied" && decision !== "error")
  )
    invalid();
  return {
    eventId: identity(row.eventId),
    source: "server_diagnostic",
    kind,
    decision,
    reasonCode: nullableText(row.reasonCode),
    observedAt: timestamp(row.observedAt),
    taskId: identity(row.taskId),
    runId: nullableIdentity(row.runId),
    callId: nullableIdentity(row.callId),
    dispatchGeneration: nullableIdentity(row.dispatchGeneration),
  };
}

export function parseMacWorkspaceSecurity(
  value: JsonValue,
  companyId: string,
): MacWorkspaceSecuritySnapshot {
  const row = record(value, [
    "schema",
    "companyId",
    "platform",
    "runtimeIntegration",
    "activationAvailable",
    "gate",
    "desiredPolicies",
    "sync",
    "telemetry",
    "completeness",
  ]);
  if (
    row.schema !== "company_os.macos_workspace_security_snapshot.v1" ||
    identity(row.companyId) !== companyId ||
    row.platform !== "macos" ||
    row.runtimeIntegration !== "blocked" ||
    row.activationAvailable !== false
  )
    invalid();
  const gate = record(row.gate, ["state", "evidenceRef"]);
  if (gate.state !== "pending" && gate.state !== "passed") invalid();
  const sync = record(row.sync, ["status", "acks"]);
  if (sync.status !== "not_connected" || !Array.isArray(sync.acks) || sync.acks.length !== 0)
    invalid();
  const telemetry = record(row.telemetry, ["status", "events"]);
  if (
    (telemetry.status !== "not_connected" && telemetry.status !== "server_receipts_only") ||
    !Array.isArray(telemetry.events) ||
    telemetry.events.length > 100
  )
    invalid();
  const events = telemetry.events.map(event);
  if (telemetry.status === "not_connected" && events.length > 0) invalid();
  const completeness = record(row.completeness, ["limit", "returned", "truncated"]);
  if (
    completeness.limit !== 100 ||
    completeness.returned !== events.length ||
    !isBooleanValue(completeness.truncated)
  )
    invalid();
  if (!Array.isArray(row.desiredPolicies) || row.desiredPolicies.length > 100) invalid();
  return {
    schema: "company_os.macos_workspace_security_snapshot.v1",
    companyId,
    platform: "macos",
    runtimeIntegration: "blocked",
    activationAvailable: false,
    gate: { state: gate.state, evidenceRef: nullableText(gate.evidenceRef) },
    desiredPolicies: row.desiredPolicies.map(policy),
    sync: { status: "not_connected", acks: [] },
    telemetry: { status: telemetry.status, events },
    completeness: { limit: 100, returned: events.length, truncated: completeness.truncated },
  };
}

export function macSecurityQueryKey(companyId: string | null) {
  return ["hsm", "mac-workspace-security-v1", companyId] as const;
}

export async function fetchMacWorkspaceSecurity(
  companyId: string,
  signal?: AbortSignal,
  fetchImpl: typeof fetch = fetch,
): Promise<MacWorkspaceSecuritySnapshot> {
  identity(companyId);
  const response = await fetchImpl(
    `/api/company/companies/${encodeURIComponent(companyId)}/workspace-security`,
    { method: "GET", cache: "no-store", signal },
  );
  if (!response.ok) {
    throw new Error(
      response.status === 404
        ? "Mac security status is unavailable on this server."
        : `Mac security status is unavailable (HTTP ${response.status}).`,
    );
  }
  const body: JsonValue = await response.json();
  if (!isJsonValue(body)) invalid();
  return parseMacWorkspaceSecurity(body, companyId);
}

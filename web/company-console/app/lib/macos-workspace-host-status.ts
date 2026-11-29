import { isBooleanValue, isJsonValue, isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "./json-value";

export type MacHostSyncStatus = "not_connected" | "reported" | "mismatch" | "stale";
export type MacHostGapReason = "process_observation_unavailable" | "proxy_observation_unavailable" |
  "policy_fetch_failed" | "artifact_read_failed" | "upload_failed";
export type MacHostObservation = { kind: "collector_heartbeat" } |
  { kind: "policy_cached"; revision_id: string; policy_sha256: string } |
  { kind: "observation_gap"; reason: MacHostGapReason };
export type MacHostPins = { artifact_sha256: string; profile_sha256: string | null; proxy_sha256: string | null };
export type MacHostAcknowledgement = {
  workspaceId: string; hostId: string; credentialId: string; credentialActive: boolean;
  revisionId: string; policyDigest: string; pins: MacHostPins; reportedAtMs: number;
  receivedAt: string; status: MacHostSyncStatus;
};
export type MacHostEvent = {
  eventId: string; workspaceId: string; hostId: string; credentialId: string;
  credentialActive: boolean; observedAtMs: number; receivedAt: string;
  observation: MacHostObservation; source: "authenticated_host_report";
};
export type MacWorkspaceHostStatus = {
  schema: "company_os.macos_workspace_host_status.v1"; companyId: string;
  runtimeIntegration: "blocked"; activationAvailable: false;
  sync: { status: MacHostSyncStatus; acks: MacHostAcknowledgement[] };
  telemetry: { status: "not_connected" | "host_reports_only"; events: MacHostEvent[] };
  completeness: { limit: 100; acksReturned: number; eventsReturned: number; truncated: boolean };
};

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const SHA256 = /^sha256:[0-9a-f]{64}$/;
const SYNC_STATUSES: MacHostSyncStatus[] = ["not_connected", "reported", "mismatch", "stale"];
const GAP_REASONS: MacHostGapReason[] = ["process_observation_unavailable", "proxy_observation_unavailable",
  "policy_fetch_failed", "artifact_read_failed", "upload_failed"];

function invalid(): never {
  throw new Error("Mac host reports use an unsupported or malformed contract.");
}

function record(value: JsonValue | undefined, keys: string[]): JsonObject {
  if (!isRecordValue(value) || Object.keys(value).length !== keys.length || keys.some(key => !(key in value))) invalid();
  return value;
}

function identity(value: JsonValue | undefined): string {
  if (!isStringValue(value) || !UUID.test(value) || value === "00000000-0000-0000-0000-000000000000") invalid();
  return value;
}

function digest(value: JsonValue | undefined): string {
  if (!isStringValue(value) || !SHA256.test(value)) invalid();
  return value;
}

function milliseconds(value: JsonValue | undefined): number {
  if (!isNumberValue(value) || !Number.isSafeInteger(value) || value < 0 || !Number.isFinite(new Date(value).getTime())) invalid();
  return value;
}

function timestamp(value: JsonValue | undefined): string {
  if (!isStringValue(value) || value.length > 64 ||
    !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$/.test(value) ||
    !Number.isFinite(Date.parse(value))) invalid();
  return value;
}

function syncStatus(value: JsonValue | undefined): MacHostSyncStatus {
  if (!isStringValue(value)) invalid();
  const status = SYNC_STATUSES.find(status => status === value);
  if (!status) invalid();
  return status;
}

function pins(value: JsonValue | undefined): MacHostPins {
  const row = record(value, ["artifact_sha256", "profile_sha256", "proxy_sha256"]);
  return { artifact_sha256: digest(row.artifact_sha256),
    profile_sha256: row.profile_sha256 === null ? null : digest(row.profile_sha256),
    proxy_sha256: row.proxy_sha256 === null ? null : digest(row.proxy_sha256) };
}

function observation(value: JsonValue | undefined): MacHostObservation {
  if (!isRecordValue(value)) invalid();
  if (value.kind === "collector_heartbeat") {
    record(value, ["kind"]);
    return { kind: "collector_heartbeat" };
  }
  if (value.kind === "policy_cached") {
    const row = record(value, ["kind", "revision_id", "policy_sha256"]);
    return { kind: "policy_cached", revision_id: identity(row.revision_id), policy_sha256: digest(row.policy_sha256) };
  }
  if (value.kind === "observation_gap") {
    const row = record(value, ["kind", "reason"]);
    const reason = GAP_REASONS.find(reason => reason === row.reason);
    if (!reason) invalid();
    return { kind: "observation_gap", reason };
  }
  return invalid();
}

function acknowledgement(value: JsonValue): MacHostAcknowledgement {
  const row = record(value, ["workspaceId", "hostId", "credentialId", "credentialActive", "revisionId",
    "policyDigest", "pins", "reportedAtMs", "receivedAt", "status"]);
  if (!isBooleanValue(row.credentialActive)) invalid();
  const status = syncStatus(row.status);
  const artifactPins = pins(row.pins);
  const reportedAtMs = milliseconds(row.reportedAtMs);
  const receivedAt = timestamp(row.receivedAt);
  if ((!row.credentialActive && status !== "not_connected") || reportedAtMs > Date.parse(receivedAt) ||
    (status === "reported" && (!artifactPins.profile_sha256 || !artifactPins.proxy_sha256))) invalid();
  return { workspaceId: identity(row.workspaceId), hostId: identity(row.hostId),
    credentialId: identity(row.credentialId), credentialActive: row.credentialActive,
    revisionId: identity(row.revisionId), policyDigest: digest(row.policyDigest), pins: artifactPins,
    reportedAtMs, receivedAt, status };
}

function event(value: JsonValue): MacHostEvent {
  const row = record(value, ["eventId", "workspaceId", "hostId", "credentialId", "credentialActive",
    "observedAtMs", "receivedAt", "observation", "source"]);
  if (row.source !== "authenticated_host_report" || !isBooleanValue(row.credentialActive)) invalid();
  const observedAtMs = milliseconds(row.observedAtMs);
  const receivedAt = timestamp(row.receivedAt);
  if (observedAtMs > Date.parse(receivedAt)) invalid();
  return { eventId: identity(row.eventId), workspaceId: identity(row.workspaceId), hostId: identity(row.hostId),
    credentialId: identity(row.credentialId), credentialActive: row.credentialActive,
    observedAtMs, receivedAt, observation: observation(row.observation), source: "authenticated_host_report" };
}

export function parseMacWorkspaceHostStatus(value: JsonValue, companyId: string): MacWorkspaceHostStatus {
  identity(companyId);
  const row = record(value, ["schema", "companyId", "runtimeIntegration", "activationAvailable", "sync", "telemetry", "completeness"]);
  if (row.schema !== "company_os.macos_workspace_host_status.v1" || identity(row.companyId) !== companyId ||
    row.runtimeIntegration !== "blocked" || row.activationAvailable !== false) invalid();
  const sync = record(row.sync, ["status", "acks"]);
  const status = syncStatus(sync.status);
  if (!Array.isArray(sync.acks) || sync.acks.length > 100) invalid();
  const acks = sync.acks.map(acknowledgement);
  if ((!acks.length && status !== "not_connected") ||
    new Set(acks.map(ack => `${ack.workspaceId}:${ack.hostId}`)).size !== acks.length) invalid();
  const telemetry = record(row.telemetry, ["status", "events"]);
  if ((telemetry.status !== "not_connected" && telemetry.status !== "host_reports_only") ||
    !Array.isArray(telemetry.events) || telemetry.events.length > 100) invalid();
  const events = telemetry.events.map(event);
  if ((telemetry.status === "not_connected" && events.length > 0) ||
    (telemetry.status === "host_reports_only" && events.length === 0) ||
    new Set(events.map(event => `${event.workspaceId}:${event.hostId}:${event.eventId}`)).size !== events.length) invalid();
  const completeness = record(row.completeness, ["limit", "acksReturned", "eventsReturned", "truncated"]);
  if (completeness.limit !== 100 || completeness.acksReturned !== acks.length ||
    completeness.eventsReturned !== events.length || !isBooleanValue(completeness.truncated)) invalid();
  return { schema: "company_os.macos_workspace_host_status.v1", companyId,
    runtimeIntegration: "blocked", activationAvailable: false, sync: { status, acks },
    telemetry: { status: telemetry.status, events },
    completeness: { limit: 100, acksReturned: acks.length, eventsReturned: events.length, truncated: completeness.truncated } };
}

export function macHostStatusQueryKey(companyId: string | null) {
  return ["hsm", "mac-workspace-host-status-v1", companyId] as const;
}

export async function fetchMacWorkspaceHostStatus(companyId: string, signal?: AbortSignal,
  fetchImpl: typeof fetch = fetch): Promise<MacWorkspaceHostStatus> {
  identity(companyId);
  const response = await fetchImpl(`/api/company/companies/${encodeURIComponent(companyId)}/workspace-security/host-status`,
    { method: "GET", cache: "no-store", signal });
  if (!response.ok) throw new Error(`Mac host reports are unavailable (HTTP ${response.status}).`);
  const body: JsonValue = await response.json();
  if (!isJsonValue(body)) invalid();
  return parseMacWorkspaceHostStatus(body, companyId);
}

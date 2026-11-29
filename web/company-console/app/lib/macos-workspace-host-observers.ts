import { isBooleanValue, isJsonValue, isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "./json-value";

export const MAC_OBSERVER_FRESHNESS_MS = 15_000;
export type MacObserverSource = "owned_process_lifecycle" | "explicit_proxy_decisions";
export type MacObserverState = "observing" | "stopped" | "unavailable";
export type MacObserverStatus = "reported" | "stale" | "unavailable" | "stopped" | "credential_inactive";
export type MacObserverReason = "source_missing" | "source_stale" | "source_scope_mismatch" |
  "source_replaced" | "source_truncated" | "source_malformed" | "source_limit_exceeded" | "observer_failed";
type ObserverStateFields = { state: MacObserverState; reason: MacObserverReason | null };
export type MacObserverObservation = {
  kind: "owned_process_lifecycle"; observer_id: string; process_instance_id: string;
  role: "workspace_leader" | "proxy_leader"; phase: "spawned" | "exited"; pid: number;
  spawned_executable_sha256: string; exit_code: number | null;
} | {
  kind: "proxy_decision"; observer_id: string; proxy_instance_id: string; source_event_sha256: string;
  destination_host: string | null; destination_port: number | null;
  outcome: "connect_completed" | "policy_denied" | "authentication_denied" | "proxy_failed";
  http_status: number; request_bytes: number; reply_bytes: number;
} | ({ kind: "observer_status"; observer_id: string; source: MacObserverSource } & ObserverStateFields);
type HostRow = {
  workspaceId: string; hostId: string; credentialId: string; credentialActive: boolean;
  observedAtMs: number; receivedAt: string; source: "authenticated_host_report";
};
export type MacObserverSourceStatus = HostRow & {
  observerId: string; observerSource: MacObserverSource; reportedState: MacObserverState;
  status: MacObserverStatus; reason: MacObserverReason | null;
};
export type MacObserverEvent = HostRow & { eventId: string; observation: MacObserverObservation };
export type MacWorkspaceHostObservers = {
  schema: "company_os.macos_workspace_host_observer_status.v1"; companyId: string;
  runtimeIntegration: "blocked"; activationAvailable: false;
  sources: MacObserverSourceStatus[]; events: MacObserverEvent[];
  completeness: { limit: 100; sourceStatesReturned: number; eventsReturned: number;
    sourceStatesTruncated: boolean; eventsTruncated: boolean };
};

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const SHA256 = /^sha256:[0-9a-f]{64}$/;
const SOURCES: MacObserverSource[] = ["owned_process_lifecycle", "explicit_proxy_decisions"];
const STATES: MacObserverState[] = ["observing", "stopped", "unavailable"];
const STATUSES: MacObserverStatus[] = ["reported", "stale", "unavailable", "stopped", "credential_inactive"];
const REASONS: MacObserverReason[] = ["source_missing", "source_stale", "source_scope_mismatch", "source_replaced",
  "source_truncated", "source_malformed", "source_limit_exceeded", "observer_failed"];

function invalid(): never {
  throw new Error("Mac observer reports use an unsupported or malformed contract.");
}

function record(value: JsonValue | undefined, keys: string[]): JsonObject {
  if (!isRecordValue(value) || Object.keys(value).length !== keys.length || keys.some(key => !(key in value))) invalid();
  return value;
}

function choice<T extends string>(value: JsonValue | undefined, values: T[]): T {
  const result = values.find(item => item === value);
  if (!result) invalid();
  return result;
}

function identity(value: JsonValue | undefined): string {
  if (!isStringValue(value) || !UUID.test(value) || value === "00000000-0000-0000-0000-000000000000") invalid();
  return value;
}

function digest(value: JsonValue | undefined): string {
  if (!isStringValue(value) || !SHA256.test(value)) invalid();
  return value;
}

function integer(value: JsonValue | undefined, min = 0, max = Number.MAX_SAFE_INTEGER): number {
  if (!isNumberValue(value) || !Number.isSafeInteger(value) || value < min || value > max) invalid();
  return value;
}

function timestamp(value: JsonValue | undefined): string {
  if (!isStringValue(value) || value.length > 64 ||
    !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?(?:Z|[+-]\d{2}:\d{2})$/.test(value) ||
    !Number.isFinite(Date.parse(value))) invalid();
  return value;
}

function host(value: JsonValue | undefined): string {
  if (!isStringValue(value) || value.length > 253 || !value.includes(".") || /^[0-9.]+$/.test(value) ||
    !value.split(".").every(label => label.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label))) invalid();
  return value;
}

function stateFields(stateValue: JsonValue | undefined, reasonValue: JsonValue | undefined): ObserverStateFields {
  const state = choice(stateValue, STATES);
  const reason = reasonValue === null ? null : choice(reasonValue, REASONS);
  if ((state === "unavailable") !== (reason !== null)) invalid();
  return { state, reason };
}

function observation(value: JsonValue | undefined): MacObserverObservation {
  if (!isRecordValue(value)) invalid();
  if (value.kind === "owned_process_lifecycle") {
    const row = record(value, ["kind", "observer_id", "process_instance_id", "role", "phase", "pid", "spawned_executable_sha256", "exit_code"]);
    const phase = choice(row.phase, ["spawned", "exited"]);
    const exitCode = row.exit_code === null ? null : integer(row.exit_code, -255, 255);
    if ((phase === "spawned") !== (exitCode === null)) invalid();
    return { kind: "owned_process_lifecycle", observer_id: identity(row.observer_id),
      process_instance_id: identity(row.process_instance_id), role: choice(row.role, ["workspace_leader", "proxy_leader"]),
      phase, pid: integer(row.pid, 1, 2_147_483_647), spawned_executable_sha256: digest(row.spawned_executable_sha256), exit_code: exitCode };
  }
  if (value.kind === "proxy_decision") {
    const row = record(value, ["kind", "observer_id", "proxy_instance_id", "source_event_sha256", "destination_host",
      "destination_port", "outcome", "http_status", "request_bytes", "reply_bytes"]);
    const destinationHost = row.destination_host === null ? null : host(row.destination_host);
    const destinationPort = row.destination_port === null ? null : integer(row.destination_port, 1, 65535);
    if ((destinationHost === null) !== (destinationPort === null)) invalid();
    const outcome = choice(row.outcome, ["connect_completed", "policy_denied", "authentication_denied", "proxy_failed"]);
    const status = integer(row.http_status, 100, 599);
    if ((outcome === "connect_completed" && status !== 200) || (outcome === "policy_denied" && status !== 403) ||
      (outcome === "authentication_denied" && status !== 407) || (outcome === "proxy_failed" && status < 400)) invalid();
    return { kind: "proxy_decision", observer_id: identity(row.observer_id), proxy_instance_id: identity(row.proxy_instance_id),
      source_event_sha256: digest(row.source_event_sha256), destination_host: destinationHost, destination_port: destinationPort,
      outcome, http_status: status, request_bytes: integer(row.request_bytes), reply_bytes: integer(row.reply_bytes) };
  }
  const row = record(value, ["kind", "observer_id", "source", "state", "reason"]);
  if (row.kind !== "observer_status") invalid();
  return { kind: "observer_status", observer_id: identity(row.observer_id), source: choice(row.source, SOURCES),
    ...stateFields(row.state, row.reason) };
}

function hostRow(row: JsonObject): HostRow {
  if (row.source !== "authenticated_host_report" || !isBooleanValue(row.credentialActive)) invalid();
  const observedAtMs = integer(row.observedAtMs, 1);
  const receivedAt = timestamp(row.receivedAt);
  if (!Number.isFinite(new Date(observedAtMs).getTime()) || observedAtMs > Date.parse(receivedAt) + MAC_OBSERVER_FRESHNESS_MS) invalid();
  return { workspaceId: identity(row.workspaceId), hostId: identity(row.hostId), credentialId: identity(row.credentialId),
    credentialActive: row.credentialActive, observedAtMs, receivedAt, source: "authenticated_host_report" };
}

function sourceStatus(value: JsonValue): MacObserverSourceStatus {
  const row = record(value, ["workspaceId", "hostId", "credentialId", "credentialActive", "observerId", "observerSource",
    "reportedState", "status", "reason", "observedAtMs", "receivedAt", "source"]);
  const fields = hostRow(row);
  const { state, reason } = stateFields(row.reportedState, row.reason);
  const status = choice(row.status, STATUSES);
  if ((!fields.credentialActive && status !== "credential_inactive") || (fields.credentialActive &&
    (state === "observing" ? status !== "reported" && status !== "stale" : status !== state))) invalid();
  return { ...fields, observerId: identity(row.observerId), observerSource: choice(row.observerSource, SOURCES),
    reportedState: state, status, reason };
}

function event(value: JsonValue): MacObserverEvent {
  const row = record(value, ["eventId", "workspaceId", "hostId", "credentialId", "credentialActive", "observedAtMs", "receivedAt", "source", "observation"]);
  return { ...hostRow(row), eventId: identity(row.eventId), observation: observation(row.observation) };
}

export function parseMacWorkspaceHostObservers(value: JsonValue, companyId: string): MacWorkspaceHostObservers {
  identity(companyId);
  const row = record(value, ["schema", "companyId", "runtimeIntegration", "activationAvailable", "sources", "events", "completeness"]);
  if (row.schema !== "company_os.macos_workspace_host_observer_status.v1" || identity(row.companyId) !== companyId ||
    row.runtimeIntegration !== "blocked" || row.activationAvailable !== false ||
    !Array.isArray(row.sources) || row.sources.length > 100 || !Array.isArray(row.events) || row.events.length > 100) invalid();
  const sources = row.sources.map(sourceStatus);
  const events = row.events.map(event);
  if (new Set(sources.map(item => `${item.workspaceId}:${item.hostId}:${item.observerSource}`)).size !== sources.length ||
    new Set(events.map(item => `${item.workspaceId}:${item.hostId}:${item.eventId}`)).size !== events.length) invalid();
  const completeness = record(row.completeness, ["limit", "sourceStatesReturned", "eventsReturned", "sourceStatesTruncated", "eventsTruncated"]);
  if (completeness.limit !== 100 || completeness.sourceStatesReturned !== sources.length || completeness.eventsReturned !== events.length ||
    !isBooleanValue(completeness.sourceStatesTruncated) || !isBooleanValue(completeness.eventsTruncated)) invalid();
  return { schema: "company_os.macos_workspace_host_observer_status.v1", companyId, runtimeIntegration: "blocked", activationAvailable: false,
    sources, events, completeness: { limit: 100, sourceStatesReturned: sources.length, eventsReturned: events.length,
      sourceStatesTruncated: completeness.sourceStatesTruncated, eventsTruncated: completeness.eventsTruncated } };
}

export function macObserverDisplayStatus(source: MacObserverSourceStatus, nowMs: number): MacObserverStatus {
  if (source.status !== "reported") return source.status;
  return !Number.isSafeInteger(nowMs) || source.observedAtMs > nowMs || Date.parse(source.receivedAt) > nowMs ||
    nowMs - source.observedAtMs > MAC_OBSERVER_FRESHNESS_MS ||
    nowMs - Date.parse(source.receivedAt) > MAC_OBSERVER_FRESHNESS_MS ? "stale" : "reported";
}

export function macHostObserversQueryKey(companyId: string | null) {
  return ["hsm", "mac-workspace-host-observers-v1", companyId] as const;
}

export async function fetchMacWorkspaceHostObservers(companyId: string, signal?: AbortSignal,
  fetchImpl: typeof fetch = fetch): Promise<MacWorkspaceHostObservers> {
  identity(companyId);
  const response = await fetchImpl(`/api/company/companies/${encodeURIComponent(companyId)}/workspace-security/host-observer-status`,
    { method: "GET", cache: "no-store", signal });
  if (!response.ok) throw new Error(`Mac observer reports are unavailable (HTTP ${response.status}).`);
  const body: JsonValue = await response.json();
  if (!isJsonValue(body)) invalid();
  return parseMacWorkspaceHostObservers(body, companyId);
}

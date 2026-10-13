import { isBooleanValue, isJsonObject, isJsonValue, isNumberValue, isStringValue } from "./json-value";
import type { JsonObject, JsonValue } from "./json-value";

export type ExtensionEntry = {
  id: string; extensionId: string; version: string; publisher: string; manifestHash: string;
  status: string; generationEpoch: number; requestedCapabilities: string[]; grantedCapabilities: string[];
};
export type ExtensionInspection = {
  contract: JsonObject; permissions: JsonObject; dependencies: JsonObject; artifacts: JsonValue[];
};
export type RecoveryExecution = {
  id: string; proposalTaskId: string; failedTaskId: string; action: string; status: string;
  attemptCount: number; nextAttemptAt: string | null; leaseExpiresAt: string | null;
  lastError: string | null; createdAt: string | null; updatedAt: string | null; appliedAt: string | null;
};
export type StorageEntry = {
  id: string; label: string; kind: string; path_hint: string; exists: boolean; bytes: number;
  files: number; directories: number; visited_entries: number; unreadable_entries: number;
  complete: boolean; available_bytes: number | null;
};
export type RustSpaceReport = {
  schema: "hsm.company_os.rust_space.v1"; available: boolean; reason?: string; generated_at: string;
  workspace?: { label: string; path_hint: string; target_directory: string };
  entries: StorageEntry[]; running_rust_processes?: number | null;
  cleanup: {
    available: boolean; reason?: string | null; command?: string | null; estimated_bytes?: number;
    /** "lower_bound" when the scan stopped at its entry limit. */
    estimate?: "exact" | "lower_bound"; target_directory?: string;
  };
};

function requiredText(value: JsonValue | undefined, field: string): string {
  if (!isStringValue(value) || !value.trim()) throw new Error(`Inventory field ${field} must be a nonempty string.`);
  return value;
}
function optionalText(value: JsonValue | undefined): string | null {
  return isStringValue(value) && value.trim() ? value : null;
}
function count(value: JsonValue | undefined, field: string, fallback?: number): number {
  if (value === undefined && fallback !== undefined) return fallback;
  if (!isNumberValue(value) || !Number.isSafeInteger(value) || value < 0) throw new Error(`Inventory field ${field} must be a nonnegative integer.`);
  return value;
}
function boolean(value: JsonValue | undefined, field: string): boolean {
  if (!isBooleanValue(value)) throw new Error(`Inventory field ${field} must be a boolean.`);
  return value;
}
function object(value: JsonValue | undefined, field: string): JsonObject {
  if (value === undefined || !isJsonObject(value)) throw new Error(`Inventory field ${field} must be an object.`);
  return value;
}
function strings(value: JsonValue | undefined, field: string): string[] {
  if (value === undefined) return [];
  if (!Array.isArray(value) || !value.every(isStringValue)) throw new Error(`Inventory field ${field} must contain strings.`);
  return value;
}

/** Decode once at the HTTP boundary; successful malformed inventories never become authoritative empty lists. */
export async function readInventoryResponse(response: Response): Promise<JsonObject> {
  const raw: unknown = await response.json().catch(() => null);
  if (!isJsonValue(raw) || !isJsonObject(raw)) {
    throw new Error(response.ok ? "Inventory response must be a JSON object." : `${response.status} ${response.statusText}`);
  }
  if (!response.ok) throw new Error(optionalText(raw.error) ?? `${response.status} ${response.statusText}`);
  return raw;
}

export function parseExtensionList(payload: JsonObject): ExtensionEntry[] {
  if (!Array.isArray(payload.extensions)) throw new Error("Extension inventory must contain an extensions list.");
  return payload.extensions.map((value) => {
    const row = object(value, "extension");
    return {
      id: requiredText(row.id, "id"), extensionId: requiredText(row.extensionId, "extensionId"),
      version: requiredText(row.version, "version"), status: requiredText(row.status, "status"),
      publisher: optionalText(row.publisher) ?? "", manifestHash: optionalText(row.manifestHash) ?? "",
      generationEpoch: count(row.generationEpoch, "generationEpoch", 0),
      requestedCapabilities: strings(row.requestedCapabilities, "requestedCapabilities"),
      grantedCapabilities: strings(row.grantedCapabilities, "grantedCapabilities"),
    };
  });
}
export function parseExtensionInspection(payload: JsonObject): ExtensionInspection {
  if (!Array.isArray(payload.artifacts)) throw new Error("Extension inspection must contain artifacts.");
  return { contract: object(payload.contract, "contract"), permissions: object(payload.permissions, "permissions"),
    dependencies: object(payload.dependencies, "dependencies"), artifacts: payload.artifacts };
}
export function parseExtensionManifest(text: string): JsonObject {
  let value: unknown;
  try { value = JSON.parse(text); } catch { throw new Error("Manifest must be valid JSON."); }
  if (!isJsonValue(value) || !isJsonObject(value)) throw new Error("Manifest must be a JSON object.");
  return value;
}
export function parseExtensionBlob(payload: JsonObject) {
  return { artifactId: requiredText(payload.artifact_id, "artifact_id"), contentDigest: requiredText(payload.content_digest, "content_digest") };
}
export function parseAdmittedExtensionId(payload: JsonObject): string | null {
  return optionalText(object(payload.extension, "extension").id);
}
export function parseRecoveryExecutions(payload: JsonObject): RecoveryExecution[] {
  if (!Array.isArray(payload.executions)) throw new Error("Recovery inventory must contain an executions list.");
  return payload.executions.map((value) => {
    const row = object(value, "execution");
    return { id: requiredText(row.id, "id"), proposalTaskId: requiredText(row.proposal_task_id, "proposal_task_id"),
      failedTaskId: requiredText(row.failed_task_id, "failed_task_id"), action: requiredText(row.action, "action"),
      status: requiredText(row.status, "status"), attemptCount: count(row.attempt_count, "attempt_count", 0),
      nextAttemptAt: optionalText(row.next_attempt_at), leaseExpiresAt: optionalText(row.lease_expires_at),
      lastError: optionalText(row.last_error), createdAt: optionalText(row.created_at),
      updatedAt: optionalText(row.updated_at), appliedAt: optionalText(row.applied_at) };
  });
}
export function parseRustSpaceReport(payload: JsonObject): RustSpaceReport {
  if (payload.schema !== "hsm.company_os.rust_space.v1") throw new Error("Unsupported Rust inventory schema.");
  if (!Array.isArray(payload.entries)) throw new Error("Rust inventory must contain entries.");
  const cleanup = object(payload.cleanup, "cleanup");
  const available = boolean(payload.available, "available");
  const cleanupAvailable = boolean(cleanup.available, "cleanup.available");
  const workspace = payload.workspace === undefined ? undefined : object(payload.workspace, "workspace");
  if (available && !workspace) throw new Error("Available Rust inventory must identify its workspace.");
  if (cleanupAvailable) {
    requiredText(cleanup.command, "cleanup.command");
    requiredText(cleanup.target_directory, "cleanup.target_directory");
    count(cleanup.estimated_bytes, "cleanup.estimated_bytes");
  }
  return {
    schema: "hsm.company_os.rust_space.v1", available, reason: optionalText(payload.reason) ?? undefined,
    generated_at: requiredText(payload.generated_at, "generated_at"),
    workspace: workspace ? { label: requiredText(workspace.label, "workspace.label"), path_hint: requiredText(workspace.path_hint, "workspace.path_hint"), target_directory: requiredText(workspace.target_directory, "workspace.target_directory") } : undefined,
    entries: payload.entries.map((value) => {
      const row = object(value, "storage entry");
      return { id: requiredText(row.id, "id"), label: requiredText(row.label, "label"), kind: requiredText(row.kind, "kind"),
        path_hint: requiredText(row.path_hint, "path_hint"), exists: boolean(row.exists, "exists"),
        bytes: count(row.bytes, "bytes"), files: count(row.files, "files"), directories: count(row.directories, "directories"),
        visited_entries: count(row.visited_entries, "visited_entries"), unreadable_entries: count(row.unreadable_entries, "unreadable_entries"),
        complete: boolean(row.complete, "complete"), available_bytes: row.available_bytes == null ? null : count(row.available_bytes, "available_bytes") };
    }),
    running_rust_processes: payload.running_rust_processes == null ? null : count(payload.running_rust_processes, "running_rust_processes"),
    cleanup: { available: cleanupAvailable, reason: optionalText(cleanup.reason), command: optionalText(cleanup.command),
      estimated_bytes: cleanup.estimated_bytes === undefined ? undefined : count(cleanup.estimated_bytes, "cleanup.estimated_bytes"),
      estimate: cleanup.estimate === "exact" || cleanup.estimate === "lower_bound" ? cleanup.estimate : undefined,
      target_directory: optionalText(cleanup.target_directory) ?? undefined },
  };
}

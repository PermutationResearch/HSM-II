import type { CompanySurfaceDocument, SurfaceNode } from "./company-surface";
import type { JsonObject, JsonValue } from "./json-value";

function isRecordValue<T>(value: T): value is T & JsonObject {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function isStringValue<T>(value: T): value is T & string { return typeof value === "string"; }
function isNumberValue<T>(value: T): value is T & number { return typeof value === "number"; }
function isBooleanValue<T>(value: T): value is T & boolean { return typeof value === "boolean"; }

export type OpenUISnapshot = {
  schema: "company-os-openui.snapshot.v1";
  source: string;
  state: Record<string, Record<string, string | number | boolean>>;
};
export type OpenUISurfaceSnapshot = OpenUISnapshot;
export const OPENUI_SURFACE_TITLE_MAX_BYTES = 160;
const MAX_BYTES = 96 * 1024;
const CHUNK_BYTES = 16 * 1024;
const encoder = new TextEncoder();
const unsafe = new Set(["__proto__", "prototype", "constructor"]);
const identifier = /^[A-Za-z][A-Za-z0-9_-]{0,47}$/;

function record<T>(value: T): value is T & JsonObject {
  return isRecordValue(value)
    && (Object.getPrototypeOf(value) === Object.prototype || Object.getPrototypeOf(value) === null);
}
function validSnapshot<T>(value: T): value is T & OpenUISnapshot {
  if (!record(value) || Object.keys(value).sort().join(",") !== "schema,source,state"
    || value.schema !== "company-os-openui.snapshot.v1" || !isStringValue(value.source)
    || !record(value.state)) return false;
  return Object.entries(value.state).every(([id, fields]) => identifier.test(id) && !unsafe.has(id)
    && record(fields) && Object.entries(fields).every(([key, field]) => key.length > 0
      && key.length <= 64 && !unsafe.has(key)
      && (isStringValue(field) || isBooleanValue(field)
        || (isNumberValue(field) && Number.isFinite(field)))));
}

/** Store only inert code chunks; the trusted host reconstructs and validates the UI. */
export function encodeOpenUISurface(snapshot: OpenUISnapshot, options: {
  title: string; runId?: string | null; taskId?: string | null; formIds: string[];
}): CompanySurfaceDocument["content"] {
  if (!validSnapshot(snapshot)) throw new Error("Invalid interactive UI snapshot");
  if (!isStringValue(options.title) || !options.title.trim() || encoder.encode(options.title).length > OPENUI_SURFACE_TITLE_MAX_BYTES
    || !Array.isArray(options.formIds) || options.formIds.length > 64
    || new Set(options.formIds).size !== options.formIds.length
    || options.formIds.some((id) => !identifier.test(id) || unsafe.has(id))
    || Object.keys(snapshot.state).some((id) => !options.formIds.includes(id))) {
    throw new Error("Invalid interactive UI Surface metadata");
  }
  const serialized = JSON.stringify(snapshot);
  if (encoder.encode(serialized).length > MAX_BYTES) throw new Error("Interactive UI snapshot exceeds storage budget");
  const chunks: string[] = [];
  let chunk = ""; let bytes = 0;
  for (const character of serialized) {
    const length = encoder.encode(character).length;
    if (bytes + length > CHUNK_BYTES) { chunks.push(chunk); chunk = ""; bytes = 0; }
    chunk += character; bytes += length;
  }
  if (chunk) chunks.push(chunk);
  const children: SurfaceNode[] = chunks.map((text, index) => ({
    key: `snapshot-${index}`, type: "code", language: "json", text,
  }));
  children.push(...options.formIds.map((id): SurfaceNode => ({
    key: `form-${id}`, type: "input", label: id, maxLength: 4096,
  })));
  const content: CompanySurfaceDocument["content"] = {
    schema: "hsm.company_os.surface.v0", kind: "openui_interactive", title: options.title,
    tree: { key: "openui-root", type: "stack", children },
  };
  if (options.runId != null) content.runId = options.runId;
  if (options.taskId != null) content.taskId = options.taskId;
  return content;
}

/** Fail closed even when callers have already parsed the enclosing Surface. */
export function decodeOpenUISurface(surface: { content: CompanySurfaceDocument["content"] }): OpenUISnapshot | null {
  const content = surface.content;
  if (!record(content) || content.schema !== "hsm.company_os.surface.v0" || content.kind !== "openui_interactive"
    || !record(content.tree) || content.tree.type !== "stack" || content.tree.key !== "openui-root"
    || !Array.isArray(content.tree.children) || content.tree.children.length > 127) return null;
  let serialized = ""; let bytes = 0; let chunkCount = 0; let inputsStarted = false;
  const formIds = new Set<string>();
  for (const child of content.tree.children) {
    if (!record(child)) return null;
    if (child.type === "input") {
      inputsStarted = true;
      if (!isStringValue(child.label) || !identifier.test(child.label) || unsafe.has(child.label)
        || child.key !== `form-${child.label}` || child.maxLength !== 4096 || formIds.has(child.label)) return null;
      formIds.add(child.label);
      if (formIds.size > 64) return null;
      continue;
    }
    if (inputsStarted || child.type !== "code" || child.language !== "json"
      || child.key !== `snapshot-${chunkCount}` || !isStringValue(child.text) || !child.text) return null;
    const length = encoder.encode(child.text).length;
    if (length > CHUNK_BYTES || (bytes += length) > MAX_BYTES || ++chunkCount > 7) return null;
    serialized += child.text;
  }
  if (!chunkCount) return null;
  try {
    const snapshot: JsonValue = JSON.parse(serialized);
    return validSnapshot(snapshot) && Object.keys(snapshot.state).every((id) => formIds.has(id)) ? snapshot : null;
  } catch { return null; }
}

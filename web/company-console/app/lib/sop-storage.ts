import type { SopExampleDocument } from "./sop-examples-types";
import { isJsonValue, isRecordValue, isStringValue, type JsonValue } from "./json-value";

function isStringArray(value: JsonValue | undefined): value is string[] {
  return Array.isArray(value) && value.every(isStringValue);
}

function isSopPhase(value: JsonValue): boolean {
  if (!isRecordValue(value)) return false;
  return (
    isStringValue(value.id) &&
    isStringValue(value.name) &&
    isStringValue(value.actor) &&
    (value.actor === "ai" || value.actor === "human" || value.actor === "both") &&
    isStringValue(value.sop_logic) &&
    isStringArray(value.actions) &&
    isStringArray(value.company_os) &&
    (!Object.hasOwn(value, "resolution") || isStringValue(value.resolution)) &&
    (!Object.hasOwn(value, "escalation") || isStringValue(value.escalation))
  );
}

function isSopGovernanceEvent(value: JsonValue): boolean {
  if (!isRecordValue(value)) return false;
  return (
    isStringValue(value.action) &&
    isStringValue(value.subject_type) &&
    isStringValue(value.subject_hint) &&
    isStringValue(value.payload_summary)
  );
}

function isSopExampleDocument(value: JsonValue): value is SopExampleDocument {
  if (!isRecordValue(value)) return false;
  const interactionLog = isRecordValue(value.interaction_log) ? value.interaction_log : null;
  return (
    value.kind === "hsm.sop_reference.v1" &&
    isStringValue(value.id) &&
    isStringValue(value.jsonFilename) &&
    isStringValue(value.tab_label) &&
    (!Object.hasOwn(value, "department") || isStringValue(value.department)) &&
    isStringValue(value.title) &&
    isStringValue(value.summary) &&
    Array.isArray(value.phases) &&
    value.phases.every(isSopPhase) &&
    interactionLog !== null &&
    isStringValue(interactionLog.description) &&
    Array.isArray(interactionLog.suggested_events) &&
    interactionLog.suggested_events.every(isSopGovernanceEvent)
  );
}

function key(companyId: string): string {
  return `hsm.ii.custom_sops.v1:${companyId}`;
}

export function loadCustomSops(companyId: string): SopExampleDocument[] {
  const storage = globalThis.window?.localStorage;
  if (!storage || !companyId) return [];
  try {
    const raw = storage.getItem(key(companyId));
    if (!raw) return [];
    const decoded = JSON.parse(raw);
    const value = isJsonValue(decoded) ? decoded : null;
    return Array.isArray(value) ? value.filter(isSopExampleDocument) : [];
  } catch {
    return [];
  }
}

export function saveCustomSops(companyId: string, docs: SopExampleDocument[]): void {
  const storage = globalThis.window?.localStorage;
  if (!storage || !companyId) return;
  storage.setItem(key(companyId), JSON.stringify(docs));
}

export function upsertCustomSop(companyId: string, doc: SopExampleDocument): SopExampleDocument[] {
  const list = loadCustomSops(companyId);
  const idx = list.findIndex((d) => d.id === doc.id);
  if (idx >= 0) list[idx] = doc;
  else list.push(doc);
  saveCustomSops(companyId, list);
  return list;
}

export function removeCustomSop(companyId: string, id: string): SopExampleDocument[] {
  const list = loadCustomSops(companyId).filter((d) => d.id !== id);
  saveCustomSops(companyId, list);
  return list;
}

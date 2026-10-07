import type { JsonObject, JsonValue } from "@/app/lib/json-value";
import { isBooleanValue, isJsonNumber, isJsonObject, isJsonString, isJsonValue, isStringValue } from "@/app/lib/json-value";

export const DELEGATED_CHILD_RECEIPT_SCHEMA = "hsm.company_os.delegated_child_receipt.v1";
export const RUN_LOG_REFERENCE_SCHEMA = "hsm.company_os.run_log_reference.v1";
export const DELEGATED_CHILD_LOG_PAGE_SIZE = 100;

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const MAX_RECEIPT_TEXT_CHARS = 1_600;
const RECEIPT_WRAPPER_KEYS = [
  "structuredContent",
  "structured_content",
  "receipt",
  "result",
  "output",
  "payload",
  "data",
  "content",
  "message",
  "text",
] as const;

export type DelegatedChildLogReference = {
  companyId: string;
  runId: string;
  afterSeq: number;
  throughSeq: number;
};

export type DelegatedChildReceipt = {
  role: string;
  workflowRole: string | null;
  summary: string;
  reference: DelegatedChildLogReference;
};

export type DelegatedChildReceiptToolEvent = {
  structured_data?: JsonValue | null;
  structuredContent?: JsonValue | null;
  structured_content?: JsonValue | null;
  data?: JsonValue | null;
  result?: JsonValue | null;
  output?: JsonValue | null;
  message?: string;
};

export type ChildRunEvent = {
  eventSeq: number;
  eventType: string;
  timestamp: string | null;
  phase: string | null;
  lane: string | null;
  backend: string | null;
  model: string | null;
  provider: string | null;
  toolName: string | null;
  durationMs: number | null;
  errorCode: string | null;
  fallbackReason: string | null;
  promptTokens: number | null;
  completionTokens: number | null;
  totalTokens: number | null;
  costUsd: number | null;
  payload: JsonValue | null;
};

export type ChildRunEventPage = {
  events: ChildRunEvent[];
  highWaterSeq: number;
  nextAfterSeq: number | null;
};

function record(value: JsonValue | undefined): JsonObject | null {
  return value !== undefined && isJsonObject(value) ? value : null;
}

function integer(value: JsonValue | undefined): number | null {
  return value !== undefined && isJsonNumber(value) && Number.isSafeInteger(value) ? value : null;
}

function nonEmptyString(value: JsonValue | undefined): string | null {
  return value !== undefined && isJsonString(value) && value.trim() ? value.trim() : null;
}

function firstObjectSlice(text: string): string | null {
  const start = text.indexOf("{");
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let index = start; index < text.length; index += 1) {
    const character = text[index];
    if (inString) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === "\"") inString = false;
      continue;
    }
    if (character === "\"") inString = true;
    else if (character === "{") depth += 1;
    else if (character === "}" && --depth === 0) return text.slice(start, index + 1);
  }
  return null;
}

function receiptFrom(value: JsonValue | undefined): DelegatedChildReceipt | null {
  const envelope = record(value);
  if (!envelope || envelope.schema !== DELEGATED_CHILD_RECEIPT_SCHEMA || envelope.status !== "success") {
    return null;
  }
  const log = record(envelope.log_reference);
  if (!log || log.schema !== RUN_LOG_REFERENCE_SCHEMA || log.source !== "run_execution_events") return null;
  const companyId = nonEmptyString(log.company_id);
  const runId = nonEmptyString(log.run_id);
  const afterSeq = integer(log.after_seq);
  const throughSeq = integer(log.through_seq);
  const rawSummary = nonEmptyString(envelope.summary);
  const rawRole = nonEmptyString(envelope.role);
  if (
    !companyId || !UUID_PATTERN.test(companyId)
    || !runId || !UUID_PATTERN.test(runId)
    || afterSeq === null || afterSeq < 0
    || throughSeq === null || throughSeq < afterSeq
    || !rawSummary || !rawRole
  ) return null;
  return {
    role: rawRole.slice(0, 120),
    workflowRole: nonEmptyString(envelope.workflow_role)?.slice(0, 160) ?? null,
    summary: rawSummary.length > MAX_RECEIPT_TEXT_CHARS
      ? `${rawSummary.slice(0, MAX_RECEIPT_TEXT_CHARS)}… [truncated]`
      : rawSummary,
    reference: { companyId: companyId.toLowerCase(), runId: runId.toLowerCase(), afterSeq, throughSeq },
  };
}

/** Extract a receipt from MCP structured envelopes or a tool's JSON result text. */
export function parseDelegatedChildReceipt(...sources: (JsonValue | undefined)[]): DelegatedChildReceipt | null {
  const visited = new Set<JsonObject>();
  let remainingNodes = 256;
  const visit = (value: JsonValue | undefined, depth: number): DelegatedChildReceipt | null => {
    if (depth > 10 || remainingNodes-- <= 0 || value == null) return null;
    if (isJsonObject(value) && visited.has(value)) return null;
    if (isJsonString(value)) {
      const slice = firstObjectSlice(value.trim());
      if (!slice) return null;
      try {
        const parsed: unknown = JSON.parse(slice);
        return isJsonValue(parsed) ? visit(parsed, depth + 1) : null;
      } catch {
        return null;
      }
    }
    if (Array.isArray(value)) {
      for (const item of value) {
        const nested = visit(item, depth + 1);
        if (nested) return nested;
      }
      return null;
    }
    const found = receiptFrom(value);
    if (found) return found;
    const object = record(value);
    if (!object) return null;
    visited.add(object);
    for (const key of RECEIPT_WRAPPER_KEYS) {
      if (Object.prototype.hasOwnProperty.call(object, key)) {
        const nested = visit(object[key], depth + 1);
        if (nested) return nested;
      }
    }
    return null;
  };
  for (const source of sources) {
    const found = visit(source, 0);
    if (found) return found;
  }
  return null;
}

export function parseDelegatedChildReceiptFromToolEvent(
  event: DelegatedChildReceiptToolEvent,
): DelegatedChildReceipt | null {
  return parseDelegatedChildReceipt(
    event.structured_data,
    event.structuredContent,
    event.structured_content,
    event.data,
    event.result,
    event.output,
    event.message,
  );
}

export function childLogReferenceMatchesCompany(
  reference: DelegatedChildLogReference,
  selectedCompanyId: string | null | undefined,
): boolean {
  return isStringValue(selectedCompanyId)
    && UUID_PATTERN.test(selectedCompanyId)
    && reference.companyId.toLowerCase() === selectedCompanyId.toLowerCase();
}

export function childLogPageUrl(
  reference: DelegatedChildLogReference,
  afterSeq: number,
  limit = DELEGATED_CHILD_LOG_PAGE_SIZE,
): string {
  if (
    !UUID_PATTERN.test(reference.companyId)
    || !UUID_PATTERN.test(reference.runId)
    || !Number.isSafeInteger(afterSeq)
    || afterSeq < reference.afterSeq
    || afterSeq > reference.throughSeq
    || !Number.isSafeInteger(limit)
    || limit < 1
    || limit > 200
  ) throw new Error("Invalid child log page request");
  const query = new URLSearchParams({
    after_seq: String(afterSeq),
    through_seq: String(reference.throughSeq),
    limit: String(limit),
  });
  return `/api/company/companies/${encodeURIComponent(reference.companyId)}/agent-runs/${encodeURIComponent(reference.runId)}/execution-events?${query}`;
}

function parseChildEvent(value: JsonValue, reference: DelegatedChildLogReference, afterSeq: number): ChildRunEvent | null {
  const row = record(value);
  const eventSeq = integer(row?.event_seq);
  const eventType = nonEmptyString(row?.event_type);
  if (
    !row || row.run_id !== reference.runId
    || eventSeq === null || eventSeq <= afterSeq || eventSeq > reference.throughSeq
    || !eventType
  ) return null;
  const usage = record(row.usage);
  const optionalNumber = (candidate: JsonValue | undefined) => candidate !== undefined && isJsonNumber(candidate) && Number.isFinite(candidate) ? candidate : null;
  return {
    eventSeq,
    eventType,
    timestamp: nonEmptyString(row.ts),
    phase: nonEmptyString(row.phase),
    lane: nonEmptyString(row.lane),
    backend: nonEmptyString(row.backend),
    model: nonEmptyString(row.model),
    provider: nonEmptyString(row.provider),
    toolName: nonEmptyString(row.tool_name),
    durationMs: optionalNumber(row.duration_ms),
    errorCode: nonEmptyString(row.error_code),
    fallbackReason: nonEmptyString(row.fallback_reason),
    promptTokens: integer(usage?.prompt_tokens),
    completionTokens: integer(usage?.completion_tokens),
    totalTokens: integer(usage?.total_tokens),
    costUsd: optionalNumber(row.cost_usd),
    payload: row.payload ?? null,
  };
}

export function nextChildLogPageCursor(
  events: ChildRunEvent[],
  reference: DelegatedChildLogReference,
  afterSeq: number,
  limit = DELEGATED_CHILD_LOG_PAGE_SIZE,
): number | null {
  if (events.length < limit) return null;
  const lastSeq = events.reduce((last, event) => Math.max(last, event.eventSeq), afterSeq);
  return lastSeq > afterSeq && lastSeq < reference.throughSeq ? lastSeq : null;
}

/** Fetch one page through the authenticated same-origin Next.js company proxy. */
export async function fetchDelegatedChildLogPage(
  reference: DelegatedChildLogReference,
  selectedCompanyId: string | null | undefined,
  afterSeq: number,
  options: {
    signal?: AbortSignal;
    fetcher?: typeof fetch;
    limit?: number;
  } = {},
): Promise<ChildRunEventPage> {
  if (!childLogReferenceMatchesCompany(reference, selectedCompanyId)) {
    throw new Error("Child log reference does not match the selected company");
  }
  const limit = options.limit ?? DELEGATED_CHILD_LOG_PAGE_SIZE;
  const url = childLogPageUrl(reference, afterSeq, limit);
  const response = await (options.fetcher ?? fetch)(url, {
    method: "GET",
    credentials: "same-origin",
    cache: "no-store",
    signal: options.signal,
  });
  const rawBody: unknown = await response.json().catch(() => null);
  if (!isJsonValue(rawBody)) throw new Error("Company OS returned invalid child log JSON");
  const body: JsonValue = rawBody;
  if (!response.ok) {
    const error = record(body);
    throw new Error(nonEmptyString(error?.error) ?? `Child log request failed (${response.status})`);
  }
  const envelope = record(body);
  if (envelope?.run_id !== reference.runId || !Array.isArray(envelope.events)) {
    throw new Error("Company OS returned an invalid child log page");
  }
  const highWaterSeq = integer(envelope.high_water_seq);
  if (highWaterSeq === null || highWaterSeq < reference.throughSeq) {
    throw new Error("Company OS returned a child log boundary older than the report");
  }
  const events = envelope.events.flatMap((event) => {
    const parsed = parseChildEvent(event, reference, afterSeq);
    return parsed ? [parsed] : [];
  }).sort((left, right) => left.eventSeq - right.eventSeq);
  return {
    events,
    highWaterSeq,
    nextAfterSeq: nextChildLogPageCursor(events, reference, afterSeq, limit),
  };
}

const SECRET_KEY_PATTERN = /(?:token|secret|password|authorization|api[_-]?key|credential|cookie)/i;

function redactPayload(value: JsonValue | undefined, depth = 0): JsonValue {
  if (value === undefined) return "[value omitted]";
  if (value === null || isBooleanValue(value) || isJsonNumber(value)) return value;
  if (isJsonString(value)) return value.length > 1_000 ? `${value.slice(0, 1_000)}… [truncated]` : value;
  if (depth >= 6) return "[nested value omitted]";
  if (Array.isArray(value)) return value.slice(0, 30).map((item) => redactPayload(item, depth + 1));
  if (!isJsonObject(value)) return "[unsupported value omitted]";
  const object = value;
  const safe: JsonObject = {};
  for (const [key, item] of Object.entries(object).slice(0, 50)) {
    safe[key] = SECRET_KEY_PATTERN.test(key) ? "[redacted]" : redactPayload(item, depth + 1);
  }
  return safe;
}

/** Format an event payload for an explicitly expanded, size-bounded disclosure. */
export function safeChildEventPayload(payload: JsonValue | null): string | null {
  if (payload === null) return null;
  let rendered: string;
  try {
    rendered = JSON.stringify(redactPayload(payload), null, 2);
  } catch {
    return "[payload unavailable]";
  }
  return rendered.length > 16_000 ? `${rendered.slice(0, 16_000)}\n… [payload truncated]` : rendered;
}

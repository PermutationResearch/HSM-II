import {
  isJsonNumber,
  isJsonObject,
  isJsonString,
  isJsonValue,
  isRecordValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import type { TraceQueryResult, TraceRow } from "@/app/lib/trace-investigation";
import { TraceQueryError } from "@/app/lib/trace-investigation";

export const TRACE_STREAM_SCHEMA = "hsm.company_os.trace_stream_event.v1";

export type TraceStreamState = "connecting" | "live" | "reconnecting" | "paused" | "unavailable" | "attention";

export class TraceStreamError extends Error {
  readonly status: number;
  readonly code: string | null;

  constructor(message: string, status: number, code: string | null = null) {
    super(message);
    this.name = "TraceStreamError";
    this.status = status;
    this.code = code;
  }
}

export function isCompanySessionAuthError(error: Error | null): boolean {
  if (!error) return false;
  if (!(error instanceof TraceStreamError) && !(error instanceof TraceQueryError)) return false;
  return error.status === 401 || error.code === "company_session_reauthorization_required";
}

export type TraceStreamFailureAction =
  | { kind: "attention" }
  | { kind: "retry"; delayMs: number }
  | { kind: "unavailable" };

const MAX_STREAM_RETRIES = 6;

export function traceStreamFailureAction(error: Error, retryCount: number): TraceStreamFailureAction {
  if (isCompanySessionAuthError(error)) return { kind: "attention" };
  if (retryCount >= MAX_STREAM_RETRIES) return { kind: "unavailable" };
  return { kind: "retry", delayMs: Math.min(1_500 * (2 ** retryCount), 30_000) };
}

const TRACE_STREAM_KINDS = [
  "reset",
  "run_started",
  "span_started",
  "span_updated",
  "span_ended",
  "run_ended",
  "heartbeat",
  "error",
] as const;

export type TraceStreamKind = (typeof TRACE_STREAM_KINDS)[number];

export type TraceStreamEvent = {
  schema: typeof TRACE_STREAM_SCHEMA;
  companyId: string;
  sequence: number;
  observedAt: string;
  kind: TraceStreamKind;
  runId?: string;
  taskId?: string | null;
  traceId?: string;
  spanId?: string;
  parentSpanId?: string | null;
  name?: string;
  agentName?: string;
  operation?: string;
  status?: string;
  startedAt?: string;
  endedAt?: string | null;
  durationInNanos?: number | null;
  toolName?: string | null;
  errorCode?: string | null;
};

export type LiveTraceRun = {
  runId: string;
  taskId?: string | null;
  traceId: string;
  name: string;
  agentName: string;
  status: string;
  startedAt: string;
  endedAt?: string | null;
  durationInNanos?: number | null;
  observedAt: string;
  spans: Map<string, TraceStreamEvent>;
};

export type LiveTraceRuns = Map<string, LiveTraceRun>;

function text(value: JsonValue | undefined): string | undefined {
  return value !== undefined && isJsonString(value) && value.trim() ? value : undefined;
}

function nullableText(value: JsonValue | undefined): string | null | undefined {
  return value === null ? null : text(value);
}

function finiteNumber(value: JsonValue | undefined): number | null | undefined {
  if (value === null) return null;
  return value !== undefined && isJsonNumber(value) && Number.isFinite(value) ? value : undefined;
}

function sequenceNumber(value: JsonValue | undefined): number | null {
  return value !== undefined && isJsonNumber(value) && Number.isSafeInteger(value) && value >= 0
    ? value
    : null;
}

function traceStreamKind(value: JsonValue | undefined): TraceStreamKind | null {
  for (const kind of TRACE_STREAM_KINDS) {
    if (value === kind) return kind;
  }
  return null;
}

function traceStreamEventObject(value: JsonValue): JsonObject {
  if (!isJsonObject(value) || value.schema !== TRACE_STREAM_SCHEMA) {
    throw new Error("trace stream event has an invalid schema");
  }
  return value;
}

export function parseTraceStreamEvent(value: JsonValue, expectedCompanyId: string): TraceStreamEvent {
  const item = traceStreamEventObject(value);
  if (item.company_id !== expectedCompanyId) throw new Error("trace stream event crossed the company boundary");
  const sequence = sequenceNumber(item.sequence);
  if (sequence === null) throw new Error("trace stream event has an invalid sequence");
  const kind = traceStreamKind(item.kind);
  if (kind === null) throw new Error("trace stream event has an invalid kind");
  const observedAt = text(item.observed_at);
  if (!observedAt) throw new Error("trace stream event is missing observed_at");
  return {
    schema: TRACE_STREAM_SCHEMA,
    companyId: expectedCompanyId,
    sequence,
    observedAt,
    kind,
    runId: text(item.run_id),
    taskId: nullableText(item.task_id),
    traceId: text(item.trace_id),
    spanId: text(item.span_id),
    parentSpanId: nullableText(item.parent_span_id),
    name: text(item.name),
    agentName: text(item.agent_name),
    operation: text(item.operation),
    status: text(item.status),
    startedAt: text(item.started_at),
    endedAt: nullableText(item.ended_at),
    durationInNanos: finiteNumber(item.duration_in_nanos),
    toolName: nullableText(item.tool_name),
    errorCode: nullableText(item.error_code),
  };
}

export function reduceTraceStreamEvent(current: LiveTraceRuns, event: TraceStreamEvent): LiveTraceRuns {
  if (event.kind === "reset") return new Map();
  if (event.kind === "heartbeat" || event.kind === "error" || !event.runId || !event.traceId) return current;
  const next = new Map(current);
  const existing = next.get(event.runId);
  const run: LiveTraceRun = existing ? { ...existing, spans: new Map(existing.spans) } : {
    runId: event.runId,
    taskId: event.taskId,
    traceId: event.traceId,
    name: event.operation === "invoke_agent" ? event.name ?? "agent run" : "agent run",
    agentName: event.agentName ?? "Company OS agent",
    status: "running",
    startedAt: event.startedAt ?? event.observedAt,
    observedAt: event.observedAt,
    spans: new Map(),
  };
  run.observedAt = event.observedAt;
  if (event.kind === "run_started" || event.kind === "run_ended") {
    run.taskId = event.taskId ?? run.taskId;
    run.name = event.name ?? run.name;
    run.agentName = event.agentName ?? run.agentName;
    run.status = event.status ?? run.status;
    run.startedAt = event.startedAt ?? run.startedAt;
    run.endedAt = event.endedAt;
    run.durationInNanos = event.durationInNanos;
  } else if (event.spanId) {
    run.spans.set(event.spanId, event);
  }
  next.set(event.runId, run);
  return next;
}

function runningDuration(startedAt: string): number | null {
  const start = Date.parse(startedAt);
  return Number.isFinite(start) ? Math.max(0, Date.now() - start) * 1_000_000 : null;
}

export function liveTraceRows(runs: LiveTraceRuns): TraceRow[] {
  return [...runs.values()]
    .sort((left, right) => Date.parse(right.startedAt) - Date.parse(left.startedAt))
    .map((run) => ({
      traceId: run.traceId,
      spanId: `${run.traceId.slice(0, 16)}`,
      name: run.name,
      startTime: run.startedAt,
      endTime: run.endedAt ?? run.observedAt,
      durationInNanos: run.durationInNanos ?? (run.status === "running" ? runningDuration(run.startedAt) : null),
      "attributes.gen_ai.agent.name": run.agentName,
      "attributes.hsm.run_id": run.runId,
      "attributes.hsm.task_id": run.taskId ?? null,
      "attributes.hsm.run_status": run.status,
      "attributes.hsm.child_span_count": run.spans.size,
      "attributes.hsm.live": true,
    }));
}

export function liveSpanResult(run: LiveTraceRun): TraceQueryResult {
  const rows = [...run.spans.values()].map((span) => ({
    traceId: span.traceId ?? run.traceId,
    spanId: span.spanId ?? null,
    parentSpanId: span.parentSpanId ?? null,
    name: span.name ?? "span",
    startTime: span.startedAt ?? span.observedAt,
    endTime: span.endedAt ?? span.observedAt,
    durationInNanos: span.durationInNanos ?? (span.status === "running" && span.startedAt ? runningDuration(span.startedAt) : null),
    "attributes.gen_ai.operation.name": span.operation ?? "event",
    "attributes.gen_ai.tool.name": span.toolName ?? null,
    "attributes.hsm.run_status": span.status ?? "running",
    "attributes.hsm.error_code": span.errorCode ?? null,
    "attributes.hsm.live": true,
  }));
  return {
    schema: "hsm.company_os.trace_query.v1",
    companyId: "",
    source: "otel-v1-apm-span-*",
    limit: 200,
    rowCount: rows.length,
    total: rows.length,
    truncated: false,
    observedAt: run.observedAt,
    columns: [],
    rows,
  };
}

function parseSseBlock(block: string): JsonValue | null {
  const data = block.split("\n")
    .filter((line) => line.startsWith("data:"))
    .map((line) => line.slice(5).trimStart())
    .join("\n");
  if (!data) return null;
  const parsed = JSON.parse(data);
  if (!isJsonValue(parsed)) throw new Error("trace stream event is not JSON data");
  return parsed;
}

export async function consumeTraceStream(args: {
  apiBase: string;
  companyId: string;
  signal: AbortSignal;
  onEvent(event: TraceStreamEvent): void;
}): Promise<void> {
  const response = await fetch(`${args.apiBase}/api/company/companies/${args.companyId}/traces/stream`, {
    headers: { Accept: "text/event-stream" },
    signal: args.signal,
  });
  if (!response.ok || !response.body) {
    const raw: unknown = await response.clone().json().catch(() => null);
    const body = isRecordValue(raw) ? raw : {};
    throw new TraceStreamError(
      isJsonString(body.error) ? body.error : `Live trace stream refused (${response.status})`,
      response.status,
      isJsonString(body.code) ? body.code : null,
    );
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return;
    buffer += decoder.decode(value, { stream: true }).replace(/\r\n/g, "\n");
    let boundary = buffer.indexOf("\n\n");
    while (boundary >= 0) {
      const block = buffer.slice(0, boundary);
      buffer = buffer.slice(boundary + 2);
      const parsed = parseSseBlock(block);
      if (parsed !== null) args.onEvent(parseTraceStreamEvent(parsed, args.companyId));
      boundary = buffer.indexOf("\n\n");
    }
  }
}

import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  isJsonNumber,
  isJsonObject,
  isJsonString,
  isJsonValue,
  isNumberValue,
  type JsonValue,
} from "@/app/lib/json-value";

export const TRACE_SOURCE = "source=otel-v1-apm-span-*";

export type TraceRow = Record<string, JsonValue>;

export type TraceQueryResult = {
  schema: string;
  companyId: string;
  source: string;
  limit: number;
  rowCount: number;
  total: number | null;
  truncated: boolean;
  observedAt: string;
  columns: Array<{ name: string; type?: string }>;
  rows: TraceRow[];
};

export class TraceQueryError extends Error {
  readonly status: number;
  readonly code: string | null;

  constructor(message: string, status: number, code: string | null = null) {
    super(message);
    this.name = "TraceQueryError";
    this.status = status;
    this.code = code;
  }
}

export function shouldRetryTraceQuery(failureCount: number, error: Error): boolean {
  if (error instanceof TraceQueryError
    && (error.status === 401 || error.code === "company_session_reauthorization_required")) {
    return false;
  }
  return failureCount < 1;
}

export type TraceRecipe = {
  id: "latest" | "errors" | "tool-failures" | "no-tools" | "slow" | "quality" | "models";
  label: string;
  question: string;
};

export const TRACE_RECIPES: TraceRecipe[] = [
  { id: "errors", label: "Failed runs", question: "Show failed runs" },
  { id: "tool-failures", label: "Tool failures", question: "Which tools are failing?" },
  { id: "no-tools", label: "Model, no tool", question: "Which traces called a model but no tool?" },
  { id: "slow", label: "Slowest", question: "Show the slowest runs" },
  { id: "quality", label: "Eval verdicts", question: "Show quality verdicts" },
];

const ROOT_FIELDS = [
  "traceId", "spanId", "name", "startTime", "endTime", "durationInNanos",
  "`attributes.gen_ai.agent.name`", "`attributes.hsm.run_id`", "`attributes.hsm.task_id`",
  "`attributes.hsm.run_status`", "`attributes.hsm.child_span_count`", "`attributes.hsm.event_count`",
  "`attributes.hsm.error_code`", "`attributes.eval.verdict`", "`attributes.eval.score`",
  "`attributes.eval.scorer.version`",
].join(", ");

export const LATEST_TRACE_STATEMENT = `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'invoke_agent' | fields ${ROOT_FIELDS} | sort - endTime`;

function runIdFromQuestion(question: string): string | null {
  return question.match(/\b[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\b/i)?.[0] ?? null;
}

function traceIdFromQuestion(question: string): string | null {
  return question.match(/\b[0-9a-f]{32}\b/i)?.[0] ?? null;
}

export function traceStatementForQuestion(question: string): string {
  const trimmed = question.trim();
  if (trimmed.toLowerCase().startsWith("source=")) return trimmed;
  const traceId = traceIdFromQuestion(trimmed);
  if (traceId) return traceSpansStatement(traceId);
  const runId = runIdFromQuestion(trimmed);
  if (runId) {
    return `${TRACE_SOURCE} | where \`attributes.hsm.run_id\` = '${runId}' | fields traceId, spanId, parentSpanId, name, startTime, endTime, durationInNanos, \`attributes.gen_ai.operation.name\`, \`attributes.gen_ai.tool.name\`, \`attributes.hsm.run_status\`, \`attributes.hsm.error_code\` | sort startTime`;
  }

  const normalized = trimmed.toLowerCase();
  if (normalized.includes("model") && (normalized.includes("no tool") || normalized.includes("without tool"))) {
    return `${TRACE_SOURCE} | stats count(eval(\`attributes.gen_ai.operation.name\`='chat')) as chats, count(eval(\`attributes.gen_ai.operation.name\`='execute_tool')) as tools by traceId | where chats >= 1 AND tools = 0 | sort - chats`;
  }
  if (normalized.includes("tool") && (normalized.includes("fail") || normalized.includes("error"))) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'execute_tool' AND \`attributes.hsm.tool.success\` = false | fields traceId, name, startTime, endTime, durationInNanos, \`attributes.gen_ai.tool.name\`, \`attributes.hsm.error_code\` | sort - endTime`;
  }
  if (normalized.includes("cancel")) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'invoke_agent' AND \`attributes.hsm.run_status\` = 'cancelled' | fields ${ROOT_FIELDS} | sort - endTime`;
  }
  if (normalized.includes("fail") || normalized.includes("error")) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'invoke_agent' AND \`attributes.hsm.run_status\` = 'error' | fields ${ROOT_FIELDS} | sort - endTime`;
  }
  if (normalized.includes("slow") || normalized.includes("latency") || normalized.includes("duration")) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'invoke_agent' | fields ${ROOT_FIELDS} | sort - durationInNanos`;
  }
  if (normalized.includes("quality") || normalized.includes("verdict") || normalized.includes("eval")) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'invoke_agent' AND isnotnull(\`attributes.eval.verdict\`) | fields traceId, endTime, \`attributes.hsm.run_id\`, \`attributes.gen_ai.agent.name\`, \`attributes.eval.verdict\`, \`attributes.eval.score\`, \`attributes.eval.scorer.version\` | sort - endTime`;
  }
  if (normalized.includes("model") || normalized.includes("provider")) {
    return `${TRACE_SOURCE} | where \`attributes.gen_ai.operation.name\` = 'chat' | stats count() as calls by \`attributes.gen_ai.request.model\`, \`attributes.gen_ai.provider.name\` | sort - calls`;
  }
  return LATEST_TRACE_STATEMENT;
}

export function traceSpansStatement(traceId: string): string {
  if (!/^[0-9a-f]{32}$/i.test(traceId)) throw new Error("trace id must be 32 hexadecimal characters");
  return `${TRACE_SOURCE} | where traceId = '${traceId}' | fields traceId, spanId, parentSpanId, name, startTime, endTime, durationInNanos, \`attributes.gen_ai.operation.name\`, \`attributes.gen_ai.request.model\`, \`attributes.gen_ai.provider.name\`, \`attributes.gen_ai.tool.name\`, \`attributes.gen_ai.usage.input_tokens\`, \`attributes.gen_ai.usage.output_tokens\`, \`attributes.hsm.tool.success\`, \`attributes.hsm.error_code\` | sort startTime`;
}

function numberValue(value: JsonValue | undefined, fallback = 0): number {
  return isNumberValue(value) && Number.isFinite(value) ? value : fallback;
}

export function traceValue(row: TraceRow, ...keys: string[]): JsonValue | undefined {
  for (const key of keys) if (Object.hasOwn(row, key)) return row[key];
  return undefined;
}

export function parseTraceQueryResult(value: JsonValue): TraceQueryResult {
  if (!isJsonObject(value)) throw new Error("Trace query returned an invalid envelope");
  const rows = Array.isArray(value.rows) ? value.rows.filter(isJsonObject) : [];
  const columns = Array.isArray(value.columns)
    ? value.columns.flatMap((column) => {
        if (!isJsonObject(column) || !isJsonString(column.name)) return [];
        return [{ name: column.name, type: isJsonString(column.type) ? column.type : undefined }];
      })
    : [];
  return {
    schema: isJsonString(value.schema) ? value.schema : "",
    companyId: isJsonString(value.company_id) ? value.company_id : "",
    source: isJsonString(value.source) ? value.source : "",
    limit: numberValue(value.limit, 100),
    rowCount: numberValue(value.row_count, rows.length),
    total: isJsonNumber(value.total) ? value.total : null,
    truncated: value.truncated === true,
    observedAt: isJsonString(value.observed_at) ? value.observed_at : "",
    columns,
    rows,
  };
}

export async function fetchTraceQuery(params: {
  apiBase: string;
  companyId: string;
  statement: string;
  limit?: number;
  signal?: AbortSignal;
}): Promise<TraceQueryResult> {
  const response = await fetch(
    companyOsUrl(params.apiBase, `/api/company/companies/${encodeURIComponent(params.companyId)}/traces/query`),
    {
      method: "POST", credentials: "include", cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ statement: params.statement, limit: params.limit ?? 100 }),
      signal: params.signal,
    },
  );
  const raw = await response.json().catch(() => null);
  if (!isJsonValue(raw)) throw new Error("Trace query returned non-JSON data");
  if (!response.ok) {
    const detail = isJsonObject(raw) && isJsonString(raw.error) ? raw.error : response.statusText;
    const code = isJsonObject(raw) && isJsonString(raw.code) ? raw.code : null;
    throw new TraceQueryError(detail || `Trace query failed with ${response.status}`, response.status, code);
  }
  return parseTraceQueryResult(raw);
}

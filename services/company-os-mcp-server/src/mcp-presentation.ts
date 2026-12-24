import {
  ApprovalRequiredError,
  CompanyOsMcpApiError,
  PlannedMutationError,
  type JsonValue,
} from "./client.js";

/**
 * Transport-neutral result contract for Company OS adapters.
 *
 * This is a disposable projection: the authoritative payload remains in
 * `data`, while the surrounding fields make the result legible to a chat host
 * and safe for a richer renderer. Nothing in this module is persisted or used
 * for governance decisions.
 */
export const COMPANY_OS_RESULT_SCHEMA = "hsm.company_os.result.v1" as const;

export type CompanyOsResultOutcomeState =
  | "succeeded"
  | "partial"
  | "approval_required"
  | "refused"
  | "failed";

export type CompanyOsResultEnvelope = {
  schema: typeof COMPANY_OS_RESULT_SCHEMA;
  kind: string;
  outcome: {
    state: CompanyOsResultOutcomeState;
    code?: string;
    message?: string;
  };
  subject: {
    company_id: string | null;
    type: string;
    id?: string;
    task_id?: string | null;
    run_id?: string | null;
  };
  presentation: {
    title: string;
    summary: string;
    status_label: string;
    highlights: Array<{ label: string; value: string }>;
  };
  /** Redacted canonical Company OS data; its own schema discriminator is kept intact. */
  data: JsonValue;
  authority: {
    source: "company_os";
    payload_schema: string | null;
    observed_at: string;
    snapshot: string | null;
    watermark: string | null;
    evidence_refs: CompanyOsEvidenceRef[];
  };
  governance: {
    disposition:
      | "read_only"
      | "governed"
      | "preview_only"
      | "approval_required"
      | "refused"
      | "unsupported";
    result_withheld: boolean;
    approval?: { required: boolean; reason: string };
    refusal?: { reason_code: string; message: string; receipt_ref?: string };
  };
  bounds: {
    payload_bytes: number;
    max_bytes: number;
    truncated: boolean;
    returned: number | null;
    total: number | null;
    limit: number | null;
    next_cursor: string | null;
    omissions: string[];
  };
  links: CompanyOsResultLink[];
};

export type CompanyOsEvidenceRef = {
  kind: string;
  id: string;
  event_seq?: number;
  digest?: string;
};

export type CompanyOsResultLink = {
  rel: "company" | "task" | "run" | "approval" | "receipt" | "console";
  label: string;
  href: string;
  id?: string;
};

export type CompanyOsMcpToolResult = {
  content: [{ type: "text"; text: string }];
  structuredContent: CompanyOsResultEnvelope;
  isError?: boolean;
};

export type CompanyOsResultContext = {
  /** The server-held principal binding, not a caller-supplied company claim. */
  companyId?: string | null;
  /** Only an operator-configured HTTPS origin is used for absolute Console links. */
  consoleOrigin?: string | null;
  observedAt?: string;
  /** Executable definition authority; contextual tools remain conservative. */
  toolAuthority?: "read_only" | "governed" | "contextual";
};

const MAX_TEXT_CHARS = 8_000;
const MAX_SUMMARY_CHARS = 480;
const MAX_HIGHLIGHTS = 6;
const MAX_EVIDENCE_REFS = 32;
const MAX_LINKS = 8;
const MAX_STRUCTURED_DATA_BYTES = 256 * 1024;
const SENSITIVE_KEY =
  /(?:^|[_-])(token|secret|password|authorization|cookie|credential|api[_-]?key|private[_-]?key|refresh|access)(?:$|[_-])/i;
const REDACTED_VALUE = "[redacted]";

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function cleanText(value: string, maxChars = MAX_SUMMARY_CHARS): string {
  return value
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, "")
    .replace(/```/g, "'''")
    .replace(/[\r\n\t]+/g, " ")
    .trim()
    .slice(0, maxChars);
}

function humanize(value: string): string {
  return value
    .replace(/^company_os_/, "")
    .replace(/[_-]+/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase())
    .replace(/\bOs\b/g, "OS");
}

function safeJsonValue(value: unknown, key = "", seen = new WeakSet<object>()): JsonValue {
  if (SENSITIVE_KEY.test(key) || /^(?:transcript|recording|audio|audiobytes)$/i.test(key)) {
    return REDACTED_VALUE;
  }
  if (value === null || typeof value === "undefined") return null;
  if (typeof value === "string") {
    return value
      .replace(/\bBearer\s+[^\s]+/gi, "Bearer [redacted]")
      .replace(/\b(?:sk|rk|xai)-[A-Za-z0-9_-]{12,}\b/g, REDACTED_VALUE);
  }
  if (typeof value === "boolean") return value;
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "bigint") return String(value);
  if (typeof value !== "object") return String(value);
  if (seen.has(value)) return "[circular]";
  seen.add(value);
  if (Array.isArray(value)) return value.map((item) => safeJsonValue(item, key, seen));
  return Object.fromEntries(
    Object.entries(value).map(([childKey, childValue]) => [
      childKey,
      safeJsonValue(childValue, childKey, seen),
    ]),
  );
}

function asObject(value: JsonValue): Record<string, JsonValue> {
  return isRecord(value) ? (value as Record<string, JsonValue>) : {};
}

function firstString(value: JsonValue, paths: string[][]): string | null {
  for (const path of paths) {
    let cursor: JsonValue | undefined = value;
    for (const key of path) {
      if (!isRecord(cursor)) {
        cursor = undefined;
        break;
      }
      cursor = cursor[key] as JsonValue | undefined;
    }
    const result = stringValue(cursor);
    if (result) return result;
  }
  return null;
}

function firstBoolean(value: JsonValue, paths: string[][]): boolean | null {
  for (const path of paths) {
    let cursor: JsonValue | undefined = value;
    for (const key of path) {
      if (!isRecord(cursor)) {
        cursor = undefined;
        break;
      }
      cursor = cursor[key] as JsonValue | undefined;
    }
    if (typeof cursor === "boolean") return cursor;
  }
  return null;
}

function firstNumber(value: JsonValue, paths: string[][]): number | null {
  for (const path of paths) {
    let cursor: JsonValue | undefined = value;
    for (const key of path) {
      if (!isRecord(cursor)) {
        cursor = undefined;
        break;
      }
      cursor = cursor[key] as JsonValue | undefined;
    }
    if (typeof cursor === "number" && Number.isFinite(cursor)) return cursor;
  }
  return null;
}

function firstNonNegativeInteger(value: JsonValue, paths: string[][]): number | null {
  const candidate = firstNumber(value, paths);
  return candidate !== null && Number.isInteger(candidate) && candidate >= 0 ? candidate : null;
}

function companyIdFrom(
  input: unknown,
  data: JsonValue,
  context: CompanyOsResultContext,
): string | null {
  if (context.companyId?.trim()) return context.companyId.trim();
  const inputObject = isRecord(input) ? input : {};
  const dataObject = asObject(data);
  const scope = asObject(dataObject.scope as JsonValue);
  const run = asObject(dataObject.run as JsonValue);
  const task = asObject(dataObject.task as JsonValue);
  return (
    [
      inputObject.company_id,
      dataObject.company_id,
      scope.company_id,
      run.company_id,
      task.company_id,
    ]
      .map(stringValue)
      .find((value): value is string => !!value) ?? null
  );
}

function idFrom(input: unknown, data: JsonValue, key: string): string | null {
  const inputObject = isRecord(input) ? input : {};
  const dataObject = asObject(data);
  const run = asObject(dataObject.run as JsonValue);
  const task = asObject(dataObject.task as JsonValue);
  return (
    [inputObject[key], dataObject[key], run[key], task[key]]
      .map(stringValue)
      .find((value): value is string => !!value) ?? null
  );
}

function companySlugFrom(data: JsonValue): string | null {
  const object = asObject(data);
  const company = asObject(object.company as JsonValue);
  return stringValue(object.company_slug) ?? stringValue(company.slug);
}

function kindFor(tool: string, data: JsonValue): string {
  if (tool === "company_os_list_tasks") return "task_list";
  if (tool === "company_os_get_task") return "task";
  if (tool.includes("run_story") || tool.includes("timeline")) return "run_story";
  if (tool.includes("verify"))
    return tool.includes("receipt") ? "receipt_verification" : "verification";
  if (tool.includes("approval")) return "approval";
  if (tool.includes("receipt")) return "receipt";
  if (tool.includes("dashboard")) return "dashboard";
  if (tool.includes("memory")) return "memory";
  if (Array.isArray(data)) return "collection";
  return "company_os_result";
}

function statusCandidate(data: JsonValue): string | null {
  return firstString(data, [
    ["status"],
    ["state"],
    ["outcome"],
    ["run", "status"],
    ["run", "outcome"],
    ["result", "status"],
  ]);
}

function isApprovalRequired(data: JsonValue): boolean {
  const status = statusCandidate(data)?.toLowerCase().replace(/[- ]/g, "_");
  return (
    firstBoolean(data, [
      ["approval_required"],
      ["requires_human"],
      ["waiting_for_approval"],
      ["awaiting_approval"],
      ["approval", "required"],
    ]) === true ||
    ["approval_required", "requires_human", "waiting_for_approval", "awaiting_approval"].includes(
      status ?? "",
    )
  );
}

function outcomeForData(data: JsonValue): CompanyOsResultEnvelope["outcome"] {
  if (isApprovalRequired(data)) return { state: "approval_required", code: "approval_required" };
  const status = statusCandidate(data)?.toLowerCase().replace(/[- ]/g, "_");
  if (!status) return { state: "succeeded" };
  if (["preview", "dry_run", "planned"].includes(status))
    return { state: "partial", code: "preview_only" };
  if (
    ["queued", "running", "pending", "waiting", "paused", "in_progress", "blocked"].includes(status)
  ) {
    return { state: "partial", code: status };
  }
  if (
    ["refused", "denied", "rejected", "forbidden", "unauthorized", "cancelled_by_policy"].includes(
      status,
    )
  ) {
    return { state: "refused", code: status };
  }
  if (["error", "failed", "failure", "cancelled"].includes(status))
    return { state: "failed", code: status };
  return { state: "succeeded" };
}

function explicitVerification(data: JsonValue): {
  state: "verified" | "not_verified" | "not_available";
  note: string;
} {
  const verified = firstBoolean(data, [
    ["verified"],
    ["verification", "verified"],
    ["result", "verified"],
  ]);
  if (verified === true)
    return { state: "verified", note: "Company OS explicitly marked this response verified." };
  if (verified === false)
    return {
      state: "not_verified",
      note: "Company OS explicitly marked this response not verified.",
    };
  if (firstBoolean(data, [["verification_supported"], ["verification", "supported"]]) === false) {
    return {
      state: "not_available",
      note: "This result family does not expose a verification contract.",
    };
  }
  return {
    state: "not_available",
    note: "Verification was not part of this response; tool success is not proof of completion.",
  };
}

function parseEvidenceRef(value: JsonValue): CompanyOsEvidenceRef | null {
  if (!isRecord(value)) return null;
  const id = cleanText(stringValue(value.id) ?? stringValue(value.ref) ?? "", 256);
  if (!id) return null;
  const kind = cleanText(stringValue(value.kind) ?? stringValue(value.type) ?? "evidence", 96);
  const eventSeq =
    typeof value.event_seq === "number" && Number.isInteger(value.event_seq) && value.event_seq >= 0
      ? value.event_seq
      : undefined;
  const digestValue = stringValue(value.digest);
  const digest = digestValue ? cleanText(digestValue, 256) : undefined;
  return {
    kind,
    id,
    ...(eventSeq === undefined ? {} : { event_seq: eventSeq }),
    ...(digest ? { digest } : {}),
  };
}

function collectEvidenceRefs(data: JsonValue): CompanyOsEvidenceRef[] {
  const refs: CompanyOsEvidenceRef[] = [];
  const seen = new Set<string>();
  const visit = (value: JsonValue, depth: number): void => {
    if (refs.length >= MAX_EVIDENCE_REFS || depth > 8) return;
    if (Array.isArray(value)) {
      value.forEach((item) => visit(item, depth + 1));
      return;
    }
    if (!isRecord(value)) return;
    for (const [key, child] of Object.entries(value)) {
      if (
        ["evidence_refs", "evidenceRefs", "evidence_references", "evidenceReferences"].includes(key)
      ) {
        const values = Array.isArray(child) ? child : [child];
        for (const item of values) {
          const ref = parseEvidenceRef(item as JsonValue);
          if (!ref) continue;
          const identity = `${ref.kind}:${ref.id}:${ref.event_seq ?? ""}:${ref.digest ?? ""}`;
          if (seen.has(identity)) continue;
          seen.add(identity);
          refs.push(ref);
        }
        continue;
      }
      visit(child as JsonValue, depth + 1);
    }
  };
  visit(data, 0);
  return refs;
}

function summaryForData(
  tool: string,
  data: JsonValue,
  outcome: CompanyOsResultEnvelope["outcome"],
): string {
  const explicit = firstString(data, [["summary"], ["message"], ["detail"], ["description"]]);
  if (explicit) return cleanText(explicit);
  if (outcome.state === "partial" && outcome.code === "preview_only")
    return "Company OS prepared a bounded preview; no mutation was performed.";
  if (outcome.state === "partial") return "Company OS has not reached a terminal state yet.";
  if (outcome.state === "approval_required")
    return "Company OS is waiting for explicit operator approval.";
  if (outcome.state === "refused") return "Company OS refused this request at a governed boundary.";
  if (outcome.state === "failed")
    return "Company OS returned a failed state; completion is not established.";
  const object = asObject(data);
  const run = asObject(object.run as JsonValue);
  const runStatus = stringValue(run.status);
  const runId = stringValue(run.id);
  if (runStatus)
    return cleanText(`${humanize(runStatus)}${runId ? ` run ${runId.slice(0, 8)}` : ""}.`);
  if (Array.isArray(data))
    return `${data.length} ${humanize(tool).toLowerCase()} result${data.length === 1 ? "" : "s"} returned.`;
  if (Object.keys(object).length === 0) return "Company OS returned an empty canonical response.";
  return "Company OS returned server-authoritative data.";
}

function statusLabel(outcome: CompanyOsResultEnvelope["outcome"]): string {
  if (outcome.state === "succeeded") return "Succeeded";
  if (outcome.state === "approval_required") return "Waiting for approval";
  if (outcome.state === "refused") return "Refused by governance";
  if (outcome.state === "failed") return "Failed";
  if (outcome.code === "preview_only") return "Preview only";
  return humanize(outcome.code ?? "pending");
}

function nextAction(
  outcome: CompanyOsResultEnvelope["outcome"],
  verification: ReturnType<typeof explicitVerification>,
): string {
  if (outcome.state === "approval_required")
    return "Obtain explicit operator approval, then retry the governed action.";
  if (outcome.state === "partial" && outcome.code === "preview_only")
    return "Review the preview before authorizing any mutation.";
  if (outcome.state === "partial") return "Wait for a terminal state, then verify independently.";
  if (outcome.state === "refused")
    return "Review the refusal code and authoritative policy evidence before retrying.";
  if (outcome.state === "failed")
    return "Inspect the failure, then retry only when the cause and identity are clear.";
  if (verification.state === "not_verified")
    return "Review the evidence and resolve verification before treating this as complete.";
  if (verification.state === "not_available")
    return "Use the evidence references or a verification tool if completion matters.";
  return "No additional action is implied by this response.";
}

function consoleHref(origin: string | null | undefined, path: string): string | null {
  if (!origin) return null;
  try {
    const parsed = new URL(origin);
    if (parsed.protocol !== "https:" || !parsed.hostname || parsed.username || parsed.password)
      return null;
    return new URL(path, `${parsed.origin}/`).toString();
  } catch {
    return null;
  }
}

function linksFor(
  tool: string,
  input: unknown,
  data: JsonValue,
  context: CompanyOsResultContext,
): CompanyOsResultLink[] {
  const origin = context.consoleOrigin;
  const companyId = companyIdFrom(input, data, context);
  const taskId = idFrom(input, data, "task_id");
  const runId = idFrom(input, data, "run_id");
  const approvalId = idFrom(input, data, "approval_id");
  const receiptId = idFrom(input, data, "receipt_id");
  const companySlug = companySlugFrom(data);
  const links: CompanyOsResultLink[] = [];
  const add = (
    rel: CompanyOsResultLink["rel"],
    id: string | null,
    label: string,
    path: string,
  ): void => {
    const href = consoleHref(origin, path);
    if (!href || links.some((link) => link.rel === rel && link.id === id)) return;
    links.push({ rel, label, href, ...(id ? { id: cleanText(id, 256) } : {}) });
  };
  const primaryPath =
    runId && companySlug
      ? `/workspace/companies/${encodeURIComponent(companySlug)}/runs/${encodeURIComponent(runId)}`
      : runId
        ? `/workspace/runs?run_id=${encodeURIComponent(runId)}`
        : taskId
          ? `/workspace/issues?task_id=${encodeURIComponent(taskId)}`
          : approvalId
            ? `/workspace/approvals?approval_id=${encodeURIComponent(approvalId)}`
            : tool === "company_os_list_tasks"
              ? "/workspace/issues"
              : tool.includes("approval")
                ? "/workspace/approvals"
                : tool.includes("run")
                  ? "/workspace/runs"
                  : "/workspace/dashboard";
  add("console", null, "Open in Company OS Console", primaryPath);
  if (companyId) add("company", companyId, "Open company workspace", "/workspace/dashboard");
  if (taskId)
    add(
      "task",
      taskId,
      "Open task workspace",
      `/workspace/issues?task_id=${encodeURIComponent(taskId)}`,
    );
  if (runId) add("run", runId, "Open run evidence", primaryPath);
  if (approvalId)
    add(
      "approval",
      approvalId,
      "Open approval inbox",
      `/workspace/approvals?approval_id=${encodeURIComponent(approvalId)}`,
    );
  if (receiptId)
    add(
      "receipt",
      receiptId,
      "Open trust trail",
      `/workspace/trace?receipt_id=${encodeURIComponent(receiptId)}`,
    );
  return links.slice(0, MAX_LINKS);
}

function highlightsFor(
  tool: string,
  data: JsonValue,
  verification: ReturnType<typeof explicitVerification>,
  evidenceCount: number,
  subject: CompanyOsResultEnvelope["subject"],
): Array<{ label: string; value: string }> {
  const highlights: Array<{ label: string; value: string }> = [];
  const add = (label: string, value: string | null | undefined): void => {
    if (
      !value ||
      highlights.length >= MAX_HIGHLIGHTS ||
      highlights.some((entry) => entry.label === label)
    )
      return;
    highlights.push({ label, value: cleanText(value, 160) });
  };
  add(
    "Subject",
    subject.type === "company_os_result"
      ? humanize(tool)
      : `${humanize(subject.type)}${subject.id ? ` · ${subject.id.slice(0, 8)}` : ""}`,
  );
  add("Task", subject.task_id);
  add("Run", subject.run_id);
  add(
    "Verification",
    verification.state === "not_available" ? "Not available" : humanize(verification.state),
  );
  add(
    "Evidence",
    evidenceCount === 0
      ? "No explicit refs"
      : `${evidenceCount} explicit ref${evidenceCount === 1 ? "" : "s"}`,
  );
  add(
    "Returned",
    firstNumber(data, [["returned"], ["count"], ["counts", "returned"]])?.toLocaleString() ?? null,
  );
  return highlights;
}

function buildEnvelope(
  tool: string,
  input: unknown,
  value: unknown,
  context: CompanyOsResultContext,
  forced?: {
    outcome?: CompanyOsResultEnvelope["outcome"];
    summary?: string;
    refusal?: CompanyOsResultEnvelope["governance"]["refusal"];
    approval?: CompanyOsResultEnvelope["governance"]["approval"];
  },
): CompanyOsResultEnvelope {
  const projectedData = safeJsonValue(value);
  const serialized = JSON.stringify(projectedData) ?? "null";
  const payloadBytes = Buffer.byteLength(serialized, "utf8");
  const evidenceRefs = collectEvidenceRefs(projectedData).slice(0, MAX_EVIDENCE_REFS);
  const subject: CompanyOsResultEnvelope["subject"] = {
    company_id: companyIdFrom(input, projectedData, context),
    type: kindFor(tool, projectedData),
  };
  const taskId = idFrom(input, projectedData, "task_id");
  const runId = idFrom(input, projectedData, "run_id");
  if (taskId) {
    subject.task_id = taskId;
    if (subject.type === "company_os_result") subject.type = "task";
  }
  if (runId) {
    subject.run_id = runId;
    if (subject.type === "company_os_result") subject.type = "run";
  }
  const primaryId =
    taskId ??
    runId ??
    idFrom(input, projectedData, "approval_id") ??
    idFrom(input, projectedData, "receipt_id");
  if (primaryId) subject.id = cleanText(primaryId, 256);
  const baseOutcome = forced?.outcome ?? outcomeForData(projectedData);
  const oversized = payloadBytes > MAX_STRUCTURED_DATA_BYTES;
  const projectedOutcome =
    oversized && baseOutcome.state === "succeeded"
      ? {
          state: "partial" as const,
          code: "payload_omitted",
          message: "Canonical payload exceeded the structured result budget.",
        }
      : baseOutcome;
  const outcome: CompanyOsResultEnvelope["outcome"] = {
    state: projectedOutcome.state,
    ...(projectedOutcome.code ? { code: cleanText(projectedOutcome.code, 160) } : {}),
    ...(projectedOutcome.message ? { message: cleanText(projectedOutcome.message, 480) } : {}),
  };
  const verification = explicitVerification(projectedData);
  const summary = cleanText(forced?.summary ?? summaryForData(tool, projectedData, outcome));
  const status = statusLabel(outcome);
  const disposition =
    outcome.state === "approval_required"
      ? "approval_required"
      : outcome.state === "refused"
        ? "refused"
        : outcome.code === "preview_only"
          ? "preview_only"
          : context.toolAuthority === "read_only"
            ? "read_only"
            : "governed";
  const dataObject = asObject(projectedData);
  const resultWithheld =
    firstBoolean(projectedData, [["result_withheld"], ["run", "result_withheld"]]) === true;
  const snapshot = firstString(projectedData, [["snapshot_as_of"], ["snapshot"], ["as_of"]]);
  const watermark = firstString(projectedData, [["watermark"], ["last_seq"], ["last_sequence"]]);
  const nextCursor = firstString(projectedData, [["next_cursor"], ["nextCursor"]]);
  const returned = firstNonNegativeInteger(projectedData, [
    ["returned"],
    ["count"],
    ["counts", "returned"],
  ]);
  const total = firstNonNegativeInteger(projectedData, [["total"], ["counts", "total"]]);
  const limit = firstNonNegativeInteger(projectedData, [["limit"], ["counts", "limit"]]);
  const bounds = {
    payload_bytes: payloadBytes,
    max_bytes: MAX_STRUCTURED_DATA_BYTES,
    truncated: oversized,
    returned,
    total,
    limit,
    next_cursor: nextCursor,
    omissions: oversized
      ? ["data: structured payload omitted; open the Console link for the full bounded projection"]
      : [],
  };
  const data = oversized ? null : projectedData;
  const authority = {
    source: "company_os" as const,
    payload_schema: stringValue(dataObject.schema) ?? stringValue(dataObject.schema_version),
    observed_at:
      context.observedAt && !Number.isNaN(Date.parse(context.observedAt))
        ? new Date(context.observedAt).toISOString()
        : new Date().toISOString(),
    snapshot,
    watermark,
    evidence_refs: evidenceRefs,
  };
  const governance: CompanyOsResultEnvelope["governance"] = {
    disposition,
    result_withheld: resultWithheld,
    ...(forced?.approval ? { approval: forced.approval } : {}),
    ...(forced?.refusal ? { refusal: forced.refusal } : {}),
  };
  return {
    schema: COMPANY_OS_RESULT_SCHEMA,
    kind: kindFor(tool, projectedData),
    outcome,
    subject,
    presentation: {
      title: humanize(tool),
      summary,
      status_label: status,
      highlights: highlightsFor(tool, projectedData, verification, evidenceRefs.length, subject),
    },
    data,
    authority,
    governance,
    bounds,
    links: linksFor(tool, input, projectedData, context),
  };
}

function errorDetails(error: unknown): {
  outcome: CompanyOsResultEnvelope["outcome"];
  data: JsonValue;
  summary: string;
  refusal?: CompanyOsResultEnvelope["governance"]["refusal"];
  approval?: CompanyOsResultEnvelope["governance"]["approval"];
} {
  if (error instanceof ApprovalRequiredError) {
    const summary =
      "Company OS requires explicit operator approval before this action can proceed.";
    return {
      outcome: { state: "approval_required", code: "approval_required", message: summary },
      data: { error: "approval_required", message: error.message },
      summary,
      approval: { required: true, reason: summary },
    };
  }
  if (error instanceof PlannedMutationError) {
    const summary = "Company OS prepared a bounded mutation preview; no request was sent.";
    return {
      outcome: { state: "partial", code: "preview_only", message: summary },
      data: { error: "preview_only", message: error.message, plan: safeJsonValue(error.plan) },
      summary,
    };
  }
  if (error instanceof CompanyOsMcpApiError) {
    const body = safeJsonValue(error.body);
    const object = asObject(body);
    const code =
      stringValue(object.code) ??
      stringValue(object.error) ??
      (error.status >= 400 && error.status < 500
        ? "company_os_request_refused"
        : "company_os_api_error");
    const refused =
      error.status === 401 ||
      error.status === 403 ||
      error.status === 409 ||
      error.status === 422 ||
      /refus|den|forbid|unauthor/i.test(code);
    const summary = cleanText(error.message);
    return {
      outcome: { state: refused ? "refused" : "failed", code, message: summary },
      data: { error: code, status: error.status, body },
      summary,
      ...(refused
        ? {
            refusal: {
              reason_code: code,
              message: summary,
              ...(stringValue(object.receipt_id)
                ? { receipt_ref: stringValue(object.receipt_id)! }
                : {}),
            },
          }
        : {}),
    };
  }
  const message = error instanceof Error ? error.message : String(error);
  const summary = cleanText(message);
  return {
    outcome: { state: "failed", code: "company_os_mcp_error", message: summary },
    data: { error: "company_os_mcp_error", message: safeJsonValue(message) },
    summary,
  };
}

export function createCompanyOsMcpSuccessResult(
  tool: string,
  input: unknown,
  value: unknown,
  context: CompanyOsResultContext = {},
  options: { verbose?: boolean } = {},
): CompanyOsMcpToolResult {
  const envelope = buildEnvelope(tool, input, value, context);
  return {
    content: [{ type: "text", text: formatCompanyOsResultText(envelope, options) }],
    structuredContent: envelope,
  };
}

export function createCompanyOsMcpErrorResult(
  tool: string,
  input: unknown,
  error: unknown,
  context: CompanyOsResultContext = {},
  options: { verbose?: boolean } = {},
): CompanyOsMcpToolResult {
  const details = errorDetails(error);
  const envelope = buildEnvelope(tool, input, details.data, context, {
    outcome: details.outcome,
    summary: details.summary,
    refusal: details.refusal,
    approval: details.approval,
  });
  return {
    content: [{ type: "text", text: formatCompanyOsResultText(envelope, options) }],
    structuredContent: envelope,
    isError: true,
  };
}

/** The data as text. Indented when that fits; otherwise compact, so that the limit is spent on data. */
function canonicalText(
  envelope: CompanyOsResultEnvelope,
  omitted: string,
  seeAlso: string,
): string {
  if (envelope.bounds.truncated) return omitted;
  const indented = JSON.stringify(envelope.data, null, 2) ?? "null";
  if (indented.length <= MAX_TEXT_CHARS) return indented;
  const compact = JSON.stringify(envelope.data);
  if (compact.length <= MAX_TEXT_CHARS) return compact;
  return `${compact.slice(0, MAX_TEXT_CHARS)}\n… canonical data truncated; ${seeAlso}`;
}

export function formatCompanyOsResultText(
  envelope: CompanyOsResultEnvelope,
  options: { verbose?: boolean } = {},
): string {
  if (options.verbose === false) {
    const head = `${envelope.presentation.status_label}${envelope.outcome.code ? ` · ${envelope.outcome.code}` : ""}`;
    const canonical = canonicalText(
      envelope,
      "Canonical payload omitted because it exceeded the structured result budget.",
      "use structuredContent.data.",
    );
    return [head, envelope.presentation.summary, "", "```json", canonical, "```"].join("\n");
  }
  const lines = [
    `# ${envelope.presentation.title}`,
    `**${envelope.presentation.status_label}** · ${humanize(envelope.outcome.state)}${envelope.outcome.code ? ` · ${envelope.outcome.code}` : ""}`,
    "",
    envelope.presentation.summary,
    "",
    `- **Subject:** ${envelope.subject.type}${envelope.subject.id ? ` · ${envelope.subject.id}` : ""}`,
    `- **Authority:** Company OS server projection${envelope.subject.company_id ? ` · company ${envelope.subject.company_id}` : ""}`,
    `- **Verification:** ${humanize(explicitVerification(envelope.data).state)} — ${explicitVerification(envelope.data).note}`,
    `- **Evidence:** ${envelope.authority.evidence_refs.length} explicit reference${envelope.authority.evidence_refs.length === 1 ? "" : "s"}`,
    `- **Next:** ${envelope.governance.disposition === "approval_required" ? "Obtain explicit operator approval, then retry the governed action." : nextAction(envelope.outcome, explicitVerification(envelope.data))}`,
  ];
  const primary = envelope.links.find((link) => link.rel === "console");
  if (primary) lines.push("", `**${primary.label}:** ${primary.href}`);
  const related = envelope.links.filter((link) => link.rel !== "console");
  if (related.length > 0) {
    lines.push("", "**Related Company OS surfaces**");
    for (const link of related)
      lines.push(`- [${link.label}](${link.href})${link.id ? ` · ${link.id}` : ""}`);
  }
  const canonical = canonicalText(
    envelope,
    "Canonical payload omitted because it exceeded the structured result budget; use the Console link for the full bounded projection.",
    "use structuredContent.data or the Console link.",
  );
  lines.push("", "### Canonical data", "", "```json", canonical, "```");
  return lines.join("\n");
}

import {
  isBooleanValue,
  isJsonObject,
  isJsonValue,
  isNumberValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

export const COMPANY_OS_RESULT_SCHEMA = "hsm.company_os.result.v1" as const;

export type CompanyOsResultOutcomeState =
  | "succeeded"
  | "partial"
  | "approval_required"
  | "refused"
  | "failed";

export type CompanyOsResultVerification = {
  state: "verified" | "not_verified" | "not_available";
  label: string;
  note: string;
};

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
  data: JsonValue | null;
  authority: {
    source: "company_os";
    payload_schema: string | null;
    observed_at: string | null;
    snapshot: string | null;
    watermark: string | null;
    evidence_refs: Array<{
      kind: string;
      id: string;
      event_seq?: number;
      digest?: string;
    }>;
  };
  governance: {
    disposition: "read_only" | "governed" | "preview_only" | "approval_required" | "refused" | "unsupported";
    result_withheld: boolean;
    approval?: { required: boolean; reason: string };
    refusal?: { reason_code: string; message: string; receipt_ref?: string };
  };
  bounds: {
    payload_bytes: number | null;
    max_bytes: number | null;
    truncated: boolean;
    returned: number | null;
    total: number | null;
    limit: number | null;
    next_cursor: string | null;
    omissions: string[];
  };
  links: Array<{
    rel: "company" | "task" | "run" | "approval" | "receipt" | "console";
    label: string;
    href: string;
    id?: string;
  }>;
};

const OUTCOME_STATES = new Set<CompanyOsResultOutcomeState>([
  "succeeded",
  "partial",
  "approval_required",
  "refused",
  "failed",
]);
const DISPOSITIONS = new Set<CompanyOsResultEnvelope["governance"]["disposition"]>([
  "read_only",
  "governed",
  "preview_only",
  "approval_required",
  "refused",
  "unsupported",
]);
const LINK_RELS = new Set<CompanyOsResultEnvelope["links"][number]["rel"]>([
  "company",
  "task",
  "run",
  "approval",
  "receipt",
  "console",
]);
const MAX_HIGHLIGHTS = 6;
const MAX_EVIDENCE_REFS = 32;
const MAX_LINKS = 8;
const MAX_TEXT = 480;
const MAX_ID = 256;
const MAX_CANDIDATE_CHARS = 320_000;

type ResultBoundaryValue = JsonValue | undefined;

function record(value: ResultBoundaryValue): JsonObject | null {
  return value !== undefined && isJsonObject(value) ? value : null;
}

function text(value: ResultBoundaryValue, max = MAX_TEXT): string | null {
  if (!isStringValue(value)) return null;
  const cleaned = Array.from(value, (character) => {
    const codePoint = character.codePointAt(0) ?? 0;
    return codePoint < 32 || codePoint === 127 ? " " : character;
  }).join("").trim();
  return cleaned ? cleaned.slice(0, max) : null;
}

function nullableText(value: ResultBoundaryValue, max = MAX_TEXT): string | null {
  return text(value, max);
}

function numberOrNull(value: ResultBoundaryValue): number | null {
  return isNumberValue(value) && Number.isInteger(value) && value >= 0 ? value : null;
}

function integerOrUndefined(value: ResultBoundaryValue): number | undefined {
  return isNumberValue(value) && Number.isInteger(value) && value >= 0 ? value : undefined;
}

function safeHref(value: ResultBoundaryValue): string | null {
  const href = text(value, 2_048);
  if (!href) return null;
  try {
    const url = new URL(href);
    return url.protocol === "https:" ? href : null;
  } catch {
    return null;
  }
}

function parseEvidenceRefs(value: ResultBoundaryValue): CompanyOsResultEnvelope["authority"]["evidence_refs"] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const refs: CompanyOsResultEnvelope["authority"]["evidence_refs"] = [];
  for (const item of value) {
    const raw = record(item);
    if (!raw) continue;
    const id = text(raw.id ?? raw.ref, MAX_ID);
    if (!id) continue;
    const kind = text(raw.kind ?? raw.type, 96) ?? "evidence";
    const eventSeq = integerOrUndefined(raw.event_seq);
    const digest = text(raw.digest, 256);
    const key = `${kind}:${id}:${eventSeq ?? ""}:${digest ?? ""}`;
    if (seen.has(key)) continue;
    seen.add(key);
    const ref: CompanyOsResultEnvelope["authority"]["evidence_refs"][number] = {
      kind,
      id,
    };
    if (eventSeq !== undefined) ref.event_seq = eventSeq;
    if (digest) ref.digest = digest;
    refs.push(ref);
    if (refs.length >= MAX_EVIDENCE_REFS) break;
  }
  return refs;
}

function parseHighlights(value: ResultBoundaryValue): CompanyOsResultEnvelope["presentation"]["highlights"] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const raw = record(item);
    const label = text(raw?.label, 64);
    const valueText = text(raw?.value, 160);
    return label && valueText ? [{ label, value: valueText }] : [];
  }).slice(0, MAX_HIGHLIGHTS);
}

function parseLinks(value: ResultBoundaryValue): CompanyOsResultEnvelope["links"] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const raw = record(item);
    const rel = text(raw?.rel, 32);
    const label = text(raw?.label, 160);
    const href = safeHref(raw?.href);
    const linkRel = rel
      ? [...LINK_RELS].find((candidate) => candidate === rel)
      : undefined;
    if (!linkRel || !label || !href) return [];
    const id = text(raw?.id, MAX_ID);
    const link: CompanyOsResultEnvelope["links"][number] = {
      rel: linkRel,
      label,
      href,
    };
    if (id) link.id = id;
    return [link];
  }).slice(0, MAX_LINKS);
}

function outcomeState(value: ResultBoundaryValue): CompanyOsResultOutcomeState | null {
  if (!isStringValue(value)) return null;
  return [...OUTCOME_STATES].find((candidate) => candidate === value) ?? null;
}

function disposition(value: ResultBoundaryValue): CompanyOsResultEnvelope["governance"]["disposition"] {
  if (!isStringValue(value)) return "unsupported";
  return [...DISPOSITIONS].find((candidate) => candidate === value) ?? "unsupported";
}

function bool(value: ResultBoundaryValue, fallback = false): boolean {
  return isBooleanValue(value) ? value : fallback;
}

/** Normalize a boundary payload before it reaches React. React escapes strings, but the parser
 * still rejects unknown shapes and unsafe link protocols so the renderer stays a read-only view. */
export function normalizeCompanyOsResult(value: ResultBoundaryValue): CompanyOsResultEnvelope | null {
  const root = record(value);
  if (!root || root.schema !== COMPANY_OS_RESULT_SCHEMA) return null;
  const outcomeRaw = record(root.outcome);
  const presentationRaw = record(root.presentation);
  if (!outcomeRaw || !presentationRaw) return null;
  const authorityRaw = record(root.authority);
  if (!authorityRaw || authorityRaw.source !== "company_os") return null;
  const state = outcomeState(outcomeRaw.state);
  const title = text(presentationRaw.title, 160);
  const summary = text(presentationRaw.summary, MAX_TEXT) ?? "Company OS returned a bounded result.";
  const statusLabel = text(presentationRaw.status_label, 96);
  const kind = text(root.kind, 96);
  if (!state || !title || !statusLabel || !kind) return null;

  const subjectRaw = record(root.subject) ?? {};
  const governanceRaw = record(root.governance) ?? {};
  const boundsRaw = record(root.bounds) ?? {};
  const approvalRaw = record(governanceRaw.approval);
  const refusalRaw = record(governanceRaw.refusal);
  const data: JsonValue | null = root.data;

  const outcome: CompanyOsResultEnvelope["outcome"] = { state };
  const outcomeCode = text(outcomeRaw.code, 160);
  const outcomeMessage = text(outcomeRaw.message, MAX_TEXT);
  if (outcomeCode) outcome.code = outcomeCode;
  if (outcomeMessage) outcome.message = outcomeMessage;

  const subject: CompanyOsResultEnvelope["subject"] = {
    company_id: nullableText(subjectRaw.company_id, MAX_ID),
    type: text(subjectRaw.type, 96) ?? "company_os_result",
    task_id: nullableText(subjectRaw.task_id, MAX_ID),
    run_id: nullableText(subjectRaw.run_id, MAX_ID),
  };
  const subjectId = text(subjectRaw.id, MAX_ID);
  if (subjectId) subject.id = subjectId;

  const governance: CompanyOsResultEnvelope["governance"] = {
    disposition: disposition(governanceRaw.disposition),
    result_withheld: bool(governanceRaw.result_withheld),
  };
  if (approvalRaw && bool(approvalRaw.required)) {
    governance.approval = {
      required: true,
      reason: text(approvalRaw.reason, MAX_TEXT) ?? "Operator approval is required.",
    };
  }
  const refusalCode = text(refusalRaw?.reason_code, 160);
  const refusalMessage = text(refusalRaw?.message, MAX_TEXT);
  if (refusalCode && refusalMessage) {
    const refusal: NonNullable<CompanyOsResultEnvelope["governance"]["refusal"]> = {
      reason_code: refusalCode,
      message: refusalMessage,
    };
    const receiptRef = text(refusalRaw?.receipt_ref, MAX_ID);
    if (receiptRef) refusal.receipt_ref = receiptRef;
    governance.refusal = refusal;
  }

  return {
    schema: COMPANY_OS_RESULT_SCHEMA,
    kind,
    outcome,
    subject,
    presentation: {
      title,
      summary,
      status_label: statusLabel,
      highlights: parseHighlights(presentationRaw.highlights),
    },
    data,
    authority: {
      source: "company_os",
      payload_schema: nullableText(authorityRaw.payload_schema, 160),
      observed_at: nullableText(authorityRaw.observed_at, 96),
      snapshot: nullableText(authorityRaw.snapshot, 160),
      watermark: nullableText(authorityRaw.watermark, 160),
      evidence_refs: parseEvidenceRefs(authorityRaw.evidence_refs),
    },
    governance,
    bounds: {
      payload_bytes: numberOrNull(boundsRaw.payload_bytes),
      max_bytes: numberOrNull(boundsRaw.max_bytes),
      truncated: bool(boundsRaw.truncated),
      returned: numberOrNull(boundsRaw.returned),
      total: numberOrNull(boundsRaw.total),
      limit: numberOrNull(boundsRaw.limit),
      next_cursor: nullableText(boundsRaw.next_cursor, MAX_ID),
      omissions: Array.isArray(boundsRaw.omissions)
        ? boundsRaw.omissions.flatMap((item) => {
            const omission = text(item, MAX_TEXT);
            return omission ? [omission] : [];
          }).slice(0, 8)
        : [],
    },
    links: parseLinks(root.links),
  };
}

function parseJson(textValue: string): JsonValue | null {
  try {
    const parsed = JSON.parse(textValue);
    return isJsonValue(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

function balancedObject(textValue: string, start: number): string | null {
  if (textValue[start] !== "{") return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let index = start; index < textValue.length; index += 1) {
    const character = textValue[index];
    if (inString) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') inString = false;
      continue;
    }
    if (character === '"') inString = true;
    else if (character === "{") depth += 1;
    else if (character === "}") {
      depth -= 1;
      if (depth === 0) return textValue.slice(start, index + 1);
    }
  }
  return null;
}

function parseResultString(value: string): CompanyOsResultEnvelope | null {
  const trimmed = value.trim().slice(0, MAX_CANDIDATE_CHARS);
  const direct = normalizeCompanyOsResult(parseJson(trimmed));
  if (direct) return direct;

  const fenced = /```(?:json)?\s*([\s\S]*?)```/gi;
  let match: RegExpExecArray | null;
  while ((match = fenced.exec(trimmed)) !== null) {
    const parsed = normalizeCompanyOsResult(parseJson((match[1] ?? "").trim()));
    if (parsed) return parsed;
  }

  const marker = trimmed.indexOf(`"schema"`);
  if (marker < 0) return null;
  let start = trimmed.lastIndexOf("{", marker);
  let attempts = 0;
  while (start >= 0 && attempts < 96) {
    const candidate = balancedObject(trimmed, start);
    if (candidate) {
      const parsed = normalizeCompanyOsResult(parseJson(candidate));
      if (parsed) return parsed;
    }
    start = trimmed.lastIndexOf("{", start - 1);
    attempts += 1;
  }
  return null;
}

/** Find the canonical envelope in MCP JSON-RPC responses, runtime events, or assistant text. */
export function parseCompanyOsResult(value: ResultBoundaryValue, depth = 0, seen = new WeakSet<object>()): CompanyOsResultEnvelope | null {
  if (depth > 5 || value === undefined) return null;
  const direct = normalizeCompanyOsResult(value);
  if (direct) return direct;
  if (isStringValue(value)) return parseResultString(value);
  if (!isJsonObject(value) && !Array.isArray(value)) return null;
  if (seen.has(value)) return null;
  seen.add(value);

  const root = record(value);
  if (!root) return null;
  for (const key of ["structuredContent", "structured_content", "company_os_result", "result", "output", "payload", "data", "content", "message", "text"]) {
    if (!Object.prototype.hasOwnProperty.call(root, key)) continue;
    const found = parseCompanyOsResult(root[key] ?? null, depth + 1, seen);
    if (found) return found;
  }
  if (Array.isArray(value)) {
    for (const item of value.slice(0, 16)) {
      const found = parseCompanyOsResult(item ?? null, depth + 1, seen);
      if (found) return found;
    }
  }
  return null;
}

function nestedBoolean(root: JsonObject, paths: string[][]): boolean | null {
  for (const path of paths) {
    let current: JsonValue = root;
    for (const key of path) {
      const object = record(current);
      const next = object?.[key];
      if (next === undefined) {
        current = null;
        break;
      }
      current = next;
    }
    if (isBooleanValue(current)) return current;
  }
  return null;
}

export function companyOsResultVerification(result: CompanyOsResultEnvelope): CompanyOsResultVerification {
  const data = record(result.data);
  const explicit = data ? nestedBoolean(data, [["verified"], ["verification", "verified"], ["result", "verified"]]) : null;
  if (explicit === true) {
    return { state: "verified", label: "Verified", note: "Company OS explicitly marked this response verified." };
  }
  if (explicit === false) {
    return { state: "not_verified", label: "Not verified", note: "Company OS explicitly marked this response not verified." };
  }
  const highlight = result.presentation.highlights.find((item) => item.label.toLowerCase() === "verification")?.value.toLowerCase() ?? "";
  if (/not verified|unverified/.test(highlight)) {
    return { state: "not_verified", label: "Not verified", note: "Company OS explicitly marked this response not verified." };
  }
  if (/\bverified\b/.test(highlight)) {
    return { state: "verified", label: "Verified", note: "Company OS explicitly marked this response verified." };
  }
  return {
    state: "not_available",
    label: "Not available",
    note: "Verification was not part of this response; tool success is not proof of completion.",
  };
}

export function companyOsResultNextAction(result: CompanyOsResultEnvelope): string {
  if (result.governance.approval?.required || result.outcome.state === "approval_required") {
    return "Obtain explicit operator approval, then retry the governed action.";
  }
  if (result.outcome.state === "partial" && result.outcome.code === "preview_only") {
    return "Review the preview before authorizing any mutation.";
  }
  if (result.outcome.state === "partial") {
    return "Wait for a terminal state, then verify independently.";
  }
  if (result.outcome.state === "refused") {
    return "Review the refusal code and authoritative policy evidence before retrying.";
  }
  if (result.outcome.state === "failed") {
    return "Inspect the failure, then retry only when the cause and identity are clear.";
  }
  if (companyOsResultVerification(result).state === "not_verified") {
    return "Review the evidence and resolve verification before treating this as complete.";
  }
  if (companyOsResultVerification(result).state === "not_available") {
    return "Use the evidence references or a verification tool if completion matters.";
  }
  return "No additional action is implied by this response.";
}

export function companyOsResultJson(result: CompanyOsResultEnvelope): string {
  if (result.bounds.truncated || result.data === null) {
    return "Canonical payload omitted because it exceeded the structured result budget. Open the Console surface for the full bounded projection.";
  }
  try {
    return JSON.stringify(result.data, null, 2).slice(0, 24_000);
  } catch {
    return "Canonical payload could not be displayed.";
  }
}

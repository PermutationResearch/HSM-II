import { readJsonObject } from "./hsm-query-utils";
import { isJsonObject, isJsonString, type JsonValue } from "./json-value";

export type PendingToolApproval = {
  approval_request_id: string;
  approval_key: string;
  tool_key: string;
  input_digest: string;
  args: JsonValue;
  summary: string;
  task_id: string | null;
  run_id: string | null;
  expires_at: string | null;
  untrusted_input: boolean;
};

export type ToolDecision = "approve" | "reject";

function isProposal(value: JsonValue): value is PendingToolApproval {
  return (
    isJsonObject(value) &&
    isJsonString(value.approval_request_id) &&
    value.approval_request_id.length > 0 &&
    isJsonString(value.approval_key) &&
    /^approval:v1:[0-9a-f]{64}$/.test(value.approval_key) &&
    isJsonString(value.tool_key) &&
    value.tool_key.length > 0 &&
    isJsonString(value.input_digest) &&
    /^sha256:[0-9a-f]{64}$/.test(value.input_digest) &&
    value.args !== undefined &&
    isJsonString(value.summary) &&
    (value.task_id === null || isJsonString(value.task_id)) &&
    (value.run_id === null || isJsonString(value.run_id)) &&
    (value.expires_at === null ||
      (isJsonString(value.expires_at) && Number.isFinite(Date.parse(value.expires_at)))) &&
    typeof value.untrusted_input === "boolean"
  );
}

function approvalsUrl(companyId: string) {
  return `/api/company/companies/${encodeURIComponent(companyId)}/tool-call-approvals`;
}

function requireAccess(response: Response) {
  if (response.status === 401 || response.status === 403) {
    throw new Error("Sign in as a company owner or admin to review tool requests.");
  }
}

export async function loadPendingToolApprovals(
  companyId: string,
  signal?: AbortSignal,
): Promise<PendingToolApproval[]> {
  const response = await fetch(`${approvalsUrl(companyId)}/pending`, {
    credentials: "same-origin",
    cache: "no-store",
    signal,
  });
  requireAccess(response);
  if (!response.ok) throw new Error(`Could not load pending tool requests (${response.status}).`);
  const { company_id, requests } = await readJsonObject(response);
  if (company_id !== companyId) throw new Error("Could not verify the company for these requests.");
  if (!Array.isArray(requests) || !requests.every(isProposal)) {
    throw new Error("Tool request data is incomplete. Refresh before deciding.");
  }
  return requests;
}

export function isToolRequestExpired(request: PendingToolApproval) {
  return request.expires_at !== null && Date.parse(request.expires_at) <= Date.now();
}

export async function decideToolApproval(
  companyId: string,
  request: PendingToolApproval,
  decision: ToolDecision,
) {
  if (isToolRequestExpired(request)) throw new Error("This tool request has expired.");
  const { approval_request_id, approval_key } = request;
  const response = await fetch(`${approvalsUrl(companyId)}/decision`, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ approval_request_id, approval_key, decision }),
  });
  requireAccess(response);
  if (response.status === 404 || response.status === 409) {
    throw new Error("This request is no longer pending. Review the updated list.");
  }
  if (!response.ok)
    throw new Error(
      `Decision unconfirmed (${response.status}). Check the request before trying again.`,
    );
  const receipt = await readJsonObject(response);
  const status = decision === "approve" ? "approved" : "rejected";
  if (
    receipt.approval_request_id !== approval_request_id ||
    receipt.approval_key !== approval_key ||
    receipt.status !== status ||
    receipt.one_shot !== true ||
    !isJsonString(receipt.receipt_event_id) ||
    !receipt.receipt_event_id.trim()
  ) {
    throw new Error("No matching decision receipt. Check the request before trying again.");
  }
  return { receiptId: receipt.receipt_event_id, status };
}

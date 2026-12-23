import { companyOsUrl } from "@/app/lib/company-api-url";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

export const COMPANY_CONTROL_V2_SCHEMA = "company_os.control.v2";

export type CompanyControlActionOffer = {
  offer_token: string;
  binding: {
    company_id: string;
    work_id: string;
    run_id?: string;
    operation_id?: string;
    operation: string;
  };
  expires_at: string;
  input: { input_type: string };
};

export type CompanyOperatingContext = {
  schema: string;
  request_id: string;
  company_id: string;
  allowed_action_offers: CompanyControlActionOffer[];
  result: {
    result_type: "operating_context";
    data: {
      work_id: string;
      run_id?: string;
      lifecycle: string;
      external_transition: string;
    };
  };
};

export type CompanyControlCommandResult = {
  schema: string;
  command_id: string;
  company_id: string;
  work_id: string;
  run_id?: string;
  status: string;
  effect: string;
  receipt_id?: string;
  operation_id?: string;
};

function object(value: JsonValue | null): JsonObject {
  return isRecordValue(value) ? value : {};
}

async function controlJson<T>(response: Response, label: string): Promise<T> {
  const body = object(await response.json().catch(() => ({})));
  if (!response.ok) {
    const message = isStringValue(body.error) ? body.error : `${label} failed (${response.status})`;
    throw new Error(message);
  }
  if (body.schema !== COMPANY_CONTROL_V2_SCHEMA) {
    throw new Error(`${label} returned an invalid control-plane schema`);
  }
  // SAFETY: each caller supplies the named response contract after this shared schema check.
  return body as T;
}

export async function queryOperatingContext(
  apiBase: string,
  companyId: string,
  taskId: string,
): Promise<CompanyOperatingContext> {
  const response = await fetch(companyOsUrl(apiBase, "/api/company/control/v2/query"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      schema: COMPANY_CONTROL_V2_SCHEMA,
      request_id: crypto.randomUUID(),
      company_id: companyId,
      query: { operation: "get_operating_context", work_id: taskId },
    }),
  });
  const result = await controlJson<CompanyOperatingContext>(response, "Operating-context query");
  if (
    result.company_id !== companyId ||
    result.result?.result_type !== "operating_context" ||
    result.result.data.work_id !== taskId
  ) {
    throw new Error("Operating-context query returned a mismatched task binding");
  }
  return result;
}

export async function claimWork(
  apiBase: string,
  companyId: string,
  taskId: string,
  idempotencyKey: string,
  offer: CompanyControlActionOffer,
  selectionDecisionId?: string,
): Promise<CompanyControlCommandResult> {
  if (
    offer.binding.company_id !== companyId ||
    offer.binding.work_id !== taskId ||
    offer.binding.operation !== "claim_work"
  ) {
    throw new Error("Claim offer does not match this Company OS task");
  }
  if (Date.parse(offer.expires_at) <= Date.now()) {
    throw new Error("Claim offer expired; request a fresh operating context");
  }
  const response = await fetch(companyOsUrl(apiBase, "/api/company/control/v2/command"), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      schema: COMPANY_CONTROL_V2_SCHEMA,
      command_id: crypto.randomUUID(),
      company_id: companyId,
      work_id: taskId,
      run_id: offer.binding.run_id,
      idempotency_key: idempotencyKey,
      offer_token: offer.offer_token,
      command: { operation: "claim_work", selection_decision_id: selectionDecisionId },
    }),
  });
  const result = await controlJson<CompanyControlCommandResult>(response, "Claim command");
  if (result.company_id !== companyId || result.work_id !== taskId) {
    throw new Error("Claim command returned a mismatched task binding");
  }
  return result;
}

import { randomUUID } from "node:crypto";
import { readFileSync, statSync } from "node:fs";
import { ApprovalRequiredError, CompanyOsMcpClient, type JsonObject } from "./client.js";

type ApplicationToken = JsonObject & {
  companyId: string;
  extensionId: string;
  extensionVersion: string;
};

export type ApplicationParams = {
  company_id?: string;
  namespace: string;
  application_id: string;
  expected_version?: number | null;
  action: JsonObject;
  confirm?: boolean;
  approval_id?: string;
};

function configuredToken(): ApplicationToken {
  const path = process.env.HSM_COMPANY_OS_APPLICATION_TOKEN_FILE;
  if (!path) throw new Error("Application kernel requires a host-configured HSM_COMPANY_OS_APPLICATION_TOKEN_FILE; do not ask the model to supply token material.");
  if (statSync(path).size > 32 * 1024) throw new Error("Application token file exceeds 32 KiB");
  let token: unknown;
  try { token = JSON.parse(readFileSync(path, "utf8")); }
  catch { throw new Error("Application token file is not valid JSON"); }
  if (!token || typeof token !== "object" || Array.isArray(token)) throw new Error("Application token file must contain an object");
  const value = token as ApplicationToken;
  if (typeof value.companyId !== "string" || typeof value.extensionId !== "string" || typeof value.extensionVersion !== "string") {
    throw new Error("Application token file is missing scoped identity");
  }
  return value;
}

/** Token authority stays out of model arguments and tool results. The API
 * rechecks the exact token, run, tenant, extension, grants and CAS version. */
export async function applicationOperation(client: CompanyOsMcpClient, params: ApplicationParams,
  readToken: () => ApplicationToken = configuredToken): Promise<unknown> {
  const companyId = client.requireCompanyId(params.company_id);
  const token = readToken();
  if (token.companyId !== companyId) throw new Error("Application token is bound to another company");
  const boundRun = process.env.COMPANY_OS_BROKER_RUN_ID;
  if (boundRun && token.runId !== boundRun) throw new Error("Application token is bound to another run");
  const path = `/api/company/companies/${encodeURIComponent(companyId)}/extensions/applications`;
  if (params.action.action === "inspect") {
    return client.get(path, { principalCompanyId: companyId,
      query: { namespace: params.namespace, applicationId: params.application_id },
      headers: { "x-hsm-extension-capability-token": Buffer.from(JSON.stringify(token)).toString("base64") } });
  }
  if (params.action.action !== "preview" && client.approvalMode === "strict" && params.confirm !== true) throw new ApprovalRequiredError("application operation");
  if (params.action.action !== "preview" && client.approvalMode === "bound") {
    // confirm=true asks a person to approve this exact operation on the host.
    if (params.confirm !== true) throw new ApprovalRequiredError("application operation");
    client.requestHostAdmission("application operation");
  }
  const input: JsonObject = { operation: "application", namespace: params.namespace,
    applicationId: params.application_id, expectedVersion: params.expected_version ?? null, action: params.action };
  if (Buffer.byteLength(JSON.stringify(input)) > 192 * 1024) throw new Error("Application request exceeds 192 KiB");
  return client.post(path, {
    invocationId: randomUUID(), token, input,
  }, { principalCompanyId: companyId });
}

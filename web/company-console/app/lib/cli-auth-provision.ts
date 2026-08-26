import { randomUUID } from "node:crypto";

import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import type { CliGrant, CliScope } from "@/app/lib/cli-auth-broker";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

function record(value: JsonValue | undefined, label: string): JsonObject {
  if (!isRecordValue(value)) throw new Error(`Company OS returned invalid ${label}`);
  return value;
}

function text(value: JsonObject, key: string, label: string): string {
  const field = value[key];
  if (!isStringValue(field) || !field.trim()) throw new Error(`Company OS ${label} is missing ${key}`);
  return field;
}

async function upstream(principalToken: string, companyId: string, path: string, init: RequestInit = {}): Promise<JsonObject> {
  const headers = new Headers(init.headers);
  if (!headers.has("content-type")) headers.set("content-type", "application/json");
  const response = await withCompanyOsPrincipal(
    principalToken,
    () => companyOsServerFetch(`${UPSTREAM}${path}`, {
      ...init,
      headers,
      cache: "no-store",
      signal: AbortSignal.timeout(15_000),
    }),
    companyId,
  );
  const value: JsonValue = await response.json().catch(() => null);
  if (!response.ok) {
    const body = record(value, "CLI provisioning error");
    throw new Error(isStringValue(body.error) ? body.error : `Company OS provisioning failed: HTTP ${response.status}`);
  }
  return record(value, "CLI provisioning response");
}

export async function provisionCliGrant(input: {
  companyId: string;
  principalToken: string;
  scopes: CliScope[];
}): Promise<CliGrant> {
  const companyId = input.companyId.toLowerCase();
  const session = await upstream(
    input.principalToken,
    companyId,
    `/api/company/companies/${encodeURIComponent(companyId)}/work-packages/principal-session`,
  );
  const actor = text(session, "principal", "principal session");
  const agentName = `companyos-cli-${randomUUID().replaceAll("-", "").slice(0, 20)}`;
  const created = await upstream(
    input.principalToken,
    companyId,
    `/api/company/companies/${encodeURIComponent(companyId)}/agents`,
    {
      method: "POST",
      body: JSON.stringify({
        name: agentName,
        role: "worker",
        title: "Company OS CLI session",
        capabilities: "companyos_cli",
        adapter_type: "companyos-cli",
        adapter_config: { ephemeral_session: true },
      }),
    },
  );
  const agent = record(created.agent, "CLI agent");
  const agentId = text(agent, "id", "CLI agent");

  for (const scope of input.scopes) {
    await upstream(
      input.principalToken,
      companyId,
      `/api/company/companies/${encodeURIComponent(companyId)}/work-packages/delegations`,
      {
        method: "POST",
        body: JSON.stringify({
          grantor: actor,
          grantee: agentName,
          action_scope: scope,
          expires_in_hours: 24 * 90,
          actor,
        }),
      },
    );
  }

  const issue = async (hours: number) => upstream(
    input.principalToken,
    companyId,
    `/api/company/companies/${encodeURIComponent(companyId)}/work-packages/principal-tokens`,
    { method: "POST", body: JSON.stringify({ principal: agentName, expires_in_hours: hours, actor }) },
  );
  const access = await issue(1);
  const refresh = await issue(24 * 90);
  const companyResponse = await upstream(input.principalToken, companyId, `/api/company/companies/${encodeURIComponent(companyId)}`);
  const company = record(companyResponse.company, "company");

  return {
    access_token: text(access, "token", "access credential"),
    refresh_token: text(refresh, "token", "refresh credential"),
    refresh_expires_at: text(refresh, "expires_at", "refresh credential"),
    session_id: agentId,
    company_id: companyId,
    company_slug: text(company, "slug", "company"),
    principal: agentName,
    scopes: input.scopes,
  };
}

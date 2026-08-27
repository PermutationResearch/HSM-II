import { randomUUID } from "node:crypto";
import { chmod, lstat, mkdir, rename, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

import { ApprovalRequiredError, CompanyOsMcpClient, type JsonObject } from "./client.js";
import type { CompanyOsHost } from "./integration.js";
import { activeCompanyAuthHome, persistActiveCompanyBinding } from "./active-company-binding.js";

export const HOST_DELEGATED_SCOPES = [
  "company_os:tasks",
  "company_os:memory",
  "company_os:customers",
  "company_os:connectors",
  "company_os:tools",
  "company_os:workspace_files",
  "company_os:validation",
  "work_packages:workflow",
] as const;

export type PassportCommissionInput = {
  host: CompanyOsHost;
  session_id: string;
  session_version: number;
  draft: JsonObject;
  slug?: string;
  display_name?: string;
  confirm?: boolean;
};

export async function startPassport(client: CompanyOsMcpClient, session: JsonObject = {}): Promise<unknown> {
  return client.post("/api/company/passports", { session });
}

export async function getPassport(client: CompanyOsMcpClient, sessionId: string): Promise<unknown> {
  return client.get(`/api/company/passports/${encodeURIComponent(sessionId)}`);
}

export async function listPassportIndustryPacks(client: CompanyOsMcpClient): Promise<unknown> {
  return client.get("/api/company/passports/industry-packs");
}

export async function answerPassport(
  client: CompanyOsMcpClient,
  input: { session_id: string; version: number; session: JsonObject },
): Promise<unknown> {
  return client.patch(`/api/company/passports/${encodeURIComponent(input.session_id)}`, {
    version: input.version,
    session: input.session,
  });
}

export async function preparePassportDraft(
  client: CompanyOsMcpClient,
  input: {
    session_id: string;
    session_version: number;
    transcript: string;
    vertical_template?: string;
    pack_contract_id?: string;
    company_name?: string;
  },
): Promise<unknown> {
  return client.post("/api/company/onboarding/draft", {
    transcript: input.transcript,
    vertical_template: input.vertical_template,
    pack_contract_id: input.pack_contract_id,
    company_name: input.company_name,
    session_id: input.session_id,
    session_version: input.session_version,
  });
}

export async function commissionPreparedPassportForHost(
  client: CompanyOsMcpClient,
  input: {
    host: CompanyOsHost;
    session_id: string;
    session_version: number;
    slug?: string;
    display_name?: string;
    confirm?: boolean;
  },
  options: CommissionOptions = {},
): Promise<Awaited<ReturnType<typeof commissionPassportForHost>>> {
  if (!input.confirm) throw new ApprovalRequiredError("commissioning a Company Passport");
  const passport = record(
    await client.get(`/api/company/passports/${encodeURIComponent(input.session_id)}`),
    "Passport",
  );
  if (passport.version !== input.session_version) {
    throw new Error("Passport version changed; review the current server copy before commissioning");
  }
  const session = record(passport.session, "Passport session");
  const draft = record(session.draft, "reviewed Passport draft") as JsonObject;
  return commissionPassportForHost(
    client,
    {
      host: input.host,
      session_id: input.session_id,
      session_version: input.session_version,
      draft,
      slug: input.slug,
      display_name: input.display_name,
      confirm: true,
    },
    options,
  );
}

type CommissionOptions = {
  authDir?: string;
  makeAuthorizedClient?: (principalToken: string, companyId: string) => CompanyOsMcpClient;
};

type RecordValue = Record<string, unknown>;

function record(value: unknown, label: string): RecordValue {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`Company OS returned an invalid ${label} response`);
  }
  return value as RecordValue;
}

function requiredString(value: unknown, label: string): string {
  if (typeof value !== "string" || value.trim() === "") {
    throw new Error(`Company OS ${label} response is missing required authority metadata`);
  }
  return value;
}

async function writePrivateJson(path: string, value: RecordValue): Promise<void> {
  await mkdir(resolve(path, ".."), { recursive: true, mode: 0o700 });
  try {
    const existing = await lstat(path);
    if (!existing.isFile() || existing.isSymbolicLink()) {
      throw new Error(`refusing unsafe Company OS credential path: ${path}`);
    }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  const temporary = `${path}.tmp.${process.pid}.${randomUUID()}`;
  await writeFile(temporary, `${JSON.stringify(value, null, 2)}\n`, {
    encoding: "utf8",
    flag: "wx",
    mode: 0o600,
  });
  await chmod(temporary, 0o600);
  await rename(temporary, path);
}

function defaultAuthDir(): string {
  return activeCompanyAuthHome(process.env);
}

export async function commissionPassportForHost(
  client: CompanyOsMcpClient,
  input: PassportCommissionInput,
  options: CommissionOptions = {},
): Promise<{
  commissioned: true;
  company_id: string;
  company_slug: string;
  host: CompanyOsHost;
  host_principal: string;
  delegated_scopes: readonly string[];
  commissioning_receipt_hash: string;
  owner_binding_path: string;
  host_binding_path: string;
}> {
  if (!input.confirm) throw new ApprovalRequiredError("commissioning a Company Passport");

  const applied = record(
    await client.post("/api/company/onboarding/apply", {
      draft: input.draft,
      slug: input.slug,
      display_name: input.display_name,
      session_id: input.session_id,
      session_version: input.session_version,
    }),
    "Passport commissioning",
  );
  const companyId = requiredString(applied.company_id, "Passport commissioning");
  const companySlug = requiredString(applied.slug, "Passport commissioning");
  const receiptHash = requiredString(applied.commissioning_receipt_hash, "Passport commissioning");
  const bootstrap = record(applied.bootstrap, "Passport bootstrap");
  const governance = record(bootstrap.governance, "Passport owner bootstrap");
  const ownerSecret = requiredString(governance.principal_token, "Passport owner bootstrap");
  const ownerCredentialId = requiredString(governance.token_id, "Passport owner bootstrap");
  const ownerExpiresAt = requiredString(governance.expires_at, "Passport owner bootstrap");

  const authDir = resolve(options.authDir ?? defaultAuthDir());
  const ownerBindingPath = join(authDir, "company-os-owner.binding.json");
  const hostBindingPath = join(authDir, "company-os-host.binding.json");
  await writePrivateJson(ownerBindingPath, {
    schema: "hsm.company_os.owner_binding.v1",
    company_id: companyId,
    principal: "owner",
    principal_token: ownerSecret,
    credential_id: ownerCredentialId,
    expires_at: ownerExpiresAt,
  });

  const ownerClient = options.makeAuthorizedClient
    ? options.makeAuthorizedClient(ownerSecret, companyId)
    : new CompanyOsMcpClient({
        apiBase: client.apiBase,
        bearerToken: client.bearerToken,
        principalToken: ownerSecret,
        principalCompanyId: companyId,
        actor: "owner",
      });
  const hostPrincipal = input.host === "claude" ? "claude-code-host" : "codex-host";
  const adapterType = input.host === "claude" ? "claude-code" : "codex";
  await ownerClient.post(
    `/api/company/companies/${encodeURIComponent(companyId)}/agents`,
    {
      name: hostPrincipal,
      role: "worker",
      title: `${input.host === "claude" ? "Claude Code" : "Codex"} companion host`,
      capabilities: "company_os_mcp",
      adapter_type: adapterType,
      adapter_config: { company_os: { transport: "stdio", managed: true } },
    },
    { principalCompanyId: companyId },
  );

  for (const scope of HOST_DELEGATED_SCOPES) {
    await ownerClient.post(
      `/api/company/companies/${encodeURIComponent(companyId)}/work-packages/delegations`,
      {
        grantor: "owner",
        grantee: hostPrincipal,
        action_scope: scope,
        expires_in_hours: 720,
        actor: "owner",
      },
      { principalCompanyId: companyId },
    );
  }

  const issued = record(
    await ownerClient.post(
      `/api/company/companies/${encodeURIComponent(companyId)}/work-packages/principal-tokens`,
      { principal: hostPrincipal, expires_in_hours: 720, actor: "owner" },
      { principalCompanyId: companyId },
    ),
    "host credential issuance",
  );
  const hostSecret = requiredString(issued.token, "host credential issuance");
  const hostCredentialId = requiredString(issued.token_id, "host credential issuance");
  const hostExpiresAt = requiredString(issued.expires_at, "host credential issuance");
  await writePrivateJson(hostBindingPath, {
    schema: "hsm.company_os.host_binding.v1",
    company_id: companyId,
    host: input.host,
    principal: hostPrincipal,
    principal_token: hostSecret,
    credential_id: hostCredentialId,
    expires_at: hostExpiresAt,
    delegated_scopes: HOST_DELEGATED_SCOPES,
  });
  await persistActiveCompanyBinding(companyId, hostSecret, {
    ...process.env,
    HSM_COMPANY_OS_AUTH_HOME: authDir,
  });

  return {
    commissioned: true,
    company_id: companyId,
    company_slug: companySlug,
    host: input.host,
    host_principal: hostPrincipal,
    delegated_scopes: HOST_DELEGATED_SCOPES,
    commissioning_receipt_hash: receiptHash,
    owner_binding_path: ownerBindingPath,
    host_binding_path: hostBindingPath,
  };
}

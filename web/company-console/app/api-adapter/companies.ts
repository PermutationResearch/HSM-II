import { api } from "./client";
import type { Company } from "./types";
import type { HsmCompanyRow } from "../lib/hsm-api-types";
import type { JsonObject, JsonValue } from "../lib/json-value";

export type CompanyBootstrap = {
  ownerPrincipal: string;
  principalToken: string;
  tokenId?: string;
  expiresAt?: string | null;
};

export type CreatedCompany = { company: Company; bootstrap?: CompanyBootstrap };
export type CompanyExport = JsonObject;
export type CompanyImportResult = JsonObject;

function mapCompany(raw: HsmCompanyRow): Company {
  return {
    id: raw.id,
    slug: raw.slug,
    name: raw.display_name,
    status: "active",
    createdAt: raw.created_at,
    hsmiiHome: raw.hsmii_home,
    issueKeyPrefix: raw.issue_key_prefix,
  };
}

export async function listCompanies(): Promise<Company[]> {
  const data = await api.get<{ companies: HsmCompanyRow[] }>("/api/company/companies");
  return data.companies.map(mapCompany);
}

export async function createCompany(input: { slug: string; name: string; hsmiiHome?: string }): Promise<CreatedCompany> {
  const data = await api.post<{
    company: HsmCompanyRow;
    bootstrap?: { governance?: { owner_principal?: string; principal_token?: string; token_id?: string; expires_at?: string | null } };
  }>("/api/company/companies", {
    slug: input.slug,
    display_name: input.name,
    hsmii_home: input.hsmiiHome,
  });
  const governance = data.bootstrap?.governance;
  return {
    company: mapCompany(data.company),
    bootstrap: governance?.principal_token ? {
      ownerPrincipal: governance.owner_principal ?? "owner",
      principalToken: governance.principal_token,
      tokenId: governance.token_id,
      expiresAt: governance.expires_at,
    } : undefined,
  };
}

export async function exportCompany(companyId: string): Promise<CompanyExport> {
  return api.get<CompanyExport>(`/api/company/companies/${companyId}/export`);
}

export async function importCompany(data: JsonValue): Promise<CompanyImportResult> {
  return api.post<CompanyImportResult, JsonValue>("/api/company/import", data);
}

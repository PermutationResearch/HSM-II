export type DesktopMcpEnvironment = Record<string, string | undefined>;

export type DesktopMcpConfig = {
  apiBase: string;
  bearerToken: string;
  companyId: string;
  principalCompanyId: string;
  principalToken: string;
  runId: string;
  runGrant: string;
  runGrantSignature: string;
  adapterId: string;
  adapterGeneration: number;
};

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

function required(env: DesktopMcpEnvironment, key: string, max = 65_536): string {
  const value = env[key]?.trim();
  if (!value || value.length > max || value.includes("\0")) {
    throw new Error(`${key} is required and must be bounded`);
  }
  return value;
}

function requiredUuid(env: DesktopMcpEnvironment, key: string): string {
  const value = required(env, key, 36);
  if (!UUID.test(value)) throw new Error(`${key} must be a UUID`);
  return value.toLowerCase();
}

function apiOrigin(env: DesktopMcpEnvironment): string {
  const raw = required(env, "HSM_COMPANY_DESKTOP_API_BASE", 2048);
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new Error("HSM_COMPANY_DESKTOP_API_BASE must be an absolute HTTP(S) origin");
  }
  if (
    !["http:", "https:"].includes(url.protocol)
    || url.username !== ""
    || url.password !== ""
    || url.pathname !== "/"
    || url.search !== ""
    || url.hash !== ""
  ) {
    throw new Error("HSM_COMPANY_DESKTOP_API_BASE must be an HTTP(S) origin without credentials, path, query, or fragment");
  }
  return url.origin;
}

export function resolveDesktopMcpConfig(
  env: DesktopMcpEnvironment = process.env,
): DesktopMcpConfig {
  const companyId = requiredUuid(env, "HSM_COMPANY_ID");
  const principalCompanyId = requiredUuid(env, "HSM_COMPANY_PRINCIPAL_COMPANY_ID");
  if (principalCompanyId !== companyId) {
    throw new Error("principal company binding does not match HSM_COMPANY_ID");
  }
  if (required(env, "HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY", 1) !== "1") {
    throw new Error("HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY must be exactly 1");
  }
  const adapterId = requiredUuid(env, "HSM_COMPANY_DESKTOP_ADAPTER_ID");
  const rawGeneration = required(env, "HSM_COMPANY_DESKTOP_ADAPTER_GENERATION", 20);
  const adapterGeneration = Number(rawGeneration);
  if (!Number.isSafeInteger(adapterGeneration) || adapterGeneration < 1) {
    throw new Error("HSM_COMPANY_DESKTOP_ADAPTER_GENERATION must be a positive safe integer");
  }

  return {
    apiBase: apiOrigin(env),
    bearerToken: required(env, "HSM_COMPANY_API_BEARER_TOKEN"),
    companyId,
    principalCompanyId,
    principalToken: required(env, "HSM_COMPANY_PRINCIPAL_TOKEN"),
    runId: requiredUuid(env, "HSM_COMPANY_DESKTOP_RUN_ID"),
    runGrant: required(env, "HSM_COMPANY_DESKTOP_RUN_GRANT"),
    runGrantSignature: required(env, "HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE", 1024),
    adapterId,
    adapterGeneration,
  };
}

/** Host bootstrap may discover only the adapter identity, never run authority. */
export function resolveDesktopHostBinding(env: DesktopMcpEnvironment = process.env) {
  const companyId = requiredUuid(env, "HSM_COMPANY_ID");
  const principalCompanyId = requiredUuid(env, "HSM_COMPANY_PRINCIPAL_COMPANY_ID");
  if (companyId !== principalCompanyId) throw new Error("principal company binding does not match HSM_COMPANY_ID");
  return {
    apiBase: apiOrigin(env),
    companyId,
    principalCompanyId,
    bearerToken: required(env, "HSM_COMPANY_API_BEARER_TOKEN"),
    principalToken: required(env, "HSM_COMPANY_PRINCIPAL_TOKEN"),
    runId: requiredUuid(env, "HSM_COMPANY_DESKTOP_RUN_ID"),
    runGrant: required(env, "HSM_COMPANY_DESKTOP_RUN_GRANT"),
    runGrantSignature: required(env, "HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE", 1024),
  };
}

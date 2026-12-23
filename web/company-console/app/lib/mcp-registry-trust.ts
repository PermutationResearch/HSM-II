import { companyOsUrl } from "./company-api-url";
import { getErrorMessage, readJsonObject } from "./hsm-query-utils";
import { isStringValue, type JsonObject, type JsonValue } from "./json-value";
import { asArray, asObject } from "./runtime-contract";

/**
 * A company-registered MCP server as `GET .../connectors/registry` reports it.
 * Trust is a person's review of exactly this launch descriptor: the server
 * refuses the registrant and model-driven principals, and trusts only the
 * `source_digest` the person saw.
 */
export type RegistryConnector = {
  key: string;
  label: string;
  transport: string;
  command: string | null;
  args: string[];
  endpointUrl: string | null;
  envRefs: string[];
  createdBy: string;
  trustState: string;
  trustedBy: string | null;
  trustedAt: string | null;
  sourceDigest: string;
};

export type TrustResult =
  | { ok: true; connector: RegistryConnector }
  | { ok: false; status: number; message: string };

type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

function text(value: JsonValue | undefined): string | null {
  return isStringValue(value) && value.trim() ? value : null;
}

function strings(value: JsonValue | undefined): string[] {
  return asArray(value).filter(isStringValue);
}

function parseConnector(row: JsonObject | null): RegistryConnector | null {
  if (!row || row.builtin === true) return null;
  const key = text(row.key);
  const sourceDigest = text(row.source_digest);
  if (!key || !sourceDigest) return null;
  return {
    key,
    label: text(row.label) ?? key,
    transport: text(row.transport) ?? "http",
    command: text(row.command),
    args: strings(row.args),
    endpointUrl: text(row.endpoint_url),
    envRefs: strings(row.env_refs),
    createdBy: text(row.created_by) ?? "unknown",
    trustState: text(row.trust_state) ?? "untrusted",
    trustedBy: text(row.trusted_by),
    trustedAt: text(row.trusted_at),
    sourceDigest,
  };
}

/** Company-registered rows only; platform built-ins have no trust step. */
export function parseRegistryConnectors(body: JsonObject): RegistryConnector[] {
  return asArray(body.connectors).flatMap((raw) => {
    const connector = parseConnector(asObject(raw));
    return connector ? [connector] : [];
  });
}

/** What trusting lets this connector do on the host, as one line. */
export function launchLine(connector: RegistryConnector): string {
  if (connector.transport === "stdio") {
    return [connector.command ?? "(no command)", ...connector.args].join(" ");
  }
  return connector.endpointUrl ?? "(no endpoint)";
}

export function registryUrl(apiBase: string, companyId: string): string {
  return companyOsUrl(apiBase, `/api/company/companies/${companyId}/connectors/registry`);
}

export async function fetchRegistryConnectors(
  fetchImpl: FetchLike,
  apiBase: string,
  companyId: string,
): Promise<RegistryConnector[]> {
  const response = await fetchImpl(registryUrl(apiBase, companyId));
  const body = await readJsonObject(response);
  if (!response.ok) throw new Error(getErrorMessage(body, `MCP registry ${response.status}`));
  return parseRegistryConnectors(body);
}

/**
 * Trust exactly the digest the person reviewed. Refusals come back with the
 * server's own words, since they say what to do next (another person must
 * trust it, or the source changed and needs a fresh review).
 */
export async function trustRegistryConnector(
  fetchImpl: FetchLike,
  apiBase: string,
  companyId: string,
  connector: Pick<RegistryConnector, "key" | "sourceDigest">,
): Promise<TrustResult> {
  const response = await fetchImpl(
    `${registryUrl(apiBase, companyId)}/${encodeURIComponent(connector.key)}/trust`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ source_digest: connector.sourceDigest }),
    },
  );
  const body = await readJsonObject(response);
  if (!response.ok) {
    return { ok: false, status: response.status, message: getErrorMessage(body, `Trust failed (HTTP ${response.status})`) };
  }
  const trusted = parseConnector(asObject(body.connector));
  if (!trusted) {
    return { ok: false, status: response.status, message: "Trust returned no connector; refresh and check its state." };
  }
  return { ok: true, connector: trusted };
}

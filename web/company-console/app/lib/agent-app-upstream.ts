import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import type { JsonObject } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

/**
 * Call the host's agent-app OAuth routes with only the Company API transport
 * bearer: these public endpoints never run inside a principal session.
 */
export function agentAppUpstream(path: "client-metadata" | "token" | "revoke", body: JsonObject): Promise<Response> {
  return companyOsServerFetch(`${UPSTREAM}/api/company/agent-app-auth/${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
    cache: "no-store",
    signal: AbortSignal.timeout(15_000),
  });
}

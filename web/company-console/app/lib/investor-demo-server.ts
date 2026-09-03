import "server-only";

import { isJsonObject, type JsonObject, type JsonValue } from "@/app/lib/json-value";

const COMPANY_OS_UPSTREAM = (
  process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847"
).replace(/\/+$/, "");
const MAX_RESPONSE_BYTES = 512 * 1024;

export type InvestorDemoFetchOptions = {
  sessionToken?: string;
  adminToken?: string;
};

/**
 * Server-only bridge for the isolated investor-demo API.
 *
 * The transport bearer and demo administrator secret are attached here and
 * are never exposed to browser JavaScript. This helper refuses every path
 * outside the dedicated investor-demo route family.
 */
export async function investorDemoFetch(
  path: string,
  init: RequestInit = {},
  options: InvestorDemoFetchOptions = {},
): Promise<Response> {
  if (!path.startsWith("/api/investor-demo/")) {
    throw new Error("Investor demo path is outside the isolated API");
  }

  const headers = new Headers(init.headers);
  headers.delete("authorization");
  headers.delete("cookie");
  headers.delete("x-company-os-demo-admin-token");
  headers.delete("x-company-os-demo-session");
  const bearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ??
    process.env.HSM_COMPANY_API_TOKEN ??
    ""
  ).trim();
  if (bearer) headers.set("authorization", "Bearer " + bearer);
  if (options.adminToken) {
    headers.set("x-company-os-demo-admin-token", options.adminToken);
  }
  if (options.sessionToken) {
    headers.set("x-company-os-demo-session", options.sessionToken);
  }
  headers.set("accept", "application/json");

  return fetch(COMPANY_OS_UPSTREAM + path, {
    ...init,
    headers,
    cache: "no-store",
    redirect: "error",
    signal: init.signal ?? AbortSignal.timeout(15_000),
  });
}

export async function readInvestorDemoJson(response: Response): Promise<JsonObject> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > MAX_RESPONSE_BYTES) {
    throw new Error("Investor demo response was too large");
  }
  const raw = await response.text();
  if (Buffer.byteLength(raw, "utf8") > MAX_RESPONSE_BYTES) {
    throw new Error("Investor demo response was too large");
  }
  if (!raw) return {};
  try {
    const parsed: JsonValue = JSON.parse(raw);
    return isJsonObject(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

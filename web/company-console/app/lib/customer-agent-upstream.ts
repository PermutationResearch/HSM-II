import type { NextRequest } from "next/server";

import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { issuerOrigin } from "@/app/lib/customer-agent-oauth";
import { isRecordValue, type JsonValue } from "@/app/lib/json-value";
import type { OAuthParams } from "@/app/lib/customer-agent-oauth";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const MAX_BODY_BYTES = 16 * 1024;

/** A JSON request body; `undefined` fields are omitted on serialization. */
export type UpstreamBody = Readonly<Record<string, JsonValue | undefined>>;

export const NO_STORE = { "cache-control": "no-store", pragma: "no-cache" } as const;

/**
 * Call the host's customer-agent routes. `companyOsServerFetch` adds only the
 * Company API transport bearer here: these public routes never run inside a
 * principal session, so no company principal can ride along.
 */
export function customerAgentUpstream(
  companyId: string,
  path: string,
  init: { method: "GET" | "POST"; body?: UpstreamBody; agentToken?: string },
): Promise<Response> {
  const headers = new Headers();
  if (init.body !== undefined) headers.set("content-type", "application/json");
  if (init.agentToken) headers.set("x-hsm-customer-agent-token", init.agentToken);
  return companyOsServerFetch(
    `${UPSTREAM}/api/company/companies/${companyId}/customer-agent/${path}`,
    {
      method: init.method,
      headers,
      body: init.body === undefined ? undefined : JSON.stringify(init.body),
      cache: "no-store",
      signal: AbortSignal.timeout(15_000),
    },
  );
}

export function upstreamUnavailable(): Response {
  return Response.json(
    { error: "temporarily_unavailable", error_description: "Company OS is not reachable right now" },
    { status: 503, headers: NO_STORE },
  );
}

/** Relay a host JSON response without letting it set cookies or caching. */
export async function relayJson(upstream: Response): Promise<Response> {
  const text = await upstream.text();
  return new Response(text || "{}", {
    status: upstream.status,
    headers: { "content-type": "application/json", ...NO_STORE },
  });
}

export function requestOrigin(req: NextRequest): string {
  return issuerOrigin(req.nextUrl.origin);
}

/** Browser-initiated consent calls must come from this Console's own pages. */
export function sameOrigin(req: NextRequest): boolean {
  const origin = req.headers.get("origin");
  if (!origin) return false;
  try {
    const parsed = new URL(origin);
    const host = (req.headers.get("x-forwarded-host") ?? req.headers.get("host") ?? "").split(",", 1)[0].trim();
    const forwardedProtocol = (req.headers.get("x-forwarded-proto") ?? "").split(",", 1)[0].trim();
    const protocol = forwardedProtocol ? `${forwardedProtocol}:` : req.nextUrl.protocol;
    return parsed.host === host && parsed.protocol === protocol;
  } catch {
    return false;
  }
}

/** Bounded body read: JSON object or application/x-www-form-urlencoded. */
export async function readParams(req: Request): Promise<OAuthParams | null> {
  const declared = Number(req.headers.get("content-length") ?? "0");
  if (declared > MAX_BODY_BYTES) return null;
  const text = await req.text();
  if (text.length > MAX_BODY_BYTES) return null;
  const type = (req.headers.get("content-type") ?? "").toLowerCase();
  if (type.includes("application/x-www-form-urlencoded")) return new URLSearchParams(text);
  try {
    const parsed: JsonValue = JSON.parse(text);
    return isRecordValue(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

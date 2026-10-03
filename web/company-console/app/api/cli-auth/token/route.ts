import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

export async function POST(req: Request) {
  const body = await readJsonObjectBody(req);
  if (!body || body.client_id !== "companyos-cli") return Response.json({ error: "invalid_client" }, { status: 400 });
  if (body.grant_type === "authorization_code" || body.grant_type === "urn:ietf:params:oauth:grant-type:device_code") {
    if (body.grant_type === "authorization_code" && (!isStringValue(body.code) || !isStringValue(body.code_verifier))) {
      return Response.json({ error: "invalid_request" }, { status: 400 });
    }
    if (body.grant_type === "urn:ietf:params:oauth:grant-type:device_code" && !isStringValue(body.device_code)) {
      return Response.json({ error: "invalid_request" }, { status: 400 });
    }
    let upstream: Response;
    try {
      upstream = await companyOsServerFetch(`${UPSTREAM}/api/company/cli-auth/token-exchange`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(body),
        cache: "no-store",
        signal: AbortSignal.timeout(15_000),
      });
    } catch {
      return Response.json({ state: "S-UNKNOWN", code: "host_unreachable", error: "temporarily_unavailable" }, {
        status: 504,
        headers: { "cache-control": "no-store" },
      });
    }
    return new Response(upstream.body, { status: upstream.status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
  }
  if (body.grant_type === "refresh_token") {
    if (!isStringValue(body.refresh_token) || !isStringValue(body.company_id)) return Response.json({ error: "invalid_request" }, { status: 400 });
    const upstream = await companyOsServerFetch(`${UPSTREAM}/api/company/cli-auth/refresh`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ company_id: body.company_id, refresh_token: body.refresh_token }),
      cache: "no-store",
      signal: AbortSignal.timeout(15_000),
    });
    return new Response(upstream.body, { status: upstream.status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
  }
  return Response.json({ error: "unsupported_grant_type" }, { status: 400 });
}

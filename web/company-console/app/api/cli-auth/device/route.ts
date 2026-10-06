import { validateCliScopes } from "@/app/lib/cli-auth-broker";
import { isFixedCliScopeSet } from "@/app/lib/cli-authorize-flow";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

export async function POST(req: Request) {
  const body = await readJsonObjectBody(req);
  try {
    if (!body || body.client_id !== "companyos-cli") throw new Error("invalid_client");
    const scopes = validateCliScopes(body.scopes);
    if (!isFixedCliScopeSet(scopes)) throw new Error("invalid_scope");
    const upstream = await companyOsServerFetch(`${UPSTREAM}/api/company/cli-auth/device`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ client_id: "companyos-cli", scopes }),
      cache: "no-store", signal: AbortSignal.timeout(15_000),
    });
    if (!upstream.ok) return new Response(upstream.body, { status: upstream.status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
    const authorization = await upstream.json();
    if (!authorization || !isStringValue(authorization.device_code) || !isStringValue(authorization.user_code)) {
      return Response.json({ error: "invalid_host_response" }, { status: 502 });
    }
    const verification = new URL("/cli/device", new URL(req.url).origin);
    if (isStringValue(body.company) && /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(body.company)) {
      verification.searchParams.set("company", body.company);
    }
    return Response.json({ ...authorization, verification_uri: verification.toString() }, { headers: { "cache-control": "no-store" } });
  } catch (error) {
    if (error instanceof TypeError || (error instanceof Error && error.name === "TimeoutError")) {
      return Response.json({ error: "host_unreachable" }, { status: 504 });
    }
    return Response.json({ error: error instanceof Error ? error.message : "invalid_request" }, { status: 400 });
  }
}

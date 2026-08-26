import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

export async function POST(req: Request) {
  const body = await readJsonObjectBody(req);
  if (!body || !isStringValue(body.company_id) || !isStringValue(body.refresh_token)) return Response.json({ error: "invalid_request" }, { status: 400 });
  const upstream = await companyOsServerFetch(`${UPSTREAM}/api/company/cli-auth/session`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body), cache: "no-store", signal: AbortSignal.timeout(15_000),
  });
  return new Response(upstream.body, { status: upstream.status, headers: { "content-type": "application/json", "cache-control": "no-store" } });
}

import { createDeviceAuthorization, validateCliScopes } from "@/app/lib/cli-auth-broker";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readJsonObjectBody(req);
  try {
    if (!body || body.client_id !== "companyos-cli") throw new Error("invalid_client");
    const authorization = createDeviceAuthorization("companyos-cli", validateCliScopes(body.scopes));
    const verification = new URL("/cli/device", new URL(req.url).origin);
    if (isStringValue(body.company) && /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(body.company)) {
      verification.searchParams.set("company", body.company);
    }
    return Response.json({ ...authorization, verification_uri: verification.toString() }, { headers: { "cache-control": "no-store" } });
  } catch (error) {
    return Response.json({ error: error instanceof Error ? error.message : "invalid_request" }, { status: 400 });
  }
}

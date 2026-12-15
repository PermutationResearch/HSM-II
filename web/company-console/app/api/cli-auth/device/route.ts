import { createCliDeviceAuthorization } from "@/app/lib/company-access-broker";
import { validateCliScopes, type CliScope } from "@/app/lib/cli-auth-scopes";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: Request) {
  const body = await readJsonObjectBody(req);
  if (!body || body.client_id !== "companyos-cli") {
    return Response.json({ error: "invalid_client", state: "S-REQ-INVALID", code: "invalid_client" }, { status: 400 });
  }
  let scopes: CliScope[];
  try {
    scopes = validateCliScopes(body.scopes);
  } catch {
    return Response.json({ error: "invalid_scope", state: "S-REQ-INVALID", code: "invalid_scope" }, { status: 400 });
  }
  try {
    const result = await createCliDeviceAuthorization("companyos-cli", scopes);
    if (result.status !== 200) {
      return Response.json(result.body, { status: result.status, headers: { "cache-control": "no-store" } });
    }
    const verification = new URL("/cli/device", new URL(req.url).origin);
    if (isStringValue(body.company) && /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/.test(body.company)) {
      verification.searchParams.set("company", body.company);
    }
    // RFC 8628 §3.3.1: the complete URI carries the user code so the page opens with it filled in.
    const complete = new URL(verification);
    if (isStringValue(result.body.user_code)) complete.searchParams.set("user_code", result.body.user_code);
    return Response.json(
      {
        ...result.body,
        verification_uri: verification.toString(),
        verification_uri_complete: complete.toString(),
      },
      { headers: { "cache-control": "no-store" } },
    );
  } catch {
    return Response.json(
      {
        state: "S-UNKNOWN",
        code: "host_unreachable",
        error: "temporarily_unavailable",
      },
      { status: 504, headers: { "cache-control": "no-store" } },
    );
  }
}

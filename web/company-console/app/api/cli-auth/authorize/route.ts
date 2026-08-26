import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { approveDevice, createBrowserCode, requestedDeviceScopes, validateCliScopes } from "@/app/lib/cli-auth-broker";
import type { CliGrant, CliScope } from "@/app/lib/cli-auth-broker";
import { jsonString, readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { isStringValue, type JsonValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

type CliProvisionRequest = { companyId: string; principalToken: string; scopes: CliScope[] };

async function provisionCliGrant(input: CliProvisionRequest): Promise<CliGrant> {
  const provision = await import("@/app/lib/cli-auth-provision");
  return provision.provisionCliGrant(input);
}

function loopbackRedirect(raw: JsonValue | undefined): URL {
  if (!isStringValue(raw)) throw new Error("A loopback redirect URI is required");
  const url = new URL(raw);
  if (url.protocol !== "http:" || !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname) || url.pathname !== "/callback" || url.username || url.password || url.hash) {
    throw new Error("Company OS CLI accepts only an HTTP loopback callback");
  }
  return url;
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ error: "Cross-origin CLI approval refused" }, { status: 403 });
  const userCode = req.nextUrl.searchParams.get("user_code") ?? "";
  const scopes = requestedDeviceScopes(userCode);
  return scopes
    ? Response.json({ scopes }, { headers: { "cache-control": "no-store" } })
    : Response.json({ error: "Device code is invalid or expired" }, { status: 404, headers: { "cache-control": "no-store" } });
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ error: "Cross-origin CLI approval refused" }, { status: 403 });
  const principalToken = req.cookies.get("hsm_principal_token")?.value?.trim() ?? "";
  const companyId = req.cookies.get("hsm_principal_company_id")?.value?.trim().toLowerCase() ?? "";
  if (!principalToken || !COMPANY_ID.test(companyId)) {
    return Response.json({ error: "Activate a company principal session before approving CLI access" }, { status: 409 });
  }
  const body = await readJsonObjectBody(req);
  try {
    if (!body) throw new Error("Invalid CLI authorization request");
    if (isStringValue(body.user_code)) {
      const scopes = requestedDeviceScopes(body.user_code);
      if (!scopes) throw new Error("Device code is invalid or expired");
      const grant = await provisionCliGrant({ companyId, principalToken, scopes });
      if (!approveDevice(body.user_code, grant)) throw new Error("Device code expired during approval");
      return Response.json({ approved: true, company_id: companyId, principal: grant.principal, scopes });
    }
    if (body.client_id !== "companyos-cli" || !isStringValue(body.state) || !/^[A-Za-z0-9_-]{32,128}$/.test(body.state)) {
      throw new Error("Invalid Company OS CLI authorization state");
    }
    const redirect = loopbackRedirect(body.redirect_uri);
    const scopes = validateCliScopes(body.scopes);
    const challenge = jsonString(body.code_challenge) ?? "";
    const grant = await provisionCliGrant({ companyId, principalToken, scopes });
    const code = createBrowserCode("companyos-cli", challenge, grant);
    redirect.searchParams.set("code", code);
    redirect.searchParams.set("state", body.state);
    return Response.json({ approved: true, redirect_to: redirect.toString(), company_id: companyId, principal: grant.principal, scopes });
  } catch (error) {
    return Response.json({ error: error instanceof Error ? error.message : "CLI authorization failed" }, { status: 400 });
  }
}

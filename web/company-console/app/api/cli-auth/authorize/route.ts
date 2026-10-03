import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { lookupCliDeviceAuthorization } from "@/app/lib/company-access-broker";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { authorizeCli, isFixedCliScopeSet } from "@/app/lib/cli-authorize-flow";
import { issueCliGrant } from "@/app/lib/company-access-broker";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

function sameOrigin(req: NextRequest): boolean {
  const origin = req.headers.get("origin");
  if (!origin) return true;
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

/**
 * The grant is authorized by the signed-in device session, so the device
 * cookie is required: never fall back to whatever identity this host stores.
 */
async function resolveSignedInDevice(req: Request): Promise<DeviceIdentity> {
  if (!humanDeviceId(req)) throw new Error("This device needs to sign in");
  return requireHumanDeviceSession(req);
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  const userCode = req.nextUrl.searchParams.get("user_code") ?? "";
  try {
    const result = await lookupCliDeviceAuthorization(userCode);
    if (result.status !== 200) return Response.json({ state: "S-REQ-INVALID", code: "device_code_invalid" }, { status: result.status, headers: { "cache-control": "no-store" } });
    const scopes = Array.isArray(result.body.scopes) ? result.body.scopes.filter(isStringValue) : [];
    return Response.json({ state: result.body.state, scopes, fixed_scope_set: isFixedCliScopeSet(scopes) }, { headers: { "cache-control": "no-store" } });
  } catch {
    return Response.json({ state: "S-UNKNOWN", code: "host_unreachable" }, { status: 504, headers: { "cache-control": "no-store" } });
  }
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  return authorizeCli(req, await readJsonObjectBody(req), {
    resolveDevice: resolveSignedInDevice,
    lookupDeviceAuthorization: lookupCliDeviceAuthorization,
    issueCliGrant,
  });
}

import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { requestedDeviceScopes } from "@/app/lib/cli-auth-broker";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { authorizeCli, isFixedCliScopeSet } from "@/app/lib/cli-authorize-flow";
import { issueCliGrant } from "@/app/lib/company-access-broker";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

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
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  const userCode = req.nextUrl.searchParams.get("user_code") ?? "";
  const scopes = requestedDeviceScopes(userCode);
  if (!scopes) return Response.json({ state: "S-REQ-INVALID", code: "device_code_invalid" }, { status: 404, headers: { "cache-control": "no-store" } });
  return Response.json({ scopes, fixed_scope_set: isFixedCliScopeSet(scopes) }, { headers: { "cache-control": "no-store" } });
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  return authorizeCli(req, await readJsonObjectBody(req), {
    resolveDevice: resolveSignedInDevice,
    issueCliGrant,
  });
}

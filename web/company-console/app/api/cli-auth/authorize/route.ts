import type { NextRequest } from "next/server";

import { unauthorizedResponse } from "@/app/lib/auth";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import { authorizeCli, isFixedCliScopeSet } from "@/app/lib/cli-authorize-flow";
import { issueCliGrant } from "@/app/lib/company-access-broker";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { isStringValue } from "@/app/lib/json-value";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { hasHumanOrOperatorSession, humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

/**
 * The grant is authorized by the signed-in device session, so the device
 * cookie is required: never fall back to whatever identity this host stores.
 */
async function resolveSignedInDevice(req: Request): Promise<DeviceIdentity> {
  if (!humanDeviceId(req)) throw new Error("This device needs to sign in");
  return requireHumanDeviceSession(req);
}

export async function GET(req: NextRequest) {
  if (!await hasHumanOrOperatorSession(req)) return unauthorizedResponse("json");
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  const userCode = req.nextUrl.searchParams.get("user_code") ?? "";
  if (!/^[A-Z0-9_-]{4}-[A-Z0-9_-]{4}$/.test(userCode)) return Response.json({ state: "S-REQ-INVALID", code: "device_code_invalid" }, { status: 404 });
  try {
    const upstream = await companyOsServerFetch(`${UPSTREAM}/api/company/cli-auth/device?user_code=${encodeURIComponent(userCode)}`, {
      cache: "no-store", signal: AbortSignal.timeout(15_000),
    });
    if (!upstream.ok) {
      const unavailable = upstream.status === 404 ? "S-REQ-INVALID" : upstream.status >= 500 ? "S-UNAVAILABLE" : "S-UNKNOWN";
      const code = upstream.status === 404 ? "device_code_invalid" : "host_unavailable";
      return Response.json({ state: unavailable, code }, { status: upstream.status, headers: { "cache-control": "no-store" } });
    }
    const body: unknown = await upstream.json();
    const scopes = body && typeof body === "object" && "scopes" in body ? body.scopes : undefined;
    if (!Array.isArray(scopes) || !scopes.every(isStringValue)) return Response.json({ state: "S-UNKNOWN", code: "invalid_host_response" }, { status: 502 });
    return Response.json({ scopes, fixed_scope_set: isFixedCliScopeSet(scopes) }, { headers: { "cache-control": "no-store" } });
  } catch {
    return Response.json({ state: "S-UNKNOWN", code: "host_unreachable" }, { status: 504 });
  }
}

export async function POST(req: NextRequest) {
  if (!await hasHumanOrOperatorSession(req)) return unauthorizedResponse("json");
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ state: "S-REQ-INVALID", code: "cross_origin" }, { status: 403 });
  return authorizeCli(req, await readJsonObjectBody(req), {
    resolveDevice: resolveSignedInDevice,
    issueCliGrant,
  });
}

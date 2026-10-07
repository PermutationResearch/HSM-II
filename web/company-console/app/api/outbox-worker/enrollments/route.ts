import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { approveOutboxWorkerEnrollment, listOutboxWorkerEnrollments } from "@/app/lib/company-access-broker";
import { readJsonObjectBody } from "@/app/lib/cli-auth-contracts";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const NO_STORE = { "cache-control": "no-store" };
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const USER_CODE = /^[A-HJ-NP-Z2-9]{4}-[A-HJ-NP-Z2-9]{4}$/;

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

/** Approval is the signed-in device's own act: never fall back to a stored identity. */
async function signedInDevice(req: Request): Promise<DeviceIdentity | null> {
  if (!humanDeviceId(req)) return null;
  try {
    return await requireHumanDeviceSession(req);
  } catch {
    return null;
  }
}

function deviceRequired() {
  return Response.json(
    { error: "Sign in on an authorized device to manage the Beads outbox worker.", code: "device_session_required" },
    { status: 401, headers: NO_STORE },
  );
}

function hostUnreachable() {
  return Response.json({ error: "Company OS is unreachable.", code: "host_unreachable" }, { status: 504, headers: NO_STORE });
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return Response.json({ code: "cross_origin" }, { status: 403, headers: NO_STORE });
  const companyId = req.nextUrl.searchParams.get("company_id") ?? "";
  if (!UUID.test(companyId)) return Response.json({ code: "invalid_request" }, { status: 400, headers: NO_STORE });
  const device = await signedInDevice(req);
  if (!device) return deviceRequired();
  try {
    const result = await listOutboxWorkerEnrollments(device, companyId);
    return Response.json(result.body, { status: result.status, headers: NO_STORE });
  } catch {
    return hostUnreachable();
  }
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return Response.json({ code: "cross_origin" }, { status: 403, headers: NO_STORE });
  const body = await readJsonObjectBody(req);
  const companyId = isStringValue(body?.company_id) ? body.company_id : "";
  const enrollmentId = isStringValue(body?.enrollment_id) ? body.enrollment_id : "";
  const userCode = isStringValue(body?.user_code) ? body.user_code.trim().toUpperCase() : "";
  if (!UUID.test(companyId) || !UUID.test(enrollmentId) || !USER_CODE.test(userCode)) {
    return Response.json({ code: "invalid_request" }, { status: 400, headers: NO_STORE });
  }
  const device = await signedInDevice(req);
  if (!device) return deviceRequired();
  try {
    const result = await approveOutboxWorkerEnrollment(device, companyId, enrollmentId, userCode);
    return Response.json(result.body, { status: result.status, headers: NO_STORE });
  } catch {
    return hostUnreachable();
  }
}

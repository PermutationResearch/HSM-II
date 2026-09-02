import { randomUUID } from "node:crypto";
import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { requestCompanyAccess, requireDeviceIdentity } from "@/app/lib/company-access-broker";
import { HUMAN_DEVICE_COOKIE } from "@/app/lib/human-session";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const companyLocator = isStringValue(body.companyLocator) ? body.companyLocator.trim() : "";
  if (!companyLocator || companyLocator.length > 160) {
    return Response.json({ error: "Enter the company ID or invitation address supplied by its owner" }, { status: 400 });
  }
  try {
    const identity = await requireDeviceIdentity(req.cookies.get(HUMAN_DEVICE_COOKIE)?.value ?? null);
    const projection = await requestCompanyAccess(identity, {
      companyLocator,
      requestedRole: body.requestedRole === "viewer" ? "viewer" : "member",
      note: isStringValue(body.note) ? body.note.trim() : undefined,
      idempotencyKey: isStringValue(body.idempotencyKey) ? body.idempotencyKey : randomUUID(),
    });
    return Response.json(projection, { status: 202 });
  } catch (error) {
    return Response.json({ error: error instanceof Error ? error.message : "Access request could not be submitted" }, { status: 400 });
  }
}

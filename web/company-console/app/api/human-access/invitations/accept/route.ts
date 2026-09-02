import { randomUUID } from "node:crypto";
import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { acceptCompanyInvitation, requireDeviceIdentity } from "@/app/lib/company-access-broker";
import { HUMAN_DEVICE_COOKIE } from "@/app/lib/human-session";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

function invitationCode(value: string): string {
  const trimmed = value.trim();
  try {
    const invitation = new URL(trimmed);
    const queryCode = invitation.searchParams.get("code")?.trim();
    if (queryCode) return queryCode;
    return invitation.pathname.split("/").filter(Boolean).at(-1)?.trim() || trimmed;
  } catch {
    return trimmed;
  }
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const code = isStringValue(body.code) ? invitationCode(body.code) : "";
  if (!code) return Response.json({ error: "Paste the invitation link or code" }, { status: 400 });
  try {
    const identity = await requireDeviceIdentity(req.cookies.get(HUMAN_DEVICE_COOKIE)?.value ?? null);
    const projection = await acceptCompanyInvitation(identity, {
      code,
      idempotencyKey: isStringValue(body.idempotencyKey) ? body.idempotencyKey : randomUUID(),
    });
    return Response.json(projection);
  } catch (error) {
    return Response.json({ error: error instanceof Error ? error.message : "This invitation cannot be used" }, { status: 400 });
  }
}

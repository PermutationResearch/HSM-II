import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  adoptLegacyOwnerBinding,
  ensureDeviceIdentity,
  membershipProjection,
  requireDeviceIdentity,
  revokeEmailDeviceSession,
} from "@/app/lib/company-access-broker";
import { HUMAN_COMPANY_COOKIE, HUMAN_DEVICE_COOKIE, hasHumanOrOperatorSession, humanDeviceId, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const MAX_AGE_SECONDS = 30 * 24 * 60 * 60;
const LEGACY_PRINCIPAL_COOKIE = "hsm_principal_token";
const LEGACY_COMPANY_COOKIE = "hsm_principal_company_id";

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

function secureCookie(req: NextRequest): boolean {
  return req.nextUrl.protocol === "https:" || process.env.HSM_OPERATOR_COOKIE_SECURE === "1";
}

function safeProjection(identity: Awaited<ReturnType<typeof requireDeviceIdentity>>) {
  return {
    ok: true,
    authenticated: true,
    identity: { id: identity.humanIdentityId, displayName: identity.displayName },
    device: { id: identity.deviceId, displayName: identity.deviceName },
  };
}

export async function GET(req: NextRequest) {
  if (!await hasHumanOrOperatorSession(req)) return unauthorizedResponse("json");
  try {
    const identity = await requireHumanDeviceSession(req);
    return NextResponse.json(safeProjection(identity));
  } catch {
    return NextResponse.json({ ok: true, authenticated: false }, { status: 401 });
  }
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return NextResponse.json({ error: "Cross-origin device sign-in refused" }, { status: 403 });
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const displayName = isStringValue(body.displayName) ? body.displayName.trim() : undefined;
  try {
    const identity = await ensureDeviceIdentity(displayName);
    const legacyCompanyId = req.cookies.get(LEGACY_COMPANY_COOKIE)?.value?.trim() ?? "";
    const legacyPrincipal = req.cookies.get(LEGACY_PRINCIPAL_COOKIE)?.value?.trim() ?? "";
    if (legacyCompanyId && legacyPrincipal) {
      const memberships = await membershipProjection(identity);
      const alreadyAuthorized = Array.isArray(memberships.companies)
        && memberships.companies.some((company) =>
          isRecordValue(company)
          && isStringValue(company.id)
          && company.id.toLowerCase() === legacyCompanyId.toLowerCase());
      if (!alreadyAuthorized) {
        await adoptLegacyOwnerBinding(identity, legacyCompanyId, legacyPrincipal);
      }
    }
    const response = NextResponse.json(safeProjection(identity));
    response.cookies.set({
      name: HUMAN_DEVICE_COOKIE,
      value: identity.deviceId,
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/",
      maxAge: MAX_AGE_SECONDS,
    });
    return response;
  } catch (error) {
    return NextResponse.json(
      { error: error instanceof Error ? error.message : "This device could not sign in" },
      { status: 503 },
    );
  }
}

export async function DELETE(req: NextRequest) {
  if (!await hasHumanOrOperatorSession(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return NextResponse.json({ error: "Cross-origin sign-out refused" }, { status: 403 });
  const cookie = humanDeviceId(req);
  const separator = cookie?.indexOf(".") ?? -1;
  if (cookie && separator >= 0) {
    try {
      await revokeEmailDeviceSession(cookie.slice(0, separator), cookie.slice(separator + 1));
    } catch {
      return NextResponse.json({ error: "sign_out_unavailable" }, { status: 503, headers: { "cache-control": "no-store" } });
    }
  }
  const response = NextResponse.json({ ok: true, authenticated: false });
  response.cookies.set({
    name: HUMAN_DEVICE_COOKIE,
    value: "",
    httpOnly: true,
    sameSite: "strict",
    secure: secureCookie(req),
    path: "/",
    maxAge: 0,
  });
  response.cookies.set({ name: HUMAN_COMPANY_COOKIE, value: "", path: "/", maxAge: 0 });
  return response;
}

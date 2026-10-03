import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { clearCompanyCredential, companyCredential } from "@/app/lib/company-access-broker";
import { clearActiveCompanySelection, persistActiveCompanyBinding, readActiveCompanyId } from "@/app/lib/active-company-binding";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { HUMAN_COMPANY_COOKIE, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const MAX_AGE_SECONDS = 12 * 60 * 60;
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

async function desktopPrincipalIsValid(companyId: string, principalToken: string): Promise<boolean> {
  try {
    const response = await withCompanyOsPrincipal(
      principalToken,
      () => companyOsServerFetch(`${UPSTREAM}/api/company/companies/${companyId}/work-packages/principal-session`, {
        cache: "no-store",
        signal: AbortSignal.timeout(10_000),
      }),
      companyId,
    );
    if (!response.ok) return false;
    const raw: unknown = await response.json().catch(() => null);
    return isRecordValue(raw) && raw.company_id === companyId && isStringValue(raw.principal);
  } catch {
    return false;
  }
}

function secureCookie(req: NextRequest): boolean {
  return req.nextUrl.protocol === "https:" || process.env.HSM_OPERATOR_COOKIE_SECURE === "1";
}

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

function safeSession(companyId: string, authorization: Awaited<ReturnType<typeof companyCredential>>) {
  return {
    ok: true,
    active: true,
    company_id: companyId,
    principal: authorization.principal,
    role: authorization.role,
    expires_at: new Date(authorization.expiresAtMs).toISOString(),
  };
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const companyId = req.cookies.get(HUMAN_COMPANY_COOKIE)?.value?.trim().toLowerCase() ?? "";
  if (!COMPANY_ID.test(companyId)) return NextResponse.json({ ok: true, active: false, company_id: null });
  let authorization: Awaited<ReturnType<typeof companyCredential>>;
  try {
    const identity = await requireHumanDeviceSession(req);
    authorization = await companyCredential(identity, companyId);
  } catch {
    const response = NextResponse.json({ ok: true, active: false, company_id: null }, { status: 401 });
    response.cookies.set({ name: HUMAN_COMPANY_COOKIE, value: "", path: "/", maxAge: 0 });
    return response;
  }
  try {
    // A background browser refresh cannot switch the desktop to another
    // company, or replace a working desktop token with one it cannot use.
    if (await readActiveCompanyId() === companyId
      && await desktopPrincipalIsValid(companyId, authorization.credential)) {
      await persistActiveCompanyBinding({ companyId, principalToken: authorization.credential });
    }
    return NextResponse.json(safeSession(companyId, authorization));
  } catch (error) {
    return NextResponse.json({ error: error instanceof Error ? error.message : "Could not refresh desktop company access" }, { status: 503 });
  }
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return NextResponse.json({ error: "Cross-origin company selection refused" }, { status: 403 });
  const raw: unknown = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const companyId = isStringValue(body.companyId) ? body.companyId.trim().toLowerCase() : "";
  if (!COMPANY_ID.test(companyId)) return NextResponse.json({ error: "Choose a valid company" }, { status: 400 });
  try {
    const identity = await requireHumanDeviceSession(req);
    const authorization = await companyCredential(identity, companyId);
    // An explicit browser switch changes the desktop only when its exact
    // principal binding also passes native desktop admission.
    if (await desktopPrincipalIsValid(companyId, authorization.credential)) {
      await persistActiveCompanyBinding({ companyId, principalToken: authorization.credential });
    }
    const response = NextResponse.json(safeSession(companyId, authorization));
    response.cookies.set({
      name: HUMAN_COMPANY_COOKIE,
      value: companyId,
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/",
      maxAge: MAX_AGE_SECONDS,
    });
    return response;
  } catch (error) {
    return NextResponse.json(
      { error: error instanceof Error ? error.message : "This device is not authorized for that company" },
      { status: 403 },
    );
  }
}

export async function DELETE(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  if (!sameOrigin(req)) return NextResponse.json({ error: "Cross-origin company sign-out refused" }, { status: 403 });
  try {
    const identity = await requireHumanDeviceSession(req);
    const companyId = req.cookies.get(HUMAN_COMPANY_COOKIE)?.value?.trim().toLowerCase() ?? null;
    clearCompanyCredential(identity, companyId);
  } catch {
    // Clearing the browser-visible selection remains safe if the device has
    // already been revoked or the server cache was lost.
  }
  const response = NextResponse.json({ ok: true, active: false });
  const companyId = req.cookies.get(HUMAN_COMPANY_COOKIE)?.value?.trim().toLowerCase() ?? "";
  if (COMPANY_ID.test(companyId)) await clearActiveCompanySelection(companyId);
  response.cookies.set({ name: HUMAN_COMPANY_COOKIE, value: "", path: "/", maxAge: 0 });
  return response;
}

import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  clearCompanyCredential,
  companyCredential,
  CompanyCredentialExchangeError,
  refreshCompanyCredentialAfterRejection,
} from "@/app/lib/company-access-broker";
import { clearActiveCompanySelection, persistActiveCompanyBinding, readActiveCompanyId } from "@/app/lib/active-company-binding";
import { companyAccessWasLost } from "@/app/lib/company-access-recovery";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { HUMAN_COMPANY_COOKIE, requireHumanDeviceSession } from "@/app/lib/human-session";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const MAX_AGE_SECONDS = 12 * 60 * 60;
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

type DesktopPrincipalStatus = "valid" | "rejected" | "unavailable";

async function desktopPrincipalStatus(companyId: string, principalToken: string): Promise<DesktopPrincipalStatus> {
  try {
    const response = await withCompanyOsPrincipal(
      principalToken,
      () => companyOsServerFetch(`${UPSTREAM}/api/company/companies/${companyId}/work-packages/principal-session`, {
        cache: "no-store",
        signal: AbortSignal.timeout(10_000),
      }),
      companyId,
    );
    if (response.status === 401) return "rejected";
    if (!response.ok) return "unavailable";
    const raw: unknown = await response.json().catch(() => null);
    return isRecordValue(raw) && raw.company_id === companyId && isStringValue(raw.principal)
      ? "valid"
      : "rejected";
  } catch {
    return "unavailable";
  }
}

async function validateDesktopCredential(
  identity: Awaited<ReturnType<typeof requireHumanDeviceSession>>,
  companyId: string,
  authorization: Awaited<ReturnType<typeof companyCredential>>,
) {
  let current = authorization;
  let status = await desktopPrincipalStatus(companyId, current.credential);
  if (status === "rejected") {
    current = await refreshCompanyCredentialAfterRejection(identity, companyId, current.credential);
    status = await desktopPrincipalStatus(companyId, current.credential);
  }
  return { authorization: current, status };
}

function companyAccessErrorResponse(status = 401) {
  // A deleted company (404) or other non-retryable refusal is lost access, not
  // an outage: a 503 here would keep the stale selection failing forever.
  const accessWasDenied = companyAccessWasLost(status);
  return NextResponse.json({
    ok: false,
    active: false,
    error: accessWasDenied
      ? "We couldn’t verify this device’s company access. Reconnect your session, or ask a company admin to confirm your membership."
      : "Company OS is temporarily unavailable while checking your company access.",
    code: accessWasDenied
      ? "company_session_reauthorization_required"
      : "company_session_refresh_unavailable",
    recovery: accessWasDenied
      ? "Choose the company again to reconnect. If access still fails, ask a company admin to confirm this device and membership."
      : "Your company selection is saved. Try again in a moment.",
  }, { status: accessWasDenied ? 401 : 503 });
}

function clearSelectionIfAccessLost(response: NextResponse, status: number): NextResponse {
  if (companyAccessWasLost(status)) {
    response.cookies.set({ name: HUMAN_COMPANY_COOKIE, value: "", path: "/", maxAge: 0 });
  }
  return response;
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
  let identity: Awaited<ReturnType<typeof requireHumanDeviceSession>>;
  let authorization: Awaited<ReturnType<typeof companyCredential>>;
  try {
    identity = await requireHumanDeviceSession(req);
    authorization = await companyCredential(identity, companyId);
  } catch (error) {
    const status = error instanceof CompanyCredentialExchangeError
      ? error.status
      : error instanceof TypeError ? 503 : 401;
    return clearSelectionIfAccessLost(companyAccessErrorResponse(status), status);
  }
  try {
    const checked = await validateDesktopCredential(identity, companyId, authorization);
    authorization = checked.authorization;
    if (checked.status === "rejected") {
      await clearActiveCompanySelection(companyId);
      return companyAccessErrorResponse(401);
    }
    // A background browser refresh cannot switch the desktop to another
    // company, or replace a working desktop token with one it cannot use.
    if (checked.status === "valid" && await readActiveCompanyId() === companyId) {
      await persistActiveCompanyBinding({ companyId, principalToken: authorization.credential });
    }
    return NextResponse.json(safeSession(companyId, authorization));
  } catch (error) {
    const status = error instanceof CompanyCredentialExchangeError ? error.status : 503;
    return clearSelectionIfAccessLost(companyAccessErrorResponse(status), status);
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
    let authorization = await companyCredential(identity, companyId);
    const checked = await validateDesktopCredential(identity, companyId, authorization);
    authorization = checked.authorization;
    if (checked.status === "rejected") {
      await clearActiveCompanySelection(companyId);
      return companyAccessErrorResponse(401);
    }
    // An explicit browser switch changes the desktop only when its exact
    // principal binding also passes native desktop admission.
    if (checked.status === "valid") {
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
    return companyAccessErrorResponse(
      error instanceof CompanyCredentialExchangeError ? error.status : 403,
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

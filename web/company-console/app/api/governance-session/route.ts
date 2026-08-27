import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { normalizeCompanyId } from "@/app/lib/proxy-safety";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";
import {
  clearActiveCompanySelection,
  persistActiveCompanyBinding,
  readStoredCompanyBinding,
} from "@/app/lib/active-company-binding";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const COOKIE = "hsm_principal_token";
const COMPANY_COOKIE = "hsm_principal_company_id";
const MAX_AGE_SECONDS = 60 * 60;
const LEGACY_COOKIE_PATH = "/api/company";
const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function cookieOptions() {
  return {
    httpOnly: true,
    secure: process.env.NODE_ENV === "production",
    sameSite: "strict" as const,
    path: "/api",
    maxAge: MAX_AGE_SECONDS,
  };
}

function setCookie(name: string, value: string, maxAge = cookieOptions().maxAge): string {
  const options = cookieOptions();
  return `${name}=${encodeURIComponent(value)}; Path=${options.path}; Max-Age=${maxAge}; HttpOnly; SameSite=Strict${options.secure ? "; Secure" : ""}`;
}

function clearSessionCookies(response: Response): void {
  response.headers.append("Set-Cookie", setCookie(COOKIE, "", 0));
  response.headers.append("Set-Cookie", setCookie(COMPANY_COOKIE, "", 0));
  response.headers.append(
    "Set-Cookie",
    `${COOKIE}=; Path=${LEGACY_COOKIE_PATH}; Max-Age=0; HttpOnly; SameSite=Strict${cookieOptions().secure ? "; Secure" : ""}`,
  );
}

function setSessionCookies(response: Response, companyId: string, principalToken: string): void {
  response.headers.append("Set-Cookie", setCookie(COOKIE, principalToken));
  response.headers.append("Set-Cookie", setCookie(COMPANY_COOKIE, companyId));
  response.headers.append(
    "Set-Cookie",
    `${COOKIE}=; Path=${LEGACY_COOKIE_PATH}; Max-Age=0; HttpOnly; SameSite=Strict${cookieOptions().secure ? "; Secure" : ""}`,
  );
}

function shouldClearSessionCookies(upstreamStatus: number): boolean {
  return upstreamStatus === 401 || upstreamStatus === 403;
}

async function validatePrincipalSession(companyId: string, principalToken: string): Promise<Response> {
  const url = `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/work-packages/principal-session`;
  try {
    return await withCompanyOsPrincipal(
      principalToken,
      () => companyOsServerFetch(url, {
        method: "GET",
        cache: "no-store",
        signal: AbortSignal.timeout(10_000),
      }),
      companyId,
    );
  } catch (error) {
    return Response.json(
      { error: "Company OS principal validation unavailable", detail: error instanceof Error ? error.message : String(error) },
      { status: 503 },
    );
  }
}

async function validatedPayload(companyId: string, principalToken: string): Promise<Response> {
  const upstream = await validatePrincipalSession(companyId, principalToken);
  const raw: JsonValue = await upstream.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  if (!upstream.ok) {
    return Response.json(body, { status: upstream.status || 401 });
  }
  const upstreamCompanyId = normalizeCompanyId(isStringValue(body.company_id) ? body.company_id : null);
  const principal = isStringValue(body.principal) ? body.principal : null;
  const role = isStringValue(body.role) && body.role.trim() ? body.role.trim() : null;
  if (upstreamCompanyId !== companyId || principal === null) {
    return Response.json({ error: "Company OS returned an invalid principal-session binding" }, { status: 502 });
  }
  return Response.json({
    ok: true,
    active: true,
    company_id: companyId,
    principal,
    role,
    expires_at: body.expires_at ?? null,
    expires_in_seconds: MAX_AGE_SECONDS,
  });
}

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const principalToken = req.cookies.get(COOKIE)?.value?.trim() ?? "";
  const companyId = (req.cookies.get(COMPANY_COOKIE)?.value?.trim() ?? "").toLowerCase();
  if (!principalToken || !COMPANY_ID.test(companyId)) {
    return Response.json({ ok: true, active: false, company_id: companyId || null });
  }
  const response = await validatedPayload(companyId, principalToken);
  const upstreamStatus = response.status;
  if (shouldClearSessionCookies(upstreamStatus)) clearSessionCookies(response);
  return response;
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const raw: JsonValue = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const principalToken = isStringValue(body.principalToken) ? body.principalToken.trim() : "";
  const requestedCompanyId = isStringValue(body.companyId) ? body.companyId.trim() : "";
  if (!principalToken || principalToken.length > 512 || !COMPANY_ID.test(requestedCompanyId)) {
    return Response.json({ error: "principalToken and a valid companyId are required" }, { status: 400 });
  }
  const companyId = requestedCompanyId.toLowerCase();

  const response = await validatedPayload(companyId, principalToken);
  if (!response.ok) return response;
  try {
    await persistActiveCompanyBinding({ companyId, principalToken });
  } catch (error) {
    return Response.json(
      { error: "Company OS could not persist the verified active-company binding", detail: error instanceof Error ? error.message : String(error) },
      { status: 503 },
    );
  }
  setSessionCookies(response, companyId, principalToken);
  return response;
}

export async function PATCH(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const raw: JsonValue = await req.json().catch(() => null);
  const body = isRecordValue(raw) ? raw : {};
  const requestedCompanyId = isStringValue(body.companyId) ? body.companyId.trim().toLowerCase() : "";
  if (!COMPANY_ID.test(requestedCompanyId)) {
    return Response.json({ error: "a valid companyId is required" }, { status: 400 });
  }

  let binding;
  try {
    binding = await readStoredCompanyBinding(requestedCompanyId);
  } catch (error) {
    return Response.json(
      { error: "Stored Company OS authority is unsafe", detail: error instanceof Error ? error.message : String(error) },
      { status: 503 },
    );
  }
  if (!binding) {
    return Response.json(
      { error: "This company has no verified principal binding on this PC. Activate its principal session first." },
      { status: 409 },
    );
  }

  const response = await validatedPayload(binding.companyId, binding.principalToken);
  if (!response.ok) return response;
  try {
    await persistActiveCompanyBinding(binding);
  } catch (error) {
    return Response.json(
      { error: "Company OS could not activate the verified company binding", detail: error instanceof Error ? error.message : String(error) },
      { status: 503 },
    );
  }
  setSessionCookies(response, binding.companyId, binding.principalToken);
  return response;
}

export async function DELETE(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const companyId = (req.cookies.get(COMPANY_COOKIE)?.value?.trim() ?? "").toLowerCase();
  try {
    await clearActiveCompanySelection(COMPANY_ID.test(companyId) ? companyId : null);
  } catch (error) {
    return Response.json(
      { error: "Company OS could not clear the active-company selection", detail: error instanceof Error ? error.message : String(error) },
      { status: 503 },
    );
  }
  const response = Response.json({ ok: true, active: false });
  clearSessionCookies(response);
  return response;
}

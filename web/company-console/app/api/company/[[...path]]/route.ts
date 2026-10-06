import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  buildScopedUpstreamUrl,
  humanSessionProxyReadAllowed,
  normalizeCompanyId,
  resolveProxyPrincipalCompany,
  sanitizeProxyRequestHeaders,
  sanitizeProxyResponseHeaders,
  upstreamSharesOrigin,
} from "@/app/lib/proxy-safety";
import {
  declaredBodyTooLarge,
  readBoundedBody,
  readBoundedUtf8Body,
} from "@/app/lib/integration-import";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import {
  companyCredential,
  recordProxyRefusal,
  type ProxyRefusalCode,
} from "@/app/lib/company-access-broker";
import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { HUMAN_COMPANY_COOKIE, requireHumanDeviceSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";
const MAX_PROXY_BODY_BYTES = 8 * 1024 * 1024;
const UPSTREAM_TIMEOUT_MS = 30_000;
const TASK_COMPANY_LOOKUP_TIMEOUT_MS = 10_000;
const TASK_COMPANY_LOOKUP_MAX_BYTES = 16 * 1024;
const CONTROL_V2_PATHS = new Set(["control/v2/query", "control/v2/command"]);
const BROKER_ONLY_PATHS = new Set([
  "human-access/devices/register",
  "human-access/memberships",
  "human-access/access-requests",
  "human-access/invitations/accept",
]);

function isBrokerOnlyPath(pathSegments: string[]): boolean {
  const joined = pathSegments.join("/");
  return BROKER_ONLY_PATHS.has(joined)
    || joined.startsWith("human-access/email-signin/")
    || joined.endsWith("/human-access/principal-exchange")
    || joined.endsWith("/human-access/adopt-owner-device")
    || joined.endsWith("/human-access/cli-grants")
    || joined.endsWith("/human-access/proxy-refusals");
}

const HOP_BY_HOP = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "te",
  "trailers",
  "transfer-encoding",
  "upgrade",
]);

function controlV2RequestCompany(pathSegments: string[], body: Uint8Array | null): string | null {
  if (!CONTROL_V2_PATHS.has(pathSegments.join("/")) || !body) return null;
  try {
    const parsed = JSON.parse(new TextDecoder().decode(body));
    const object = isRecordValue(parsed) ? parsed : {};
    return normalizeCompanyId(isStringValue(object.company_id) ? object.company_id : null);
  } catch {
    return null;
  }
}

async function proxyToRust(req: NextRequest, pathSegments: string[]): Promise<Response> {
  if (upstreamSharesOrigin(UPSTREAM, req.nextUrl.origin)) {
    return Response.json(
      { error: "Company OS upstream must not use the Console origin" },
      { status: 503 },
    );
  }
  if (isBrokerOnlyPath(pathSegments)) {
    return Response.json(
      { error: "This identity operation is only available through the secure company broker" },
      { status: 404 },
    );
  }
  let dest: string;
  try {
    dest = buildScopedUpstreamUrl(UPSTREAM, "/api/company", pathSegments, req.nextUrl.search);
  } catch {
    return Response.json({ error: "invalid Company OS proxy path" }, { status: 400 });
  }
  const headers = new Headers();
  req.headers.forEach((value, key) => {
    const k = key.toLowerCase();
    if (!HOP_BY_HOP.has(k) && k !== "host") {
      headers.set(key, value);
    }
  });
  // The browser authenticates to Next with OPERATOR_SECRET. Rust has a separate
  // transport credential which must never be shipped to browser JavaScript.
  // Replace (never forward) the browser Authorization/Cookie headers here.
  const safeHeaders = sanitizeProxyRequestHeaders(headers);
  const upstreamBearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  if (upstreamBearer) safeHeaders.set("authorization", `Bearer ${upstreamBearer}`);
  let forwardedBody: Uint8Array | null = null;
  if (req.method !== "GET" && req.method !== "HEAD") {
    if (declaredBodyTooLarge(req.headers, MAX_PROXY_BODY_BYTES)) {
      return Response.json({ error: "request body too large" }, { status: 413 });
    }
    const body = await readBoundedBody(req.body, MAX_PROXY_BODY_BYTES);
    if (!body.ok) {
      return Response.json({ error: "request body too large" }, { status: 413 });
    }
    forwardedBody = body.bytes;
  }
  // A proxy refusal is a governance outcome, not just an HTTP response:
  // report it into the selected company's ledger so denials never read as
  // silent zeros. Fire-and-forget — the receipt is evidence, never control
  // flow, and must not delay or change the 403.
  let receiptIdentity: DeviceIdentity | null = null;
  const ledgerProxyRefusal = (
    companyId: string,
    code: ProxyRefusalCode,
    requestedCompanyId: string | null,
  ) => {
    if (!receiptIdentity) return;
    void recordProxyRefusal({
      identity: receiptIdentity,
      companyId,
      code,
      requestedPath: `/${pathSegments.join("/")}`,
      requestedCompanyId,
    }).catch((error) => {
      console.warn(
        "console proxy refusal receipt failed:",
        error instanceof Error ? error.message : String(error),
      );
    });
  };
  const humanCompanyId = normalizeCompanyId(req.cookies.get(HUMAN_COMPANY_COOKIE)?.value);
  if (humanCompanyId) {
    try {
      receiptIdentity = await requireHumanDeviceSession(req);
    } catch {
      return Response.json({ code: "human_session_invalid", error: "This device needs to sign in" }, { status: 401 });
    }
  }
  const humanPathCompanyId = humanCompanyId
    ? await resolveProxyPrincipalCompany(pathSegments, humanCompanyId, resolveTaskCompanyId)
    : null;
  const requestCompanyId = humanPathCompanyId ?? controlV2RequestCompany(pathSegments, forwardedBody);
  if (humanCompanyId) {
    if (requestCompanyId !== humanCompanyId) {
      ledgerProxyRefusal(humanCompanyId, "cross_company_scope_refused", requestCompanyId);
      return Response.json(
        { error: "The requested Company OS scope does not match the selected company" },
        { status: 403 },
      );
    }
    try {
      const authorization = await companyCredential(receiptIdentity!, humanCompanyId);
      safeHeaders.set("x-hsm-principal-token", authorization.credential);
    } catch (error) {
      ledgerProxyRefusal(humanCompanyId, "company_credential_refused", requestCompanyId);
      return Response.json(
        { error: error instanceof Error ? error.message : "This device is not authorized for the selected company" },
        { status: 403 },
      );
    }
  } else {
    // Explicit advanced-recovery sessions remain available for operators while
    // ordinary workspace traffic uses the device-bound human session above.
    const principalToken = req.cookies.get(PRINCIPAL_COOKIE)?.value?.trim();
    const boundCompanyId = normalizeCompanyId(req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value);
    const legacyPathCompanyId = principalToken && boundCompanyId
      ? await resolveProxyPrincipalCompany(pathSegments, boundCompanyId, resolveTaskCompanyId)
      : null;
    const legacyRequestCompanyId = legacyPathCompanyId ?? controlV2RequestCompany(pathSegments, forwardedBody);
    if (principalToken && boundCompanyId && legacyRequestCompanyId === boundCompanyId) {
      safeHeaders.set("x-hsm-principal-token", principalToken);
    }
  }
  const init: RequestInit = {
    method: req.method,
    headers: safeHeaders,
    redirect: "manual",
  };
  if (req.method !== "GET" && req.method !== "HEAD") {
    init.body = forwardedBody ? new Uint8Array(forwardedBody).buffer : null;
  }
  let res: Response;
  const abort = new AbortController();
  const timeout = setTimeout(() => abort.abort(), UPSTREAM_TIMEOUT_MS);
  init.signal = abort.signal;
  try {
    res = await fetch(dest, init);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return Response.json(
      {
        error: "Company OS API unavailable",
        upstream: UPSTREAM,
        detail: message,
      },
      { status: 503 },
    );
  } finally {
    clearTimeout(timeout);
  }
  const out = sanitizeProxyResponseHeaders(res.headers);
  return new Response(res.body, {
    status: res.status,
    statusText: res.statusText,
    headers: out,
  });
}

async function resolveTaskCompanyId(taskId: string): Promise<string | null> {
  let url: string;
  try {
    url = buildScopedUpstreamUrl(
      UPSTREAM,
      "/api/company",
      ["tasks", taskId, "company"],
      "",
    );
  } catch {
    return null;
  }
  const headers = new Headers({ Accept: "application/json" });
  const bearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  if (bearer) headers.set("authorization", `Bearer ${bearer}`);
  try {
    const response = await fetch(url, {
      method: "GET",
      headers,
      cache: "no-store",
      signal: AbortSignal.timeout(TASK_COMPANY_LOOKUP_TIMEOUT_MS),
    });
    if (!response.ok) return null;
    if (declaredBodyTooLarge(response.headers, TASK_COMPANY_LOOKUP_MAX_BYTES)) return null;
    const result = await readBoundedUtf8Body(response.body, TASK_COMPANY_LOOKUP_MAX_BYTES);
    if (!result.ok) return null;
    const body = (() => {
      try {
        const parsed = JSON.parse(result.text);
        return isRecordValue(parsed) ? parsed : null;
      } catch {
        return null;
      }
    })();
    return normalizeCompanyId(isStringValue(body?.company_id) ? body.company_id : null);
  } catch {
    return null;
  }
}

type Ctx = { params: Promise<{ path?: string[] }> };

async function handle(req: NextRequest, ctx: Ctx) {
  const { path } = await ctx.params;
  if (!verifyOperatorToken(req)) {
    const selected = normalizeCompanyId(req.cookies.get(HUMAN_COMPANY_COOKIE)?.value);
    if (!humanSessionProxyReadAllowed(req.method, path ?? [], selected)) {
      return Response.json({ code: "human_proxy_path_refused", error: "This path requires operator access" }, { status: 403 });
    }
    try { await requireHumanDeviceSession(req); } catch { return unauthorizedResponse("json"); }
  }
  return proxyToRust(req, path ?? []);
}

export const GET = handle;
export const HEAD = handle;
export const POST = handle;
export const PUT = handle;
export const PATCH = handle;
export const DELETE = handle;

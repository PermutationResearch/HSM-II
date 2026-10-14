import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  buildScopedUpstreamUrl,
  normalizeCompanyId,
  resolveProxyPrincipalCompany,
  sanitizeProxyRequestHeaders,
  sanitizeProxyResponseHeaders,
  upstreamSharesOrigin,
} from "@/app/lib/proxy-safety";
import { declaredBodyTooLarge, readBoundedBody } from "@/app/lib/integration-import";
import { lookupTaskCompanyId } from "@/app/lib/task-company-lookup";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import {
  companyCredential,
  companyTaskCredential,
  CompanyCredentialExchangeError,
  refreshCompanyCredentialAfterRejection,
  refreshCompanyTaskCredentialAfterRejection,
  recordProxyRefusal,
  type ProxyRefusalCode,
} from "@/app/lib/company-access-broker";
import {
  canRetryCompanyPrincipalRead,
  companyAccessWasLost,
  retrySafeCompanyReadAfterUnauthorized,
} from "@/app/lib/company-access-recovery";
import { bindCompanyTaskActor, usesCompanyTaskCredential } from "@/app/lib/company-task-authority";
import { HUMAN_COMPANY_COOKIE, requireHumanDeviceSession } from "@/app/lib/human-session";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";
const MAX_PROXY_BODY_BYTES = 8 * 1024 * 1024;
const UPSTREAM_TIMEOUT_MS = 30_000;
const CONTROL_V2_PATHS = new Set(["control/v2/query", "control/v2/command"]);
const BROKER_ONLY_PATHS = new Set([
  "human-access/devices/register",
  "human-access/memberships",
  "human-access/access-requests",
  "human-access/invitations/accept",
]);

function companySessionRecoveryResponse(status: number): Response {
  // A deleted company (404) or other non-retryable refusal is lost access:
  // drop the selection so every later request does not 503 against it.
  const accessWasDenied = companyAccessWasLost(status);
  return Response.json({
    error: accessWasDenied
      ? "We couldn’t verify your access to this company. Reconnect your company session, or ask a company admin to confirm your membership."
      : "Company OS couldn’t refresh your session just now. Try again when the service is available.",
    code: accessWasDenied
      ? "company_session_reauthorization_required"
      : "company_session_refresh_unavailable",
    recovery: accessWasDenied
      ? "Use the company selector to reconnect. If access still fails, ask a company admin to confirm this device and membership."
      : "Your current company selection is saved. Retry the read in a moment.",
  }, {
    status: accessWasDenied ? 401 : 503,
    headers: accessWasDenied
      ? { "set-cookie": `${HUMAN_COMPANY_COOKIE}=; Path=/; Max-Age=0` }
      : undefined,
  });
}

function isBrokerOnlyPath(pathSegments: string[]): boolean {
  const joined = pathSegments.join("/");
  return BROKER_ONLY_PATHS.has(joined)
    || joined.endsWith("/human-access/principal-exchange")
    || joined.endsWith("/human-access/desktop-agent-exchange")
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

/**
 * `GET /api/company/companies` names no company in its path. Company OS answers it only for a
 * principal bound to a company (review R1), so the proxy scopes it to the session's own company.
 */
function isCompanyListRead(method: string, pathSegments: string[]): boolean {
  return (method === "GET" || method === "HEAD")
    && pathSegments.length === 1
    && pathSegments[0] === "companies";
}

/** The host platform principal, which Company OS lets list every company. Operator-only. */
function platformPrincipalToken(): string | null {
  const token = (process.env.HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN ?? "").trim();
  return token.length >= 32 ? token : null;
}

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
  const ledgerProxyRefusal = (
    companyId: string,
    code: ProxyRefusalCode,
    requestedCompanyId: string | null,
  ) => {
    void recordProxyRefusal({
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
  const humanPathCompanyId = humanCompanyId
    ? await resolveProxyPrincipalCompany(pathSegments, humanCompanyId, resolveTaskCompanyId)
    : null;
  const companyListRead = isCompanyListRead(req.method, pathSegments);
  const requestCompanyId = humanPathCompanyId
    ?? (companyListRead ? humanCompanyId : controlV2RequestCompany(pathSegments, forwardedBody));
  const safeReadRetry = canRetryCompanyPrincipalRead(req.method, pathSegments);
  let recoverHumanCredential: (() => Promise<void>) | null = null;
  // Task mutations are never retried here, but a rejected task credential
  // must not keep being served from the cache until it nears expiry.
  let evictRejectedTaskCredential: (() => void) | null = null;
  const globalHealthRead = pathSegments.length === 1
    && pathSegments[0] === "health"
    && (req.method === "GET" || req.method === "HEAD");
  if (humanCompanyId) {
    if (!globalHealthRead) {
      if (requestCompanyId !== humanCompanyId) {
        ledgerProxyRefusal(humanCompanyId, "cross_company_scope_refused", requestCompanyId);
        return Response.json(
          { error: "The requested Company OS scope does not match the selected company" },
          { status: 403 },
        );
      }
      try {
        const identity = await requireHumanDeviceSession(req);
        const taskExecution = usesCompanyTaskCredential(req.method, pathSegments);
        const authorization = await (taskExecution ? companyTaskCredential : companyCredential)(identity, humanCompanyId);
        safeHeaders.set("x-hsm-principal-token", authorization.credential);
        if (companyListRead) safeHeaders.set("x-hsm-principal-company-id", humanCompanyId);
        if (taskExecution && forwardedBody && safeHeaders.get("content-type")?.includes("application/json")) {
          const originalBody = new TextDecoder().decode(forwardedBody);
          const boundBody = bindCompanyTaskActor(originalBody, req.method, pathSegments, authorization.principal);
          if (boundBody !== originalBody) {
            forwardedBody = new TextEncoder().encode(boundBody);
            safeHeaders.delete("content-length");
          }
        }
        let rejectedCredential = authorization.credential;
        recoverHumanCredential = async () => {
          const refreshed = await (taskExecution
            ? refreshCompanyTaskCredentialAfterRejection
            : refreshCompanyCredentialAfterRejection)(
            identity,
            humanCompanyId,
            rejectedCredential,
          );
          rejectedCredential = refreshed.credential;
          safeHeaders.set("x-hsm-principal-token", refreshed.credential);
        };
        if (taskExecution) {
          evictRejectedTaskCredential = () => {
            void refreshCompanyTaskCredentialAfterRejection(identity, humanCompanyId, rejectedCredential)
              .catch(() => undefined);
          };
        }
      } catch (error) {
        ledgerProxyRefusal(humanCompanyId, "company_credential_refused", requestCompanyId);
        const status = error instanceof CompanyCredentialExchangeError
          ? error.status
          : error instanceof TypeError ? 503 : 401;
        return companySessionRecoveryResponse(status);
      }
    }
  } else {
    // Explicit advanced-recovery sessions remain available for operators while
    // ordinary workspace traffic uses the device-bound human session above.
    const principalToken = req.cookies.get(PRINCIPAL_COOKIE)?.value?.trim();
    const boundCompanyId = normalizeCompanyId(req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value);
    const legacyPathCompanyId = principalToken && boundCompanyId
      ? await resolveProxyPrincipalCompany(pathSegments, boundCompanyId, resolveTaskCompanyId)
      : null;
    const legacyRequestCompanyId = legacyPathCompanyId
      ?? (companyListRead ? boundCompanyId : controlV2RequestCompany(pathSegments, forwardedBody));
    if (principalToken && boundCompanyId && legacyRequestCompanyId === boundCompanyId) {
      safeHeaders.set("x-hsm-principal-token", principalToken);
      // Listing companies has no company in its path; the host lists only the
      // company the principal is bound to, so forward that binding with it.
      if (companyListRead) safeHeaders.set("x-hsm-principal-company-id", boundCompanyId);
    } else if (companyListRead) {
      // An operator without a company session lists companies only when the host exported the
      // platform principal to the Console; otherwise Company OS refuses the bare bearer.
      const platform = platformPrincipalToken();
      if (platform) safeHeaders.set("x-hsm-principal-token", platform);
    }
    // Fail closed: a mutation reaching this fallback without an effective
    // principal would be forwarded with the bare transport bearer. Refuse it
    // at the proxy instead of letting a bearer-only mutation reach the host.
    if (!safeHeaders.has("x-hsm-principal-token")
        && req.method !== "GET"
        && req.method !== "HEAD") {
      return Response.json(
        { error: "an authenticated company session is required for this operation" },
        { status: 403 },
      );
    }
  }
  const makeAttemptInit = (): RequestInit => {
    const init: RequestInit = {
      method: req.method,
      headers: new Headers(safeHeaders),
      redirect: "manual",
    };
    if (req.method !== "GET" && req.method !== "HEAD") {
      init.body = forwardedBody ? Uint8Array.from(forwardedBody).buffer : null;
    }
    return init;
  };
  const fetchUpstream = async (): Promise<Response> => {
    const abort = new AbortController();
    const timeout = setTimeout(() => abort.abort(), UPSTREAM_TIMEOUT_MS);
    try {
      return await fetch(dest, { ...makeAttemptInit(), signal: abort.signal });
    } finally {
      clearTimeout(timeout);
    }
  };
  let res: Response;
  try {
    res = await fetchUpstream();
    if (evictRejectedTaskCredential && res.status === 401) evictRejectedTaskCredential();
    if (recoverHumanCredential) {
      let recovered;
      try {
        recovered = await retrySafeCompanyReadAfterUnauthorized({
          response: res,
          safeRead: safeReadRetry,
          refreshCredential: recoverHumanCredential,
          retryRequest: fetchUpstream,
        });
      } catch (error) {
        ledgerProxyRefusal(humanCompanyId!, "company_credential_refused", requestCompanyId);
        return companySessionRecoveryResponse(
          error instanceof CompanyCredentialExchangeError ? error.status : 503,
        );
      }
      res = recovered.response;
      if (recovered.retried && res.status === 401) {
        await res.body?.cancel().catch(() => undefined);
        ledgerProxyRefusal(humanCompanyId!, "company_credential_refused", requestCompanyId);
        return Response.json({
          error: "We couldn’t verify your access to this company after refreshing your session. Reconnect, or ask a company admin to confirm your membership.",
          code: "company_session_reauthorization_required",
          recovery: "Use the company selector to reconnect. If access still fails, ask a company admin to confirm this device and membership.",
        }, { status: 401 });
      }
    }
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
  }
  const out = sanitizeProxyResponseHeaders(res.headers);
  return new Response(res.body, {
    status: res.status,
    statusText: res.statusText,
    headers: out,
  });
}

function resolveTaskCompanyId(taskId: string): Promise<string | null> {
  return lookupTaskCompanyId(UPSTREAM, taskId);
}

type Ctx = { params: Promise<{ path?: string[] }> };

async function handle(req: NextRequest, ctx: Ctx) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }
  const { path } = await ctx.params;
  return proxyToRust(req, path ?? []);
}

export const GET = handle;
export const HEAD = handle;
export const POST = handle;
export const PUT = handle;
export const PATCH = handle;
export const DELETE = handle;

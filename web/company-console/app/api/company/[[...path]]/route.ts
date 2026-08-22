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
import {
  declaredBodyTooLarge,
  readBoundedBody,
  readBoundedUtf8Body,
} from "@/app/lib/integration-import";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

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
  const principalToken = req.cookies.get(PRINCIPAL_COOKIE)?.value?.trim();
  const boundCompanyId = normalizeCompanyId(req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value);
  const pathCompanyId = principalToken && boundCompanyId
    ? await resolveProxyPrincipalCompany(pathSegments, boundCompanyId, resolveTaskCompanyId)
    : null;
  const principalCompanyId = pathCompanyId
    ?? controlV2RequestCompany(pathSegments, forwardedBody);
  if (principalToken && boundCompanyId && principalCompanyId === boundCompanyId) {
    safeHeaders.set("x-hsm-principal-token", principalToken);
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

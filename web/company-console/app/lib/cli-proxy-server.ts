import type { NextRequest } from "next/server";

import { normalizeCompanyId, resolveProxyPrincipalCompany } from "@/app/lib/proxy-safety";
import { lookupTaskCompanyId } from "@/app/lib/task-company-lookup";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const MAX_BODY_BYTES = 8 * 1024 * 1024;
/** Must match `ACCESS_PREFIX` in src/company_os/agent_app_auth.rs. */
const AGENT_APP_ACCESS_PREFIX = "hsmaa_";

/** Company-agnostic reads that carry no tenant data. */
const UNSCOPED_READS = new Set(["health", "operator-vocabulary", "operator-utilities"]);

/**
 * The company a CLI request addresses, or null when it addresses none, more
 * than one, or one other than the CLI session's company.
 *
 * The proxy lends the host transport bearer, so it must never forward a request
 * whose company it cannot name: Company OS reads that sit behind the bearer
 * alone would otherwise serve any tenant (2026-09-30 teardown, LB-1). The
 * presented access token is authenticated by Company OS itself against the
 * company named here.
 */
async function requestScope(
  scoped: string[],
  method: string,
  search: URLSearchParams,
  body: Uint8Array | null,
  bound: string,
): Promise<"company" | "unscoped" | null> {
  if (scoped.includes("human-access")) return null;
  if (scoped[0] === "companies" || scoped[0] === "tasks") {
    const resolved = await resolveProxyPrincipalCompany(scoped, bound, (taskId) =>
      lookupTaskCompanyId(UPSTREAM, taskId),
    );
    if (resolved !== bound) return null;
    const queryCompany = search.get("company_id");
    return queryCompany === null || normalizeCompanyId(queryCompany) === bound ? "company" : null;
  }
  if ((method === "GET" || method === "HEAD") && scoped.length === 1 && UNSCOPED_READS.has(scoped[0])) {
    return "unscoped";
  }
  if (scoped[0] === "hitl") {
    const named = method === "GET" || method === "HEAD" ? search.get("company_id") : bodyCompanyId(body);
    return normalizeCompanyId(named) === bound ? "company" : null;
  }
  return null;
}

function bodyCompanyId(body: Uint8Array | null): string | null {
  if (!body) return null;
  try {
    const parsed: unknown = JSON.parse(new TextDecoder().decode(body));
    return isRecordValue(parsed) && isStringValue(parsed.company_id) ? parsed.company_id : null;
  } catch {
    return null;
  }
}

export async function proxy(req: NextRequest, context: { params: Promise<{ path?: string[] }> }): Promise<Response> {
  const authorization = req.headers.get("authorization") ?? "";
  const accessToken = authorization.match(/^Bearer ([A-Za-z0-9_-]{32,512})$/)?.[1];
  if (!accessToken) return Response.json({ error: "A Company OS CLI access token is required" }, { status: 401 });
  // An outside agent's access token is issued for the MCP bridge only. Its
  // prefix is part of the hashed secret, so it cannot be stripped to pass here.
  if (accessToken.startsWith(AGENT_APP_ACCESS_PREFIX)) {
    return Response.json(
      { error: "Outside-agent tokens work only through the Company OS MCP server", code: "agent_app_token_refused" },
      { status: 403 },
    );
  }
  const boundCompanyId = normalizeCompanyId(req.headers.get("x-hsm-principal-company-id"));
  if (!boundCompanyId) {
    return Response.json(
      { error: "A Company OS CLI request must name its company", code: "cli_company_binding_required" },
      { status: 401 },
    );
  }
  const segments = (await context.params).path ?? [];
  if (segments.length < 2 || segments[0] !== "api" || segments[1] !== "company" || segments.some((part) => !part || part === "." || part === "..")) {
    return Response.json({ error: "CLI proxy accepts only Company OS API paths" }, { status: 404 });
  }
  const serviceBearer = (process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? "").trim();
  if (!serviceBearer) return Response.json({ error: "Company OS transport authentication is not configured" }, { status: 503 });
  let body: Uint8Array | null = null;
  if (req.method !== "GET" && req.method !== "HEAD") {
    const bytes = new Uint8Array(await req.arrayBuffer());
    if (bytes.byteLength > MAX_BODY_BYTES) return Response.json({ error: "request body too large" }, { status: 413 });
    body = bytes;
  }
  const scope = await requestScope(segments.slice(2), req.method, req.nextUrl.searchParams, body, boundCompanyId);
  if (!scope) {
    return Response.json(
      { error: "This request is outside the CLI session's company", code: "cli_scope_refused" },
      { status: 403 },
    );
  }
  const upstreamUrl = new URL(`${UPSTREAM}/${segments.map(encodeURIComponent).join("/")}`);
  upstreamUrl.search = req.nextUrl.search;
  const headers = new Headers({ accept: "application/json" });
  headers.set("authorization", `Bearer ${serviceBearer}`);
  headers.set("x-hsm-principal-token", accessToken);
  headers.set("x-hsm-principal-company-id", boundCompanyId);
  const contentType = req.headers.get("content-type");
  if (contentType) headers.set("content-type", contentType);
  for (const name of ["idempotency-key", "x-hsm-command-id", "x-hsm-request-id"]) {
    const value = req.headers.get(name);
    if (value) headers.set(name, value.slice(0, 256));
  }
  const upstream = await fetch(upstreamUrl, {
    method: req.method,
    headers,
    body: body ? new Uint8Array(body).buffer : undefined,
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(120_000),
  });
  const responseHeaders = new Headers();
  const upstreamType = upstream.headers.get("content-type");
  if (upstreamType) responseHeaders.set("content-type", upstreamType);
  responseHeaders.set("cache-control", "no-store");
  return new Response(upstream.body, { status: upstream.status, headers: responseHeaders });
}

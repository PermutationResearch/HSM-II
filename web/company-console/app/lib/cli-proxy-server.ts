import type { NextRequest } from "next/server";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const CLI_RESOURCES = new Set([
  "agent-runs", "beads", "commands", "customer-requests", "customers",
  "dashboard", "document-profile", "email", "flywheel", "mcp", "memory",
  "operator", "receipts", "recovery-executions", "run-forks", "runs",
  "subagent-spawns", "tasks", "tools", "traces", "workflow-approvals",
]);

async function validCliSession(serviceBearer: string, companyId: string, accessToken: string): Promise<boolean> {
  const response = await fetch(`${UPSTREAM}/api/company/cli-auth/session`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${serviceBearer}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({ company_id: companyId, refresh_token: accessToken }),
    redirect: "error",
    cache: "no-store",
    signal: AbortSignal.timeout(15_000),
  });
  if (response.status === 401 || response.status === 403) return false;
  if (!response.ok) throw new Error(`CLI session check failed: HTTP ${response.status}`);
  const raw = await response.text();
  if (Buffer.byteLength(raw, "utf8") > 64 * 1024) throw new Error("CLI session check exceeded 64 KiB");
  const session: unknown = JSON.parse(raw);
  return typeof session === "object" && session !== null &&
    "authenticated" in session && session.authenticated === true &&
    "company_id" in session && session.company_id === companyId &&
    "scopes" in session && Array.isArray(session.scopes) && session.scopes.length > 0;
}

export async function proxy(req: NextRequest, context: { params: Promise<{ path?: string[] }> }): Promise<Response> {
  const authorization = req.headers.get("authorization") ?? "";
  const accessToken = authorization.match(/^Bearer ([A-Za-z0-9_-]{32,512})$/)?.[1];
  if (!accessToken) return Response.json({ error: "A Company OS CLI access token is required" }, { status: 401 });
  const segments = (await context.params).path ?? [];
  if (segments.length < 2 || segments[0] !== "api" || segments[1] !== "company" || segments.some((part) => !part || part === "." || part === "..")) {
    return Response.json({ error: "CLI proxy accepts only Company OS API paths" }, { status: 404 });
  }
  const companyId = req.headers.get("x-hsm-principal-company-id")?.trim().toLowerCase() ?? "";
  if (!COMPANY_ID.test(companyId)) {
    return Response.json({ code: "cli_company_required", error: "CLI company identity is required" }, { status: 400 });
  }
  if (segments[2] !== "companies" || segments[3]?.toLowerCase() !== companyId ||
      (segments[4] && !CLI_RESOURCES.has(segments[4])) ||
      (segments.length === 4 && req.method !== "GET") ||
      ((segments[4] === "workflow-approvals" || segments[4] === "operator") && req.method !== "GET")) {
    return Response.json({ code: "cli_route_refused", error: "CLI route is outside the company session" }, { status: 403 });
  }
  const queryCompanyIds = req.nextUrl.searchParams.getAll("company_id");
  if (queryCompanyIds.some((value) => value.toLowerCase() !== companyId)) {
    return Response.json({ code: "cli_route_refused", error: "CLI route is outside the company session" }, { status: 403 });
  }
  const upstreamUrl = new URL(`${UPSTREAM}/${segments.map(encodeURIComponent).join("/")}`);
  upstreamUrl.search = req.nextUrl.search;
  const serviceBearer = (process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? "").trim();
  if (!serviceBearer) return Response.json({ error: "Company OS transport authentication is not configured" }, { status: 503 });
  try {
    if (!await validCliSession(serviceBearer, companyId, accessToken)) {
      return Response.json({ code: "cli_session_invalid", error: "CLI session is invalid or expired" }, { status: 401 });
    }
  } catch {
    return Response.json({ code: "cli_session_unavailable", error: "CLI session could not be checked" }, { status: 503 });
  }
  const headers = new Headers({ accept: "application/json" });
  headers.set("authorization", `Bearer ${serviceBearer}`);
  headers.set("x-hsm-principal-token", accessToken);
  headers.set("x-hsm-principal-company-id", companyId);
  const contentType = req.headers.get("content-type");
  if (contentType) headers.set("content-type", contentType);
  for (const name of ["idempotency-key", "x-hsm-command-id", "x-hsm-request-id"]) {
    const value = req.headers.get(name);
    if (value) headers.set(name, value.slice(0, 256));
  }
  const upstream = await fetch(upstreamUrl, {
    method: req.method,
    headers,
    body: req.method === "GET" || req.method === "HEAD" ? undefined : await req.arrayBuffer(),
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

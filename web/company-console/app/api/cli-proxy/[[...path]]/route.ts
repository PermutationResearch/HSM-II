import type { NextRequest } from "next/server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const COMPANY_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

export async function proxy(req: NextRequest, context: { params: Promise<{ path?: string[] }> }): Promise<Response> {
  const authorization = req.headers.get("authorization") ?? "";
  const accessToken = authorization.match(/^Bearer ([A-Za-z0-9_-]{32,512})$/)?.[1];
  if (!accessToken) return Response.json({ error: "A Company OS CLI access token is required" }, { status: 401 });
  const segments = (await context.params).path ?? [];
  if (segments.length < 2 || segments[0] !== "api" || segments[1] !== "company" || segments.some((part) => !part || part === "." || part === "..")) {
    return Response.json({ error: "CLI proxy accepts only Company OS API paths" }, { status: 404 });
  }
  const upstreamUrl = new URL(`${UPSTREAM}/${segments.map(encodeURIComponent).join("/")}`);
  upstreamUrl.search = req.nextUrl.search;
  const headers = new Headers({ accept: "application/json" });
  const serviceBearer = (process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? "").trim();
  if (!serviceBearer) return Response.json({ error: "Company OS transport authentication is not configured" }, { status: 503 });
  headers.set("authorization", `Bearer ${serviceBearer}`);
  headers.set("x-hsm-principal-token", accessToken);
  const companyId = req.headers.get("x-hsm-principal-company-id")?.trim() ?? "";
  if (COMPANY_ID.test(companyId)) headers.set("x-hsm-principal-company-id", companyId.toLowerCase());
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

export const GET = proxy;
export const POST = proxy;
export const PATCH = proxy;
export const PUT = proxy;
export const DELETE = proxy;

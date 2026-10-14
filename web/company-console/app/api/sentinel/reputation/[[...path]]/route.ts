import { sentinelReputationRequest } from "@/app/lib/sentinel-reputation-server";
import { NextRequest, NextResponse } from "next/server";
import { assertUrlAllowed, rateLimitFromRequest, strictSecurityEnabled } from "@/app/lib/strict-security";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";

const SENTINEL_REPUTATION_PROXY_TIMEOUT_MS = 5_000;

function validateProxyRequest(req: NextRequest, path: string[]): NextResponse | null {
  const method = req.method.toUpperCase();
  if (method !== "GET" && method !== "HEAD") {
    return NextResponse.json({ error: "Method not allowed" }, { status: 405, headers: { Allow: "GET, HEAD" } });
  }
  if (path.length !== 1 || path[0] !== "reputation") {
    return NextResponse.json({ error: "Unknown Sentinel reputation endpoint" }, { status: 404 });
  }
  const query = req.nextUrl.searchParams.get("query") ?? "";
  if (!query.trim()) {
    return NextResponse.json({ error: "query is required" }, { status: 400 });
  }
  if (query.length > 512) {
    return NextResponse.json({ error: "query exceeds maximum length" }, { status: 413 });
  }
  return null;
}

async function proxy(req: NextRequest, path: string[] = []): Promise<NextResponse> {
  const invalid = validateProxyRequest(req, path);
  if (invalid) return invalid;

  let request: ReturnType<typeof sentinelReputationRequest>;
  try { request = sentinelReputationRequest(req.nextUrl.searchParams.get("query") ?? ""); }
  catch { return NextResponse.json({ error: "Sentinel reputation is not configured" }, { status: 503 }); }
  const upstreamUrl = new URL(request.url);
  if (strictSecurityEnabled()) {
    const rl = await rateLimitFromRequest(req, "sentinel-proxy");
    if (!rl.ok) {
      return NextResponse.json({ error: "Rate limit exceeded", retry_after_ms: rl.retryAfterMs ?? 0 }, { status: 429 });
    }
    const deny = assertUrlAllowed(upstreamUrl.toString());
    if (deny) {
      return NextResponse.json({ error: deny }, { status: 403 });
    }
  }
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), SENTINEL_REPUTATION_PROXY_TIMEOUT_MS);
  try {
    const res = await fetch(upstreamUrl.toString(), {
      method: req.method.toUpperCase(),
      headers: request.headers,
      redirect: "error",
      signal: ctrl.signal,
    });
    const text = await res.text().catch(() => "");
    return new NextResponse(text, {
      status: res.status,
      headers: { "Content-Type": res.headers.get("content-type") ?? "application/json" },
    });
  } catch {
    return NextResponse.json(
      { error: "Sentinel reputation upstream unavailable" },
      { status: 502 },
    );
  } finally {
    clearTimeout(timer);
  }
}

function authGuard(req: NextRequest): Response | null {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  return null;
}

export async function GET(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}
export async function HEAD(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}
export async function POST(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}
export async function PUT(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}
export async function PATCH(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}
export async function DELETE(req: NextRequest, ctx: { params: Promise<{ path?: string[] }> }) {
  const deny = authGuard(req); if (deny) return deny;
  const { path = [] } = await ctx.params;
  return proxy(req, path);
}

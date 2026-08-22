import type { NextRequest } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  buildScopedUpstreamUrl,
  sanitizeProxyRequestHeaders,
  sanitizeProxyResponseHeaders,
} from "@/app/lib/proxy-safety";
import { declaredBodyTooLarge, readBoundedBody } from "@/app/lib/integration-import";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const MAX_PROXY_BODY_BYTES = 8 * 1024 * 1024;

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

async function proxyToRust(req: NextRequest, pathSegments: string[]): Promise<Response> {
  let dest: string;
  try {
    dest = buildScopedUpstreamUrl(UPSTREAM, "/api/console", pathSegments, req.nextUrl.search);
  } catch {
    return Response.json({ error: "invalid Console proxy path" }, { status: 400 });
  }
  const headers = new Headers();
  req.headers.forEach((value, key) => {
    const k = key.toLowerCase();
    if (!HOP_BY_HOP.has(k) && k !== "host") {
      headers.set(key, value);
    }
  });
  // The browser authenticates to Next with OPERATOR_SECRET (verifyOperatorToken
  // above). Rust has a separate transport credential which must never reach
  // browser JavaScript, so replace — never forward — the browser's own
  // Authorization header here. Same contract as the /api/company proxy.
  //
  // hsm-cjq0: the console's POST routes now require this bearer upstream. Before
  // that they were unauthenticated at the Rust listener, and this proxy was the
  // only thing checking anything at all.
  const safeHeaders = sanitizeProxyRequestHeaders(headers);
  const upstreamBearer = (
    process.env.HSM_COMPANY_API_BEARER_TOKEN ?? process.env.HSM_COMPANY_API_TOKEN ?? ""
  ).trim();
  if (upstreamBearer) safeHeaders.set("authorization", `Bearer ${upstreamBearer}`);
  const init: RequestInit = {
    method: req.method,
    headers: safeHeaders,
    redirect: "manual",
  };
  if (req.method !== "GET" && req.method !== "HEAD") {
    if (declaredBodyTooLarge(req.headers, MAX_PROXY_BODY_BYTES)) {
      return Response.json({ error: "request body too large" }, { status: 413 });
    }
    const body = await readBoundedBody(req.body, MAX_PROXY_BODY_BYTES);
    if (!body.ok) {
      return Response.json({ error: "request body too large" }, { status: 413 });
    }
    init.body = new Uint8Array(body.bytes).buffer;
  }
  const res = await fetch(dest, init);
  const out = sanitizeProxyResponseHeaders(res.headers);
  return new Response(res.body, {
    status: res.status,
    statusText: res.statusText,
    headers: out,
  });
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

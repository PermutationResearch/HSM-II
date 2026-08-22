import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  companyOsServerFetch,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import {
  buildScopedUpstreamUrl,
  normalizeCompanyId,
  sanitizeProxyResponseHeaders,
} from "@/app/lib/proxy-safety";
import { declaredBodyTooLarge, readBoundedBody } from "@/app/lib/integration-import";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const PRINCIPAL_COOKIE = "hsm_principal_token";
const PRINCIPAL_COMPANY_COOKIE = "hsm_principal_company_id";
const MAX_BODY_BYTES = 8 * 1024 * 1024;
const UPSTREAM_TIMEOUT_MS = 30_000;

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

/** POST proxy for memory row delete (avoids DELETE stripped by intermediaries). */
export async function POST(
  req: NextRequest,
  ctx: { params: Promise<{ companyId: string; memoryId: string }> },
) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }

  const params = await ctx.params;
  const companyId = normalizeCompanyId(params.companyId);
  const memoryId = normalizeCompanyId(params.memoryId);
  if (!companyId || !memoryId) {
    return Response.json({ error: "invalid companyId or memoryId" }, { status: 400 });
  }
  const dest = buildScopedUpstreamUrl(
    UPSTREAM,
    "/api/company",
    ["companies", companyId, "memory", memoryId, "delete"],
    req.nextUrl.search,
  );
  const headers = new Headers();
  req.headers.forEach((value, key) => {
    const k = key.toLowerCase();
    if (!HOP_BY_HOP.has(k) && k !== "host") {
      headers.set(key, value);
    }
  });
  if (declaredBodyTooLarge(req.headers, MAX_BODY_BYTES)) {
    return Response.json({ error: "request body too large" }, { status: 413 });
  }
  const body = await readBoundedBody(req.body, MAX_BODY_BYTES);
  if (!body.ok) return Response.json({ error: "request body too large" }, { status: 413 });
  const abort = new AbortController();
  const timeout = setTimeout(() => abort.abort(), UPSTREAM_TIMEOUT_MS);
  let res: Response;
  try {
    res = await withCompanyOsPrincipal(req.cookies.get(PRINCIPAL_COOKIE)?.value, () =>
      companyOsServerFetch(dest, {
        method: "POST",
        headers,
        body: body.bytes.byteLength ? new Uint8Array(body.bytes).buffer : undefined,
        redirect: "manual",
        signal: abort.signal,
      }), req.cookies.get(PRINCIPAL_COMPANY_COOKIE)?.value,
    );
  } catch (error) {
    return Response.json(
      { error: "Company OS API unavailable", detail: error instanceof Error ? error.message : String(error) },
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

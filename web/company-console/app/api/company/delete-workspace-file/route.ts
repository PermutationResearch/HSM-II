import type { NextRequest } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import {
  companyOsServerFetch,
  withCompanyOsPrincipal,
} from "@/app/lib/company-os-server-auth";
import {
  buildScopedUpstreamUrl,
  parseWorkspaceDeleteBody,
  sanitizeProxyResponseHeaders,
} from "@/app/lib/proxy-safety";
import { declaredBodyTooLarge, readBoundedUtf8Body } from "@/app/lib/integration-import";
import { isJsonValue, type JsonValue } from "@/app/lib/json-value";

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

/**
 * Flat POST proxy for workspace file delete. Static segment wins over `[[...path]]`, avoiding
 * Next.js 404s on deep routes like `.../companies/[id]/workspace/file/delete` in some setups.
 */
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }

  if (declaredBodyTooLarge(req.headers, MAX_BODY_BYTES)) {
    return Response.json({ error: "request body too large" }, { status: 413 });
  }
  const body = await readBoundedUtf8Body(req.body, MAX_BODY_BYTES);
  if (!body.ok) {
    return Response.json({ error: "request body too large" }, { status: 413 });
  }
  let parsed: JsonValue | null = null;
  try {
    const candidate = JSON.parse(body.text);
    if (!isJsonValue(candidate)) {
      return Response.json({ error: "invalid JSON body" }, { status: 400 });
    }
    parsed = candidate;
  } catch {
    return Response.json({ error: "invalid JSON body" }, { status: 400 });
  }
  const request = parseWorkspaceDeleteBody(parsed);
  if (!request) {
    return Response.json({ error: "companyId and path are required" }, { status: 400 });
  }
  const { companyId, path: relPath } = request;

  const dest = buildScopedUpstreamUrl(
    UPSTREAM,
    "/api/company",
    ["companies", companyId, "workspace", "file", "delete"],
    req.nextUrl.search,
  );
  const headers = new Headers();
  req.headers.forEach((value, key) => {
    const k = key.toLowerCase();
    if (
      !HOP_BY_HOP.has(k) &&
      k !== "host" &&
      k !== "content-length" &&
      k !== "content-type"
    ) {
      headers.set(key, value);
    }
  });
  headers.set("Content-Type", "application/json");

  const abort = new AbortController();
  const timeout = setTimeout(() => abort.abort(), UPSTREAM_TIMEOUT_MS);
  let res: Response;
  try {
    res = await withCompanyOsPrincipal(req.cookies.get(PRINCIPAL_COOKIE)?.value, () =>
      companyOsServerFetch(dest, {
        method: "POST",
        headers,
        body: JSON.stringify({ path: relPath }),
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

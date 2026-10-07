import type { NextRequest } from "next/server";

import {
  inviteCookieName,
  isInviteCode,
  issuerUrl,
  normalizeCompanyIdParam,
  resourceUrl,
} from "@/app/lib/customer-agent-oauth";
import {
  customerAgentUpstream,
  NO_STORE,
  readParams,
  requestOrigin,
  sameOrigin,
  upstreamUnavailable,
} from "@/app/lib/customer-agent-upstream";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

type RouteContext = { params: Promise<{ companyId: string }> };

async function checkInvite(companyId: string, inviteCode: string) {
  const upstream = await customerAgentUpstream(companyId, "oauth/invite-check", {
    method: "POST",
    body: { inviteCode },
  });
  const parsed: unknown = await upstream.json().catch(() => null);
  return { ok: upstream.ok, body: isRecordValue(parsed) ? parsed : {} };
}

/**
 * Redeem the invite link: the code arrives in the page's URL fragment (never
 * in a server log) and is kept in an HttpOnly cookie until the customer
 * approves an agent. Nothing is consumed here.
 */
export async function POST(req: NextRequest, context: RouteContext) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404, headers: NO_STORE });
  if (!sameOrigin(req)) return Response.json({ error: "cross_origin" }, { status: 403, headers: NO_STORE });
  const params = await readParams(req);
  const code = params && !(params instanceof URLSearchParams) ? params.code : undefined;
  if (!isInviteCode(code)) {
    return Response.json({ error: "invite_invalid_or_expired" }, { status: 400, headers: NO_STORE });
  }
  let checked: Awaited<ReturnType<typeof checkInvite>>;
  try {
    checked = await checkInvite(companyId, code);
  } catch {
    return upstreamUnavailable();
  }
  if (!checked.ok) {
    return Response.json({ error: "invite_invalid_or_expired" }, { status: 400, headers: NO_STORE });
  }
  const origin = requestOrigin(req);
  const expiresAt = isStringValue(checked.body.expiresAt) ? Date.parse(checked.body.expiresAt) : Number.NaN;
  const maxAge = Number.isFinite(expiresAt)
    ? Math.max(60, Math.min(72 * 3600, Math.floor((expiresAt - Date.now()) / 1000)))
    : 3600;
  const response = Response.json(
    {
      ok: true,
      companyName: checked.body.companyName ?? null,
      customerName: checked.body.customerName ?? null,
      expiresAt: checked.body.expiresAt ?? null,
      issuer: issuerUrl(origin, companyId),
      resource: resourceUrl(origin, companyId),
    },
    { headers: NO_STORE },
  );
  const secure = req.nextUrl.protocol === "https:" || req.headers.get("x-forwarded-proto") === "https";
  response.headers.append(
    "set-cookie",
    `${inviteCookieName(companyId)}=${code}; Path=/; Max-Age=${maxAge}; HttpOnly; SameSite=Lax${secure ? "; Secure" : ""}`,
  );
  return response;
}

/** Whether this browser holds a still-valid invite for the company. */
export async function GET(req: NextRequest, context: RouteContext) {
  const companyId = normalizeCompanyIdParam((await context.params).companyId);
  if (!companyId) return Response.json({ error: "not_found" }, { status: 404, headers: NO_STORE });
  const code = req.cookies.get(inviteCookieName(companyId))?.value;
  if (!isInviteCode(code)) return Response.json({ hasInvite: false }, { headers: NO_STORE });
  try {
    const checked = await checkInvite(companyId, code);
    if (!checked.ok) return Response.json({ hasInvite: false }, { headers: NO_STORE });
    return Response.json(
      {
        hasInvite: true,
        companyName: checked.body.companyName ?? null,
        customerName: checked.body.customerName ?? null,
      },
      { headers: NO_STORE },
    );
  } catch {
    return upstreamUnavailable();
  }
}

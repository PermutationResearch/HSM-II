import type { NextRequest } from "next/server";

import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

/**
 * Proxy GET /api/fleet → hsm_console `/api/company/telemetry/v1/fleet`.
 * The operator token gates the page; the Rust bearer is attached server-side.
 * Only a collector instance has rows; every other instance answers an empty
 * fleet, which the page renders as "this instance is not a collector".
 */
export async function GET(req: NextRequest): Promise<Response> {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  const limit = req.nextUrl.searchParams.get("limit");
  const query = limit && /^\d{1,4}$/.test(limit) ? `?limit=${limit}` : "";
  try {
    const res = await companyOsServerFetch(
      `${UPSTREAM}/api/company/telemetry/v1/fleet${query}`,
      { cache: "no-store" },
    );
    const body = await res.text();
    return new Response(body, {
      status: res.status,
      headers: {
        "Content-Type": res.headers.get("content-type") ?? "application/json; charset=utf-8",
      },
    });
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return Response.json(
      { error: "Fleet telemetry service unreachable", detail, upstream: UPSTREAM },
      { status: 503 },
    );
  }
}

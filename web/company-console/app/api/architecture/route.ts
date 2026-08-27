import type { NextRequest } from "next/server";

import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

/** Proxy GET /api/architecture → hsm_console (System / Architecture workspace page). */
export async function GET(req: NextRequest): Promise<Response> {
  if (!verifyOperatorToken(req)) return unauthorizedResponse("json");
  try {
    const res = await fetch(`${UPSTREAM}/api/architecture`, { cache: "no-store" });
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
      {
        error: "Architecture service unreachable",
        detail,
        upstream: UPSTREAM,
      },
      { status: 503 },
    );
  }
}

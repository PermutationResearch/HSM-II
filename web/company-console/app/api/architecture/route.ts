import type { NextRequest } from "next/server";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

export async function GET(req: NextRequest) {
  try {
    const res = await fetch(`${UPSTREAM}/api/architecture${req.nextUrl.search}`, {
      method: "GET",
    });
    const body = await res.arrayBuffer();
    const headers = new Headers();
    const ct = res.headers.get("content-type");
    if (ct) headers.set("content-type", ct);
    return new Response(body, { status: res.status, headers });
  } catch {
    return new Response(JSON.stringify({ error: "architecture endpoint unavailable" }), {
      status: 503,
      headers: { "content-type": "application/json" },
    });
  }
}

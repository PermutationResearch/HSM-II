import { NextResponse } from "next/server";

import { buildAgentChatRuntimeSnapshot } from "@/app/lib/agent-chat-runtime";
import { unauthorizedResponse, verifyOperatorToken } from "@/app/lib/auth";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? process.env.HSM_URL ?? "http://127.0.0.1:3847").replace(
  /\/+$/,
  "",
);

/** GET /api/agent-chat-runtime — chat + worker LLM snapshot for operator UI demos. */
export async function GET(request: Request) {
  if (!verifyOperatorToken(request)) return unauthorizedResponse("json");
  const snapshot = await buildAgentChatRuntimeSnapshot(UPSTREAM);
  return NextResponse.json(snapshot, {
    headers: { "Cache-Control": "no-store" },
  });
}

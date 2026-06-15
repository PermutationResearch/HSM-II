/**
 * POST /api/operator-dictation
 *
 * FreeFlow-inspired operator dictation for Company OS agent-chat:
 * - JSON body with `transcript` (browser STT), or
 * - multipart form with `audio` (Groq whisper STT fallback)
 * - optional Ollama cleanup with company vocabulary
 */
import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { processOperatorDictation } from "@/app/lib/operator-dictation-server";
import { rateLimitFromRequest } from "@/app/lib/strict-security";

export const maxDuration = 60;

const MAX_DICTATION_REQUEST_BYTES = 32 * 1024 * 1024;
const MAX_AUDIO_BYTES = 25 * 1024 * 1024;
const MAX_TRANSCRIPT_CHARS = 50_000;

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) && n > MAX_DICTATION_REQUEST_BYTES;
}

async function readJsonBody(req: NextRequest) {
  return (await req.json().catch(() => ({}))) as Record<string, unknown>;
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();

  const rl = await rateLimitFromRequest(req, "operator-dictation");
  if (!rl.ok) {
    return NextResponse.json({ error: "Rate limit exceeded" }, { status: 429 });
  }

  if (requestBodyTooLarge(req)) {
    return NextResponse.json(
      { error: `request body exceeds maximum size (${MAX_DICTATION_REQUEST_BYTES} bytes)` },
      { status: 413 },
    );
  }

  const contentType = req.headers.get("content-type") ?? "";

  try {
    if (contentType.includes("multipart/form-data")) {
      const form = await req.formData();
      const companyId = String(form.get("companyId") ?? "").trim();
      if (!companyId) {
        return NextResponse.json({ error: "companyId required" }, { status: 400 });
      }

      const audioEntry = form.get("audio");
      if (!(audioEntry instanceof Blob) || audioEntry.size === 0) {
        return NextResponse.json({ error: "audio file required" }, { status: 400 });
      }
      if (audioEntry.size > MAX_AUDIO_BYTES) {
        return NextResponse.json(
          { error: `audio file exceeds maximum size (${MAX_AUDIO_BYTES} bytes)` },
          { status: 413 },
        );
      }

      const buffer = Buffer.from(await audioEntry.arrayBuffer());
      const result = await processOperatorDictation({
        companyId,
        audio: buffer,
        audioFileName: "dictation.webm",
        audioMimeType: audioEntry.type || "audio/webm",
        context: String(form.get("context") ?? ""),
        destination: String(form.get("destination") ?? ""),
        persona: String(form.get("persona") ?? ""),
        taskTitle: String(form.get("taskTitle") ?? ""),
      });

      return NextResponse.json(result);
    }

    const body = await readJsonBody(req);
    const companyId = typeof body.companyId === "string" ? body.companyId.trim() : "";
    if (!companyId) {
      return NextResponse.json({ error: "companyId required" }, { status: 400 });
    }

    const transcript = typeof body.transcript === "string" ? body.transcript : "";
    if (transcript.length > MAX_TRANSCRIPT_CHARS) {
      return NextResponse.json(
        { error: `transcript exceeds maximum length (${MAX_TRANSCRIPT_CHARS} characters)` },
        { status: 413 },
      );
    }
    const skipCleanup = body.skipCleanup === true;

    const result = await processOperatorDictation({
      companyId,
      transcript,
      context: typeof body.context === "string" ? body.context : undefined,
      destination: typeof body.destination === "string" ? body.destination : undefined,
      persona: typeof body.persona === "string" ? body.persona : undefined,
      taskTitle: typeof body.taskTitle === "string" ? body.taskTitle : undefined,
      skipCleanup,
    });

    return NextResponse.json(result);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.warn("[operator-dictation]", message);
    return NextResponse.json({ error: message }, { status: 502 });
  }
}

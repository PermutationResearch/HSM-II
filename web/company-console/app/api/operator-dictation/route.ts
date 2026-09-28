/**
 * POST /api/operator-dictation
 *
 * FreeFlow-inspired operator dictation for Company OS agent-chat:
 * - JSON body with `transcript` (browser STT), or
 * - multipart form with `audio` (local Parakeet Redux by default, or configured Groq STT)
 * - optional Ollama cleanup with company vocabulary
 */
import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { processOperatorDictation } from "@/app/lib/operator-dictation-server";
import { rateLimitFromRequest } from "@/app/lib/strict-security";
import { asObject } from "@/app/lib/runtime-contract";
import { isStringValue } from "@/app/lib/json-value";
import type { JsonObject } from "@/app/lib/json-value";

export const maxDuration = 180;

const MAX_DICTATION_REQUEST_BYTES = 32 * 1024 * 1024;
const MAX_AUDIO_BYTES = 25 * 1024 * 1024;
const MAX_TRANSCRIPT_CHARS = 50_000;

function requestBodyTooLarge(req: NextRequest): boolean {
  const raw = req.headers.get("content-length");
  if (!raw) return false;
  const n = Number.parseInt(raw, 10);
  return Number.isFinite(n) && n > MAX_DICTATION_REQUEST_BYTES;
}

async function readJsonBody(req: NextRequest): Promise<JsonObject> {
  return asObject(await req.json().catch(() => ({}))) ?? {};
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
    const companyId = isStringValue(body.companyId) ? body.companyId.trim() : "";
    if (!companyId) {
      return NextResponse.json({ error: "companyId required" }, { status: 400 });
    }

    const transcript = isStringValue(body.transcript) ? body.transcript : "";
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
      context: isStringValue(body.context) ? body.context : undefined,
      destination: isStringValue(body.destination) ? body.destination : undefined,
      persona: isStringValue(body.persona) ? body.persona : undefined,
      taskTitle: isStringValue(body.taskTitle) ? body.taskTitle : undefined,
      skipCleanup,
    });

    return NextResponse.json(result);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    console.warn("[operator-dictation]", message);
    return NextResponse.json({ error: message }, { status: 502 });
  }
}

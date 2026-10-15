import { NextRequest, NextResponse } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { buildChatCompletionRequest, extractChatCompletionText } from "@/app/lib/agent-chat-provider.mjs";
import { readCompanyRuntimeChatBackend, readJsonCapped } from "@/app/lib/agent-chat-server";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";
import { declaredBodyTooLarge, readBoundedUtf8Body } from "@/app/lib/integration-import";
import { bindChatPrincipal, rateLimitFromRequest } from "@/app/lib/strict-security";
import { EFFECTCRAFT_PLAN_PROMPT, parseEffectcraftPlan } from "@/app/lib/effectcraft-plan";

import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

export const maxDuration = 60;
export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();
  if (declaredBodyTooLarge(req.headers, 24 * 1024)) return NextResponse.json({ error: "Request too large" }, { status: 413 });
  if (!(await rateLimitFromRequest(req, "effectcraft-plan")).ok) return NextResponse.json({ error: "Rate limit exceeded" }, { status: 429 });
  const body = await readBoundedUtf8Body(req.body, 24 * 1024);
  if (!body.ok) return NextResponse.json({ error: "Request too large" }, { status: 413 });
  let input: JsonValue;
  try { input = JSON.parse(body.text); } catch { return NextResponse.json({ error: "Invalid JSON" }, { status: 400 }); }
  if (!isRecordValue(input)) return NextResponse.json({ error: "Invalid request" }, { status: 400 });
  const { companyId, request, brief } = input;
  if (!isStringValue(companyId) || !isStringValue(request) || !request.trim() || request.length > 2000 || !isStringValue(brief) || brief.length > 12000) return NextResponse.json({ error: "A company and a request are required; shorten the request or brief." }, { status: 400 });
  const binding = bindChatPrincipal(await resolveCompanyPrincipalSession(req), companyId);
  if (!binding.ok) return NextResponse.json({ error: binding.message }, { status: binding.status });
  try {
    const result = await withCompanyOsPrincipal(binding.session.token, async () => {
      const backend = readCompanyRuntimeChatBackend(companyId);
      const completion = buildChatCompletionRequest({ backend, messages: [{ role: "system", content: EFFECTCRAFT_PLAN_PROMPT }, { role: "user", content: JSON.stringify({ request, brief }) }], maxTokens: 800, temperature: 0.2, stream: false });
      const response = await companyOsServerFetch(completion.url, { method: "POST", headers: completion.headers, body: completion.body, signal: AbortSignal.timeout(45000) });
      if (!response.ok) throw new Error(`Company OS model request failed (${response.status}).`);
      const payload = await readJsonCapped(response, 128 * 1024);
      return { plan: parseEffectcraftPlan(JSON.parse(extractChatCompletionText(payload))), model: backend.model };
    }, binding.session.companyId);
    return NextResponse.json(result);
  } catch (error) {
    console.warn("[effectcraft-plan]", error instanceof Error ? error.message : "Generation failed");
    return NextResponse.json({ error: "Composition generation failed. Check the Company OS model service and retry." }, { status: 502 });
  }
}

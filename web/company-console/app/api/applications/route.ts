import { NextRequest } from "next/server";
import { readFileSync, statSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { resolveCompanyPrincipalSession } from "@/app/lib/human-session";
import { bindChatPrincipal } from "@/app/lib/strict-security";
import { companyOsServerFetch, withCompanyOsPrincipal } from "@/app/lib/company-os-server-auth";
import { readBoundedUtf8Body } from "@/app/lib/integration-import";
import { isJsonObject, isJsonValue, isJsonString, type JsonValue } from "@/app/lib/json-value";
import { applicationView, recoveryAction } from "@/app/lib/application-view";

export const runtime = "nodejs";
const upstream = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();
  // The browser cannot lend host authority cross-origin.
  const origin = req.headers.get("origin");
  if (origin && origin !== req.nextUrl.origin) return Response.json({ error: "Cross-origin application request refused" }, { status: 403 });
  const body = await readBoundedUtf8Body(req.body, 80 * 1024);
  if (!body.ok) return Response.json({ error: "Request too large" }, { status: 413 });
  let decoded: JsonValue;
  try { const value = JSON.parse(body.text); if (!isJsonValue(value)) throw new Error("Invalid JSON value"); decoded = value; } catch { return Response.json({ error: "Invalid JSON" }, { status: 400 }); }
  if (!isJsonObject(decoded)) return Response.json({ error: "Invalid request" }, { status: 400 });
  const input = decoded;
  const { companyId, namespace, applicationId, function: functionName, expectedVersion } = input;
  if (!isJsonString(companyId) || !isJsonString(namespace) || !/^[A-Za-z0-9_.:-]{1,128}$/.test(namespace)
      || !isJsonString(applicationId) || !/^[A-Za-z0-9_.:-]{1,256}$/.test(applicationId)) return Response.json({ error: "Invalid application identity" }, { status: 400 });
  const binding = bindChatPrincipal(await resolveCompanyPrincipalSession(req), companyId);
  if (!binding.ok) return Response.json({ error: binding.message }, { status: binding.status });
  let recovery: JsonValue | undefined;
  if (input.recovery !== undefined) {
    try { recovery = recoveryAction(input.recovery); }
    catch (cause) { return Response.json({ error: cause instanceof Error ? cause.message : "Invalid recovery request" }, { status: 400 }); }
  }
  try {
    const file = process.env.HSM_COMPANY_OS_APPLICATION_TOKEN_FILE;
    if (!file || statSync(file).size > 32 * 1024) throw new Error("Application authority is not configured");
    const token = JSON.parse(readFileSync(file, "utf8"));
    if (token.companyId !== companyId) return Response.json({ error: "Application authority belongs to another company" }, { status: 403 });
    return await withCompanyOsPrincipal(binding.session.token, async () => {
      const path = `${upstream}/api/company/companies/${encodeURIComponent(companyId)}/extensions/applications`;
      const inspection = await companyOsServerFetch(`${path}?namespace=${encodeURIComponent(namespace)}&applicationId=${encodeURIComponent(applicationId)}`, {
        headers: { "x-hsm-extension-capability-token": Buffer.from(JSON.stringify(token)).toString("base64") }, cache: "no-store", signal: AbortSignal.timeout(15000),
      });
      const payload = await inspection.json();
      if (!isJsonValue(payload)) throw new Error("Invalid application response");
      if (!inspection.ok) return Response.json(payload, { status: inspection.status });
      if (functionName === undefined && recovery === undefined) return Response.json(payload);
      const view = applicationView(payload);
      if (!view || (recovery === undefined && !view.screens.some(screen => screen.submit_function === functionName || screen.delete_function === functionName))) return Response.json({ error: "Function is not bound to an installed screen" }, { status: 403 });
      if (expectedVersion !== view.version) return Response.json({ error: "Application changed; refresh before submitting" }, { status: 409 });
      const response = await companyOsServerFetch(path, { method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ invocationId: randomUUID(), token, input: { operation: "application", namespace, applicationId, expectedVersion,
          action: recovery ?? { action: "call", function: functionName, input: input.input ?? null } } }), signal: AbortSignal.timeout(15000) });
      return Response.json(await response.json(), { status: response.status });
    }, companyId);
  } catch {
    return Response.json({ error: "Application host unavailable or authority not configured" }, { status: 503 });
  }
}

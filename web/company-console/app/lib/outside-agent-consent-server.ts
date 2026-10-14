import "server-only";

import type { DeviceIdentity } from "@/app/lib/device-key-store";
import { isNumberValue, isRecordValue, type JsonObject } from "@/app/lib/json-value";
import { outsideAgentCallback, outsideAgentProjectIds, outsideAgentRequest, outsideAgentUuid } from "@/app/lib/outside-agent-consent";

type Dependencies = {
  resolveDevice(req: Request): Promise<DeviceIdentity>;
  request(identity: DeviceIdentity, companyId: string, suffix: string, body?: JsonObject): Promise<{ status: number; body: JsonObject }>;
};

function reply(body: JsonObject, status = 200): Response {
  return Response.json(body, { status, headers: { "cache-control": "no-store" } });
}

export class OutsideAgentBodyLimitError extends Error {}

/** Bound bytes during streaming and cancel immediately when the limit is exceeded. */
export async function readOutsideAgentBody(source: Pick<Request, "body" | "headers">, limit: number): Promise<string> {
  if (!source.body) return "";
  const reader = source.body.getReader();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const pieces: string[] = [];
  let received = 0;
  try {
    const declared = Number(source.headers.get("content-length"));
    if (Number.isFinite(declared) && declared > limit) throw new OutsideAgentBodyLimitError("Body limit exceeded");
    while (true) {
      const next = await reader.read();
      if (next.done) break;
      received += next.value.byteLength;
      if (received > limit) throw new OutsideAgentBodyLimitError("Body limit exceeded");
      pieces.push(decoder.decode(next.value, { stream: true }));
    }
    pieces.push(decoder.decode());
    return pieces.join("");
  } catch (error) {
    await reader.cancel().catch(() => undefined);
    throw error;
  } finally {
    reader.releaseLock();
  }
}

export function outsideAgentSameOrigin(req: Request): boolean {
  const origin = req.headers.get("origin");
  if (!origin || req.headers.get("sec-fetch-site") === "cross-site") return false;
  try {
    const url = new URL(req.url);
    const host = (req.headers.get("x-forwarded-host") ?? req.headers.get("host") ?? url.host).split(",", 1)[0].trim();
    const protocol = (req.headers.get("x-forwarded-proto") ?? url.protocol.replace(":", "")).split(",", 1)[0].trim();
    return new URL(origin).origin === `${protocol}://${host}`;
  } catch {
    return false;
  }
}

export async function outsideAgentConsent(req: Request, deps: Dependencies): Promise<Response> {
  if (req.method === "POST" && !outsideAgentSameOrigin(req)) return reply({ error: "Same-origin approval required", code: "cross_origin" }, 403);
  const url = new URL(req.url);
  let body: JsonObject | null = null;
  if (req.method === "POST") {
    if (!req.headers.get("content-type")?.startsWith("application/json")) return reply({ error: "JSON request required" }, 400);
    try {
      const raw = await readOutsideAgentBody(req, 16_384);
      const parsed: unknown = JSON.parse(raw);
      body = isRecordValue(parsed) ? parsed : null;
    } catch (error) {
      if (error instanceof OutsideAgentBodyLimitError) return reply({ error: "Request too large" }, 413);
      // Invalid JSON, malformed UTF-8, and interrupted bodies are refused below.
    }
    if (!body) return reply({ error: "Invalid request" }, 400);
  }
  const companyId = body ? body.company_id : url.searchParams.get("company_id");
  const requestId = body ? body.request_id : url.searchParams.get("request_id");
  const revoke = body?.action === "revoke";
  if (!outsideAgentUuid(companyId) || (requestId != null && !outsideAgentUuid(requestId))) return reply({ error: "Invalid company or request ID" }, 400);
  if (req.method === "POST") {
    if (revoke) {
      if (!outsideAgentUuid(body?.grant_id) || requestId != null) return reply({ error: "Invalid grant ID" }, 400);
    } else {
      if (!outsideAgentUuid(requestId) || !["approve", "deny"].includes(String(body?.decision)) || !["read_only", "manage_chats"].includes(String(body?.mode))) return reply({ error: "Invalid approval decision" }, 400);
      if (!outsideAgentProjectIds(body?.project_ids)) return reply({ error: "Invalid project IDs" }, 400);
    }
  }
  let identity: DeviceIdentity;
  try {
    identity = await deps.resolveDevice(req);
  } catch {
    return reply({ error: "Sign in on this device to review outside agents", code: "device_session_required" }, 401);
  }
  try {
    if (req.method === "GET") {
      const result = await deps.request(identity, companyId, requestId ? `/requests/${requestId}` : "");
      if (result.status === 200 && requestId && (!outsideAgentRequest(result.body) || result.body.request_id !== requestId)) return reply({ error: "Invalid authorization preview" }, 502);
      return reply(result.body, result.status);
    }
    if (revoke) {
      const result = await deps.request(identity, companyId, `/grants/${body!.grant_id}/revoke`, {});
      return reply(result.body, result.status);
    }
    const current = await deps.request(identity, companyId, `/requests/${requestId}`);
    if (current.status !== 200) return reply(current.body, current.status);
    const preview = outsideAgentRequest(current.body);
    if (!preview || preview.request_id !== requestId) return reply({ error: "Invalid authorization preview" }, 502);
    if (preview.status !== "pending") return reply({ error: "This authorization request is no longer pending", code: preview.status }, 409);
    const decision = body!.decision === "approve" ? "approve" : "deny";
    const result = await deps.request(identity, companyId, `/requests/${requestId}/decision`, { decision, mode: body!.mode, project_ids: body!.project_ids });
    if (result.status < 200 || result.status >= 300) return reply(result.body, result.status);
    const redirect = outsideAgentCallback(preview, result.body.redirect_to, decision);
    if (!redirect) return reply({ error: "Authorization saved, but the callback could not be verified. Return to your MCP client.", code: "callback_invalid" }, 502);
    return reply({ redirect_to: redirect });
  } catch (error) {
    const status = isRecordValue(error) && isNumberValue(error.status) ? error.status : 504;
    return reply({ error: status === 403 ? "An authorized owner or admin is required" : "Company OS could not confirm this request", code: status === 403 ? "not_authorized" : "host_unreachable" }, status);
  }
}

export function outsideAgentHostBody<T>(value: T): JsonObject {
  return isRecordValue(value) ? value : { error: "Invalid Company OS response" };
}

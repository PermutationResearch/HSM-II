import { isRecordValue, isStringValue } from "@/app/lib/json-value";

export type OutsideAgentRequest = {
  request_id: string;
  client_name: string;
  client_id: string;
  redirect_uri: string;
  resource: string;
  device_id: string;
  status: string;
};

export function outsideAgentUuid<T>(value: T): value is T & string {
  return isStringValue(value) && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value);
}

export function outsideAgentProjectIds<T>(value: T): value is T & (string[] | null) {
  return value === null || (Array.isArray(value) && value.length <= 100 && value.every((id) => isStringValue(id) && id.length > 0 && id.length <= 128 && id.split("").every((character: string) => character.charCodeAt(0) >= 32 && (character.charCodeAt(0) < 127 || character.charCodeAt(0) > 159))));
}

export function outsideAgentRequest<T>(value: T): OutsideAgentRequest | null {
  if (!isRecordValue(value)) return null;
  const text = (key: string) => isStringValue(value[key]) && value[key].length > 0 && value[key].length <= 4096 ? value[key] : null;
  const requestId = text("request_id");
  const clientName = text("client_name");
  const clientId = text("client_id");
  const redirectUri = text("redirect_uri");
  const resource = text("resource");
  const deviceId = text("device_id");
  const status = text("status");
  if (!outsideAgentUuid(requestId) || !clientName || !clientId || !redirectUri || !resource || !deviceId || !status) return null;
  return { request_id: requestId, client_name: clientName, client_id: clientId, redirect_uri: redirectUri, resource, device_id: deviceId, status };
}

/** Navigate only to the stored client's callback plus OAuth response fields. */
export function outsideAgentCallback<T>(preview: OutsideAgentRequest, value: T, decision: "approve" | "deny"): string | null {
  if (!isStringValue(value) || value.length > 8192) return null;
  try {
    const expected = new URL(preview.redirect_uri);
    const actual = new URL(value);
    const loopback = expected.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(expected.hostname);
    if (expected.protocol !== "https:" && !loopback) return null;
    if (expected.username || expected.password || expected.hash || actual.username || actual.password || actual.hash) return null;
    if (actual.origin !== expected.origin || actual.pathname !== expected.pathname) return null;
    const responseKeys = new Set(["state", decision === "approve" ? "code" : "error", ...(decision === "deny" ? ["error_description"] : [])]);
    for (const [key] of actual.searchParams) {
      if (actual.searchParams.getAll(key).length !== 1) return null;
      if (!expected.searchParams.has(key) && !responseKeys.has(key)) return null;
    }
    for (const [key, item] of expected.searchParams) {
      if (responseKeys.has(key) || actual.searchParams.get(key) !== item) return null;
    }
    if (decision === "approve" && !actual.searchParams.get("code")) return null;
    if (decision === "deny" && actual.searchParams.get("error") !== "access_denied") return null;
    return actual.href;
  } catch {
    return null;
  }
}

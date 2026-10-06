import "server-only";

import type { NextRequest } from "next/server";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { isRecordValue, isStringValue, type JsonObject } from "@/app/lib/json-value";

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/+$/, "");
const PREFIX = "/api/company/human-access/email-signin";
const MAX_RESPONSE_BYTES = 64 * 1024;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[1-5][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const SECRET = /^[A-Za-z0-9_-]{32,256}$/;

export const EMAIL_INTENT_COOKIE = "hsm_email_signin_intent";
export const HUMAN_DEVICE_COOKIE_MAX_AGE = 30 * 24 * 60 * 60;

export function sameOrigin(req: NextRequest): boolean {
  const origin = req.headers.get("origin");
  if (!origin) return false;
  try {
    const parsed = new URL(origin);
    const host = (req.headers.get("x-forwarded-host") ?? req.headers.get("host") ?? "").split(",", 1)[0].trim();
    const forwardedProtocol = (req.headers.get("x-forwarded-proto") ?? "").split(",", 1)[0].trim();
    const protocol = forwardedProtocol ? `${forwardedProtocol}:` : req.nextUrl.protocol;
    return parsed.host === host && parsed.protocol === protocol;
  } catch {
    return false;
  }
}

export function secureCookie(req: NextRequest): boolean {
  return req.nextUrl.protocol === "https:" || process.env.HSM_OPERATOR_COOKIE_SECURE === "1";
}

export type EmailIntent = {
  requestId: string;
  clientSecret: string;
  expiresAt: string;
};

export class EmailSignInError extends Error {
  readonly code: string;
  readonly status: number;

  constructor(code: string, status: number) {
    super(code);
    this.code = code;
    this.status = status;
  }
}

export function isUuid(value: unknown): value is string {
  return isStringValue(value) && UUID.test(value);
}

export function isSecret(value: unknown): value is string {
  return isStringValue(value) && SECRET.test(value);
}

export function expiresInSeconds(value: string, limit: number): number {
  const seconds = Math.ceil((Date.parse(value) - Date.now()) / 1000);
  if (!Number.isFinite(seconds) || seconds <= 0) throw new EmailSignInError("expired", 410);
  return Math.min(seconds, limit);
}

export function encodeIntent(intent: EmailIntent): string {
  return Buffer.from(JSON.stringify(intent), "utf8").toString("base64url");
}

export function decodeIntent(value: string | undefined): EmailIntent | null {
  if (!value || value.length > 2048) return null;
  try {
    const parsed: unknown = JSON.parse(Buffer.from(value, "base64url").toString("utf8"));
    if (!isRecordValue(parsed) || !isUuid(parsed.requestId) || !isSecret(parsed.clientSecret)
      || !isStringValue(parsed.expiresAt) || !Number.isFinite(Date.parse(parsed.expiresAt))) return null;
    if (Date.parse(parsed.expiresAt) <= Date.now()) return null;
    return { requestId: parsed.requestId, clientSecret: parsed.clientSecret, expiresAt: parsed.expiresAt };
  } catch {
    return null;
  }
}

async function readBoundedJson(response: Response): Promise<JsonObject> {
  const declared = Number(response.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > MAX_RESPONSE_BYTES) throw new EmailSignInError("invalid_host_response", 502);
  const reader = response.body?.getReader();
  if (!reader) throw new EmailSignInError("invalid_host_response", 502);
  const chunks: Uint8Array[] = [];
  let size = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > MAX_RESPONSE_BYTES) {
      await reader.cancel();
      throw new EmailSignInError("invalid_host_response", 502);
    }
    chunks.push(value);
  }
  const raw = Buffer.concat(chunks).toString("utf8");
  try {
    const parsed: unknown = JSON.parse(raw);
    if (isRecordValue(parsed)) return parsed;
  } catch {
    // An invalid host response is never projected back to a browser.
  }
  throw new EmailSignInError("invalid_host_response", 502);
}

export async function emailHostPost(path: "start" | "status" | "verify" | "complete", body: JsonObject): Promise<JsonObject> {
  let response: Response;
  try {
    response = await companyOsServerFetch(`${UPSTREAM}${PREFIX}/${path}`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      cache: "no-store",
      redirect: "error",
      signal: AbortSignal.timeout(15_000),
    });
  } catch {
    throw new EmailSignInError("host_unavailable", 503);
  }
  const payload = await readBoundedJson(response);
  if (!response.ok) {
    throw new EmailSignInError(response.status === 429 ? "rate_limited" : "sign_in_refused", response.status);
  }
  return payload;
}

export function parseStartResponse(body: JsonObject): EmailIntent {
  if (body.ok !== true || !isUuid(body.request_id) || !isSecret(body.client_secret)
    || !isStringValue(body.expires_at)) throw new EmailSignInError("invalid_host_response", 502);
  expiresInSeconds(body.expires_at, 10 * 60);
  return { requestId: body.request_id, clientSecret: body.client_secret, expiresAt: body.expires_at };
}

export function parseStatusResponse(body: JsonObject): "pending" | "verified" | "expired" {
  if (body.state === "pending" || body.state === "verified" || body.state === "expired") return body.state;
  throw new EmailSignInError("invalid_host_response", 502);
}

export function parseCompleteResponse(body: JsonObject): {
  identityId: string;
  displayName: string;
  deviceId: string;
  deviceName: string;
  sessionSecret: string;
  sessionExpiresAt: string;
} {
  const identity = isRecordValue(body.identity) ? body.identity : null;
  const device = isRecordValue(body.device) ? body.device : null;
  const session = isRecordValue(body.session) ? body.session : null;
  if (body.ok !== true || !identity || !device || !session
    || !isUuid(identity.id) || !isStringValue(identity.displayName)
    || !isUuid(device.id) || !isStringValue(device.displayName)
    || !isSecret(session.secret) || !isStringValue(session.expires_at)) {
    throw new EmailSignInError("invalid_host_response", 502);
  }
  expiresInSeconds(session.expires_at, HUMAN_DEVICE_COOKIE_MAX_AGE);
  return {
    identityId: identity.id,
    displayName: identity.displayName,
    deviceId: device.id,
    deviceName: device.displayName,
    sessionSecret: session.secret,
    sessionExpiresAt: session.expires_at,
  };
}

export function errorResponse(error: unknown): Response {
  const failure = error instanceof EmailSignInError ? error : new EmailSignInError("sign_in_unavailable", 503);
  return Response.json({ error: failure.code }, { status: failure.status, headers: { "cache-control": "no-store" } });
}

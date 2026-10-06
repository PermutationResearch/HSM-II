import type { NextRequest } from "next/server";
import { NextResponse } from "next/server";
import { createDeviceKeyMaterial, persistDeviceIdentity, type DeviceIdentity } from "@/app/lib/device-key-store";
import { HUMAN_DEVICE_COOKIE } from "@/app/lib/human-session";
import {
  decodeIntent, EMAIL_INTENT_COOKIE, emailHostPost, EmailSignInError, errorResponse,
  expiresInSeconds, HUMAN_DEVICE_COOKIE_MAX_AGE, parseCompleteResponse,
  parseStatusResponse, sameOrigin, secureCookie,
} from "@/app/lib/human-email-signin";

export const runtime = "nodejs";
export const dynamic = "force-dynamic";

export async function POST(req: NextRequest) {
  if (!sameOrigin(req)) return NextResponse.json({ error: "cross_origin_refused" }, { status: 403, headers: { "cache-control": "no-store" } });
  const intent = decodeIntent(req.cookies.get(EMAIL_INTENT_COOKIE)?.value);
  if (!intent) return NextResponse.json({ error: "sign_in_expired" }, { status: 410, headers: { "cache-control": "no-store" } });
  try {
    const state = parseStatusResponse(await emailHostPost("status", {
      request_id: intent.requestId,
      client_secret: intent.clientSecret,
    }));
    if (state !== "verified") throw new EmailSignInError(state === "expired" ? "sign_in_expired" : "verification_pending", state === "expired" ? 410 : 409);

    // The private key remains server-side. The host consumes the verified
    // one-shot intent before either a key or session cookie is persisted.
    const material = createDeviceKeyMaterial();
    const deviceName = /Electron/i.test(req.headers.get("user-agent") ?? "") ? "Company OS desktop" : "Company OS browser";
    const completed = parseCompleteResponse(await emailHostPost("complete", {
      request_id: intent.requestId,
      client_secret: intent.clientSecret,
      display_name: "Company OS member",
      device_name: deviceName,
      public_key_base64: material.publicKeyBase64,
    }));
    const identity: DeviceIdentity = {
      ...material,
      deviceId: completed.deviceId,
      humanIdentityId: completed.identityId,
      displayName: completed.displayName,
      deviceName: completed.deviceName,
    };
    await persistDeviceIdentity(identity, { primary: false });

    const response = NextResponse.json({
      ok: true,
      identity: { id: completed.identityId, displayName: completed.displayName },
      device: { id: completed.deviceId, displayName: completed.deviceName },
    }, { headers: { "cache-control": "no-store" } });
    response.cookies.set({
      name: HUMAN_DEVICE_COOKIE,
      value: `${completed.deviceId}.${completed.sessionSecret}`,
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/",
      maxAge: expiresInSeconds(completed.sessionExpiresAt, HUMAN_DEVICE_COOKIE_MAX_AGE),
    });
    response.cookies.set({
      name: EMAIL_INTENT_COOKIE,
      value: "",
      httpOnly: true,
      sameSite: "strict",
      secure: secureCookie(req),
      path: "/api/human-email-signin",
      maxAge: 0,
    });
    return response;
  } catch (error) {
    return errorResponse(error);
  }
}

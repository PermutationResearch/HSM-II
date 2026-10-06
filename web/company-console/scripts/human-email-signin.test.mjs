import assert from "node:assert/strict";
import test from "node:test";
import { NextRequest } from "next/server.js";

process.env.OPERATOR_SECRET = "email-signout-test-secret";

const { POST: start } = await import("../app/api/human-email-signin/start/route.ts");
const { POST: status } = await import("../app/api/human-email-signin/status/route.ts");
const { POST: verify } = await import("../app/api/human-email-signin/verify/route.ts");
const { POST: complete } = await import("../app/api/human-email-signin/complete/route.ts");
const { DELETE: signOut } = await import("../app/api/human-session/route.ts");
const { signInDestination } = await import("../app/lib/sign-in-navigation.ts");

const requestId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const clientSecret = "s".repeat(43);
const token = "t".repeat(43);
const expiresAt = new Date(Date.now() + 10 * 60_000).toISOString();

function request(path, body = {}, cookie = "", origin = "http://console.test") {
  return new NextRequest(`http://console.test/api/human-email-signin/${path}`, {
    method: "POST",
    headers: { origin, host: "console.test", cookie, "content-type": "application/json" },
    body: JSON.stringify(body),
  });
}

test("email start keeps its polling secret only in an HttpOnly cookie", async () => {
  const previousFetch = globalThis.fetch;
  const calls = [];
  globalThis.fetch = async (input, init) => {
    const path = new URL(String(input)).pathname;
    calls.push({ path, body: JSON.parse(init.body) });
    return path.endsWith("/status")
      ? Response.json({ state: "pending" })
      : Response.json({ ok: true, request_id: requestId, client_secret: clientSecret, expires_at: expiresAt });
  };
  try {
    const crossOrigin = await start(request("start", { email: "person@example.test" }, "", "https://attacker.test"));
    assert.equal(crossOrigin.status, 403);
    assert.equal(calls.length, 0, "cross-origin requests never reach the host");

    const response = await start(request("start", { email: "Person@Example.Test" }));
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { ok: true, expires_at: expiresAt });
    const cookie = response.headers.get("set-cookie") ?? "";
    assert.match(cookie, /hsm_email_signin_intent=/);
    assert.match(cookie, /httponly/i);
    assert.match(cookie, /samesite=strict/i);
    assert.equal(calls[0].body.email, "person@example.test");
    assert.equal(calls[0].path, "/api/company/human-access/email-signin/start");

    const pending = await status(request("status", {}, cookie.split(";", 1)[0]));
    assert.equal(pending.status, 200);
    assert.deepEqual(await pending.json(), { state: "pending" });
    assert.deepEqual(calls[1].body, { request_id: requestId, client_secret: clientSecret });
  } finally {
    globalThis.fetch = previousFetch;
  }
});

test("verification does not establish a device session", async () => {
  const previousFetch = globalThis.fetch;
  globalThis.fetch = async () => Response.json({ ok: true });
  try {
    const response = await verify(request("verify", { token }));
    assert.equal(response.status, 200);
    assert.deepEqual(await response.json(), { ok: true });
    assert.equal(response.headers.get("set-cookie"), null);
  } finally {
    globalThis.fetch = previousFetch;
  }
});

test("pending email sign-in cannot register a device or set its cookie", async () => {
  const previousFetch = globalThis.fetch;
  const paths = [];
  globalThis.fetch = async (input) => {
    const path = new URL(String(input)).pathname;
    paths.push(path);
    return path.endsWith("/status")
      ? Response.json({ state: "pending" })
      : Response.json({ error: "not_ready" }, { status: 409 });
  };
  try {
    const intent = Buffer.from(JSON.stringify({ requestId, clientSecret, expiresAt })).toString("base64url");
    const response = await complete(request("complete", {}, `hsm_email_signin_intent=${intent}`));
    assert.equal(response.status, 409);
    assert.deepEqual(await response.json(), { error: "verification_pending" });
    assert.deepEqual(paths, ["/api/company/human-access/email-signin/status"], "completion never reaches the host before verification");
    assert.equal(response.headers.get("set-cookie"), null);
  } finally {
    globalThis.fetch = previousFetch;
  }
});

test("email login preserves only workspace and CLI authorization destinations", () => {
  assert.equal(signInDestination("?next=%2Fcli%2Fauthorize%3Fstate%3Dabc"), "/cli/authorize?state=abc");
  assert.equal(signInDestination("?next=%2Fcli%2Fdevice%3Fuser_code%3DABCD"), "/cli/device?user_code=ABCD");
  assert.equal(signInDestination("?next=%2Fworkspace%2Fstart"), "/workspace/start");
  assert.equal(signInDestination("?next=%2F%2Fevil.test"), "/workspace/start");
  assert.equal(signInDestination("?next=https%3A%2F%2Fevil.test"), "/workspace/start");
});

test("email sign-out revokes the host session before clearing the browser cookie", async () => {
  const previousFetch = globalThis.fetch;
  const deviceId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  const cookie = `op_token=email-signout-test-secret; hsm_human_device=${deviceId}.${clientSecret}`;
  const request = () => new NextRequest("http://console.test/api/human-session", {
    method: "DELETE",
    headers: { origin: "http://console.test", host: "console.test", cookie },
  });
  const calls = [];
  globalThis.fetch = async (input, init) => {
    calls.push({ path: new URL(String(input)).pathname, body: JSON.parse(init.body) });
    return Response.json({ ok: true });
  };
  try {
    const result = await signOut(request());
    assert.equal(result.status, 200);
    assert.deepEqual(calls, [{
      path: "/api/company/human-access/email-signin/revoke",
      body: { device_id: deviceId, session_secret: clientSecret },
    }]);
    assert.match(result.headers.get("set-cookie") ?? "", /hsm_human_device=;.*Max-Age=0/i);

    globalThis.fetch = async () => { throw new Error("host unavailable"); };
    const failed = await signOut(request());
    assert.equal(failed.status, 503);
    assert.equal(failed.headers.get("set-cookie"), null, "failed revocation must not claim sign-out");
  } finally {
    globalThis.fetch = previousFetch;
  }
});

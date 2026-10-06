// CLI authorization through the signed-in human device session.
//
// The only faked seam is `fetch` at the Company OS host boundary, and every
// host response below copies the shape the Rust `…/human-access/cli-grants`
// handler emits (src/company_os/human_access/mod.rs). The device broker's
// signing runs for real; the device identity is injected so no test reads the
// macOS Keychain.
import assert from "node:assert/strict";
import { createHash, createPublicKey, randomUUID, verify } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

import { NextRequest } from "next/server.js";

process.env.OPERATOR_SECRET = "cli-authorize-flow-secret";
process.env.HSM_COMPANY_API_BEARER_TOKEN = "cli-authorize-flow-transport";
process.env.HSM_CONSOLE_URL = "http://host.test";

const { authorizeCli } = await import("../app/lib/cli-authorize-flow.ts");
const { issueCliGrant } = await import("../app/lib/company-access-broker.ts");
const { createDeviceKeyMaterial } = await import("../app/lib/device-key-store.ts");
const { CLI_SCOPES } = await import("../app/lib/cli-auth-broker.ts");
const { POST: authorizeRoute } = await import("../app/api/cli-auth/authorize/route.ts");

const root = resolve(import.meta.dirname, "..");
const COMPANY_ID = "083b7e62-ff0b-47aa-9c89-bf9e09ffd883";
const SENTINELS = {
  code: "c".repeat(43),
};
const identity = { ...createDeviceKeyMaterial("Test Owner"), deviceId: randomUUID(), humanIdentityId: randomUUID() };
const deps = { resolveDevice: async () => identity, issueCliGrant };

/** Authorization receipt shape emitted by the host; no credentials exist yet. */
function hostAuthorized(overrides = {}) {
  return {
    ok: true,
    company_id: COMPANY_ID,
    company_slug: "gestion-velora",
    scopes: [...CLI_SCOPES].sort(),
    receipt_id: randomUUID(),
    code: SENTINELS.code,
    ...overrides,
  };
}

/** Swap global fetch for a recorder that answers like the host. */
function fakeHost(respond) {
  const calls = [];
  const original = globalThis.fetch;
  globalThis.fetch = async (input, init = {}) => {
    const call = { url: String(input), method: init.method ?? "GET", headers: new Headers(init.headers), body: init.body ? String(init.body) : "" };
    calls.push(call);
    return respond(call);
  };
  return { calls, restore: () => { globalThis.fetch = original; } };
}

function pkce() {
  const verifier = randomUUID() + randomUUID();
  return { verifier, challenge: createHash("sha256").update(verifier).digest("base64url") };
}

function loopbackBody(overrides = {}) {
  const { verifier, challenge } = pkce();
  return {
    verifier,
    body: {
      company_id: COMPANY_ID,
      idempotency_key: randomUUID(),
      client_id: "companyos-cli",
      state: "s".repeat(40),
      redirect_uri: "http://127.0.0.1:48123/callback",
      code_challenge: challenge,
      scopes: [...CLI_SCOPES],
      ...overrides,
    },
  };
}

function consoleRequest(cookie) {
  return new NextRequest("http://console.test/api/cli-auth/authorize", {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: "{}",
  });
}

test("signed-in owner device records a host authorization with PKCE bound to its proof", async () => {
  const host = fakeHost(() => Response.json(hostAuthorized(), { status: 201 }));
  try {
    const { verifier, body } = loopbackBody();
    // Stale legacy cookies ride along, exactly like the lapsed PC binding.
    const req = consoleRequest(`op_token=cli-authorize-flow-secret; hsm_principal_token=hsmp_lapsed; hsm_principal_company_id=${COMPANY_ID}`);
    const response = await authorizeCli(req, body, deps);
    const text = await response.text();
    assert.equal(response.status, 200, text);
    const result = JSON.parse(text);
    assert.equal(result.state, "authorized");
    assert.match(result.receipt_id, /^[0-9a-f-]{36}$/);

    assert.equal(host.calls.length, 1, "exactly one upstream call");
    const [call] = host.calls;
    assert.equal(call.url, `http://host.test/api/company/companies/${COMPANY_ID}/human-access/cli-grants`);
    assert.equal(call.method, "POST");
    assert.deepEqual(JSON.parse(call.body), { idempotencyKey: body.idempotency_key, codeChallenge: body.code_challenge }, "PKCE challenge is bound by the host");
    assert.equal(call.headers.has("x-hsm-principal-token"), false, "the lapsed legacy credential is never used");
    assert.equal(call.headers.get("authorization"), "Bearer cli-authorize-flow-transport");

    // The device proof is a real Ed25519 signature over the v3 target-bound proof body.
    const proofBody = `hsm.company_os.cli_grant.v3\n36:${body.idempotency_key}\n8:loopback\n43:${body.code_challenge}`;
    const canonical = [
      "hsm.company_os.device_request.v1", identity.deviceId, call.headers.get("x-hsm-device-timestamp"),
      call.headers.get("x-hsm-device-nonce"), "POST", new URL(call.url).pathname,
      createHash("sha256").update(proofBody).digest("hex"),
    ].join("\n");
    const publicKey = createPublicKey({ key: { kty: "OKP", crv: "Ed25519", x: Buffer.from(identity.publicKeyBase64, "base64").toString("base64url") }, format: "jwk" });
    assert.equal(verify(null, Buffer.from(canonical), publicKey, Buffer.from(call.headers.get("x-hsm-device-signature"), "base64")), true);

    assert.equal(text.includes("hsmp_"), false, "authorization returns no token material");
    const redirect = new URL(result.redirect_to);
    assert.equal(redirect.searchParams.get("state"), body.state);
    assert.equal(redirect.searchParams.get("code"), SENTINELS.code);
  } finally {
    host.restore();
  }
});

test("lapsed legacy binding + no human device session → actionable sign-in state, nothing sent upstream", async () => {
  const host = fakeHost(() => { throw new Error("no upstream call expected"); });
  try {
    const response = await authorizeRoute(new NextRequest("http://console.test/api/cli-auth/authorize", {
      method: "POST",
      headers: {
        "content-type": "application/json",
        cookie: `op_token=cli-authorize-flow-secret; hsm_principal_token=hsmp_lapsed; hsm_principal_company_id=${COMPANY_ID}`,
      },
      body: JSON.stringify(loopbackBody().body),
    }));
    assert.equal(response.status, 401);
    assert.deepEqual(await response.json(), { state: "S-SIGNIN", code: "device_session_required" });
    assert.equal(host.calls.length, 0, "no legacy principal-session, agents, delegations, or token calls");
  } finally {
    host.restore();
  }
});

test("host refusals map to their own state by code and never carry credentials", async () => {
  const cases = [
    [403, { error: "x", code: "not_owner_admin" }, "S-DENIED-ROLE"],
    [403, { error: "x", code: "membership_inactive" }, "S-DENIED-MEMBERSHIP"],
    [403, { error: "x", code: "device_not_authorized" }, "S-DENIED-DEVICE"],
    [401, { error: "x", code: "device_proof_expired" }, "S-DEVICE-PROOF"],
    [409, { error: "x", code: "device_proof_replayed" }, "S-DEVICE-PROOF"],
    [409, { error: "x", code: "conflict_retry" }, "S-IN-PROGRESS"],
    [409, { error: "x", code: "idempotency_key_conflict" }, "S-INVARIANT"],
    [503, { error: "x", code: "cli_grants_unavailable" }, "S-UNAVAILABLE"],
    [404, {}, "S-UNAVAILABLE"],
    [500, { error: "Company OS could not record the CLI grant", code: "grant_failed", request_id: "req-1" }, "S-FAILED"],
  ];
  for (const [status, hostBody, expected] of cases) {
    const host = fakeHost(() => Response.json(hostBody, { status }));
    try {
      const response = await authorizeCli(consoleRequest(""), loopbackBody().body, deps);
      const result = await response.json();
      assert.equal(result.state, expected, `${status} ${hostBody.code}`);
      assert.equal("error" in result || "redirect_to" in result, false, "no host text or redirect on refusal");
      if (hostBody.code === "grant_failed") assert.equal(result.request_id, "req-1");
    } finally {
      host.restore();
    }
  }
});

test("a scope list other than the fixed seven is refused before any upstream call", async () => {
  const host = fakeHost(() => { throw new Error("no upstream call expected"); });
  try {
    const response = await authorizeCli(consoleRequest(""), loopbackBody({ scopes: ["company_os:tasks"] }).body, deps);
    assert.equal(response.status, 400);
    assert.deepEqual(await response.json(), { state: "S-REQ-INVALID", code: "scope_set_mismatch" });
    assert.equal(host.calls.length, 0);
  } finally {
    host.restore();
  }
});

test("a 2xx without a committed receipt is not reported as success", async () => {
  const host = fakeHost(() => Response.json(hostAuthorized({ receipt_id: undefined }), { status: 201 }));
  try {
    const response = await authorizeCli(consoleRequest(""), loopbackBody().body, deps);
    const result = await response.json();
    assert.equal(result.state, "S-UNKNOWN");
    assert.equal("redirect_to" in result, false);
  } finally {
    host.restore();
  }
});

test("an unanswered grant is unknown, and a retry forwards the same idempotency key", async () => {
  const host = fakeHost(() => { throw new TypeError("fetch failed"); });
  try {
    const { body } = loopbackBody();
    const first = await authorizeCli(consoleRequest(""), body, deps);
    assert.equal((await first.json()).state, "S-UNKNOWN");
    await authorizeCli(consoleRequest(""), body, deps);
    const keys = host.calls.map((call) => JSON.parse(call.body).idempotencyKey);
    assert.deepEqual(keys, [body.idempotency_key, body.idempotency_key]);
  } finally {
    host.restore();
  }
});

test("device flow records an authorization without exposing a token or browser code", async () => {
  const host = fakeHost(() => Response.json(hostAuthorized({ code: undefined }), { status: 201 }));
  try {
    const response = await authorizeCli(consoleRequest(""), { company_id: COMPANY_ID, idempotency_key: randomUUID(), user_code: "ABCD-EFGH" }, deps);
    const result = await response.json();
    assert.equal(result.state, "authorized");
    assert.equal(result.redirect_to, undefined);
    assert.equal(result.refresh_token, undefined);
    assert.equal(JSON.parse(host.calls[0].body).userCode, "ABCD-EFGH");
  } finally {
    host.restore();
  }
});

test("the legacy provisioning chain is gone from the CLI authorization path", () => {
  assert.equal(existsSync(resolve(root, "app/lib/cli-auth-provision.ts")), false);
  const sources = ["app/api/cli-auth/authorize/route.ts", "app/lib/cli-authorize-flow.ts", "app/components/cli/CliAuthorizationFlow.tsx", "app/cli/authorize/page.tsx", "app/cli/device/page.tsx"]
    .map((path) => readFileSync(resolve(root, path), "utf8")).join("\n");
  for (const forbidden of ["governance-session", "operator-session", "hsm_principal_token", "/work-packages/delegations", "/work-packages/principal-tokens", "provisionCliGrant", "/api/company/companies\""]) {
    assert.equal(sources.includes(forbidden), false, `${forbidden} must not appear`);
  }
  const proxy = readFileSync(resolve(root, "app/api/company/[[...path]]/route.ts"), "utf8");
  assert.match(proxy, /human-access\/cli-grants/, "the browser proxy must not forward cli-grants");
});

#!/usr/bin/env node

/**
 * Disposable browser proof for the Company Console WebAuthn surface.
 *
 * This deliberately intercepts the HTTP API so the proof is deterministic and
 * cannot mutate a real tenant. The browser ceremony itself is real: Chrome's
 * CDP virtual authenticator creates and then signs a credential, while the
 * console's production client serialises both payloads. Rust verification is
 * covered separately by tests/webauthn_human_approval.rs.
 */

import { createHash, randomBytes, randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { chromium } from "../web/company-console/node_modules/playwright/index.mjs";

const COMPANY_ID = "31000000-0000-0000-0000-000000000001";
const ORIGIN = "http://localhost:3050";
const RP_ID = "localhost";
const ROOT = resolve(new URL("..", import.meta.url).pathname);
const ARTIFACT = resolve(
  process.env.HSM_WEBAUTHN_BROWSER_ARTIFACT ??
    "docs/company-os/proofs/webauthn-browser-virtual-authenticator.v1.json",
);
const executablePath =
  process.env.HSM_BROWSER_EXECUTABLE ??
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

function base64url(bytes) {
  return Buffer.from(bytes).toString("base64url");
}

function sha256(value) {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

function json(route, body, status = 200) {
  return route.fulfill({
    status,
    contentType: "application/json",
    body: JSON.stringify(body),
  });
}

const registrationCeremonyId = randomUUID();
const registrationChallenge = base64url(randomBytes(32));
const authenticationCeremonyId = randomUUID();
const authenticationChallenge = base64url(randomBytes(32));
const registrationPublicKey = {
  challenge: registrationChallenge,
  rp: { id: RP_ID, name: "HSM Company OS" },
  user: {
    id: base64url(Buffer.from("owner")),
    name: "owner",
    displayName: "owner",
  },
  pubKeyCredParams: [{ type: "public-key", alg: -7 }],
  timeout: 60_000,
  attestation: "none",
};

let registrationStartBody = null;
let registrationFinishBody = null;
let authenticationStartBody = null;
let authenticationFinishBody = null;
let credentialId = null;

const browser = await chromium.launch({
  headless: true,
  executablePath,
  args: ["--no-sandbox", "--disable-gpu"],
});
console.error("[webauthn-proof] browser launched");
const context = await browser.newContext({ baseURL: ORIGIN });
const page = await context.newPage();
page.setDefaultTimeout(10_000);
page.setDefaultNavigationTimeout(15_000);
page.on("pageerror", (error) => console.error(`[webauthn-proof] pageerror: ${error.message}`));
page.on("requestfailed", (request) => console.error(`[webauthn-proof] requestfailed: ${request.method()} ${request.url()} ${request.failure()?.errorText ?? "unknown"}`));
const cdp = await context.newCDPSession(page);

await cdp.send("WebAuthn.enable");
await cdp.send("WebAuthn.addVirtualAuthenticator", {
  options: {
    protocol: "ctap2",
    transport: "internal",
    hasResidentKey: true,
    hasUserVerification: true,
    isUserVerified: true,
    automaticPresenceSimulation: true,
  },
});
console.error("[webauthn-proof] virtual authenticator enabled");

await page.route("**/api/**", async (route) => {
  const request = route.request();
  const url = new URL(request.url());
  const path = url.pathname;
  const method = request.method();
  let body = null;
  if (method === "POST") {
    try {
      body = request.postDataJSON();
    } catch {
      body = null;
    }
  }

  if (path === "/api/company/health") {
    return json(route, {
      postgres_configured: true,
      postgres_ok: true,
      agent_runtime: { worker: { primary_provider: "proof" } },
      model_gateway: { openrouter_platform_key_configured: false },
    });
  }
  if (path === "/api/company/companies") {
    return json(route, {
      companies: [{ id: COMPANY_ID, slug: "proof", display_name: "Proof Company" }],
    });
  }
  if (path === "/api/governance-session") {
    return json(route, { ok: true, active: true, company_id: COMPANY_ID, principal: "owner" });
  }
  if (path.endsWith("/operator-inbox")) {
    return json(route, { counts: { total: 0 }, items: [], lanes: [] });
  }
  if (path.endsWith("/agent-runs")) return json(route, { runs: [] });

  if (path.endsWith("/registration/start") && method === "POST") {
    registrationStartBody = body;
    return json(route, {
      ok: true,
      ceremony_id: registrationCeremonyId,
      public_key: registrationPublicKey,
    });
  }
  if (path.endsWith("/registration/finish") && method === "POST") {
    registrationFinishBody = body;
    credentialId = body?.response?.id ?? null;
    if (!credentialId) return json(route, { error: "credential id missing" }, 400);
    return json(route, { ok: true, key_id: "proof-webauthn-key", credential_id: credentialId });
  }
  if (path.endsWith("/authentication/start") && method === "POST") {
    authenticationStartBody = body;
    if (!credentialId) return json(route, { error: "registration must precede authentication" }, 409);
    return json(route, {
      ok: true,
      ceremony_id: authenticationCeremonyId,
      public_key: {
        challenge: authenticationChallenge,
        rpId: RP_ID,
        timeout: 60_000,
        userVerification: "required",
        allowCredentials: [{ type: "public-key", id: credentialId }],
      },
    });
  }
  if (path.endsWith("/record-override") && method === "POST") {
    authenticationFinishBody = body;
    return json(route, { ok: true, schema: "hsm.company_os.webauthn.approval_evidence.v1" });
  }

  // The page has optional polling surfaces. Keep them harmless and tenant
  // scoped; the four ceremony requests above are the assertions under test.
  return json(route, {});
});

try {
  console.error("[webauthn-proof] navigating");
  await page.goto("/workspace/approvals", { waitUntil: "domcontentloaded", timeout: 20_000 });
  console.error("[webauthn-proof] navigation complete");
  await page.locator("#webauthn-principal").waitFor({ state: "visible", timeout: 20_000 });
  console.error("[webauthn-proof] approval panel visible");

  const principal = page.locator("#webauthn-principal");
  if (!(await principal.inputValue())) await principal.fill("owner");

  await page.getByRole("button", { name: "Enroll passkey" }).click();
  console.error("[webauthn-proof] registration clicked");
  await page.getByText(/Passkey enrolled:/).waitFor({ state: "visible", timeout: 20_000 });
  console.error("[webauthn-proof] registration complete");
  await page.getByRole("button", { name: "Record with passkey" }).click();
  console.error("[webauthn-proof] authentication clicked");
  await page.getByText("WebAuthn approval recorded").waitFor({ state: "visible", timeout: 20_000 });
  console.error("[webauthn-proof] authentication complete");

  if (!registrationStartBody || !registrationFinishBody || !authenticationStartBody || !authenticationFinishBody) {
    throw new Error("one or more ceremony requests were not observed");
  }
  if (authenticationFinishBody.webauthn_ceremony_id !== authenticationCeremonyId) {
    throw new Error("authentication ceremony id was not forwarded to the approval endpoint");
  }
  if (authenticationFinishBody.webauthn_response?.type !== "public-key") {
    throw new Error("serialized assertion is missing public-key type");
  }

  const artifact = {
    schema: "hsm.company_os.webauthn.browser_virtual_authenticator.v1",
    observed_at: new Date().toISOString(),
    command: "node scripts/webauthn-browser-proof.mjs",
    origin: ORIGIN,
    rp_id: RP_ID,
    browser: "Chrome virtual authenticator via CDP WebAuthn",
    registration: {
      ceremony_id: registrationCeremonyId,
      challenge: registrationChallenge,
      request_body_sha256: sha256(registrationStartBody),
      response_body_sha256: sha256(registrationFinishBody),
      credential_id: credentialId,
    },
    authentication: {
      ceremony_id: authenticationCeremonyId,
      challenge: authenticationChallenge,
      request_body_sha256: sha256(authenticationStartBody),
      response_body_sha256: sha256(authenticationFinishBody),
      assertion_type: authenticationFinishBody.webauthn_response.type,
      assertion_raw_id: authenticationFinishBody.webauthn_response.rawId,
      assertion_client_data_json: authenticationFinishBody.webauthn_response.response.clientDataJSON,
      assertion_authenticator_data: authenticationFinishBody.webauthn_response.response.authenticatorData,
      assertion_signature: authenticationFinishBody.webauthn_response.response.signature,
    },
    assertions: {
      registration_ui_completed: true,
      authentication_ui_completed: true,
      ceremony_id_forwarded: true,
      serialized_assertion_forwarded: true,
    },
    limitations: [
      "HTTP API responses were intercepted and were not sent to a canonical Company OS tenant.",
      "Use tests/webauthn_human_approval.rs for disposable PostgreSQL and Rust binding coverage.",
    ],
  };
  await mkdir(dirname(ARTIFACT), { recursive: true });
  await writeFile(ARTIFACT, `${JSON.stringify(artifact, null, 2)}\n`, "utf8");
  console.log(JSON.stringify({ artifact: ARTIFACT, credential_id: credentialId, authentication_ceremony_id: authenticationCeremonyId }, null, 2));
} finally {
  const bodyText = await page.locator("body").innerText().catch(() => "<body unavailable>");
  if (bodyText.includes("WebAuthn") || bodyText.includes("Passkey")) {
    console.error(`[webauthn-proof] final body:\n${bodyText.slice(-2000)}`);
  }
  console.error(`[webauthn-proof] captured registrationStart=${Boolean(registrationStartBody)} registrationFinish=${Boolean(registrationFinishBody)} authenticationStart=${Boolean(authenticationStartBody)} authenticationFinish=${Boolean(authenticationFinishBody)}`);
  await Promise.race([
    cdp.send("WebAuthn.disable").catch(() => undefined),
    new Promise((resolve) => setTimeout(resolve, 2_000)),
  ]);
  await Promise.race([
    browser.close().catch(() => undefined),
    new Promise((resolve) => setTimeout(resolve, 5_000)),
  ]);
}

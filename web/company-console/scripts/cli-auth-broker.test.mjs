import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import test from "node:test";

import {
  approveDevice,
  createBrowserCode,
  createDeviceAuthorization,
  exchangeBrowserCode,
  exchangeDeviceCode,
  requestedDeviceScopes,
} from "../app/lib/cli-auth-broker.ts";

const grant = {
  access_token: "access",
  refresh_token: "refresh",
  refresh_expires_at: "2026-09-25T00:00:00Z",
  session_id: "session-1",
  company_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
  company_slug: "acme",
  principal: "companyos-cli-session-1",
  scopes: ["company_os:tasks"],
};

test("browser authorization codes are PKCE-bound and single use", () => {
  const verifier = "a".repeat(43);
  const challenge = createHash("sha256").update(verifier).digest("base64url");
  const code = createBrowserCode("companyos-cli", challenge, grant);
  assert.equal(exchangeBrowserCode("companyos-cli", code, "b".repeat(43)), undefined);
  assert.deepEqual(exchangeBrowserCode("companyos-cli", code, verifier), grant);
  assert.equal(exchangeBrowserCode("companyos-cli", code, verifier), undefined);
});

test("device codes disclose no grant before browser approval and are single use", () => {
  const created = createDeviceAuthorization("companyos-cli", ["company_os:tasks"]);
  assert.equal(exchangeDeviceCode("companyos-cli", created.device_code), "pending");
  assert.deepEqual(requestedDeviceScopes(created.user_code), ["company_os:tasks"]);
  assert.equal(approveDevice(created.user_code, grant), true);
  assert.deepEqual(exchangeDeviceCode("companyos-cli", created.device_code), grant);
  assert.equal(exchangeDeviceCode("companyos-cli", created.device_code), undefined);
});

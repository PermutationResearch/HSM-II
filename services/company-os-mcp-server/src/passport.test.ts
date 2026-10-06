import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { commissionPassportForHost } from "./passport.js";

test("Passport commissioning stores scoped host authority out of band", async () => {
  const authDir = mkdtempSync(join(tmpdir(), "companyos-passport-auth-"));
  const requests: Array<{ url: string; body: unknown }> = [];
  const fetchImpl: typeof fetch = async (input, init) => {
    const url = input.toString();
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    requests.push({ url, body });
    let response: unknown;
    if (url.endsWith("/api/company/onboarding/apply")) {
      response = {
        company_id: "11111111-1111-4111-8111-111111111111",
        slug: "acme",
        commissioning_receipt_hash: "receipt-1",
        bootstrap: {
          governance: {
            principal_token: "hsmp_owner_secret",
            token_id: "22222222-2222-4222-8222-222222222222",
            expires_at: "2026-09-20T00:00:00Z",
          },
        },
      };
    } else if (url.endsWith("/agents")) {
      response = { agent: { id: "33333333-3333-4333-8333-333333333333", name: "codex-host" } };
    } else if (url.endsWith("/principal-tokens")) {
      response = {
        token: "hsmp_host_secret",
        token_id: "44444444-4444-4444-8444-444444444444",
        principal: "codex-host",
        expires_at: "2026-09-19T00:00:00Z",
      };
    } else if (url.endsWith("/delegations")) {
      response = { ok: true, delegation_id: `delegation-${requests.length}` };
    } else {
      return new Response(JSON.stringify({ error: "unexpected route" }), { status: 404 });
    }
    return new Response(JSON.stringify(response), { headers: { "content-type": "application/json" } });
  };
  const client = new CompanyOsMcpClient({
    apiBase: "http://company.test",
    bearerToken: "service-bearer",
    fetchImpl,
  });

  const result = await commissionPassportForHost(
    client,
    {
      host: "codex",
      session_id: "55555555-5555-4555-8555-555555555555",
      session_version: 7,
      draft: { company_name: "Acme" },
      confirm: true,
    },
    {
      authDir,
      makeAuthorizedClient: (principalToken: string, companyId: string) =>
        new CompanyOsMcpClient({
          apiBase: "http://company.test",
          bearerToken: "service-bearer",
          principalToken,
          principalCompanyId: companyId,
          fetchImpl,
        }),
    },
  );

  const serialized = JSON.stringify(result);
  assert.doesNotMatch(serialized, /hsmp_owner_secret|hsmp_host_secret|principal_token|token/i);
  assert.equal(result.company_id, "11111111-1111-4111-8111-111111111111");
  assert.equal(result.host_principal, "codex-host");
  assert.equal(result.delegated_scopes.length, 8);

  const ownerPath = join(authDir, "company-os-owner.binding.json");
  const hostPath = join(authDir, "company-os-host.binding.json");
  const activePath = join(authDir, "company-os-active-company.env");
  const tenantPath = join(authDir, "company-os-tenants", "11111111-1111-4111-8111-111111111111.env");
  assert.equal(statSync(ownerPath).mode & 0o777, 0o600);
  assert.equal(statSync(hostPath).mode & 0o777, 0o600);
  assert.equal(statSync(activePath).mode & 0o777, 0o600);
  assert.equal(statSync(tenantPath).mode & 0o777, 0o600);
  assert.match(readFileSync(ownerPath, "utf8"), /hsmp_owner_secret/);
  assert.match(readFileSync(hostPath, "utf8"), /hsmp_host_secret/);
  assert.doesNotMatch(readFileSync(activePath, "utf8"), /hsmp_host_secret/);
  assert.match(readFileSync(tenantPath, "utf8"), /hsmp_host_secret/);
  assert.equal(requests.filter((request) => request.url.endsWith("/delegations")).length, 8);
});

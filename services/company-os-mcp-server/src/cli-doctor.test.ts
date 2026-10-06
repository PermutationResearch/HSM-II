import assert from "node:assert/strict";
import test from "node:test";

import { CompanyOsMcpClient } from "./client.js";
import { runCliDoctor } from "./cli-doctor.js";
import type { CliAuthService } from "./cli-client.js";

function stubAuth(status: Record<string, unknown> | Error): CliAuthService {
  return {
    login: async () => ({}),
    loginDevice: async () => ({}),
    logout: async () => ({}),
    status: async () => {
      if (status instanceof Error) throw status;
      return status;
    },
    access: async () => ({
      accessToken: "token",
      apiBase: "http://company.test",
      companyId: "company-1",
      principal: "operator@acme",
    }),
  };
}

function routedFetch(routes: Record<string, unknown>) {
  const requests: string[] = [];
  const fetchImpl: typeof fetch = async (input) => {
    const pathname = new URL(input.toString()).pathname;
    requests.push(pathname);
    if (!(pathname in routes)) {
      return new Response(JSON.stringify({ error: "not found" }), {
        status: 404,
        headers: { "Content-Type": "application/json" },
      });
    }
    return new Response(JSON.stringify(routes[pathname]), {
      headers: { "Content-Type": "application/json" },
    });
  };
  return { fetchImpl, requests };
}

function checkById(report: { checks: Array<{ id: string; ok: boolean; reason: string }> }, id: string) {
  const check = report.checks.find((candidate) => candidate.id === id);
  assert.ok(check, `doctor report is missing the ${id} check`);
  return check;
}

test("doctor composes client preflight with the authoritative server checks", async () => {
  const serverDoctor = {
    checks: [
      { id: "worker_binding_admission", ok: true, reason: "all active worker runs have an authority snapshot" },
      { id: "execution_receipt_columns", ok: true, reason: "all immutable receipt columns are present" },
    ],
  };
  const { fetchImpl, requests } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-1/operator/doctor": serverDoctor,
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client,
      auth: stubAuth({
        authenticated: true,
        company_id: "company-1",
        principal: "operator@acme",
        credential_store: "os_keychain",
      }),
      readBinding: () => ({ companyId: "company-1", principalToken: "principal-token" }),
      credentialSource: () => null,
    },
  );
  assert.equal(report.ok, true);
  assert.equal(checkById(report, "credentials").ok, true);
  assert.equal(checkById(report, "active_company_binding").ok, true);
  assert.equal(checkById(report, "server_health").ok, true);
  assert.equal(checkById(report, "authoritative_doctor").ok, true);
  assert.deepEqual(report.server, serverDoctor);
  assert.deepEqual(requests, [
    "/api/company/health",
    "/api/company/companies/company-1/operator/doctor",
  ]);
});

test("doctor reports every broken layer instead of dying on the first error", async () => {
  const fetchImpl: typeof fetch = async () => {
    throw new Error("connect ECONNREFUSED 127.0.0.1:8080");
  };
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client,
      auth: stubAuth({ authenticated: false, credential_store: "os_keychain" }),
      readBinding: () => {
        throw new Error("active Company OS selection contradicts its tenant credential binding");
      },
      credentialSource: () => null,
    },
  );
  assert.equal(report.ok, false);
  const credentials = checkById(report, "credentials");
  assert.equal(credentials.ok, false);
  assert.match(credentials.reason, /login/);
  const binding = checkById(report, "active_company_binding");
  assert.equal(binding.ok, false);
  assert.match(binding.reason, /contradicts its tenant credential binding/);
  const health = checkById(report, "server_health");
  assert.equal(health.ok, false);
  assert.match(health.reason, /ECONNREFUSED/);
  assert.equal(checkById(report, "authoritative_doctor").ok, false);
  assert.equal(report.server, null);
});

test("doctor surfaces a missing active company selection as remediation, not an error", async () => {
  const { fetchImpl } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-1/operator/doctor": { checks: [{ id: "x", ok: true, reason: "fine" }] },
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client,
      auth: stubAuth({ authenticated: true, principal: "operator@acme", credential_store: "os_keychain" }),
      readBinding: () => null,
      credentialSource: () => null,
    },
  );
  assert.equal(report.ok, false);
  const binding = checkById(report, "active_company_binding");
  assert.equal(binding.ok, false);
  assert.match(binding.reason, /company use/);
});

test("doctor fails when the authoritative server checks fail and passes the payload through verbatim", async () => {
  const serverDoctor = {
    checks: [
      { id: "worker_binding_admission", ok: false, reason: "active unattended run lacks immutable host authority" },
      { id: "execution_receipt_columns", ok: true, reason: "all immutable receipt columns are present" },
    ],
  };
  const { fetchImpl } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-1/operator/doctor": serverDoctor,
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client,
      auth: stubAuth({ authenticated: true, principal: "operator@acme", credential_store: "os_keychain" }),
      readBinding: () => ({ companyId: "company-1", principalToken: "principal-token" }),
      credentialSource: () => null,
    },
  );
  assert.equal(report.ok, false);
  const authoritative = checkById(report, "authoritative_doctor");
  assert.equal(authoritative.ok, false);
  assert.match(authoritative.reason, /1 authoritative check/);
  assert.deepEqual(report.server, serverDoctor);
});

test("doctor accepts auth-file credentials when the keychain has no session", async () => {
  const { fetchImpl } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-1/operator/doctor": { checks: [{ id: "x", ok: true, reason: "fine" }] },
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client,
      auth: stubAuth({ authenticated: false, credential_store: "os_keychain" }),
      readBinding: () => ({ companyId: "company-1", principalToken: "principal-token" }),
      credentialSource: () => "auth_files",
    },
  );
  assert.equal(report.ok, true);
  const credentials = checkById(report, "credentials");
  assert.equal(credentials.ok, true);
  assert.match(credentials.reason, /auth files/);
});

test("doctor reports auth files as effective even when a keychain session is live", async () => {
  const { fetchImpl } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-1/operator/doctor": { checks: [] },
  });
  const report = await runCliDoctor(
    { companyId: undefined, limit: undefined },
    {
      client: new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl }),
      auth: stubAuth({ authenticated: true, principal: "keychain-user", credential_store: "os_keychain" }),
      readBinding: () => ({ companyId: "company-1", principalToken: "principal-token" }),
      credentialSource: () => "auth_files",
    },
  );
  assert.match(checkById(report, "credentials").reason, /effective credential source: Company OS auth files/);
});

test("doctor honors an explicit --company-id for the authoritative checks", async () => {
  const { fetchImpl, requests } = routedFetch({
    "/api/company/health": { status: "ok" },
    "/api/company/companies/company-2/operator/doctor": { checks: [{ id: "x", ok: true, reason: "fine" }] },
  });
  const client = new CompanyOsMcpClient({ apiBase: "http://company.test", defaultCompanyId: "company-1", fetchImpl });
  const report = await runCliDoctor(
    { companyId: "company-2", limit: undefined },
    {
      client,
      auth: stubAuth({ authenticated: true, principal: "operator@acme", credential_store: "os_keychain" }),
      readBinding: () => ({ companyId: "company-1", principalToken: "principal-token" }),
      credentialSource: () => null,
    },
  );
  assert.equal(report.ok, true);
  assert.ok(requests.includes("/api/company/companies/company-2/operator/doctor"));
});

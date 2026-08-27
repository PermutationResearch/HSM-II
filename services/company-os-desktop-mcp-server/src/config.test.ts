import assert from "node:assert/strict";
import test from "node:test";

import { resolveDesktopMcpConfig } from "./config.js";

const COMPANY_ID = "00000000-0000-4000-8000-000000000001";
const RUN_ID = "00000000-0000-4000-8000-000000000002";
const ADAPTER_ID = "00000000-0000-4000-8000-000000000003";

function validEnv(): Record<string, string> {
  return {
    HSM_COMPANY_DESKTOP_API_BASE: "http://127.0.0.1:3847",
    HSM_COMPANY_API_BEARER_TOKEN: "transport-secret",
    HSM_COMPANY_ID: COMPANY_ID,
    HSM_COMPANY_PRINCIPAL_COMPANY_ID: COMPANY_ID,
    HSM_COMPANY_PRINCIPAL_TOKEN: "principal-secret",
    HSM_COMPANY_DESKTOP_RUN_ID: RUN_ID,
    HSM_COMPANY_DESKTOP_RUN_GRANT: "signed-run-grant",
    HSM_COMPANY_DESKTOP_RUN_GRANT_SIGNATURE: "signed-run-grant-signature",
    HSM_COMPANY_DESKTOP_ADAPTER_ID: ADAPTER_ID,
    HSM_COMPANY_DESKTOP_ADAPTER_GENERATION: "7",
    HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY: "1",
  };
}

test("desktop MCP configuration is explicit, tenant-bound, run-bound, and adapter-bound", () => {
  const config = resolveDesktopMcpConfig(validEnv());

  assert.equal(config.apiBase, "http://127.0.0.1:3847");
  assert.equal(config.companyId, COMPANY_ID);
  assert.equal(config.principalCompanyId, COMPANY_ID);
  assert.equal(config.runId, RUN_ID);
  assert.equal(config.adapterId, ADAPTER_ID);
  assert.equal(config.adapterGeneration, 7);
});

test("desktop MCP denies every missing authority or health prerequisite", () => {
  for (const key of Object.keys(validEnv())) {
    const env = validEnv();
    delete env[key];
    assert.throws(
      () => resolveDesktopMcpConfig(env),
      new RegExp(key),
      `missing ${key} must fail closed`,
    );
  }
});

test("desktop MCP refuses tenant drift, unhealthy adapters, and unsafe API origins", () => {
  assert.throws(
    () => resolveDesktopMcpConfig({
      ...validEnv(),
      HSM_COMPANY_PRINCIPAL_COMPANY_ID: "00000000-0000-4000-8000-000000000099",
    }),
    /principal company binding/i,
  );
  assert.throws(
    () => resolveDesktopMcpConfig({ ...validEnv(), HSM_COMPANY_DESKTOP_ADAPTER_HEALTHY: "0" }),
    /ADAPTER_HEALTHY/,
  );
  assert.throws(
    () => resolveDesktopMcpConfig({ ...validEnv(), HSM_COMPANY_DESKTOP_ADAPTER_ID: "adapter-1" }),
    /ADAPTER_ID.*UUID/,
  );
  assert.throws(
    () => resolveDesktopMcpConfig({
      ...validEnv(),
      HSM_COMPANY_DESKTOP_API_BASE: "http://user:secret@127.0.0.1:3847/path?x=1",
    }),
    /origin/i,
  );
});

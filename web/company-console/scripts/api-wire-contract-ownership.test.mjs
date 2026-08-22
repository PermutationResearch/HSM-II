import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const ROOT = new URL("../", import.meta.url);
const source = (path) => readFile(new URL(path, ROOT), "utf8");

test("adapter modules consume canonical raw Company OS types", async () => {
  const [companies, agents, health, rawTypes] = await Promise.all([
    source("app/api-adapter/companies.ts"),
    source("app/api-adapter/agents.ts"),
    source("app/api-adapter/health.ts"),
    source("app/lib/hsm-api-types.ts"),
  ]);
  assert.match(companies, /import type \{ HsmCompanyRow \} from "\.\.\/lib\/hsm-api-types"/);
  assert.match(agents, /import type \{ HsmCompanyAgentRow \} from "\.\.\/lib\/hsm-api-types"/);
  assert.match(health, /HsmCompanyHealth/);
  assert.match(health, /HsmCompanyStats/);
  assert.match(health, /HsmHealthResponse/);
  for (const [name, text] of [["companies", companies], ["agents", agents], ["health", health]]) {
    assert.doesNotMatch(text, /(?:interface|type)\s+Hsm(?:CompanyRow|AgentRow|HealthResponse|CompanyHealth|Stats)\b/, `${name} redeclares a raw HSM shape`);
  }
  for (const typeName of ["HsmCompanyRow", "HsmCompanyAgentRow", "HsmCompanyHealth", "HsmHealthResponse", "HsmCompanyStats"]) {
    assert.match(rawTypes, new RegExp(`(?:export type|export interface) ${typeName}\\b`), `canonical file is missing ${typeName}`);
  }
});

test("Paperclip remains an explicit camelCase compatibility edge", async () => {
  const [bridge, paperclipTypes, adapter] = await Promise.all([
    source("app/lib/paperclip-hsm-bridge.ts"),
    source("app/api-adapter/types.ts"),
    source("app/lib/hsm-api-adapter.ts"),
  ]);
  assert.match(bridge, /display_name/);
  assert.match(bridge, /created_at/);
  assert.match(paperclipTypes, /interface Company/);
  assert.match(paperclipTypes, /createdAt/);
  assert.match(adapter, /paperclip-hsm-bridge/);
});

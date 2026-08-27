import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");

function read(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

test("first-run setup readiness is a strict server projection", () => {
  const component = read("app/components/workspace/FirstRunOnboarding.tsx");
  const queries = read("app/lib/hsm-queries.ts");
  const types = read("app/lib/hsm-api-types.ts");

  assert.match(queries, /company_os\.setup_readiness\.v1/);
  assert.match(queries, /\/setup-readiness/);
  assert.match(queries, /object\.checks\.every\(isHsmSetupReadinessCheck\)/);
  assert.match(types, /"api" \| "model" \| "worker" \| "mcp" \| "desktop"/);
  assert.match(types, /"ready"[\s\S]*"failed"[\s\S]*"stale"[\s\S]*"not_observed"[\s\S]*"not_configured"/);

  assert.match(component, /useSetupReadiness\(apiBase, companyId\)/);
  assert.match(component, /setupReadiness\?\.overall\.ready \? "Ready" : "Needs attention"/);
  assert.match(component, /data-testid="setup-readiness"/);
  assert.match(component, /data-testid="run-proof-outcomes"/);
  assert.doesNotMatch(component, /model:\s*modelChoice === "ui-only"/);
  assert.doesNotMatch(component, /workspace:\s*postgresOk/);
});

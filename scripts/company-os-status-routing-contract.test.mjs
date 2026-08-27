#!/usr/bin/env node

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const skill = readFileSync(
  new URL("../skills/company-os-closed-loops/SKILL.md", import.meta.url),
  "utf8",
);

const start = skill.indexOf("### Company OS status checks");
const end = skill.indexOf("\n### ", start + 4);
assert.notEqual(start, -1, "status-check branch must exist");
assert.notEqual(end, -1, "status-check branch must remain co-located and bounded");

const branch = skill.slice(start, end).replace(/\s+/g, " ");
for (const required of [
  "company_os_health",
  "health is company-agnostic",
  "company_os_health` before resolving a company",
  "do not call `company_os_list_companies`",
  "/api/company/health",
  "engine_info",
  "not independently probed",
  "pgrep",
  "must not be used as a Company OS readiness probe",
  "never converts missing process-list access",
]) {
  assert.ok(branch.includes(required), `status-check branch must contain: ${required}`);
}

assert.ok(
  branch.indexOf("company_os_health` before resolving a company") <
    branch.indexOf("company_os_list_companies"),
  "status checks must route health before any company-list operation",
);

console.log("company-os status routing contract: PASS");

import assert from "node:assert/strict";
import test from "node:test";

import {
  assertCompanyOsMcpToolScopeSatisfied,
  parseCompanyOsMcpToolScope,
} from "./tool-scope.js";

test("an absent broker scope preserves the standalone catalog", () => {
  assert.equal(parseCompanyOsMcpToolScope(undefined), null);
});

test("a broker scope is explicit, bounded, and duplicate-free", () => {
  assert.deepEqual(
    [...parseCompanyOsMcpToolScope(" company_os_health,company_os_dashboard ")!],
    ["company_os_health", "company_os_dashboard"],
  );
  assert.throws(() => parseCompanyOsMcpToolScope(""), /must not be empty/);
  assert.throws(
    () => parseCompanyOsMcpToolScope("company_os_health,company_os_health"),
    /Duplicate/,
  );
  assert.throws(() => parseCompanyOsMcpToolScope("company.os.health"), /Invalid/);
});

test("a typo in the broker scope fails before the MCP server connects", () => {
  const scope = parseCompanyOsMcpToolScope("company_os_health,company_os_typo");
  assert.throws(
    () => assertCompanyOsMcpToolScopeSatisfied(scope, new Set(["company_os_health"])),
    /company_os_typo/,
  );
});

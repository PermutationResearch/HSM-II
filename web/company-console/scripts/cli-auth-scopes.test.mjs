import assert from "node:assert/strict";
import test from "node:test";

import { CLI_SCOPES, validateCliScopes } from "../app/lib/cli-auth-scopes.ts";

test("CLI authorization accepts only the canonical seven-scope projection", () => {
  assert.deepEqual(validateCliScopes([...CLI_SCOPES].reverse()), [...CLI_SCOPES].sort());
  assert.throws(() => validateCliScopes(["company_os:tasks"]), /fixed CLI scope set/);
  assert.throws(() => validateCliScopes([...CLI_SCOPES, "company_os:root"]), /fixed CLI scope set/);
});

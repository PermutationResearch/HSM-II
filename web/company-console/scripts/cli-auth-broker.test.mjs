import assert from "node:assert/strict";
import test from "node:test";

import { CLI_SCOPES, validateCliScopes } from "../app/lib/cli-auth-broker.ts";

test("CLI scope validation accepts the fixed set and rejects unknown scopes", () => {
  assert.deepEqual(validateCliScopes([...CLI_SCOPES]), [...CLI_SCOPES]);
  assert.throws(() => validateCliScopes(["company_os:admin"]), /invalid/);
});

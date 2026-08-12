import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

test("full extension gate composes contracts SDKs transports and live PostgreSQL", () => {
  const runner = readFileSync(new URL("./hsm-extension-full-conformance.sh", import.meta.url), "utf8");
  assert.match(runner, /hsm-extension-conformance\.test\.mjs/);
  assert.match(runner, /cargo test -p hsm-extension-sdk/);
  assert.match(runner, /npm --prefix sdk\/javascript test/);
  assert.match(runner, /cargo test -p hsm-extension-wasi-runtime/);
  assert.match(runner, /extension_lifecycle_transport/);
  assert.match(runner, /DATABASE_URL/);
  assert.match(runner, /HSM_COMMITTED_MIGRATIONS_DIR/);
  assert.match(runner, /test --lib 'extension_'/);
});

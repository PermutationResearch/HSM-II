import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const root = resolve(import.meta.dirname, "..");

test("automatic dispatch validates active agent identity before applying the frontier cap", () => {
  const source = readFileSync(resolve(root, "src/company_os/http_ops.rs"), "utf8");
  const start = source.indexOf("async fn canonical_auto_dispatch_eligible_tasks");
  const end = source.indexOf("// Historical implementation", start);
  const scheduler = source.slice(start, end);

  assert.ok(start >= 0 && end > start, "canonical scheduler source is present");
  assert.match(scheduler, /CROSS JOIN LATERAL/);
  assert.match(scheduler, /EXISTS\s*\(\s*SELECT 1 FROM company_agents/s);
  assert.match(scheduler, /agent\.status='active'/);
  assert.ok(
    scheduler.indexOf("company_agents") < scheduler.indexOf("LIMIT $1"),
    "agent eligibility must be evaluated before LIMIT applies the dispatch cap",
  );
});

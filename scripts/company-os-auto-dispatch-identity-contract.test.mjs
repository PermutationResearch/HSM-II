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
  const sql = (name) => {
    const body = source.match(new RegExp(`const ${name}: &str = r#"([^]*?)"#;`));
    assert.ok(body, `${name} is present`);
    return body[1];
  };
  assert.match(sql("AUTO_DISPATCH_ASSIGNMENT_SQL"), /CROSS JOIN LATERAL/);
  const gate = sql("AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL");
  assert.match(gate, /EXISTS\s*\(\s*SELECT 1 FROM company_agents/s);
  assert.match(gate, /agent\.status='active'/);
  assert.match(scheduler, /assignment = AUTO_DISPATCH_ASSIGNMENT_SQL,/);
  assert.match(scheduler, /active_assignee_gate = AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL,/);
  const used = scheduler.indexOf("AND {active_assignee_gate}");
  assert.ok(
    used >= 0 && used < scheduler.indexOf("LIMIT $1"),
    "agent eligibility must be evaluated before LIMIT applies the dispatch cap",
  );
});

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

  // The identity predicates live in shared constants (also used by readiness
  // reports); the scheduler must splice them in before its LIMIT $1 cap.
  const constant = (name) => {
    const at = source.indexOf(`const ${name}: &str = r#"`);
    assert.ok(at >= 0, `${name} is defined`);
    return source.slice(at, source.indexOf('"#;', at));
  };
  const assignment = constant("AUTO_DISPATCH_ASSIGNMENT_SQL");
  const activeGate = constant("AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL");

  assert.match(assignment, /CROSS JOIN LATERAL/);
  assert.match(activeGate, /EXISTS\s*\(\s*SELECT 1 FROM company_agents/s);
  assert.match(activeGate, /agent\.status='active'/);
  assert.match(scheduler, /assignment = AUTO_DISPATCH_ASSIGNMENT_SQL/);
  assert.match(scheduler, /active_assignee_gate = AUTO_DISPATCH_ACTIVE_ASSIGNEE_GATE_SQL/);
  assert.ok(
    scheduler.indexOf("{active_assignee_gate}") >= 0 &&
      scheduler.indexOf("{active_assignee_gate}") < scheduler.indexOf("LIMIT $1"),
    "agent eligibility must be evaluated before LIMIT applies the dispatch cap",
  );
});

import assert from "node:assert/strict";
import test from "node:test";

import {
  LATEST_TRACE_STATEMENT,
  parseTraceQueryResult,
  traceSpansStatement,
  traceStatementForQuestion,
} from "../app/lib/trace-investigation.ts";

test("plain-language failure shapes compile to bounded trace-source PPL", () => {
  const noTools = traceStatementForQuestion("Which traces called a model but no tool?");
  assert.match(noTools, /^source=otel-v1-apm-span-\*/);
  assert.match(noTools, /chats >= 1 AND tools = 0/);

  const failures = traceStatementForQuestion("show failed runs");
  assert.match(failures, /attributes\.hsm\.run_status/);
  assert.match(failures, /= 'error'/);

  assert.equal(traceStatementForQuestion("what happened recently?"), LATEST_TRACE_STATEMENT);
});

test("a trace id pivots to its ordered span sequence", () => {
  const id = "1234567890abcdef1234567890abcdef";
  assert.equal(traceStatementForQuestion(`inspect trace ${id}`), traceSpansStatement(id));
  assert.throws(() => traceSpansStatement("not-a-trace"), /32 hexadecimal/);
});

test("trace response parsing keeps typed rows and bounded metadata", () => {
  const parsed = parseTraceQueryResult({
    schema: "hsm.company_os.trace_query.v1",
    company_id: "company-1",
    source: "otel-v1-apm-span-*",
    limit: 50,
    row_count: 1,
    total: 3,
    truncated: true,
    observed_at: "2026-09-15T20:00:00Z",
    columns: [{ name: "traceId", type: "string" }],
    rows: [{ traceId: "abc" }, "discard-me"],
  });
  assert.equal(parsed.rowCount, 1);
  assert.equal(parsed.rows.length, 1);
  assert.equal(parsed.columns[0]?.name, "traceId");
  assert.equal(parsed.truncated, true);
});

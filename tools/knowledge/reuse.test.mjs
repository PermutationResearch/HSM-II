import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { reuse } from "./feedback.mjs";

function samples(t) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "reuse-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const project = createHash("sha256").update(root).digest("hex");
  const route = "/guide/example";
  const log = ["one", "two"].map((name) => join(root, name));
  const row = (id, changes = {}) => ({
    project,
    route,
    id,
    ok: true,
    lookup_us: 10,
    page_bytes: 500,
    context_bytes: 400,
    input_tokens: 1000,
    output_tokens: 200,
    cached_tokens: 90,
    prefix: { group: "f".repeat(64), observed: true, input: 100, cached: 50 },
    ...changes,
  });
  const save = (i, ...rows) => writeFileSync(log[i], rows.map((r) => JSON.stringify(r)).join("\n"));
  return { row, save, report: () => reuse({ root, route, log }) };
}

test("reuse counts the first sample per session and group, separating errors and missing usage", (t) => {
  const { row, save, report } = samples(t);
  save(0, row("1", { ok: false }), row("2"), row("3", { route: "/guide/other" }));
  save(1, row("4", { prefix: { ...row("4").prefix, input: 0, cached: 0, observed: false } }));
  assert.deepEqual(report(), {
    logs: 2,
    groups: [
      {
        sessions: 2,
        measured: 0,
        failed: 1,
        missing_usage: 1,
        with_reads: 0,
        input_tokens: 0,
        cached_tokens: 0,
        cached_fraction: null,
      },
    ],
  });
});

test("reuse rejects duplicate, foreign, legacy and contradictory evidence", (t) => {
  const { row, save, report } = samples(t);
  save(0, row("1"));
  for (const entry of [
    row("1"),
    row("2", { project: "a".repeat(64) }),
    row("3", { prefix: undefined }),
    ...[
      { cached: 101 },
      { input: -1 },
      { cached: 1.25 },
      { observed: false },
      { group: "bad" },
    ].map((change) => row("4", { prefix: { ...row("4").prefix, ...change } })),
  ]) {
    save(1, entry);
    assert.throws(report);
  }
});

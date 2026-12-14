import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test("formatted removal tables enforce each file ceiling, including a padded row next to a compact one", (t) => {
  const root = mkdtempSync(join(tmpdir(), "removal-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const docs = join(root, "docs/company-os");
  mkdirSync(docs, { recursive: true });
  mkdirSync(join(root, "scripts"));
  const gate = join(root, "scripts/runtime-removal-ledger-contract.mjs");
  copyFileSync(new URL("./runtime-removal-ledger-contract.mjs", import.meta.url), gate);
  writeFileSync(
    join(docs, "RUNTIME_INVENTORY.json"),
    JSON.stringify({ inventories: { legacy: [{ id: "old", decision: "retire" }] } }),
  );
  writeFileSync(
    join(docs, "RUNTIME_REMOVAL_LEDGER.md"),
    ["Retire `old`.", "| `small.rs`     | 1     | Limit |", "| `other.rs` | 5 | Limit |"].join(
      "\n",
    ),
  );
  writeFileSync(join(root, "other.rs"), "a\n");
  const run = (lines) => {
    writeFileSync(join(root, "small.rs"), "x\n".repeat(lines));
    const result = spawnSync(process.execPath, [gate], { encoding: "utf8" });
    assert.ifError(result.error);
    return { code: result.status, ...JSON.parse(result.stdout) };
  };
  const exceeded = run(3);
  assert.equal(exceeded.code, 1);
  assert.equal(exceeded.budget_rows, 2);
  assert.match(exceeded.failures[0], /small.rs grew/);
  assert.equal(run(1).code, 0);
});

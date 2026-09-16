import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { spawnSync } from "node:child_process";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const SCRIPT = resolve(ROOT, "scripts/company-os-run-ledger-drift.sh");

function runWithCount(count) {
  const sandbox = mkdtempSync(resolve(tmpdir(), "company-os-ledger-drift-"));
  const psql = resolve(sandbox, "psql");
  writeFileSync(
    psql,
    `#!/bin/bash\ncat >/dev/null\nprintf '%s\\n' '${count}'\n`,
    "utf8",
  );
  chmodSync(psql, 0o755);
  try {
    return spawnSync("/bin/bash", [SCRIPT], {
      cwd: ROOT,
      env: {
        ...process.env,
        PATH: `${sandbox}:/usr/bin:/bin`,
        HSM_COMPANY_OS_DATABASE_URL: "postgres://fixture",
      },
      encoding: "utf8",
    });
  } finally {
    rmSync(sandbox, { recursive: true, force: true });
  }
}

test("ledger drift probe fails closed on nonzero drift", () => {
  const result = runWithCount(2);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /run_ledger_drift_count=2/);
});

test("ledger drift probe passes when the operating ledger is aligned", () => {
  const result = runWithCount(0);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /run_ledger_drift_count=0/);
});

test("market readiness runs the drift probe as a release gate", () => {
  const readiness = readFileSync(resolve(ROOT, "scripts/company-os-market-readiness.sh"), "utf8");
  assert.match(readiness, /run_step "Run ledger drift"/);
  assert.match(readiness, /company-os-run-ledger-drift\.sh/);
});

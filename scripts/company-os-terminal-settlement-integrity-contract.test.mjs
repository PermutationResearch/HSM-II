import test from "node:test";
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";

const ROOT = resolve(new URL("..", import.meta.url).pathname);
const AUDIT = resolve(ROOT, "scripts/company-os-terminal-settlement-integrity.sh");

function runAudit(rows, mode = "--report") {
  const fixture = mkdtempSync(join(tmpdir(), "hsm-tsi-audit-"));
  const fakePsql = join(fixture, "psql");
  writeFileSync(
    fakePsql,
    `#!/usr/bin/env bash
set -euo pipefail
sed -n '1,$p' >/dev/null
printf '%s' "${rows.replaceAll("\\", "\\\\").replaceAll('"', '\\"').replaceAll("$", "\\$").replaceAll("`", "\\`")}"
`,
  );
  chmodSync(fakePsql, 0o755);

  try {
    return spawnSync(AUDIT, [mode], {
      cwd: ROOT,
      encoding: "utf8",
      env: {
        ...process.env,
        DATABASE_URL: "postgres://audit-fixture",
        PATH: `${fixture}${delimiter}${process.env.PATH ?? ""}`,
      },
    });
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

test("report mode exposes stratified populations and findings without acting as a gate", () => {
  const result = runAudit(
    [
      "population\thsm\tcanonical\tguarded\twith_generation\t126",
      "check\tU_RECEIPT_CONFLICTS\tgate\t1\t126",
      "check\tL_OWNERLESS_RUNNING\ttriage\t2\t126",
      "check\tF_SNAPSHOT_DISAGREEMENT\tresearch\t3\t679",
      "",
    ].join("\n"),
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^tsi_mode=report$/m);
  assert.match(
    result.stdout,
    /^tsi_population writer_lane=hsm authority=canonical schema_era=guarded generation=with_generation count=126$/m,
  );
  assert.match(
    result.stdout,
    /^tsi_check=U_RECEIPT_CONFLICTS policy=gate status=fail violations=1 population=126$/m,
  );
  assert.match(
    result.stdout,
    /^tsi_check=L_OWNERLESS_RUNNING policy=triage status=fail violations=2 population=126$/m,
  );
  assert.match(
    result.stdout,
    /^tsi_check=F_SNAPSHOT_DISAGREEMENT policy=research status=fail violations=3 population=679$/m,
  );
});

test("check mode fails when a promoted gate reports a violation", () => {
  const result = runAudit(
    [
      "check\tU_RECEIPT_CONFLICTS\tgate\t1\t126",
      "check\tL_OWNERLESS_RUNNING\ttriage\t2\t126",
      "",
    ].join("\n"),
    "--check",
  );

  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /^tsi_mode=check$/m);
  assert.match(result.stdout, /^tsi_check=U_RECEIPT_CONFLICTS policy=gate status=fail /m);
});

test("check mode does not promote triage or research findings into gates", () => {
  const result = runAudit(
    [
      "check\tL_OWNERLESS_RUNNING\ttriage\t2\t126",
      "check\tF_SNAPSHOT_DISAGREEMENT\tresearch\t3\t679",
      "",
    ].join("\n"),
    "--check",
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^tsi_check=L_OWNERLESS_RUNNING policy=triage status=fail /m);
  assert.match(result.stdout, /^tsi_check=F_SNAPSHOT_DISAGREEMENT policy=research status=fail /m);
});

test("check mode fails closed when a promoted gate has no evidence population", () => {
  const result = runAudit("check\tU_RECEIPT_CONFLICTS\tgate\t0\t0\n", "--check");

  assert.equal(result.status, 1, result.stderr);
  assert.match(
    result.stdout,
    /^tsi_check=U_RECEIPT_CONFLICTS policy=gate status=no_data violations=0 population=0$/m,
  );
});

test("market readiness records TSI evidence without promoting triage findings", () => {
  const readiness = readFileSync(resolve(ROOT, "scripts/company-os-market-readiness.sh"), "utf8");
  const drift = readiness.indexOf('run_step "Run ledger drift"');
  const tsi = readiness.indexOf('run_step "Terminal settlement integrity report"');
  const ownership = readiness.indexOf('run_step "Canonical write ownership contract"');

  assert.ok(drift >= 0, "readiness keeps the lifecycle-drift gate");
  assert.ok(tsi > drift, "TSI evidence follows lifecycle drift");
  assert.ok(ownership > tsi, "TSI evidence precedes the next release contract");
  assert.match(
    readiness,
    /company-os-terminal-settlement-integrity\.sh" --report/,
    "readiness must not promote triage or research findings through --check",
  );
});

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import test from "node:test";

const ROOT = resolve(import.meta.dirname, "..");
const reportPath = "docs/company-os/proofs/hsm-adapter-lifecycle.v1.json";

function fixture(t) {
  const root = mkdtempSync(resolve(tmpdir(), "hsm-lifecycle-check-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const report = JSON.parse(readFileSync(resolve(ROOT, reportPath), "utf8"));
  for (const path of [
    "scripts/adapter-lifecycle-conformance.mjs",
    reportPath,
    ...report.source_refs,
  ]) {
    mkdirSync(dirname(resolve(root, path)), { recursive: true });
    copyFileSync(resolve(ROOT, path), resolve(root, path));
  }
  return {
    root,
    report,
    check() {
      return spawnSync(process.execPath, ["scripts/adapter-lifecycle-conformance.mjs", "--check"], {
        cwd: root,
        encoding: "utf8",
      });
    },
  };
}

test("lifecycle CLI and artifact report source checks, not behavioral proof", () => {
  const output = JSON.parse(
    execFileSync(process.execPath, ["scripts/adapter-lifecycle-conformance.mjs", "--check"], {
      cwd: ROOT,
      encoding: "utf8",
    }),
  );
  assert.equal(output.proof_level, "source_only");
  assert.equal(output.behavioral_tests_executed, 0);
  const report = JSON.parse(readFileSync(resolve(ROOT, reportPath), "utf8"));
  assert.equal(report.proof_level, "source_only");
  assert.equal(report.behavioral_tests_executed, 0);
  assert.equal(report.adapters.length, 5);
  for (const adapter of report.adapters) {
    assert.equal(adapter.status, "source_checks_passed", adapter.adapter_id);
    assert.ok(adapter.checked_patterns.length > 0, adapter.adapter_id);
    assert.equal(
      adapter.evidence,
      undefined,
      "source matches must not be listed as runtime evidence",
    );
  }
  assert.doesNotMatch(
    JSON.stringify(report),
    /(?:unit|integration|e2e)_proven|production_observed/,
  );
});

test("lifecycle --check rejects a stale artifact without rewriting it", (t) => {
  const context = fixture(t);
  context.report.adapters.pop();
  const stale = JSON.stringify(context.report);
  writeFileSync(resolve(context.root, reportPath), stale);
  const result = context.check();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /is stale; regenerate it/);
  assert.equal(readFileSync(resolve(context.root, reportPath), "utf8"), stale);
});

test("lifecycle --check still rejects a missing required browser source pattern", (t) => {
  const context = fixture(t);
  const browser = resolve(context.root, "src/tools/browser_tools.rs");
  const source = readFileSync(browser, "utf8");
  assert.ok(source.includes("session_id is required"));
  writeFileSync(browser, source.replaceAll("session_id is required", "missing identity"));
  const result = context.check();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /browser must require explicit session identity/);
});

test("lifecycle rejects loss of the lease check on vendor run closure", (t) => {
  const context = fixture(t);
  const worker = resolve(context.root, "src/company_os/rlm_repl.rs");
  const source = readFileSync(worker, "utf8");
  const changed = source.replace("AND worker_lease_expires_at > NOW()", "");
  assert.notEqual(changed, source);
  writeFileSync(worker, changed);
  const result = context.check();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /vendor closure must use the active lease/);
});

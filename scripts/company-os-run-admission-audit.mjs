#!/usr/bin/env node

/**
 * Mechanical audit for every source-level `agent_runs` creation seam.
 *
 * This is deliberately a source audit, not a claim that a database trigger
 * can see which application path created a row. Genuine production admission
 * edges must carry server-owned effective-runtime composition evidence. Test
 * fixtures, probes, and historical economics backfills are enumerated rather
 * than silently treated as admissions.
 */

import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { relative, resolve } from "node:path";

const DEFAULT_ROOT = resolve(new URL("..", import.meta.url).pathname);
const INSERT_RE = /INSERT\s+INTO\s+agent_runs\b/gi;
const CANONICAL_ADMISSIONS = new Set([
  "src/company_os/agent_runs.rs",
  "src/company_os/http_worker.rs",
  "src/company_os/http_api/auto_dispatch.rs",
  "src/company_os/external_adapter.rs",
  "src/company_os/prompt_receipts.rs",
  "src/company_os/world_repairs/verification.rs",
]);

function rustFiles(root) {
  const files = [];
  const visit = (directory) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      if (entry.name.startsWith(".")) continue;
      const path = resolve(directory, entry.name);
      if (entry.isDirectory()) {
        visit(path);
      } else if (entry.isFile() && entry.name.endsWith(".rs")) {
        const source = readFileSync(path, "utf8");
        if (INSERT_RE.test(source)) {
          INSERT_RE.lastIndex = 0;
          files.push(path);
        }
      }
    }
  };
  for (const directory of ["src", "crates"]) {
    const path = resolve(root, directory);
    visit(path);
  }
  return files.sort();
}

function lineNumber(source, index) {
  return source.slice(0, index).split("\n").length;
}

function isFixtureFile(rel) {
  const segments = rel.split("/");
  return (
    segments.some((segment) => segment === "tests" || segment.endsWith("_tests")) ||
    rel.endsWith("/tests.rs") ||
    /(?:^|\/)[^/]*_tests\.rs$/.test(rel) ||
    /(?:^|\/)test_[^/]+\.rs$/.test(rel)
  );
}

function classify(rel, source, hitIndex) {
  // Canonical admission modules also contain test helpers. Their module-level
  // `mod tests` boundary lets us retain a precise production/fixture split
  // despite small cfg(test) helper items that appear earlier in the file.
  if (CANONICAL_ADMISSIONS.has(rel)) {
    const testModule = source.search(/#\[cfg\(test\)\]\s*mod\s+tests\b/);
    return testModule === -1 || hitIndex < testModule ? "production_admission" : "fixture";
  }
  if (rel === "src/company_os/workflow_economics/backfill.rs") return "backfill";
  if (rel === "src/bin/hsm_vcs_broker_probe.rs") return "probe";
  // The operator's sandbox self-test: a fixed diagnostic run, with no agent,
  // prompt or model whose composition could be recorded.
  if (rel === "src/company_os/workspace_baseline/store.rs") return "probe";
  if (isFixtureFile(rel)) return "fixture";
  const before = source.slice(0, hitIndex);
  // Any SQL in a source file after a cfg(test) item is fixture setup. This
  // intentionally treats inline helper modules (`*_tests`, regression modules,
  // and `mod tests`) uniformly for non-canonical files.
  if (before.lastIndexOf("#[cfg(test)]") > -1) return "fixture";
  return "unknown";
}

export function auditRunAdmissions(inputRoot = DEFAULT_ROOT) {
  const originalRoot = resolve(inputRoot);
  const rows = [];
  for (const absolutePath of rustFiles(originalRoot)) {
    const source = readFileSync(absolutePath, "utf8");
    const rel = relative(originalRoot, absolutePath).replaceAll("\\", "/");
    for (const match of source.matchAll(INSERT_RE)) {
      const category = classify(rel, source, match.index ?? 0);
      rows.push({
        path: rel,
        line: lineNumber(source, match.index ?? 0),
        category,
        composition_evidence:
          category === "production_admission" ? /runtime_composition/.test(source) : null,
      });
    }
  }
  return rows.sort((a, b) => `${a.path}:${a.line}`.localeCompare(`${b.path}:${b.line}`));
}

export function validateRunAdmissionAudit(rows) {
  const unknown = rows.filter((row) => row.category === "unknown");
  assert.equal(
    unknown.length,
    0,
    `unclassified agent_runs creation seams: ${JSON.stringify(unknown)}`,
  );
  const production = rows.filter((row) => row.category === "production_admission");
  assert.ok(production.length > 0, "the audit must discover production admissions");
  for (const row of production) {
    assert.equal(
      row.composition_evidence,
      true,
      `${row.path}:${row.line} lacks server-owned runtime composition evidence`,
    );
  }
  for (const path of CANONICAL_ADMISSIONS) {
    assert.ok(
      production.some((row) => row.path === path),
      `${path} is a canonical admission but no INSERT was audited`,
    );
  }
  return {
    production_admissions: production,
    fixtures: rows.filter((row) => row.category === "fixture"),
    backfills: rows.filter((row) => row.category === "backfill"),
    probes: rows.filter((row) => row.category === "probe"),
  };
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(new URL(import.meta.url).pathname)) {
  const cliRoot = process.argv.slice(2).find((argument) => !argument.startsWith("-"));
  const rows = auditRunAdmissions(cliRoot || DEFAULT_ROOT);
  const report = validateRunAdmissionAudit(rows);
  process.stdout.write(
    `${JSON.stringify({ schema: "hsm.company_os.run_admission_audit.v1", ...report }, null, 2)}\n`,
  );
}

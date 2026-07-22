#!/usr/bin/env node

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const manifestPath = process.argv[2] ?? null;
const expected = manifestPath ? JSON.parse(readFileSync(manifestPath, "utf8")) : null;
const status = spawnSync(
  "git",
  ["-c", "core.quotePath=false", "status", "--porcelain=v1", "-uall", "-z"],
  { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
);
if (status.status !== 0) {
  process.stderr.write(status.stderr || "git status failed\n");
  process.exit(2);
}

const rules = [
  {
    group: "runtime_kernel",
    disposition: "include",
    matches: (path) =>
      path === "Cargo.toml" ||
      path === "NOTICE" ||
      path.startsWith("crates/") ||
      path.startsWith("third_party/"),
  },
  {
    group: "runtime_rust_and_contracts",
    disposition: "include",
    matches: (path) =>
      path.startsWith("src/") ||
      path.startsWith("migrations/") ||
      path.startsWith("tests/") ||
      path === "docs/EVAL_AND_META_HARNESS.md" ||
      path === "docs/PROVIDER_STREAMING_CONFORMANCE.md" ||
      path === "docs/RUNTIME_BASELINE_AND_PROMOTION.md" ||
      path === "docs/THIRD_PARTY_NOTICES.md" ||
      path.startsWith("docs/security/") ||
      path.startsWith("docs/company-os/") ||
      path.startsWith("docs/plans/"),
  },
  {
    group: "runtime_services",
    disposition: "include",
    matches: (path) =>
      path.startsWith("services/") &&
      path !== "services/executor/services/executor/package-lock.json",
  },
  {
    group: "company_console",
    disposition: "include",
    matches: (path) => path.startsWith("web/company-console/"),
  },
  {
    group: "runtime_operations_and_ledger",
    disposition: "include",
    matches: (path) =>
      path === ".env.example" ||
      path === ".gitignore" ||
      path === "AGENTS.md" ||
      path === ".beads/issues.jsonl" ||
      path === ".bv/baseline.json" ||
      path.startsWith(".github/") ||
      path.startsWith("scripts/") ||
      path.startsWith("tasks/"),
  },
  {
    group: "generated_history_and_run_artifacts",
    disposition: "exclude",
    matches: (path) =>
      path.startsWith(".beads/.br_history/") ||
      path.startsWith(".recursive/run/") ||
      path.startsWith("output/") ||
      path === "services/executor/services/executor/package-lock.json",
  },
  {
    group: "operator_local_configuration",
    disposition: "exclude",
    matches: (path) =>
      path.startsWith(".agents/") ||
      path.startsWith(".codex/") ||
      path.startsWith(".mimocode/") ||
      path.startsWith(".recursive/") ||
      path.startsWith("claudedocs/") ||
      path.startsWith(".claude/"),
  },
  {
    group: "unrelated_product_and_external_corpora",
    disposition: "exclude",
    matches: (path) =>
      path.startsWith("web_interface/") ||
      path.startsWith("company-workflows/") ||
      path.startsWith("external/") ||
      path.startsWith("docs/pitch/"),
  },
];

const worktreeEntries = status.stdout
  .split("\0")
  .filter(Boolean)
  .map((record) => ({ status: record.slice(0, 2), path: record.slice(3) }));
const committed = expected
  ? spawnSync("git", ["diff", "--name-only", "-z", `${expected.base_commit}...HEAD`], {
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    }).stdout
      .split("\0")
      .filter(Boolean)
      .map((path) => ({ status: "C", path }))
  : [];
const byPath = new Map(committed.map((entry) => [entry.path, entry]));
for (const entry of worktreeEntries) byPath.set(entry.path, entry);
const entries = [...byPath.values()]
  .map((entry) => {
    const rule = rules.find((candidate) => candidate.matches(entry.path));
    return {
      ...entry,
      group: rule?.group ?? "unaccounted",
      disposition: rule?.disposition ?? "unaccounted",
    };
  })
  .sort((left, right) => left.path.localeCompare(right.path));

const counts = Object.fromEntries(
  [...new Set(entries.map((entry) => entry.group))]
    .sort()
    .map((group) => [group, entries.filter((entry) => entry.group === group).length]),
);
const included = entries.filter((entry) => entry.disposition === "include");
const excluded = entries.filter((entry) => entry.disposition === "exclude");
const unaccounted = entries.filter((entry) => entry.disposition === "unaccounted");
const digest = createHash("sha256")
  // Freeze the release set, not volatile excluded artifacts such as Beads gate
  // history. Exclusions must still match a named rule and any unaccounted path
  // fails below, but recording verification evidence must not invalidate the
  // baseline it just verified.
  .update(included.map((entry) => `${entry.path}\t${entry.group}\n`).join(""))
  .digest("hex");

const report = {
  schema: "hsm.runtime_worktree_baseline.v1",
  // A supplied manifest freezes the pre-stack anchor. Reporting HEAD here
  // makes an otherwise identical inventory fail as soon as its first group is
  // committed, defeating the continuity proof this verifier exists to make.
  base_commit:
    expected?.base_commit ??
    spawnSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).stdout.trim(),
  branch: spawnSync("git", ["branch", "--show-current"], { encoding: "utf8" }).stdout.trim(),
  entry_count: entries.length,
  included_count: included.length,
  excluded_count: excluded.length,
  unaccounted_count: unaccounted.length,
  digest,
  counts,
  unaccounted: unaccounted.map(({ status: state, path }) => ({ status: state, path })),
};

if (manifestPath) {
  const mismatches = [];
  for (const key of ["schema", "base_commit", "branch", "included_count", "unaccounted_count", "digest"]) {
    if (expected[key] !== report[key]) mismatches.push(`${key}: expected ${expected[key]} got ${report[key]}`);
  }
  const includedGroups = rules
    .filter((rule) => rule.disposition === "include")
    .map((rule) => rule.group);
  for (const group of includedGroups) {
    if (expected.counts?.[group] !== report.counts?.[group]) {
      mismatches.push(`${group} count: expected ${expected.counts?.[group]} got ${report.counts?.[group]}`);
    }
  }
  report.matches_manifest = mismatches.length === 0;
  report.mismatches = mismatches;
}

process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exit(unaccounted.length === 0 && report.matches_manifest !== false ? 0 : 1);

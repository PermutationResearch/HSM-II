// Behavior test for the beads route's real dependency chain:
// br CLI -> sqlite workspace -> JSON contracts consumed by
// /api/beads-viewer and company_beads_insight.
// Runs against a throwaway `br init` workspace; skips cleanly when br is absent.
// Run with: node --disable-warning=ExperimentalWarning --experimental-strip-types --test <this file>
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const BR = process.env.HSM_BR_BIN?.trim() || "br";
const brProbe = spawnSync(BR, ["--version"], { encoding: "utf8" });
const brAvailable = brProbe.status === 0;
const skipReason = brAvailable ? false : `${BR} binary not available (set HSM_BR_BIN); live beads CLI path not exercised`;

function runBr(args, cwd) {
  const result = spawnSync(BR, args, { cwd, encoding: "utf8", timeout: 20_000 });
  assert.equal(result.status, 0, `${BR} ${args.join(" ")} failed: ${result.stderr}`);
  return result.stdout.trim();
}

function runBrParsed(args, cwd) {
  const stdout = runBr(args, cwd);
  return stdout ? JSON.parse(stdout) : null;
}

test("br create/ready/dep contract against a temp workspace", { skip: skipReason }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "beads-behavior-"));
  try {
    runBr(["init"], dir);

    // Create the health-check bead with the exact argv the import lane produces.
    const { buildIntegrationImportPlan, buildHealthCheckBeadArgs } = await import(
      "../app/lib/integration-import.ts"
    );
    const { discoverCompanyIntegrations } = await import("../app/lib/integration-discovery.ts");
    const document = discoverCompanyIntegrations({ query: "github" }).find(
      (candidate) => candidate.providerKey === "github",
    );
    assert.ok(document, "github must be in the seeded catalog");
    const plan = buildIntegrationImportPlan(document);
    const created = runBrParsed(buildHealthCheckBeadArgs(plan.healthCheckBead, "behavior-test"), dir);
    assert.ok(created && typeof created.id === "string" && created.id.length > 0, "br create --json must return the issue with an id");
    assert.equal(created.title, plan.healthCheckBead.title);
    assert.ok(created.labels.includes("integration"));

    // The core route command (COMMAND_SPECS "ready") sees the new bead.
    const ready = runBrParsed(["ready", "--json"], dir);
    assert.ok(Array.isArray(ready), "br ready --json must return an array");
    assert.ok(ready.some((issue) => issue.id === created.id), "created bead must be ready");

    // Dependency chain: dependent bead leaves the ready set.
    const blockerId = runBr(["q", "Blocker bead"], dir);
    const dependentId = runBr(["q", "Dependent bead"], dir);
    runBrParsed(["dep", "add", dependentId, blockerId, "--json"], dir);

    const readyAfterDep = runBrParsed(["ready", "--json"], dir);
    const readyIds = readyAfterDep.map((issue) => issue.id);
    assert.ok(readyIds.includes(blockerId), "blocker stays ready");
    assert.ok(!readyIds.includes(dependentId), "dependent bead must leave the ready set");

    // The shapes company_beads_insight hydrates from:
    // br list --json -> { issues: [...] } with dependency_count,
    // br dep list <id> --json -> [{ depends_on_id }].
    const listed = runBrParsed(["list", "--json"], dir);
    assert.ok(Array.isArray(listed.issues), "br list --json must wrap issues[]");
    const dependent = listed.issues.find((issue) => issue.id === dependentId);
    assert.ok(dependent, "dependent issue present in list");
    assert.equal(dependent.dependency_count, 1, "dependency_count drives the bounded dep lookup");

    const deps = runBrParsed(["dep", "list", dependentId, "--json"], dir);
    assert.ok(Array.isArray(deps) && deps.length === 1);
    assert.equal(deps[0].depends_on_id, blockerId, "dep list exposes depends_on_id for edge hydration");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("runBrJson helper returns structured errors instead of throwing", { skip: skipReason }, async () => {
  const { runBrJson } = await import("../app/lib/beads-cli.ts");
  const dir = mkdtempSync(join(tmpdir(), "beads-behavior-"));
  try {
    runBr(["init"], dir);
    const ok = runBrJson(["ready", "--json"], dir);
    assert.equal(ok.ok, true);
    assert.ok(Array.isArray(ok.data));

    const bad = runBrJson(["definitely-not-a-command", "--json"], dir);
    assert.equal(bad.ok, false);
    assert.ok(typeof bad.error === "string" && bad.error.length > 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { WORLD_REPAIR_GATES, publishWorldRepairGates } from "./lib/world-repair-gates.mjs";
const gates = resolve(import.meta.dirname, "beads-verification-gates.mjs");
const governed = resolve(import.meta.dirname, "br-governed.mjs");

test("gate recording exposes structured validation errors despite stderr warnings", () => {
  const cwd = mkdtempSync(resolve(tmpdir(), "gate-error-"));
  try {
    assert.equal(spawnSync("br", ["init", "--prefix", "error"], { cwd }).status, 0);
    const created = spawnSync(
      process.execPath,
      [governed, "create", "diagnostic fixture", "--silent"],
      { cwd, encoding: "utf8" },
    );
    assert.equal(created.status, 0, created.stdout + created.stderr);
    const fake = resolve(cwd, "fake-br.mjs");
    writeFileSync(
      fake,
      `#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
const args = process.argv.slice(2);
if (args[0] === 'gate' && args[1] === 'report') {
  process.stderr.write('2026-11-27T00:00:00Z WARN fsqlite WAL-FEC warning\\n');
  process.stdout.write(JSON.stringify({error:{code:'VALIDATION_FAILED',message:'no configured transition requires package0_local_checks'}}));
  process.exit(2);
}
const result = spawnSync('br', args, {encoding:'utf8'});
process.stdout.write(result.stdout ?? ''); process.stderr.write(result.stderr ?? ''); process.exit(result.status ?? 1);
`,
      { mode: 0o755 },
    );
    const result = spawnSync(
      process.execPath,
      [
        gates,
        "record",
        created.stdout.trim(),
        "--gate",
        "package0_local_checks",
        "--status",
        "pass",
        "--evidence",
        "fixture:local",
      ],
      {
        cwd,
        encoding: "utf8",
        env: { ...process.env, HSM_BEAD_LEDGER_DIR: cwd, HSM_REAL_BR: fake },
      },
    );
    assert.equal(result.status, 2);
    assert.match(
      JSON.parse(result.stdout).error,
      /no configured transition requires package0_local_checks/,
    );
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

for (const platform of [
  {
    name: "Linux",
    label: "linux-workspace-pilot-package0",
    local: "package0_local_checks",
    acceptance: "package0_linux_acceptance",
  },
  {
    name: "Mac",
    label: "macos-workspace-pilot-package0",
    local: "package0_macos_local_checks",
    acceptance: "package0_macos_acceptance",
  },
])
  test(`pilot local evidence records without satisfying pending ${platform.name} closure gate`, () => {
    const cwd = mkdtempSync(resolve(tmpdir(), "pilot-gates-"));
    const invoke = (args) =>
      spawnSync(process.execPath, [governed, ...args], { cwd, encoding: "utf8" });
    try {
      assert.equal(spawnSync("br", ["init", "--prefix", "pilot"], { cwd }).status, 0);
      writeFileSync(
        resolve(cwd, ".beads/policy.yaml"),
        readFileSync(resolve(import.meta.dirname, "../.beads/policy.yaml")),
      );
      for (const status of ["open", "in_progress"]) {
        const created = invoke([
          "create",
          "pilot package zero",
          "--labels",
          platform.label,
          "--status",
          status,
          "--silent",
        ]);
        assert.equal(created.status, 0, created.stdout + created.stderr);
        const id = created.stdout.trim();
        const local = spawnSync(
          process.execPath,
          [
            gates,
            "record",
            id,
            "--gate",
            platform.local,
            "--status",
            "pass",
            "--evidence",
            "fixture:tests",
            "--to",
            "closed",
          ],
          { cwd, encoding: "utf8", env: { ...process.env, HSM_BEAD_LEDGER_DIR: cwd } },
        );
        assert.equal(local.status, 0, local.stdout + local.stderr);
        const listed = invoke(["gate", "list", id, "--json"]);
        const transition = JSON.parse(listed.stdout).gated_transitions.find(
          (row) => row.to === "closed",
        );
        assert.equal(transition.gates.find((row) => row.gate === platform.local).satisfied, true);
        assert.equal(
          transition.gates.find((row) => row.gate === platform.acceptance).satisfied,
          false,
        );
        assert.notEqual(
          invoke(["close", id, "--reason", `must refuse without ${platform.name} proof`, "--json"])
            .status,
          0,
        );
      }
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  });
test("record uses governed lock and explicit closure target for ambiguous policies", () => {
  const cwd = mkdtempSync(resolve(tmpdir(), "repair-gate-"));
  const br = (args) => {
    const result = spawnSync("br", args, { cwd, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout;
  };
  try {
    br(["init", "--prefix", "gate"]);
    writeFileSync(
      resolve(cwd, ".beads/policy.yaml"),
      'workflow:\n  gates:\n    "open -> closed":\n      require_if:\n        - label: verified\n          gate: suite\n    "open -> in_progress":\n      require_if:\n        - label: verified\n          gate: suite\n',
    );
    const id = br(["create", "gated", "--labels", "verified", "--silent"]).trim();
    const args = [
      gates,
      "record",
      id,
      "--gate",
      "suite",
      "--status",
      "pass",
      "--evidence",
      "receipt:123",
      "--to",
      "closed",
    ];
    const invoke = () =>
      spawnSync(process.execPath, args, {
        cwd,
        encoding: "utf8",
        env: { ...process.env, HSM_BEAD_LEDGER_DIR: cwd },
      });
    const locked = resolve(cwd, ".beads/br-governed.lock");
    mkdirSync(locked);
    writeFileSync(resolve(locked, "owner.json"), JSON.stringify({ pid: process.pid }));
    const refused = invoke();
    assert.notEqual(refused.status, 0);
    assert.match(refused.stdout, /another governed mutation/);
    rmSync(locked, { recursive: true });
    const recorded = invoke();
    assert.equal(recorded.status, 0, recorded.stdout + recorded.stderr);
    assert.match(br(["gate", "list", id, "--robot"]), /receipt:123/);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("repair closure requires actual policy gates and fresh exact readback", () => {
  const cwd = mkdtempSync(resolve(tmpdir(), "world-gates-"));
  const command = (_, args) =>
    spawnSync(process.execPath, [resolve(import.meta.dirname, "br-governed.mjs"), ...args], {
      cwd,
      encoding: "utf8",
    });
  try {
    assert.equal(spawnSync("br", ["init", "--prefix", "world"], { cwd }).status, 0);
    const made = command({}, ["create", "Repair gates", "--labels", "world-repair", "--silent"]);
    assert.equal(made.status, 0, made.stderr);
    const bead_id = made.stdout.trim();
    const evidence = {
      bead_id,
      generation: 1,
      evidence_digest: "a".repeat(64),
      gates: WORLD_REPAIR_GATES.map((gate) => ({
        gate,
        status: "pass",
        evidence: "receipt:exact",
      })),
    };
    assert.throws(() => publishWorldRepairGates({}, evidence, command), /closure policy/);
    writeFileSync(
      resolve(cwd, ".beads/policy.yaml"),
      `workflow:\n  gates:\n    "open -> closed":\n      require_if:\n${WORLD_REPAIR_GATES.map((gate) => `        - {label: world-repair, gate: ${gate}}\n`).join("")}`,
    );
    assert.notEqual(
      command({}, ["close", bead_id, "--reason", "premature", "--json"]).status,
      0,
      "real required gates must refuse close before publication",
    );
    const failed = {
      ...evidence,
      gates: evidence.gates.map((row) => ({
        ...row,
        status: row.gate === "world_regression_verified" ? "fail" : "pass",
      })),
    };
    publishWorldRepairGates({}, failed, command);
    assert.notEqual(
      command({}, ["close", bead_id, "--reason", "failed regression", "--json"]).status,
      0,
    );
    assert.equal(publishWorldRepairGates({}, evidence, command).status, "observed");
    assert.equal(
      command({}, ["close", bead_id, "--reason", "fresh verified receipt", "--json"]).status,
      0,
    );
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { WORLD_REPAIR_GATES, publishWorldRepairGates } from "./lib/world-repair-gates.mjs";
const gates = resolve(import.meta.dirname, "beads-verification-gates.mjs");
test("record uses governed lock and explicit closure target for ambiguous policies", () => {
  const cwd = mkdtempSync(resolve(tmpdir(), "repair-gate-"));
  const br = (args) => { const result = spawnSync("br", args, { cwd, encoding: "utf8" }); assert.equal(result.status, 0, result.stderr); return result.stdout; };
  try {
    br(["init", "--prefix", "gate"]);
    writeFileSync(resolve(cwd, ".beads/policy.yaml"), 'workflow:\n  gates:\n    "open -> closed":\n      require_if:\n        - label: verified\n          gate: suite\n    "open -> in_progress":\n      require_if:\n        - label: verified\n          gate: suite\n');
    const id = br(["create", "gated", "--labels", "verified", "--silent"]).trim();
    const args = [gates, "record", id, "--gate", "suite", "--status", "pass", "--evidence", "receipt:123", "--to", "closed"];
    const invoke = () => spawnSync(process.execPath, args, { cwd, encoding: "utf8", env: { ...process.env, HSM_BEAD_LEDGER_DIR: cwd } });
    const locked = resolve(cwd, ".beads/br-governed.lock"); mkdirSync(locked); writeFileSync(resolve(locked, "owner.json"), JSON.stringify({ pid: process.pid }));
    const refused = invoke(); assert.notEqual(refused.status, 0); assert.match(refused.stdout, /another governed mutation/);
    rmSync(locked, { recursive: true });
    const recorded = invoke(); assert.equal(recorded.status, 0, recorded.stdout + recorded.stderr);
    assert.match(br(["gate", "list", id, "--robot"]), /receipt:123/);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test("repair closure requires actual policy gates and fresh exact readback", () => {
  const cwd = mkdtempSync(resolve(tmpdir(), "world-gates-"));
  const command = (_, args) => spawnSync(process.execPath, [resolve(import.meta.dirname, "br-governed.mjs"), ...args], { cwd, encoding: 'utf8' });
  try {
    assert.equal(spawnSync('br', ['init', '--prefix', 'world'], { cwd }).status, 0);
    const made = command({}, ['create', 'Repair gates', '--labels', 'world-repair', '--silent']); assert.equal(made.status, 0, made.stderr); const bead_id = made.stdout.trim();
    const evidence = { bead_id, generation: 1, evidence_digest: 'a'.repeat(64), gates: WORLD_REPAIR_GATES.map((gate) => ({ gate, status: 'pass', evidence: 'receipt:exact' })) };
    assert.throws(() => publishWorldRepairGates({}, evidence, command), /closure policy/);
    writeFileSync(resolve(cwd, '.beads/policy.yaml'), `workflow:\n  gates:\n    "open -> closed":\n      require_if:\n${WORLD_REPAIR_GATES.map((gate) => `        - {label: world-repair, gate: ${gate}}\n`).join('')}`);
    assert.notEqual(command({}, ['close', bead_id, '--reason', 'premature', '--json']).status, 0, 'real required gates must refuse close before publication');
    const failed = { ...evidence, gates: evidence.gates.map((row) => ({ ...row, status: row.gate === 'world_regression_verified' ? 'fail' : 'pass' })) };
    publishWorldRepairGates({}, failed, command);
    assert.notEqual(command({}, ['close', bead_id, '--reason', 'failed regression', '--json']).status, 0);
    assert.equal(publishWorldRepairGates({}, evidence, command).status, 'observed');
    assert.equal(command({}, ['close', bead_id, '--reason', 'fresh verified receipt', '--json']).status, 0);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

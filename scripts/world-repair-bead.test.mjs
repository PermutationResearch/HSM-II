import { validatePublication } from "./lib/world-repair-bead.mjs";
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";

const wrapper = resolve(import.meta.dirname, "br-governed.mjs");
function run(cwd, args) { return spawnSync(process.execPath, [wrapper, ...args], { cwd, encoding: "utf8" }); }
const payload = { schema: "hsm.company_os.world_repair_publication.v1", companyId: "11111111-1111-4111-8111-111111111111", episodeId: "22222222-2222-4222-8222-222222222222", externalRef: "companyos-world-repair:11111111-1111-4111-8111-111111111111:22222222-2222-4222-8222-222222222222", title: "Repair totals", type: "bug", priority: 2, labels: ["world-repair"], acceptanceCriteria: "Accepted and verified", sourceEventIds: ["33333333-3333-4333-8333-333333333333"], context: { artifactId: "44444444-4444-4444-8444-444444444444" } };
function fixture(body) { const cwd = mkdtempSync(resolve(tmpdir(), "world-bead-")); try { const init = spawnSync("br", ["init", "--prefix", "repair"], { cwd, encoding: "utf8" }); assert.equal(init.status, 0, init.stderr); body(cwd); } finally { rmSync(cwd, { recursive: true, force: true }); } }
test("ensure creates once and reuses exact immutable publication after restart", () => fixture((cwd) => {
  const first = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify(payload)]);
  assert.equal(first.status, 0, first.stderr);
  const second = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify(payload)]);
  assert.equal(second.status, 0, second.stderr);
  assert.equal(JSON.parse(first.stdout).beadId, JSON.parse(second.stdout).beadId);
  assert.equal(JSON.parse(second.stdout).created, false);
  const changed = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify({ ...payload, title: "Changed request" })]);
  assert.notEqual(changed.status, 0);
  assert.match(changed.stderr, /immutable publication mismatch/);
}));
test("ensure refuses mismatching existing external reference and tenant mismatch", () => fixture((cwd) => {
  for (const title of ["one"]) { const made = spawnSync("br", ["create", title, "--external-ref", payload.externalRef, "--json"], { cwd, encoding: "utf8" }); assert.equal(made.status, 0, made.stderr); }
  const duplicate = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify(payload)]);
  assert.notEqual(duplicate.status, 0);
  assert.match(duplicate.stderr, /immutable publication mismatch/);
  const wrong = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify({ ...payload, companyId: payload.episodeId })]);
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /externalRef/);
}));
test("ensure refuses agent-supplied unattended label and database switching", () => fixture((cwd) => {
  const automatic = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify({ ...payload, labels: ["world-repair", "company-os-auto"] })]);
  assert.notEqual(automatic.status, 0);
  const switched = run(cwd, ["ensure-world-repair", "--payload", JSON.stringify(payload), "--db", "other.db"]);
  assert.notEqual(switched.status, 0);
}));

test("lost real create response is recovered by exact readback", () => fixture((cwd) => {
  const realBr = spawnSync('which', ['br'], { encoding: 'utf8' }).stdout.trim();
  const shim = resolve(cwd, 'lose-response.mjs');
  writeFileSync(shim, `#!${process.execPath}\nimport { spawnSync } from 'node:child_process';\nconst args = process.argv.slice(2); const result = spawnSync(${JSON.stringify(realBr)}, args, { encoding: 'utf8' }); if (args[0] === 'create') process.exit(7); process.stdout.write(result.stdout || ''); process.stderr.write(result.stderr || ''); process.exit(result.status || 0);\n`, { mode: 0o700 });
  const created = spawnSync(process.execPath, [wrapper, 'ensure-world-repair', '--payload', JSON.stringify(payload)], { cwd, encoding: 'utf8', env: { ...process.env, HSM_REAL_BR: shim } });
  assert.equal(created.status, 0, created.stderr);
  const recovered = run(cwd, ['ensure-world-repair', '--payload', JSON.stringify(payload)]);
  assert.equal(recovered.status, 0, recovered.stderr);
  assert.equal(JSON.parse(created.stdout).beadId, JSON.parse(recovered.stdout).beadId);
}));

test("reviewed prerequisite becomes a real blocker and unresolved prerequisite creates no work", () => fixture((cwd) => {
  const childId = '55555555-5555-4555-8555-555555555555';
  const child = { ...payload, episodeId: childId, externalRef: `companyos-world-repair:${payload.companyId}:${childId}`, title: 'Dependent repair', dependencyExternalRefs: [payload.externalRef] };
  const unresolved = run(cwd, ['ensure-world-repair', '--payload', JSON.stringify(child)]); assert.notEqual(unresolved.status, 0); assert.match(unresolved.stderr, /unresolved/);
  const empty = JSON.parse(spawnSync('br', ['list', '--all', '--json'], { cwd, encoding: 'utf8' }).stdout); assert.equal(empty.issues.length, 0);
  const parent = run(cwd, ['ensure-world-repair', '--payload', JSON.stringify(payload)]); assert.equal(parent.status, 0, parent.stderr);
  const made = run(cwd, ['ensure-world-repair', '--payload', JSON.stringify(child)]); assert.equal(made.status, 0, made.stderr);
  const bead = JSON.parse(made.stdout).beadId;
  const deps = JSON.parse(spawnSync('br', ['dep', 'list', bead, '--json'], { cwd, encoding: 'utf8' }).stdout); assert.equal(deps.length, 1);
  const ready = JSON.parse(spawnSync('br', ['ready', '--json'], { cwd, encoding: 'utf8' }).stdout); assert.ok(!ready.some((issue) => issue.id === bead), 'unresolved real prerequisite must keep dependent out of br/bv ready work');
  const replay = run(cwd, ['ensure-world-repair', '--payload', JSON.stringify(child)]); assert.equal(replay.status, 0, replay.stderr); assert.equal(JSON.parse(replay.stdout).beadId, bead);
}));

test('unattended publication requires explicit reviewed policy receipt', () => {
  const automatic = { ...payload, labels: [...payload.labels, 'company-os-auto'] };
  assert.throws(() => validatePublication(automatic), /unattended/);
  assert.throws(() => validatePublication({ ...automatic, executionPolicy: { unattended: true, decisionReceiptId: null } }), /unattended/);
  assert.throws(() => validatePublication({ ...automatic, executionPolicy: { unattended: true, decisionReceiptId: payload.episodeId } }), /executionPolicy/);
  assert.equal(validatePublication({ ...automatic, executionPolicy: { unattended: true, decisionReceiptId: payload.episodeId, builderAgentId: payload.companyId } }).executionPolicy.unattended, true);
});

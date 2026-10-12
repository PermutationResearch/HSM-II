import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { drainRepairOnce } from "./company-os-world-repair-worker.mjs";
import { WORLD_REPAIR_GATES } from "./lib/world-repair-gates.mjs";
import { publicationDigest } from "./lib/world-repair-bead.mjs";
const company = "11111111-1111-4111-8111-111111111111", episode = "22222222-2222-4222-8222-222222222222";
const payload = { schema: "hsm.company_os.world_repair_publication.v1", companyId: company, episodeId: episode, externalRef: `companyos-world-repair:${company}:${episode}`, title: "Repair total", type: "bug", priority: 2, labels: ["world-repair"], acceptanceCriteria: "Accepted and verified", sourceEventIds: [episode], context: { artifactId: episode } };
function fixture() { const cwd = mkdtempSync(resolve(tmpdir(), "repair-worker-")); const init = spawnSync("br", ["init", "--prefix", "worker"], { cwd, encoding: "utf8" }); assert.equal(init.status, 0, init.stderr); return cwd; }
function transport(config, observations, options = {}) { return async (_, path, init) => {
  if (path.endsWith("/repair-enrollment")) return { enrollment: { publish: true, observe: true, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
  if (path.endsWith("/intake")) return {};
  if (path.endsWith("/repairs")) return { repairs: [{ id: episode, company_id: company, stage: "queued" }] };
  if (path.endsWith("/begin")) return { publication: { intent_id: episode, lease_id: episode, payload, payload_sha256: options.badDigest ? "bad" : publicationDigest(payload), external_ref: payload.externalRef } };
  if (path.endsWith("/observe")) { observations.push(init.body); if (options.loseResponse) throw new Error("lost observation response"); return {}; }
  throw new Error(`unexpected request ${path}`);
}; }
test("lost observation response recovers same real bead without another create", async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, ".beads"), limit: 25 };
  const observations = [];
  const command = (_, args) => spawnSync(process.execPath, [resolve(import.meta.dirname, "br-governed.mjs"), ...args], { cwd, encoding: "utf8" });
  try {
    await assert.rejects(drainRepairOnce(config, { request: transport(config, observations, { loseResponse: true }), command }), /lost observation/);
    await drainRepairOnce(config, { request: transport(config, observations), command });
    assert.equal(observations.length, 2); assert.equal(observations[0].bead_id, observations[1].bead_id); assert.equal(observations[1].status, "observed");
    const listed = spawnSync("br", ["list", "--all", "--json"], { cwd, encoding: "utf8" }); assert.equal(JSON.parse(listed.stdout).issues.length, 1);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});
test("bad immutable digest is refused before any ledger effect", async () => {
  const config = { companyId: company, workspaceId: episode, ledgerPath: "/enrolled", limit: 25 }; let calls = 0;
  await assert.rejects(drainRepairOnce(config, { request: transport(config, [], { badDigest: true }), command: () => { calls++; return {}; } }), /immutable publication/);
  assert.equal(calls, 0);
});
test("unconfirmed command is observed as ambiguous and never a fabricated success", async () => {
  const config = { companyId: company, workspaceId: episode, ledgerPath: "/enrolled", limit: 25 }, observations = [];
  await drainRepairOnce(config, { request: transport(config, observations), command: () => ({ status: 4, stdout: "" }) });
  assert.equal(observations[0].status, "ambiguous"); assert.equal(observations[0].bead_id, null);
});

test("observation-only enrollment intakes without authorizing publication", async () => {
  const config = { companyId: company, workspaceId: episode, ledgerPath: '/enrolled', limit: 25 }; let intake = false;
  const results = await drainRepairOnce(config, { request: async (_, path) => {
    if (path.endsWith('/repair-enrollment')) return { enrollment: { observe: true, publish: false, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
    if (path.endsWith('/intake')) { intake = true; return {}; }
    throw new Error('publication must remain unauthorized');
  }, command: () => { throw new Error('ledger write must remain unauthorized'); } });
  assert.equal(intake, true); assert.deepEqual(results, []);
});

test("server verification evidence is published as real required gates and observed", async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, '.beads'), limit: 25 };
  const command = (_, args) => spawnSync(process.execPath, [resolve(import.meta.dirname, 'br-governed.mjs'), ...args], { cwd, encoding: 'utf8' });
  try {
    const made = command(config, ['create', 'Verified repair', '--labels', 'world-repair', '--silent']); assert.equal(made.status, 0, made.stderr); const bead_id = made.stdout.trim();
    writeFileSync(resolve(cwd, '.beads/policy.yaml'), `workflow:\n  gates:\n    "open -> closed":\n      require_if:\n${WORLD_REPAIR_GATES.map((gate) => `        - {label: world-repair, gate: ${gate}}\n`).join('')}`);
    let observation;
    const evidence = { intent_id: episode, lease_id: episode, bead_id, generation: 1, evidence_digest: 'a'.repeat(64), gates: WORLD_REPAIR_GATES.map((gate) => ({ gate, status: 'pass', evidence: 'receipt:verified' })) };
    const request = async (_, path, init) => {
      if (path.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
      if (path.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'verified', bead_id }] };
      if (path.endsWith('/gates')) return evidence;
      if (path.endsWith('/gates/observe')) { observation = init.body; return {}; }
      throw new Error(`unexpected ${path}`);
    };
    await drainRepairOnce(config, { request, command }); assert.equal(observation.status, 'observed');
    const first = JSON.parse(command(config, ['gate', 'list', bead_id, '--robot']).stdout); assert.equal(first.history.length, 4);
    await drainRepairOnce(config, { request, command });
    const replay = JSON.parse(command(config, ['gate', 'list', bead_id, '--robot']).stdout); assert.equal(replay.history.length, 4, 'replay must reuse the exact gate observations');
    assert.equal(command(config, ['close', bead_id, '--reason', 'exact verified receipt', '--json']).status, 0);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test("publisher walks completed history pages before selecting actionable work", async () => {
  const config = { companyId: company, workspaceId: episode, ledgerPath: '/enrolled', limit: 1 }; let page = 0, observed = false;
  const request = async (_, path, init) => {
    if (path.endsWith('/repair-enrollment')) return { enrollment: { observe: false, publish: true, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
    if (path.includes('/repairs?') || path.endsWith('/repairs')) { page++; return page === 1 ? { repairs: [{ id: company, company_id: company, stage: 'closed' }], cursor: company, has_more: true } : { repairs: [{ id: episode, company_id: company, stage: 'queued' }], has_more: false }; }
    if (path.endsWith('/begin')) return { publication: { intent_id: episode, lease_id: episode, payload, payload_sha256: publicationDigest(payload), external_ref: payload.externalRef } };
    if (path.endsWith('/observe')) { observed = true; return {}; }
    throw new Error(`unexpected request ${path}`);
  };
  await drainRepairOnce(config, { request, command: () => ({ status: 4, stdout: '' }) });
  assert.equal(page, 2); assert.equal(observed, true);
});

test("stale closed repair is reopened with guarded identity and observed readback", async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, '.beads'), limit: 25 };
  const command = (_, args) => spawnSync(process.execPath, [resolve(import.meta.dirname, 'br-governed.mjs'), ...args], { cwd, encoding: 'utf8' });
  try {
    const made = command(config, ['ensure-world-repair', '--payload', JSON.stringify(payload)]); assert.equal(made.status, 0, made.stderr); const bead_id = JSON.parse(made.stdout).beadId;
    assert.equal(spawnSync('br', ['close', bead_id, '--reason', 'stale old verified close'], { cwd }).status, 0);
    let observation;
    const request = async (_, path, init) => {
      if (path.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
      if (path.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'reconciliation_required', bead_id }] };
      if (path.endsWith('/publication/reconcile')) {
        if (init.body.observation) { observation = init.body.observation; return {}; }
        return { reconciliation: { intent_id: episode, lease_id: episode, generation: 2, bead_id, external_ref: payload.externalRef } };
      }
      throw new Error(`unexpected ${path}`);
    };
    await drainRepairOnce(config, { request, command });
    assert.equal(observation.status, 'observed'); assert.equal(observation.external_status, 'open'); assert.match(observation.result_digest, /^[a-f0-9]{64}$/);
    const shown = JSON.parse(command(config, ['show', bead_id, '--json']).stdout); assert.equal(shown[0].status, 'open');
    const comments = command(config, ['comments', 'list', bead_id, '--json']); assert.match(comments.stdout, /stale external closure reconciliation/);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test("confirmed gate publication survives real external closure before close settlement", async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, '.beads'), limit: 25 };
  let ledgerCalls = 0;
  const command = (_, args) => { ledgerCalls++; return spawnSync(process.execPath, [resolve(import.meta.dirname, 'br-governed.mjs'), ...args], { cwd, encoding: 'utf8' }); };
  try {
    const made = command(config, ['create', 'Lost close settlement', '--labels', 'world-repair', '--silent']);
    assert.equal(made.status, 0, made.stderr);
    const bead_id = made.stdout.trim();
    writeFileSync(resolve(cwd, '.beads/policy.yaml'), `workflow:\n  gates:\n    "open -> closed":\n      require_if:\n${WORLD_REPAIR_GATES.map((gate) => `        - {label: world-repair, gate: ${gate}}\n`).join('')}`);
    const evidence = { status: 'pending', intent_id: episode, lease_id: episode, bead_id, generation: 1, evidence_digest: 'b'.repeat(64), gates: WORLD_REPAIR_GATES.map((gate) => ({ gate, status: 'pass', evidence: 'receipt:verified' })) };
    const observations = [];
    const request = async (_, path, init) => {
      if (path.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
      if (path.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'verified', bead_id }] };
      if (path.endsWith('/gates')) return evidence;
      if (path.endsWith('/gates/observe')) { observations.push(init.body); evidence.status = init.body.status; return {}; }
      throw new Error(`unexpected ${path}`);
    };
    await drainRepairOnce(config, { request, command });
    assert.equal(evidence.status, 'observed');
    const closed = command(config, ['close', bead_id, '--reason', 'Verified external close; settlement response lost', '--json']);
    assert.equal(closed.status, 0, closed.stderr);
    ledgerCalls = 0;
    await drainRepairOnce(config, { request, command });
    assert.equal(evidence.status, 'observed', 'a closed bead cannot downgrade the confirmed current-generation gate intent');
    assert.equal(observations.length, 1, 'confirmed gate evidence is not overwritten during close response recovery');
    assert.equal(ledgerCalls, 0, 'confirmed gate publication requires no additional external operation');
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test('reviewed builder claim recovers lost receipt without a second real claim', async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, '.beads'), limit: 25, version: 'test', reconcileGraceMs: 0 };
  const actor = 'reviewed-builder'; let mutations = 0, lose = true, status = 'prepared'; const observations = [];
  const command = (_, args) => { if (args.includes('--claim')) mutations++; return spawnSync(process.execPath, [resolve(import.meta.dirname, 'br-governed.mjs'), ...args], { cwd, encoding: 'utf8' }); };
  try {
    const made = command(config, ['ensure-world-repair', '--payload', JSON.stringify(payload)]); assert.equal(made.status, 0, made.stderr); const bead_id = JSON.parse(made.stdout).beadId;
    const request = async (_, path, init) => {
      if (path.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, unattended: true, decision_receipt_id: episode, builder_agent_id: company, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
      if (path.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'published', bead_id, task_id: episode }] };
      if (path.endsWith('/dispatch')) return { status: 'already_started' };
      if (path.endsWith('/claim')) return { builder_agent_id: company, builder_actor: actor, operation: { id: episode, company_id: company, bead_id, task_id: episode, operation: 'claim', request_hash: 'a'.repeat(64), status } };
      if (path.endsWith('/begin')) { status = 'executing'; return { created: true }; }
      if (path.endsWith('/observe')) { observations.push(init.body); if (lose) { lose = false; throw new Error('lost claim receipt'); } status = 'applied'; return {}; }
      throw new Error(`unexpected ${path}`);
    };
    await assert.rejects(drainRepairOnce(config, { request, command }), /lost claim receipt/);
    await drainRepairOnce(config, { request, command });
    assert.equal(mutations, 1, 'persisted claim must recover by observation only');
    assert.equal(observations[0].classification, 'applied'); assert.equal(observations[1].classification, 'lost_success');
    const shown = JSON.parse(command(config, ['show', bead_id, '--json']).stdout); assert.equal(shown[0].assignee, actor); assert.equal(shown[0].status, 'in_progress');
    assert.equal(command(config, ['update', bead_id, '--assignee', 'different-builder', '--json']).status, 0);
    status = 'executing';
    await drainRepairOnce(config, { request, command });
    assert.equal(observations.at(-1).classification, 'ambiguous', 'another builder assignment cannot count as recovered success');
    assert.equal(mutations, 1);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

test('unattended enrollment without a reviewed builder never prepares a claim', async () => {
  const config = { companyId: company, workspaceId: episode, ledgerPath: '/enrolled', limit: 25 };
  const request = async (_, path) => {
    if (path.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, unattended: true, decision_receipt_id: episode, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
    if (path.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'published', bead_id: 'test-1', task_id: episode }] };
    throw new Error(`unreviewed claim must not be prepared: ${path}`);
  };
  assert.deepEqual(await drainRepairOnce(config, { request, command: () => { throw new Error('unreviewed ledger access'); } }), []);
});

for (const kind of ['native', 'external']) test(`settled reviewed claim invokes exact ordinary ${kind} runtime admission`, async () => {
  const cwd = fixture(), config = { companyId: company, workspaceId: episode, ledgerPath: resolve(cwd, '.beads'), limit: 25 };
  const command = (_, args) => spawnSync(process.execPath, [resolve(import.meta.dirname, 'br-governed.mjs'), ...args], { cwd, encoding: 'utf8' });
  try {
    const made = command(config, ['ensure-world-repair', '--payload', JSON.stringify(payload)]); assert.equal(made.status, 0, made.stderr); const bead_id = JSON.parse(made.stdout).beadId;
    const body = kind === 'native' ? { risk_level: 'high', ralph_iterations: 3 } : { taskId: episode, companyAgentId: company, externalRunId: `world-repair:${episode}:1:attempt:1` };
    const path = kind === 'native' ? `/api/company/tasks/${episode}/execute-worker` : `/api/company/companies/${company}/external-adapter/wake`;
    let dispatched = 0, tamper = false;
    const request = async (_, url) => {
      if (url.endsWith('/repair-enrollment')) return { enrollment: { publish: true, observe: false, unattended: true, decision_receipt_id: episode, builder_agent_id: company, workspace_id: config.workspaceId, ledger_path: config.ledgerPath } };
      if (url.endsWith('/repairs')) return { repairs: [{ id: episode, company_id: company, stage: 'published', generation: 1, task_id: episode, bead_id }] };
      if (url.endsWith('/claim')) return { builder_agent_id: company, builder_actor: 'reviewed-builder', operation: { id: episode, company_id: company, task_id: episode, bead_id, operation: 'claim', status: 'applied' } };
      if (url.endsWith('/dispatch')) return { kind, method: 'POST', path: tamper ? `${path}/other` : path, body, generation: 1, task_id: episode, builder_agent_id: company };
      throw new Error(`unexpected ${url}`);
    };
    const dispatchRequest = async (cfg, target, init) => { dispatched++; assert.equal(cfg, config); assert.equal(target, path); assert.deepEqual(init.body, body); return {}; };
    await drainRepairOnce(config, { request, command, dispatchRequest }); assert.equal(dispatched, 1);
    tamper = true;
    await assert.rejects(drainRepairOnce(config, { request, command, dispatchRequest }), /dispatch identity mismatch/); assert.equal(dispatched, 1);
  } finally { rmSync(cwd, { recursive: true, force: true }); }
});

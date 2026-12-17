import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { accessSync, constants, mkdirSync, readFileSync, realpathSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertCandidate } from '/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/checkout/scripts/company-os-integrate.mjs';
import { verifyPostgres } from '/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/checkout/scripts/company-os-integration-postgres.mjs';

const out = dirname(fileURLToPath(import.meta.url));
const checkout = '/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/checkout';
assert.equal(realpathSync(checkout), checkout, 'owned candidate must be the explicit recovered directory');
assert(process.argv.length === 4, 'usage: node probe.mjs ABSOLUTE_BINARY ABSOLUTE_CANDIDATE_MANIFEST');
const binary = realpathSync(resolve(process.argv[2]));
const manifestPath = realpathSync(resolve(process.argv[3]));
const recoveredBinary = '/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/artifacts/hsm_console-189918';
const isRecoveredArtifact = binary === recoveredBinary;
if (isRecoveredArtifact) {
  const privateArtifacts = dirname(recoveredBinary);
  assert.equal(realpathSync(privateArtifacts), privateArtifacts, 'owned recovery artifact directory must be direct');
  const owner = statSync(privateArtifacts);
  assert(owner.isDirectory() && owner.uid === process.getuid() && (owner.mode & 0o777) === 0o700,
    'owned recovery artifacts require the current user and private directory mode');
  assert.equal(statSync(binary).uid, process.getuid(), 'recovered executable must belong to the current user');
}
assert(!binary.includes('/Applications/') && !binary.includes('/.company-os-desktop/')
  && (!binary.startsWith('/Users/cno/hyper-stigmergic-morphogenesisII/') || isRecoveredArtifact),
  'operating/shared binaries refused except the exact protected recovered artifact');
accessSync(binary, constants.X_OK);
assert(statSync(binary).isFile() && statSync(binary).size > 1024 * 1024, 'complete executable required');
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
const manifestBytes = readFileSync(manifestPath);
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const binaryHash = sha(readFileSync(binary));
if (isRecoveredArtifact) assert.equal(binaryHash, '1b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02', 'recovered artifact must match the preserved full-backend binary');
const oldHash = '74bd7fc2e84ea3043f6b7b9279bb418b2e840264ae5cff29f2bce96944fcea1f';
const preFixHashes = [oldHash, '1b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02'];
const label = preFixHashes.includes(binaryHash) ? 'red' : 'green';
const artifactNames = ['probe.mjs', 'run-fixture.mjs', 'verify-one-shot.mjs', 'verify-authority-sql.mjs'];
const artifactHashes = Object.fromEntries(artifactNames.map(name => [name, sha(readFileSync(join(out, name)))]));
const evidence = join(out, label);
mkdirSync(evidence, { recursive: true, mode: 0o700 });
const proofPath = join(out, `${label}-fixture-proof.json`);
const proof = {
  schema: 'company_os.one_shot_http_fixture.v1', integration_verified: false,
  started_at: new Date().toISOString(), probe: label === 'red' ? 'old_binary_regression' : 'new_binary_regression',
  binary, binary_sha256: binaryHash, binary_bytes: statSync(binary).size,
  manifest: manifestPath, manifest_sha256: sha(manifestBytes), tree: manifest.tree,
  migrations: manifest.migrations.length, fixture_artifact_sha256: artifactHashes,
  build_executed: false, gates: [],
};
const save = () => writeFileSync(proofPath, `${JSON.stringify(proof, null, 2)}\n`, { mode: 0o600 });
const frozen = () => {
  assert.equal(realpathSync(assertCandidate(dirname(manifestPath), manifest)), realpathSync(checkout));
  assert.equal(sha(readFileSync(manifestPath)), proof.manifest_sha256, 'manifest changed');
  assert.equal(sha(readFileSync(binary)), binaryHash, 'supplied binary changed');
  for (const [name, hash] of Object.entries(artifactHashes))
    assert.equal(sha(readFileSync(join(out, name))), hash, `owned fixture changed: ${name}`);
};
save();
try {
  frozen();
  proof.frozen_preflight = true;
  await verifyPostgres({ checkout, out: evidence, manifest,
    checks: [{ kind: 'runtime', name: 'public one-shot HTTP compatibility', timeout_ms: 300000,
      argv: [process.execPath, join(out, 'run-fixture.mjs'), '--binary', binary,
        '--console-dir', join(checkout, 'web/company-console'), '--evidence-dir', evidence] }],
    gate: row => { proof.gates.push(row); save(); }, assertUnchanged: frozen,
  });
  frozen();
  proof.frozen_postflight = true;
  for (const kind of ['fresh', 'upgrade']) {
    const receipt = JSON.parse(readFileSync(join(evidence, kind, 'acceptance.json'), 'utf8'));
    assert.equal(receipt.passed, true, `${kind} actual HTTP fixture failed`);
    assert.equal(receipt.binary_sha256, binaryHash);
    assert.equal(receipt.one_shot_http.negative_missing_consumption_link.status, 403);
    assert.equal(receipt.one_shot_http.positive_exact_human_one_shot.status, 200);
    assert.equal(receipt.protected_human_authority.five_role_execute.length, 5);
    assert.equal(receipt.protected_human_authority.liveness.length, 9);
    assert.equal(receipt.protected_human_authority.role_grants_changed, false);
  }
  proof.exit_code = 0;
  proof.http_fixture_verified = true;
} catch (error) {
  proof.exit_code = 1;
  proof.error = error.message;
  process.exitCode = 1;
} finally {
  proof.finished_at = new Date().toISOString();
  proof.temporary_cluster_cleanup = proof.gates.findLast(row => row.name === 'temporary cluster cleanup')?.status ?? 'not started';
  save();
}
console.log(JSON.stringify({ probe: proof.probe, exit_code: proof.exit_code, migrations: proof.migrations,
  http_fixture_verified: proof.http_fixture_verified ?? false, cleanup: proof.temporary_cluster_cleanup,
  proof: proofPath, error: proof.error }));

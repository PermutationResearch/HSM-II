import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { accessSync, constants, mkdirSync, readFileSync, realpathSync, lstatSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pathToFileURL } from 'node:url';


const out = dirname(fileURLToPath(import.meta.url));
const checkout = "/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/checkout";
assert.equal(out, "/Users/cno/hyper-stigmergic-morphogenesisII/tasks/session-integration-recovery-01a134ae/bound-refusal", 'owned fixture folder required');
const { assertCandidate } = await import(pathToFileURL(join(checkout, 'scripts/company-os-integrate.mjs')));
const { verifyPostgres } = await import(pathToFileURL(join(checkout, 'scripts/company-os-integration-postgres.mjs')));
assert(process.argv.length === 4, 'usage: node probe.mjs ABSOLUTE_BINARY ABSOLUTE_CANDIDATE_MANIFEST');
const binary = realpathSync(resolve(process.argv[2]));
const manifestPath = realpathSync(resolve(process.argv[3]));
const recoveryArtifacts = '/Users/cno/hyper-stigmergic-morphogenesisII/.codex/session-integration-01a134ae/artifacts';
const exactRecoveredBinary = join(recoveryArtifacts, 'hsm_console-189918');
let ownedRecoveredBinary = false;
if (binary === exactRecoveredBinary) {
  const parent = lstatSync(recoveryArtifacts), executable = lstatSync(binary);
  assert(parent.isDirectory() && !parent.isSymbolicLink() && realpathSync(recoveryArtifacts) === recoveryArtifacts
    && parent.uid === process.getuid() && (parent.mode & 0o777) === 0o700, 'owned private recovery artifact directory required');
  assert(executable.isFile() && !executable.isSymbolicLink() && executable.uid === process.getuid()
    && (executable.mode & 0o022) === 0, 'owned recovery executable required');
  ownedRecoveredBinary = true;
}
assert(!binary.includes('/Applications/') && !binary.includes('/.company-os-desktop/')
  && (!binary.startsWith('/Users/cno/hyper-stigmergic-morphogenesisII/') || ownedRecoveredBinary),
'operating/shared binaries refused');
accessSync(binary, constants.X_OK);
assert(statSync(binary).isFile() && statSync(binary).size > 1024 * 1024, 'complete executable required');
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
const manifestBytes = readFileSync(manifestPath);
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const binaryHash = sha(readFileSync(binary));
const oldHash = '1b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02';
if (ownedRecoveredBinary) assert.equal(binaryHash, oldHash, 'recovered RED artifact bytes must match verified old binary');
const label = binaryHash === oldHash ? 'red' : 'green';
const artifactNames = ['probe.mjs', 'run-fixture.mjs', 'verify-bound-refusals.mjs'];
const artifactHashes = Object.fromEntries(artifactNames.map(name => [name, sha(readFileSync(join(out, name)))]));
const evidence = join(out, label);
mkdirSync(evidence, { recursive: true, mode: 0o700 });
const proofPath = join(out, `${label}-fixture-proof.json`);
const proof = {
  schema: 'company_os.bound_refusal_http_fixture.v1', integration_verified: false,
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
    checks: [{ kind: 'runtime', name: 'public bound-refusal HTTP compatibility', timeout_ms: 300000,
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
    assert.equal(receipt.cases, 7);
    assert.equal(receipt.matched_receipts, 7);
    assert.equal(receipt.missing_receipts, 0);
    assert.equal(receipt.forged_and_unissued_no_attribution, true);
    assert.equal(receipt.wrong_uri_tenant_no_attribution, true);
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

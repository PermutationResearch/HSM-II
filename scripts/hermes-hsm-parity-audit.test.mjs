import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, resolve } from 'node:path';
import test from 'node:test';

const ROOT = resolve(import.meta.dirname, '..');
const lifecycleReport = 'docs/company-os/proofs/hsm-adapter-lifecycle.v1.json';

function fixture(t) {
  const root = mkdtempSync(resolve(tmpdir(), 'hsm-parity-audit-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const ledger = JSON.parse(readFileSync(resolve(ROOT, 'config/hermes-hsm-parity.v1.json'), 'utf8'));
  for (const capability of ledger.capabilities) {
    for (const path of [...capability.implementation_refs, ...capability.proof_refs, ...(capability.source_check_refs ?? [])]) {
      const target = resolve(root, path);
      if (existsSync(target)) continue;
      mkdirSync(dirname(target), { recursive: true });
      symlinkSync(resolve(ROOT, path), target);
    }
  }
  mkdirSync(resolve(root, 'scripts'), { recursive: true });
  copyFileSync(resolve(ROOT, 'scripts/hermes-hsm-parity-audit.mjs'), resolve(root, 'scripts/hermes-hsm-parity-audit.mjs'));
  return {
    root,
    ledger,
    run() {
      mkdirSync(resolve(root, 'config'), { recursive: true });
      writeFileSync(resolve(root, 'config/hermes-hsm-parity.v1.json'), JSON.stringify(ledger));
      return spawnSync(process.execPath, ['scripts/hermes-hsm-parity-audit.mjs'], { cwd: root, encoding: 'utf8' });
    },
  };
}

test('parity ledger separates lifecycle source checks from behavioral proof references', () => {
  const ledger = JSON.parse(readFileSync(resolve(ROOT, 'config/hermes-hsm-parity.v1.json'), 'utf8'));
  for (const id of ['providers.vendor_cli', 'browser.automation']) {
    const capability = ledger.capabilities.find((entry) => entry.capability_id === id);
    assert.ok(!capability.proof_refs.includes(lifecycleReport), id);
    assert.ok(capability.source_check_refs.includes(lifecycleReport), id);
  }
  const output = JSON.parse(execFileSync(process.execPath, ['scripts/hermes-hsm-parity-audit.mjs'], {
    cwd: ROOT, encoding: 'utf8',
  }));
  assert.equal(output.verdict, 'ledger_structure_valid');
  assert.equal(output.behavioral_tests_executed, 0);
});

test('parity audit rejects a source-only report in proof_refs even at another path', (t) => {
  const context = fixture(t);
  copyFileSync(resolve(ROOT, lifecycleReport), resolve(context.root, 'renamed-report.json'));
  context.ledger.capabilities[0].proof_refs.push('renamed-report.json');
  const result = context.run();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /source-only.*proof_refs/);
});

test('parity audit rejects missing source-check references', (t) => {
  const context = fixture(t);
  context.ledger.capabilities[0].source_check_refs = ['missing-source-check.json'];
  const result = context.run();
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /missing-source-check\.json/);
});

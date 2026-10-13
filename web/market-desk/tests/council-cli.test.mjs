import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openHarnessStore } from '../harness-store.mjs';
import { runCouncilCli } from '../council-cli.mjs';

const T0 = 1_800_000_000;
const dir = mkdtempSync(join(tmpdir(), 'council-cli-'));
const ideaFile = (name, idea) => { const path = join(dir, name); writeFileSync(path, JSON.stringify(idea)); return path; };
const clean = { edge_bps: 40, fee_source: 'pool', pool_health: 'ok', quote_fresh: true, signal_status: 'forward-testing', evidence: [] };

try {
  // Eligibility is the owner's declaration and persists; until then nothing is actionable.
  {
    const store = openHarnessStore(':memory:');
    let clock = T0;
    const cli = argv => runCouncilCli(argv, { store, now: () => clock });
    assert.equal(cli(['eligibility']).status, 'unknown');
    assert.equal(cli(['propose', ideaFile('a.json', { symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', facts: clean })]).verdict, 'no_trade');
    assert.throws(() => cli(['eligibility', 'CA', 'maybe']), /usage: eligibility/);
    assert.equal(cli(['eligibility', 'CA', 'confirmed']).status, 'confirmed');
    const call = cli(['propose', ideaFile('b.json', { symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 'trend', falsifier: 'below 200d', facts: clean })]);
    assert.equal(call.verdict, 'propose', 'a confirmed declaration lets a clean idea through');

    // Accept refuses until every checklist id is acknowledged explicitly; there is no "ack all".
    const ids = call.checklist.map(i => i.id).join(',');
    assert.throws(() => cli(['accept', String(call.id), '--entry', '10', '--pre-mortem', 'gap down', '--ack', 'all']), /checklist not acknowledged/);
    assert.throws(() => cli(['accept', String(call.id), '--entry', 'x', '--pre-mortem', 'gap down', '--ack', ids]), /--entry must be a number/);
    assert.equal(cli(['accept', String(call.id), '--entry', '10', '--pre-mortem', 'gap down', '--ack', ids]).owner_action, 'accepted');
    cli(['tag', String(call.id), 'chased_move', '--note', 'bought after a 4% day']);
    assert.equal(cli(['close', String(call.id), '--exit', '9']).realized_pct, -10);
    assert.deepEqual(cli(['warnings', '--symbol', 'NVDA']).map(w => w.tag), ['chased_move']);

    // The brief remembers when it last ran, so the next one is quiet.
    clock = T0 + 60;
    assert.equal(cli(['brief']).changed, true);
    clock = T0 + 120;
    assert.deepEqual(cli(['brief']).lines, ['Nothing changed since the last brief.']);

    // "facts": "store" reads point-in-time facts instead of trusting the file.
    store.record([{ source: 's', kind: 'quote', key: 'AMD', observed_at: clock - 30, fetched_at: clock - 29, max_age_s: 120, value: { mid: 5 } }]);
    const fromStore = cli(['propose', ideaFile('c.json', { symbol: 'AMD', signal: 'momentum_6_1', side: 'buy', facts: 'store', signal_status: 'forward-testing', edge_bps: 30 })]);
    assert.equal(fromStore.evidence.length, 1, 'the quote observation is the evidence');
    assert.ok(fromStore.roles.bull.some(p => /edge 30/.test(p.claim)));
    assert.equal(fromStore.verdict, 'no_trade', 'no pool observation is a veto, as in harness-risk.mjs');
    assert.ok(fromStore.roles.risk.some(r => r.claim === 'no fresh pool state to price the order'));

    assert.throws(() => cli(['nope']), /unknown command nope/);
    store.close();
  }

  // The entry point runs against a file store and reports bad input with exit code 2.
  {
    const script = fileURLToPath(new URL('../council-cli.mjs', import.meta.url));
    const storePath = join(dir, 'harness.sqlite');
    const run = (...args) => spawnSync(process.execPath, [script, ...args, '--store', storePath], { encoding: 'utf8' });
    const set = run('eligibility', 'CA', 'confirmed');
    assert.equal(set.status, 0, set.stderr);
    assert.equal(JSON.parse(set.stdout).jurisdiction, 'CA');
    assert.equal(JSON.parse(run('eligibility').stdout).status, 'confirmed', 'the declaration persists across runs');
    const bad = run('accept', '1', '--entry', '10');
    assert.equal(bad.status, 2);
    assert.match(bad.stderr, /council: no council call 1/);
    const out = join(dir, 'journal.json');
    assert.equal(run('export', '--team', 'desk-a', '--out', out).status, 0);
    assert.equal(JSON.parse(readFileSync(out, 'utf8')).team, 'desk-a');
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
console.log('council cli tests passed');

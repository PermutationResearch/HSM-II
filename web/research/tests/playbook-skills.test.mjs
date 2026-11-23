// Playbooks as SKILL.md files: each parses into routing (description with triggers and negative scope, groups,
// patterns) and behavior (guard, state, steps, evaluation, answer, completion, commands); malformed files fail loudly;
// selection is exactly what it was when the playbooks were code; a guard line is the loop's smallest revision.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, mkdirSync, writeFileSync, readFileSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { PLAYBOOKS, PLAYBOOK_DIR, parseSkill, loadPlaybooks, selectPlaybook, playbookMessage, effectivePlaybook, playbookCatalog } from '../core/playbooks.mjs';
import { createPolicyStore, baseline } from '../learning/policy-store.mjs';
import { isNarrowing } from '../learning/policy-loop.mjs';
import { createDeskExtensions } from '../core/desk-extensions.mjs';

const temp = t => { const d = mkdtempSync(join(tmpdir(), 'pb-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

test('every playbook is a SKILL.md with routing in its frontmatter and behavior in its body', () => {
  assert.equal(PLAYBOOKS.length, readdirSync(PLAYBOOK_DIR, { withFileTypes: true }).filter(d => d.isDirectory()).length);
  for (const p of PLAYBOOKS) {
    assert.match(p.description, /Use when .*Not for /s, `${p.id}: triggers and negative scope`);
    for (const f of ['guard', 'steps', 'rules', 'answer', 'completion']) assert.ok(p[f].length, `${p.id}: ${f}`);
    assert.ok(p.guard.some(g => /false start costs .*; a check costs/i.test(g)), `${p.id}: the guard names its false-start cost`);
    assert.match(p.state, /step:/, `${p.id}: the state block tracks its step`);
    assert.deepEqual(p.commands.map(c => c.name), ['show state', 'save state', 'resume from:', 'refresh', 'just the number']);
  }
  assert.deepEqual(playbookCatalog().map(c => c.id), PLAYBOOKS.map(p => p.id));
});

test('selection is exactly what it was when the playbooks were code (frozen 2026-11-08)', () => {
  const table = [['What does THELMA say about NVDA?', 'thelma'], ['compare backpack vs hyperliquid btc', 'venue_compare'], ['top longs and shorts today', 'forecast'], ['what are the odds of a fed cut', 'polymarket_odds'], ['what if CPI comes in hot', 'scenario'], ['borrow rate against cbBTC on morpho', 'lending'], ['put BTC on my dashboard', 'cards'], ['remind me what we found about SOL', 'recall'], ['is there enough history to test this rule', 'data_check'], ['my saved watches since frozen', 'saved_rules'], ['compare ETH and SOL over 30 days', 'crypto_compare'], ['hello', null], ['Is BTC funding rich right now?', 'funding']]; // was null until the owner-approved funding route (2026-11-09)
  for (const [q, id] of table) assert.equal(selectPlaybook(q)?.id ?? null, id, q);
  assert.deepEqual(PLAYBOOKS.map(p => p.id), ['data_check', 'recall', 'saved_rules', 'venue_compare', 'forecast', 'polymarket_odds', 'scenario', 'crypto_compare', 'lending', 'cards', 'thelma', 'funding'], 'declared order breaks ties');
});

test('the turn carries the whole playbook: guard first, state, steps, evaluation, answer, completion, commands', () => {
  const m = playbookMessage(selectPlaybook('is there enough data to test it'));
  const order = ['Guard (before any step)', 'State (keep it current', 'Steps:', 'Evaluation:', 'Answer:', 'Completion (check the draft', 'Commands the person may use'].map(h => m.indexOf(h));
  assert.ok(order.every((i, k) => i > 0 && (k === 0 || i > order[k - 1])), `sections in order: ${order}`);
  assert.match(m, /"just the number" \(this run only/);
});

test('a malformed SKILL.md fails loudly and names its file', t => {
  const good = readFileSync(join(PLAYBOOK_DIR, 'recall', 'SKILL.md'), 'utf8');
  assert.throws(() => parseSkill(good.replace(/## Guard[\s\S]*?## State/, '## State'), 'x/SKILL.md'), /x\/SKILL\.md: missing ## Guard/);
  assert.throws(() => parseSkill(good.replace('Not for current figures', 'Avoid current figures'), 'x/SKILL.md'), /negative scope/);
  assert.throws(() => parseSkill(good.replace(/  - \/\\b\(remind me\|recall\)\\b\/i/, '  - remind me'), 'x/SKILL.md'), /is not \/regex\/flags/);
  assert.throws(() => parseSkill(good.replace('```state', '```'), 'x/SKILL.md'), /state block/);
  assert.throws(() => parseSkill('# no frontmatter', 'x/SKILL.md'), /no frontmatter/);
  const dir = temp(t);
  mkdirSync(join(dir, 'other'));
  writeFileSync(join(dir, 'other', 'SKILL.md'), good);
  assert.throws(() => loadPlaybooks(dir), /name recall must match its folder/);
});

test('a guard line is the loop\'s smallest revision: it narrows, is versioned, and reaches the turn; patterns never change', t => {
  const store = createPolicyStore({ home: temp(t) });
  t.after(() => store.close());
  const base = baseline('playbook:lending');
  const guard = [...base.guard, 'Except when the collateral is a stock token: then read its oracle state first.'];
  assert.equal(isNarrowing(base, { guard }), true);
  const c = store.propose({ artifact: 'playbook:lending', changes: { guard }, operator: 'add_condition' });
  assert.equal(c.cadence, 'eval', 'a guard is routing, judged at eval cadence');
  store.decide(c.id, { promote: true });
  const p = selectPlaybook('borrow rate against cbBTC on morpho', store.active().playbooks);
  assert.match(playbookMessage(p), /stock token: then read its oracle state first/);
  assert.equal(effectivePlaybook(p, {}).patterns, PLAYBOOKS.find(x => x.id === 'lending').patterns);
  assert.throws(() => store.propose({ artifact: 'playbook:lending', changes: { patterns: ['/.*/'] } }), /cannot change patterns/);
});

test('the launcher lists each playbook by its description and each declared command', t => {
  const desk = createDeskExtensions({ home: temp(t) });
  t.after(() => desk.close());
  const tool = desk.tools().find(x => x.name === 'load_playbook');
  const listed = tool.handler({}).playbooks.find(p => p.id === 'lending');
  assert.match(listed.description, /Use when .*Not for/s);
  assert.deepEqual(listed.commands, ['show state', 'save state', 'resume from:', 'refresh', 'just the number']);
  const search = desk.tools().find(x => x.name === 'launcher_search');
  const found = search.handler({ query: 'just the number' });
  assert.ok(JSON.stringify(found).includes('Lending rates: just the number'), 'commands are launchable items');
});

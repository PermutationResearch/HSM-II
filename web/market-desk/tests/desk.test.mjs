import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer as netServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openHarnessStore } from '../harness-store.mjs';
import { createCouncil } from '../harness-council.mjs';
import { createPostmortems, POSTMORTEMS_SCHEMA } from '../council-postmortem.mjs';
import { ingestProposals, PROPOSALS_SCHEMA } from '../council-intake.mjs';
import { runDesk, agentArgs, DESK_READ_TOOLS } from '../desk.mjs';

const T0 = 1_800_000_000;

// The permission boundary: dontAsk, built-in tools limited, no foreign MCP servers, and no decision or order tools.
{
  for (const job of ['research', 'postmortem']) {
    const args = agentArgs(job, { prompt: 'brief' });
    assert.deepEqual(args.slice(0, 2), ['-p', 'brief']);
    assert.equal(args[args.indexOf('--permission-mode') + 1], 'dontAsk', 'anything not allowed is refused without asking');
    assert.equal(args[args.indexOf('--tools') + 1], 'Bash,Read,Write');
    assert.ok(args.includes('--strict-mcp-config'), 'no MCP servers beyond the one given');
    const allowed = args.slice(args.indexOf('--allowedTools') + 1);
    assert.ok(allowed.length > 0);
    for (const rule of allowed) {
      assert.doesNotMatch(rule, /place_|cancel_|exercise_|record_paper|council-cli\.mjs (accept|reject|tag|close|confirm|dismiss|eligibility|export|import|expire)/, rule);
      assert.match(rule, /^(Bash\((node council-cli\.mjs |mkdir -p runtime\/agent-runs)|Edit\(runtime\/agent-runs\/\*\*\)|Read\((runtime\/agent-runs|agents)\/\*\*\))/, rule);
    }
    assert.ok(!allowed.some(r => r.startsWith('mcp__')), 'no MCP tools without a configured endpoint');
    const withMcp = agentArgs(job, { prompt: 'brief', mcpConfigPath: '/x/desk-mcp.json' });
    const mcpTools = withMcp.slice(withMcp.indexOf('--allowedTools') + 1).filter(r => r.startsWith('mcp__'));
    assert.equal(mcpTools.length, DESK_READ_TOOLS.length);
    assert.ok(mcpTools.every(t => /^mcp__market-desk__[a-z_]+$/.test(t)), 'exact tool names, no wildcards');
    assert.ok(!mcpTools.some(t => /record_paper/.test(t)));
  }
  const research = agentArgs('research', { prompt: 'p' }).join(' ');
  assert.match(research, /council-cli\.mjs evidence \*/);
  assert.doesNotMatch(research, /postmortem-context/, 'each job gets only its own commands');
  assert.throws(() => agentArgs('trader', { prompt: 'p' }), /unknown agent job trader/);
  assert.ok(!research.includes('Write('), 'the claude CLI ignores Write(path) rules; file writes need Edit(path)');
}

function world() {
  const store = openHarnessStore(':memory:');
  const [quote, pool] = store.record([
    { source: 'rh', kind: 'quote', key: 'NVDA', observed_at: T0 - 30, fetched_at: T0 - 29, max_age_s: 120, value: { mid: 100 } },
    { source: 'chain', kind: 'pool', key: 'NVDA', observed_at: T0 - 20, fetched_at: T0 - 19, max_age_s: 300, value: { mid: 100, fee_source: 'pool' } },
  ]);
  store.setState('council_eligibility', { jurisdiction: 'CA', status: 'confirmed' });
  const lines = [], answers = [], calls = [], fakeAgents = {};
  let clock = T0;
  const opts = {
    store, now: () => clock, print: l => lines.push(String(l)), env: {},
    ask: async q => { lines.push(`? ${q}`); if (!answers.length) throw new Error(`unexpected question: ${q}`); return answers.shift(); },
    runAgent: (job, args) => { calls.push({ job, ...args }); return fakeAgents[job]?.() ?? { status: 0, output: 'done' }; },
  };
  return { store, ids: { quote, pool }, lines, answers, calls, opts, fakeAgents, setClock: t => { clock = t; } };
}

// The whole loop: research, today, decide, close, post-mortem, review.
{
  const empty = world();
  empty.store.db.exec('DELETE FROM observations');
  assert.equal((await runDesk(['research'], empty.opts)).ran, false);
  assert.equal(empty.calls.length, 0, 'no market data means no agent run');

  const w = world();
  w.fakeAgents.research = () => {
    ingestProposals(w.store, createCouncil(w.store, { eligibility: { jurisdiction: 'CA', status: 'confirmed' } }), {
      schema: PROPOSALS_SCHEMA, agent: 'research', run_id: 'research-2027-01-15', ideas: [
        { symbol: 'NVDA', side: 'buy', thesis: 'pool and quote agree', falsifier: 'pool 1% under quote', confidence: 60,
          bull: [{ claim: 'pool at quote', evidence: [w.ids.quote, w.ids.pool] }] }] }, { at: T0 });
    return { status: 0, output: 'Proposed NVDA.' };
  };
  const out = await runDesk(['research'], w.opts);
  assert.equal(w.calls[0].job, 'research');
  assert.match(w.calls[0].prompt, /Daily research run/, 'the brief is the prompt');
  assert.match(w.calls[0].prompt, /run_id is research-2027-01-15/);
  assert.equal(out.recorded.length, 1);
  assert.ok(w.lines.some(l => l.includes('1 proposal(s) recorded. Next: ./desk decide')));

  w.lines.length = 0;
  const today = await runDesk([], w.opts);
  assert.deepEqual(today.pending, out.recorded);
  assert.ok(w.lines.some(l => l.trim().startsWith('Waiting for your decision (1)')));

  // A checklist item left unconfirmed blocks acceptance; a full walk-through accepts.
  const id = out.recorded[0];
  w.answers.push('a', 'loses if the pool gaps down', 'y', 'n');
  await runDesk(['decide'], w.opts);
  assert.ok(w.lines.some(l => l.startsWith('Not accepted: you did not confirm')));
  assert.equal(createCouncil(w.store).get(id).owner_action, null);
  const items = createCouncil(w.store).get(id).checklist.length;
  w.answers.push('a', 'loses if the pool gaps down', ...Array(items).fill('y'), '100.5');
  assert.deepEqual((await runDesk(['decide'], w.opts)).decided, [{ id, action: 'accepted' }]);
  assert.equal(createCouncil(w.store).get(id).entry_price, 100.5);
  assert.equal(w.answers.length, 0, 'every scripted answer was asked for');

  w.calls.length = 0;
  assert.equal((await runDesk(['postmortem'], w.opts)).ran, false);
  assert.equal(w.calls.length, 0, 'nothing closed means no post-mortem run');
  w.setClock(T0 + 7200);
  await runDesk(['close', String(id), '--exit', '98'], w.opts);
  w.fakeAgents.postmortem = () => {
    createPostmortems(w.store, createCouncil(w.store)).ingest({ schema: POSTMORTEMS_SCHEMA, agent: 'postmortem', run_id: 'postmortem-2027-01-15',
      drafts: [{ call_id: id, summary: 'Lost 2.5%.', what_happened: 'Faded after entry.', pre_mortem_check: 'did_not', lesson: 'Wait an hour.',
        suggested_tags: [{ tag: 'thin_evidence', why: 'Only one quote and one pool read.', evidence: [w.ids.quote] }] }] }, { at: T0 + 7300 });
    return { status: 0, output: 'Drafted 1.' };
  };
  const pm = await runDesk(['postmortem'], w.opts);
  assert.match(w.calls[0].prompt, new RegExp(`Calls to review: ${id}\\.`));
  assert.equal(pm.drafts.length, 1);

  w.answers.push('all', '');
  const reviewed = await runDesk(['review'], w.opts);
  assert.deepEqual(reviewed.reviewed, [{ id: pm.drafts[0], action: 'confirmed', tags: ['thin_evidence'] }]);
  assert.deepEqual(createCouncil(w.store).get(id).tags, ['thin_evidence'], 'the confirmed suggestion is now a mistake tag');
  assert.ok(w.lines.some(l => l.includes('They will show on the checklist of your next NVDA')));
}

// A signed-out claude gets a fix, not just an error.
{
  const w = world();
  w.fakeAgents.research = () => ({ status: 1, output: 'Failed to authenticate: OAuth session expired and could not be refreshed', errors: '' });
  await runDesk(['research'], w.opts);
  assert.ok(w.lines.some(l => l.startsWith('The claude command is not signed in')));
}

// Reject walk-through; interactive commands refuse to run without a terminal; other commands pass through.
{
  const w = world();
  const council = createCouncil(w.store, { eligibility: { jurisdiction: 'CA', status: 'confirmed' } });
  const c = council.propose({ at: T0, symbol: 'NVDA', signal: 'momentum_6_1', side: 'buy', thesis: 't', falsifier: 'f',
    facts: { quote_fresh: true, pool_health: 'ok', edge_bps: 20, signal_status: 'forward-testing', evidence: [] } });
  w.answers.push('r', 'too late in the day');
  assert.deepEqual((await runDesk(['decide', String(c.id)], w.opts)).decided, [{ id: c.id, action: 'rejected' }]);
  assert.equal(createCouncil(w.store).get(c.id).pre_mortem, 'too late in the day');
  await assert.rejects(runDesk(['decide'], { ...w.opts, ask: undefined }), /decide is interactive/);
  await assert.rejects(runDesk(['review'], { ...w.opts, ask: undefined }), /review is interactive/);
  assert.equal((await runDesk(['scorecard'], w.opts)).sample.calls, 1);
}

// The wrapper runs from any directory.
{
  const help = spawnSync(fileURLToPath(new URL('../desk', import.meta.url)), ['help'], { encoding: 'utf8', cwd: '/' });
  assert.equal(help.status, 0, help.stderr);
  assert.match(help.stdout, /One command for the Market Desk/);
}
// Research at Level 1+: positions go to the agent as an unverified context file; a failure never blocks the run.
{
  const w = world();
  w.fakeAgents.research = () => ({ status: 0, output: 'ok' });
  const portfolio = async () => ({ source: 'robinhood:get_equity_positions', verified: false, as_of: T0, positions: [{ symbol: 'NVDA', quantity: 3, market_value: 540 }] });
  await runDesk(['research'], { ...w.opts, portfolio });
  const file = fileURLToPath(new URL('../runtime/agent-runs/portfolio-research-2027-01-15.json', import.meta.url));
  assert.ok(existsSync(file));
  assert.deepEqual(JSON.parse(readFileSync(file, 'utf8')).positions, [{ symbol: 'NVDA', quantity: 3, market_value: 540 }]);
  assert.match(w.calls[0].prompt, /portfolio-research-2027-01-15\.json .*Never cite it as evidence/s);
  rmSync(file);
  const failing = world();
  failing.fakeAgents.research = () => ({ status: 0, output: 'ok' });
  await runDesk(['research'], { ...failing.opts, portfolio: async () => { throw new Error('signed out'); } });
  assert.ok(failing.lines.some(l => l.startsWith('Portfolio context unavailable (signed out)')));
  assert.equal(failing.calls.length, 1, 'research still ran');
  assert.doesNotMatch(failing.calls[0].prompt, /Portfolio context \(Level 1/);
}

// connections prints the state without touching Robinhood.
{
  const w = world();
  const s = await runDesk(['connections'], w.opts);
  assert.equal(s.level, 0);
  assert.ok(w.lines.includes('Robinhood: not connected'));
}

// ./desk ui serves the Connect page on 127.0.0.1 with a launch token in the printed link.
{
  const port = await new Promise(resolve => { const srv = netServer(); srv.listen(0, '127.0.0.1', () => { const { port: p } = srv.address(); srv.close(() => resolve(p)); }); });
  const dir = mkdtempSync(join(tmpdir(), 'desk-ui-'));
  const child = spawn(fileURLToPath(new URL('../desk', import.meta.url)), ['ui', '--no-open', '--port', String(port)],
    { env: { ...process.env, MARKET_DESK_STORE: join(dir, 'harness.sqlite'), MARKET_DESK_SECRETS: 'file' } });
  try {
    let deadline;
    const link = await new Promise((resolve, reject) => {
      let out = '';
      child.stdout.on('data', c => { out += c; const m = /Open: (\S+)/.exec(out); if (m) resolve(m[1]); });
      child.on('exit', code => reject(new Error(`ui exited ${code}`)));
      deadline = setTimeout(() => reject(new Error(`no link printed: ${out}`)), 10_000);
    }).finally(() => clearTimeout(deadline));
    assert.match(link, new RegExp(`^http://127\\.0\\.0\\.1:${port}/\\?t=[0-9a-f]{48}$`));
    const page = await fetch(link);
    assert.equal(page.status, 200);
    assert.match(await page.text(), /Connect your AI/);
    const state = await fetch(`http://127.0.0.1:${port}/api/state`, { headers: { 'x-desk-token': new URL(link).searchParams.get('t') } });
    assert.equal((await state.json()).level, 0);
  } finally {
    child.kill('SIGINT');
    await new Promise(r => child.once('exit', r));
    rmSync(dir, { recursive: true, force: true });
  }
}
console.log('desk tests passed');

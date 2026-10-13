// One command for the Market Desk:  ./desk  (or: npm run desk -- <command>)
//
//   ./desk                 today: what changed, what waits for your decision, drafts to review, data health
//   ./desk setup           checks what is missing and prints the command that fixes it (changes nothing)
//   ./desk research        the research agent proposes ideas (AI legwork; it cannot decide anything)
//   ./desk decide [id]     walk through pending proposals: accept, reject or skip, one question at a time
//   ./desk postmortem      the post-mortem agent drafts reviews of closed calls and suggests mistake tags
//   ./desk review [id]     walk through drafts: confirm the tags you agree with, or dismiss
//   ./desk up [service]    start everything: data service, collector, Arb Radar gateway, Connect page
//   ./desk status          what is running, healthy, and where; ./desk down stops what ./desk up started
//   ./desk open            open the Connect page; ./desk logs <service> shows a service's recent log
//   ./desk ui              open the Connect page: Robinhood levels, staged orders, wallet (this Mac only)
//   ./desk connections     what is connected, at which level, and any policy alerts
//   ./desk where           where your journal and its backups live
//   ./desk backup          a verified snapshot now (./desk also takes one a day)
//   ./desk migrate-store [--from <path>]   move an older journal into ~/.market-desk (stop the collector first)
//   ./desk help            this list; any other command goes to council-cli.mjs (show, scorecard, tag, close, ...)
//
// Agents run as `claude -p` with only the tools their job needs and every other tool refused without asking
// (--permission-mode dontAsk). They never see order tools; nothing here trades.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { deskHome, resolveStorePath, legacyStores, migrateStore, backupStore, STORE_FILE } from './desk-home.mjs';
import { openHarnessStore } from './harness-store.mjs';
import { createCouncil } from './harness-council.mjs';
import { createPostmortems } from './council-postmortem.mjs';
import { runCouncilCli } from './council-cli.mjs';
import { createConnections } from './desk-connect.mjs';
import { createDeskServer, brokerFromSecrets, DEFAULT_PORT } from './desk-server.mjs';
import { createSecretStore } from './secret-store.mjs';
import * as stack from './desk-services.mjs';

const ROOT = dirname(fileURLToPath(import.meta.url));
const BACKUP_EVERY_S = 20 * 3600;

/** The usage lines at the top of this file. */
export function helpText() {
  const lines = readFileSync(fileURLToPath(import.meta.url), 'utf8').split('\n');
  const end = lines.findIndex(l => !l.startsWith('//'));
  return lines.slice(0, end).map(l => l.slice(3)).join('\n');
}
const ELIGIBILITY_KEY = 'council_eligibility';

// Read-only tools an agent may call on the Market Desk MCP (the Arb Radar gateway). Exact names, no wildcards:
// record_paper_* and anything that writes are absent on purpose.
export const DESK_READ_TOOLS = Object.freeze([
  'get_chain_status', 'search_stock_tokens', 'get_stock_token_screener', 'get_stock_token_quotes', 'get_stock_token_candles',
  'get_stock_token_tape', 'get_stock_token_flow', 'get_stock_token_pulse', 'get_tape', 'get_large_trades', 'get_token_candles',
  'get_token_trail', 'get_market_view', 'get_tape_observation', 'get_wallet_holdings', 'get_wallet_trading', 'get_top_traders',
  'get_closed_positions', 'verify_tokens', 'get_pools', 'get_market_snapshot', 'get_reference_feed', 'get_hyperliquid_large_fills',
  'get_hyperliquid_books', 'get_hyperliquid_forecast',
  'list_strategies', 'get_strategy', 'recent_signals', 'radar_status', 'find_venues', 'list_lsts', 'find_stake_routes',
  'recent_dry_runs', 'paper_trades', 'route_report',
]);

const AGENT_JOBS = {
  research: {
    brief: 'agents/daily-research.md',
    commands: ['node council-cli.mjs symbols', 'node council-cli.mjs symbols *', 'node council-cli.mjs evidence *',
      'node council-cli.mjs ingest runtime/agent-runs/*'],
  },
  postmortem: {
    brief: 'agents/post-mortem.md',
    commands: ['node council-cli.mjs postmortems-pending', 'node council-cli.mjs postmortem-context *',
      'node council-cli.mjs postmortem-ingest runtime/agent-runs/*'],
  },
};

/** The exact `claude` arguments for one agent job. Pure, so the permission boundary is testable. */
export function agentArgs(job, { prompt, mcpConfigPath = null }) {
  const spec = AGENT_JOBS[job];
  if (!spec) throw new Error(`unknown agent job ${job}`);
  const allowed = [
    ...spec.commands.map(c => `Bash(${c})`),
    // File writes are matched by Edit(path) rules only; the claude CLI ignores Write(path) rules.
    'Bash(mkdir -p runtime/agent-runs)', 'Edit(runtime/agent-runs/**)', 'Read(runtime/agent-runs/**)', 'Read(agents/**)',
    ...(mcpConfigPath ? DESK_READ_TOOLS.map(t => `mcp__market-desk__${t}`) : []),
  ];
  return ['-p', prompt, '--permission-mode', 'dontAsk', '--tools', 'Bash,Read,Write', '--strict-mcp-config',
    ...(mcpConfigPath ? ['--mcp-config', mcpConfigPath] : []), '--allowedTools', ...allowed];
}

/** MCP config for the agent: only the Market Desk endpoint. The token stays in the environment, never on disk. */
function writeMcpConfig(env) {
  if (!env.DESK_MCP_URL) return null;
  const path = join(ROOT, 'runtime', 'desk-mcp.json');
  mkdirSync(dirname(path), { recursive: true });
  const server = { type: 'http', url: env.DESK_MCP_URL, ...(env.DESK_MCP_TOKEN ? { headers: { Authorization: 'Bearer ${DESK_MCP_TOKEN}' } } : {}) };
  writeFileSync(path, JSON.stringify({ mcpServers: { 'market-desk': server } }, null, 1));
  return path;
}

function defaultRunAgent(job, { prompt, env }) {
  const mcpConfigPath = writeMcpConfig(env);
  const result = spawnSync('claude', agentArgs(job, { prompt, mcpConfigPath }), {
    cwd: ROOT, env, encoding: 'utf8', timeout: 20 * 60_000, maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error?.code === 'ENOENT') throw new Error('the claude command is not installed; see ./desk setup');
  if (result.error) throw result.error;
  return { status: result.status, output: (result.stdout || '').trim(), errors: (result.stderr || '').trim() };
}

const day = at => new Date(at * 1000).toISOString().slice(0, 10);
function reportAgent(result, print) {
  if (result.output) print(result.output);
  if (result.status === 0) return;
  print(`Agent exited with status ${result.status}${result.errors ? `: ${result.errors.slice(0, 400)}` : ''}`);
  if (/authenticat|log ?in|oauth/i.test(`${result.output} ${result.errors}`)) {
    print('The claude command is not signed in. Run `claude` once in a terminal, sign in, then retry.');
  }
}
const line = (c) => `#${c.id} ${c.verdict.toUpperCase().padEnd(8)} ${c.side} ${c.symbol} [${c.source ?? 'rules'}] ${c.thesis || '(no thesis)'}`;

function showCall(c, print) {
  print(`\n${line(c)}`);
  print(`  falsifier: ${c.falsifier || '(none)'}   confidence: ${c.confidence}`);
  for (const [side, label] of [['bull', 'for'], ['bear', 'against'], ['risk', 'risk']]) {
    for (const p of c.roles[side] ?? []) print(`  ${label.padEnd(7)} ${p.claim}${p.veto ? ' (VETO)' : ''}`);
  }
  if (c.roles.agent) {
    for (const p of c.roles.agent.bull) print(`  agent+  ${p.claim} [obs ${p.evidence.join(', ')}]`);
    for (const p of c.roles.agent.bear) print(`  agent-  ${p.claim} [obs ${p.evidence.join(', ')}]`);
    for (const p of c.roles.agent.context) print(`  context ${p.claim} (unverified, ${p.source})`);
  }
}

/** Runs one desk command. `ask(question)` returns the owner's answer; `print` writes a line. */
export async function runDesk(argv, { store, now = () => Date.now() / 1000, print = console.log, ask, runAgent = defaultRunAgent, env = process.env,
  home = null, storePath = null, portfolio = null } = {}) {
  const [command = 'today', ...rest] = argv;
  const at = now();
  const eligibility = store.getState(ELIGIBILITY_KEY, { jurisdiction: null, status: 'unknown' });
  const council = createCouncil(store, { eligibility });
  const postmortems = createPostmortems(store, council);
  const pendingCalls = () => council.history().filter(c => c.owner_action === null && c.verdict === 'propose');

  switch (command) {
    case 'today': {
      print(`Market Desk — ${day(at)}`);
      if (eligibility.status !== 'confirmed') print('! Eligibility not confirmed: every idea is vetoed. Run: ./desk eligibility <jurisdiction> confirmed');
      const brief = runCouncilCli(['brief'], { store, now });
      for (const l of brief.lines) print(`  ${l}`);
      const pending = pendingCalls();
      print(pending.length ? `\nWaiting for your decision (${pending.length}):  ./desk decide` : '\nNo proposals waiting for your decision.');
      for (const c of pending) print(`  ${line(c)}`);
      const drafts = postmortems.drafts();
      if (drafts.length) print(`\nPost-mortem drafts to review (${drafts.length}):  ./desk review`);
      const toDraft = postmortems.pending();
      if (toDraft.length) print(`Closed calls without a post-mortem (${toDraft.length}):  ./desk postmortem`);
      const quotes = store.keys('quote', at, at - 86_400).map(k => store.asOf('quote', k, at)).filter(Boolean);
      const newest = quotes.length ? Math.round(Math.min(...quotes.map(q => q.age_s))) : null;
      print(newest === null ? '\nData: no quotes in the last 24 h. Start the collector: node harness-runner.mjs run'
        : `\nData: ${quotes.length} symbols quoted, newest ${newest} s old.`);
      if (home && at - store.getState('desk_last_backup_at', 0) >= BACKUP_EVERY_S) {
        try {
          const b = backupStore(store, { home, env, now });
          print(`Backup: ${b.path}${b.external?.skipped ? ` (external ${b.external.dir}: ${b.external.skipped})` : b.external ? ' + external copy' : ''}`);
        } catch (failure) { print(`! Backup failed: ${failure.message}`); }
      }
      return { brief, pending: pending.map(c => c.id), drafts: drafts.map(d => d.id), to_draft: toDraft };
    }

    case 'setup': {
      const checks = [];
      const [major, minor] = process.versions.node.split('.').map(Number);
      checks.push(['Node 22.5+ (node:sqlite)', major > 22 || (major === 22 && minor >= 5), 'install Node 22.5 or newer']);
      checks.push(['dependencies installed', existsSync(join(ROOT, 'node_modules', '@noble', 'hashes')), 'npm ci   (in web/market-desk)']);
      const claude = spawnSync('claude', ['--version'], { encoding: 'utf8' });
      checks.push(['claude command (runs the agents)', !claude.error && claude.status === 0, 'install Claude Code: https://claude.com/claude-code']);
      checks.push(['eligibility confirmed', eligibility.status === 'confirmed', './desk eligibility <jurisdiction> confirmed   (only if you are eligible)']);
      const fresh = store.keys('quote', at, at - 3600).length;
      checks.push(['market data in the last hour', fresh > 0, 'node harness-runner.mjs run   (leave it running)']);
      checks.push(['agents can read Market Desk MCP (optional)', Boolean(env.DESK_MCP_URL), 'export DESK_MCP_URL=http://127.0.0.1:8787/mcp   (and DESK_MCP_TOKEN if the gateway needs a key)']);
      for (const [name, ok, fix] of checks) print(`${ok ? '✓' : '✗'} ${name}${ok ? '' : `\n    fix: ${fix}`}`);
      return { ok: checks.every(([, ok], i) => ok || i === checks.length - 1), checks: checks.map(([name, ok]) => ({ name, ok })) };
    }

    case 'research': {
      if (!store.keys('quote', at, at - 3600).length) {
        print('No market data from the last hour, so there is nothing to research. Start the collector: node harness-runner.mjs run');
        return { ran: false };
      }
      const runId = `research-${day(at)}`;
      let prompt = `${readFileSync(join(ROOT, AGENT_JOBS.research.brief), 'utf8')}\n\nToday's run_id is ${runId}.`;
      if (portfolio) {
        try {
          const ctx = await portfolio();
          if (ctx) {
            const file = `runtime/agent-runs/portfolio-${runId}.json`;
            mkdirSync(join(ROOT, 'runtime', 'agent-runs'), { recursive: true });
            writeFileSync(join(ROOT, file), JSON.stringify(ctx, null, 1));
            prompt += `\n\nPortfolio context (Level 1, unverified): ${file} lists the owner's Robinhood positions. Use it to avoid doubling up and to note concentration. Never cite it as evidence.`;
            print(`Portfolio context: ${ctx.positions.length} position(s) shared with the agent as unverified context.`);
          }
        } catch (failure) { print(`Portfolio context unavailable (${failure.message}); researching without it.`); }
      }
      print(`Research agent running (${runId}). It proposes; you decide.`);
      const result = runAgent('research', { prompt, env });
      reportAgent(result, print);
      const recorded = council.history().filter(c => c.run_id === runId);
      print(recorded.length ? `\n${recorded.length} proposal(s) recorded. Next: ./desk decide` : '\nNo proposals recorded this run.');
      return { ran: true, status: result.status, run_id: runId, recorded: recorded.map(c => c.id) };
    }

    case 'postmortem': {
      const pending = postmortems.pending();
      if (!pending.length) { print('No closed calls need a post-mortem.'); return { ran: false }; }
      const runId = `postmortem-${day(at)}`;
      const prompt = `${readFileSync(join(ROOT, AGENT_JOBS.postmortem.brief), 'utf8')}\n\nToday's run_id is ${runId}. Calls to review: ${pending.join(', ')}.`;
      print(`Post-mortem agent drafting ${pending.length} review(s) (${runId}). It suggests; you confirm.`);
      const result = runAgent('postmortem', { prompt, env });
      reportAgent(result, print);
      const drafted = postmortems.drafts().filter(d => d.run_id === runId);
      print(drafted.length ? `\n${drafted.length} draft(s) ready. Next: ./desk review` : '\nNo drafts recorded this run.');
      return { ran: true, status: result.status, run_id: runId, drafts: drafted.map(d => d.id) };
    }

    case 'decide': {
      if (!ask) throw new Error('decide is interactive; run it in a terminal');
      const targets = rest[0] ? [council.get(Number(rest[0]))] : pendingCalls();
      if (!targets.length) { print('Nothing waiting for your decision.'); return { decided: [] }; }
      const decided = [];
      for (const c of targets) {
        if (c.owner_action) { print(`#${c.id} is already ${c.owner_action}.`); continue; }
        showCall(c, print);
        const choice = (await ask('Accept, reject or skip? [a/r/s] ')).trim().toLowerCase();
        if (choice === 'r') {
          const reason = await ask('Why? (optional) ');
          council.reject(c.id, { at: now(), reason });
          decided.push({ id: c.id, action: 'rejected' });
          print(`#${c.id} rejected.`);
          continue;
        }
        if (choice !== 'a') { print(`#${c.id} skipped.`); continue; }
        const preMortem = (await ask('Pre-mortem — this loses money if: ')).trim();
        if (!preMortem) { print('Not accepted: a pre-mortem is required.'); continue; }
        const acked = [];
        let refused = null;
        for (const item of c.checklist) {
          const yes = (await ask(`  ${item.text} — confirm? [y/n] `)).trim().toLowerCase() === 'y';
          if (!yes) { refused = item; break; }
          acked.push(item.id);
        }
        if (refused) { print(`Not accepted: you did not confirm "${refused.text}".`); continue; }
        const entry = Number((await ask('Your entry price (what you paid or will pay): ')).trim());
        if (!(entry > 0)) { print('Not accepted: the entry price must be a positive number.'); continue; }
        council.accept(c.id, { pre_mortem: preMortem, acked, entry_price: entry, at: now() });
        decided.push({ id: c.id, action: 'accepted' });
        print(`#${c.id} accepted (a decision record; place any order yourself with your broker). Close it later: ./desk close ${c.id} --exit <price>`);
      }
      return { decided };
    }

    case 'review': {
      if (!ask) throw new Error('review is interactive; run it in a terminal');
      const drafts = rest[0] ? [postmortems.get(Number(rest[0]))] : postmortems.drafts();
      if (!drafts.length) { print('No post-mortem drafts to review.'); return { reviewed: [] }; }
      const reviewed = [];
      for (const d of drafts) {
        if (d.status !== 'draft') { print(`Draft ${d.id} is already ${d.status}.`); continue; }
        const c = council.get(d.call_id);
        print(`\nDraft ${d.id} for ${line(c)}`);
        print(`  result: ${c.realized_pct}%   your pre-mortem: "${c.pre_mortem}" — agent says: ${d.draft.pre_mortem_check}`);
        print(`  summary: ${d.draft.summary}`);
        print(`  what happened: ${d.draft.what_happened}`);
        print(`  lesson: ${d.draft.lesson}`);
        if (!d.draft.suggested_tags.length) print('  suggested tags: none');
        for (const t of d.draft.suggested_tags) print(`  suggest ${t.tag}: ${t.why} [obs ${t.evidence.join(', ')}]`);
        const answer = (await ask('Confirm which tags? (comma list, "all", "none", "dismiss" or "skip") ')).trim().toLowerCase();
        if (answer === 'skip' || answer === '') { print(`Draft ${d.id} skipped.`); continue; }
        if (answer === 'dismiss') {
          postmortems.dismiss(d.id, { at: now(), reason: (await ask('Why? (optional) ')).trim() });
          reviewed.push({ id: d.id, action: 'dismissed' });
          print(`Draft ${d.id} dismissed.`);
          continue;
        }
        const tags = answer === 'all' ? d.draft.suggested_tags.map(t => t.tag) : answer === 'none' ? [] : answer.split(',').map(t => t.trim()).filter(Boolean);
        const note = (await ask('Your note (optional; the agent\'s reason is used if blank): ')).trim();
        try {
          postmortems.confirm(d.id, { tags, note, at: now() });
        } catch (failure) { print(`Not confirmed: ${failure.message}`); continue; }
        reviewed.push({ id: d.id, action: 'confirmed', tags });
        print(tags.length ? `Confirmed ${tags.join(', ')}. They will show on the checklist of your next ${c.symbol} or ${c.signal} call.` : `Confirmed with no mistakes tagged.`);
      }
      return { reviewed };
    }

    case 'help': {
      print(helpText());
      return {};
    }

    case 'connections': {
      const s = createConnections(store, { now }).state();
      const names = ['Market data', 'See my portfolio', 'Preview orders', 'Stage orders for my approval'];
      print(`Level ${s.level}: ${names[s.level]}`);
      print(`Robinhood: ${s.robinhood?.verified_at ? `connected, checked ${new Date(s.robinhood.verified_at * 1000).toISOString()}` : 'not connected'}`);
      if (s.robinhood?.approvals) print(`Trade approvals: ${s.robinhood.approvals.on ? 'ON' : 'OFF or unreadable'} (checked ${new Date(s.robinhood.approvals.checked_at * 1000).toISOString()})`);
      print(`Wallet: ${s.wallet ? `${s.wallet.address} (${s.wallet.level === 'W1' ? 'proven yours' : 'watch only'})` : 'none'}`);
      print(`Limits: $${s.limits.max_order_usd} per order, $${s.limits.max_daily_staged_usd} per day`);
      for (const b of s.breaches ?? []) print(`! Policy alert ${new Date(b.at * 1000).toISOString()}: ${b.note} (call #${b.call_id})`);
      print('Change any of this with: ./desk ui');
      return s;
    }

    case 'where': {
      const info = { journal: storePath, home, backups: home ? join(home, 'backups') : null,
        external_backups: env.MARKET_DESK_BACKUP_DIR ?? null, last_backup_at: store.getState('desk_last_backup_at', null),
        provenance: store.getState('desk_store_provenance', null) };
      for (const [k, v] of Object.entries(info)) print(`${k}: ${v === null ? '-' : typeof v === 'object' ? JSON.stringify(v) : v}`);
      return info;
    }

    case 'backup': {
      if (!home) throw new Error('backup needs the journal home; run it through ./desk');
      const b = backupStore(store, { home, env, now });
      print(`Backup: ${b.path} (verified; ${Object.values(b.rows).reduce((a, n) => a + n, 0)} rows)`);
      if (b.external) print(b.external.skipped ? `External copy skipped: ${b.external.dir} ${b.external.skipped}` : `External copy: ${b.external.written}`);
      if (b.pruned.length) print(`Removed ${b.pruned.length} old snapshot(s).`);
      return b;
    }

    default: {
      const result = runCouncilCli([command, ...rest], { store, now });
      print(JSON.stringify(result, null, 1));
      return result;
    }
  }
}

async function main(argv) {
  const option = name => { const i = argv.indexOf(`--${name}`); return i >= 0 ? argv[i + 1] : null; };
  const args = argv.filter((a, i) => !['--store', '--from', '--port', '--no-open'].includes(a) && !['--store', '--from', '--port'].includes(argv[i - 1]));
  if (args[0] === 'help') { console.log(helpText()); return; }
  if (args[0] === 'migrate-store') {
    // Runs before any journal is opened: it is how a legacy journal reaches the per-user home.
    try {
      const from = option('from') ?? legacyStores(ROOT)[0];
      if (!from) throw new Error('no legacy journal found; pass --from <path>');
      const to = process.env.MARKET_DESK_STORE || join(deskHome(), STORE_FILE);
      const r = migrateStore({ from, to });
      console.log(`Moved ${r.from}\n   -> ${r.to} (verified: ${Object.entries(r.counts).map(([t, n]) => `${t} ${n}`).join(', ')})\nOriginal kept as ${r.kept_as}`);
    } catch (failure) { console.error(`desk: ${failure.message}`); process.exitCode = 2; }
    return;
  }
  if (['up', 'down', 'status', 'logs', 'open'].includes(args[0])) {
    const home = deskHome();
    const names = args.slice(1).filter(Boolean);
    try {
      if (args[0] === 'up') { await stack.up({ home, names: names.length ? names : null }); console.log('\nNext: ./desk status   (and ./desk open for the Connect page)'); }
      if (args[0] === 'down') await stack.down({ home, names: names.length ? names : null });
      if (args[0] === 'logs') console.log(stack.tail(home, names[0] ?? 'trenches'));
      if (args[0] === 'status') {
        const s = await stack.status({ home });
        for (const [name, v] of Object.entries(s)) {
          const state = v.missing ? `not built (${v.missing})` : v.pid ? `running, pid ${v.pid}` : v.elsewhere.length ? `running outside ./desk (${v.elsewhere.join(', ')})` : 'stopped';
          const health = v.healthy === null ? '' : v.healthy ? ' · healthy' : ' · not answering';
          console.log(`${name.padEnd(9)} ${state}${health}${v.url ? `  ${v.url}` : ''}`);
        }
        if (s.radar.healthy) console.log(`\nAgents connect here: claude mcp add market-desk --transport http ${s.radar.mcp}`);
      }
      if (args[0] === 'open') {
        const s = await stack.status({ home });
        if (!s.connect.healthy) { console.log('The Connect page is not running. Start it with: ./desk up connect'); return; }
        const link = `${s.connect.url}/?t=${stack.connectToken(home)}`;
        console.log(link);
        if (process.platform === 'darwin' && !argv.includes('--no-open')) spawnSync('open', [link]);
      }
    } catch (failure) { console.error(`desk: ${failure.message}`); process.exitCode = 2; }
    return;
  }
  let storePath;
  try { storePath = resolveStorePath({ explicit: option('store'), root: ROOT }); }
  catch (failure) { console.error(`desk: ${failure.message}`); process.exitCode = 2; return; }
  const store = openHarnessStore(storePath);
  const home = option('store') || process.env.MARKET_DESK_STORE ? dirname(storePath) : deskHome();
  const secrets = createSecretStore({ home, ...(process.env.MARKET_DESK_SECRETS ? { kind: process.env.MARKET_DESK_SECRETS } : {}) });
  if (args[0] === 'ui') {
    const port = Number(option('port') ?? DEFAULT_PORT);
    const ui = createDeskServer({ store, secrets, port, home, ...(process.env.MARKET_DESK_UI_TOKEN ? { token: process.env.MARKET_DESK_UI_TOKEN } : {}) });
    try { await ui.listen(); } catch (failure) { console.error(`desk: could not start on port ${port} (${failure.code ?? failure.message}); try --port <n>`); store.close(); process.exitCode = 2; return; }
    console.log(`Market Desk Connect is running on this Mac only.\nOpen: ${ui.url}\nStop with Ctrl-C.`);
    if (process.platform === 'darwin' && !argv.includes('--no-open')) spawnSync('open', [ui.url]);
    const stop = async () => { await ui.close(); store.close(); process.exit(0); };
    process.on('SIGINT', stop); process.on('SIGTERM', stop);
    return;
  }
  const portfolio = async () => { const broker = brokerFromSecrets({ secrets }); return broker ? createConnections(store, { broker }).portfolioContext() : null; };
  const rl = process.stdin.isTTY ? createInterface({ input: process.stdin, output: process.stdout }) : null;
  try {
    await runDesk(args, { store, ask: rl ? q => rl.question(q) : undefined, home, storePath, portfolio });
  } catch (failure) {
    console.error(`desk: ${failure.message}`);
    process.exitCode = 2;
  } finally {
    rl?.close();
    store.close();
  }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main(process.argv.slice(2));

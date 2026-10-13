// Owner's council desk on the command line. This is the only place a call is accepted, rejected, tagged or closed:
// the journal is the owner's private record, so it is never served on /mcp or through Arb Radar's gateway.
// Nothing here trades. Usage:
//   node council-cli.mjs brief                         what changed since the last brief
//   node council-cli.mjs scorecard | history [--limit n] | show <id> | tags
//   node council-cli.mjs warnings --symbol NVDA [--signal momentum_6_1]
//   node council-cli.mjs eligibility [<jurisdiction> <confirmed|unknown>]
//   node council-cli.mjs propose <idea.json>          an idea; "facts": "store" reads them from the harness store
//   node council-cli.mjs accept <id> --entry <price> --pre-mortem "<text>" --ack <id,id,...>
//   node council-cli.mjs reject <id> [--reason "<text>"]
//   node council-cli.mjs tag <id> <tag> [--note "<text>"]
//   node council-cli.mjs close <id> --exit <price>
//   node council-cli.mjs expire | export --team <name> [--out file] | import <file>
// For a research agent (market data only, never the journal; it can propose, never decide):
//   node council-cli.mjs symbols [--hours 24]        symbols with recent quotes in the harness store
//   node council-cli.mjs evidence --symbol NVDA [--hours 24]   observations with the ids a claim must cite
//   node council-cli.mjs ingest <proposals.json>      a research run's proposals, through council-intake.mjs
// For a post-mortem agent (drafts only; the owner confirms):
//   node council-cli.mjs postmortems-pending            accepted, closed calls with no draft yet
//   node council-cli.mjs postmortem-context <call id>   the call as decided, its outcome, and market observations
//   node council-cli.mjs postmortem-ingest <drafts.json>
// Owner review of drafts:
//   node council-cli.mjs drafts | confirm <draft id> --tags a,b [--note "<text>"] | dismiss <draft id> [--reason "<text>"]
// Options: --store <path> (default: MARKET_DESK_STORE, else ~/.market-desk/harness.sqlite; see desk-home.mjs)
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { resolveStorePath } from './desk-home.mjs';
import { openHarnessStore } from './harness-store.mjs';
import { createCouncil, buildFacts, MISTAKE_TAGS } from './harness-council.mjs';
import { ingestProposals } from './council-intake.mjs';
import { createPostmortems } from './council-postmortem.mjs';

const ELIGIBILITY_KEY = 'council_eligibility', LAST_BRIEF_KEY = 'council_last_brief_at';
const EVIDENCE_KINDS = ['quote', 'pool', 'momentum', 'thelma'];

function parseArgs(argv) {
  const positional = [], options = {};
  for (let i = 0; i < argv.length; i++) {
    if (argv[i].startsWith('--')) { options[argv[i].slice(2)] = argv[i + 1] ?? ''; i++; } else positional.push(argv[i]);
  }
  return { positional, options };
}

const number = (value, name) => {
  const n = Number(value);
  if (value === undefined || value === '' || !Number.isFinite(n)) throw new Error(`--${name} must be a number`);
  return n;
};
const callId = value => {
  const n = Number(value);
  if (!Number.isInteger(n) || n <= 0) throw new Error('a call id is required');
  return n;
};

/** Runs one command against an open store. Returns the printable result; throws on invalid input. */
export function runCouncilCli(argv, { store, now = () => Date.now() / 1000 }) {
  const [command, ...rest] = argv;
  const { positional, options } = parseArgs(rest);
  const council = createCouncil(store, { eligibility: store.getState(ELIGIBILITY_KEY, { jurisdiction: null, status: 'unknown' }) });
  const at = now();
  const postmortems = createPostmortems(store, council);
  switch (command) {
    case 'brief': {
      const since = store.getState(LAST_BRIEF_KEY, 0);
      const brief = council.brief(since, at);
      store.setState(LAST_BRIEF_KEY, at);
      return brief;
    }
    case 'scorecard': return council.scorecard();
    case 'history': return council.history().slice(-(options.limit ? callId(options.limit) : 20));
    case 'show': return council.get(callId(positional[0]));
    case 'tags': return MISTAKE_TAGS;
    case 'warnings': {
      if (!options.symbol) throw new Error('--symbol is required');
      return council.repeatWarnings({ symbol: options.symbol, signal: options.signal ?? null });
    }
    case 'eligibility': {
      if (!positional.length) return council.eligibility;
      const [jurisdiction, status] = positional;
      if (!jurisdiction || !['confirmed', 'unknown'].includes(status)) throw new Error('usage: eligibility <jurisdiction> <confirmed|unknown>');
      const value = { jurisdiction, status, set_at: at };
      store.setState(ELIGIBILITY_KEY, value);
      return value;
    }
    case 'propose': {
      if (!positional[0]) throw new Error('usage: propose <idea.json>');
      const idea = JSON.parse(readFileSync(positional[0], 'utf8'));
      if (idea.facts === 'store') {
        idea.facts = buildFacts(store, idea.symbol, at, { signalStatus: idea.signal_status, edgeBps: idea.edge_bps ?? null, weekend: Boolean(idea.weekend) });
      }
      delete idea.signal_status; delete idea.edge_bps; delete idea.weekend;
      return council.propose({ ...idea, at });
    }
    case 'accept': {
      const acked = (options.ack ?? '').split(',').map(s => s.trim()).filter(Boolean);
      return council.accept(callId(positional[0]), { pre_mortem: options['pre-mortem'], acked, entry_price: number(options.entry, 'entry'), at });
    }
    case 'reject': return council.reject(callId(positional[0]), { at, reason: options.reason ?? '' });
    case 'tag': return council.tag(callId(positional[0]), positional[1], { note: options.note ?? '', at });
    case 'close': return council.close(callId(positional[0]), { exit_price: number(options.exit, 'exit'), at });
    case 'expire': return { ignored: council.expire(at) };
    case 'export': {
      if (!options.team) throw new Error('--team is required');
      const snapshot = council.exportJournal(options.team);
      if (options.out) { writeFileSync(options.out, JSON.stringify(snapshot, null, 1)); return { written: options.out, calls: snapshot.calls.length }; }
      return snapshot;
    }
    case 'import': {
      if (!positional[0]) throw new Error('usage: import <file>');
      return council.importJournal(JSON.parse(readFileSync(positional[0], 'utf8')));
    }
    case 'symbols': {
      const hours = options.hours ? number(options.hours, 'hours') : 24;
      return store.keys('quote', at, at - hours * 3600).sort();
    }
    case 'evidence': {
      if (!options.symbol) throw new Error('--symbol is required');
      const hours = options.hours ? number(options.hours, 'hours') : 24;
      const since = at - hours * 3600;
      const rows = [...EVIDENCE_KINDS.flatMap(kind => store.history(kind, options.symbol, at, since)),
        ...store.keys('futures', at, since).flatMap(key => store.history('futures', key, at, since))];
      return { symbol: options.symbol, as_of: at, observations: rows.map(({ id, source, kind, key, observed_at, fetched_at, fresh, value }) =>
        ({ id, source, kind, key, observed_at, fetched_at, fresh, value })) };
    }
    case 'ingest': {
      if (!positional[0]) throw new Error('usage: ingest <proposals.json>');
      return ingestProposals(store, council, JSON.parse(readFileSync(positional[0], 'utf8')), { at });
    }
    case 'postmortems-pending': return postmortems.pending();
    case 'postmortem-context': return postmortems.context(callId(positional[0]), at);
    case 'postmortem-ingest': {
      if (!positional[0]) throw new Error('usage: postmortem-ingest <drafts.json>');
      return postmortems.ingest(JSON.parse(readFileSync(positional[0], 'utf8')), { at });
    }
    case 'drafts': return postmortems.drafts();
    case 'confirm': {
      const tags = options.tags === undefined ? null : options.tags.split(',').map(t => t.trim()).filter(Boolean);
      if (tags === null) throw new Error('--tags is required: a comma list of suggested tags, or "" for none');
      return postmortems.confirm(callId(positional[0]), { tags, note: options.note ?? '', at });
    }
    case 'dismiss': return postmortems.dismiss(callId(positional[0]), { at, reason: options.reason ?? '' });
    default: throw new Error(`unknown command ${command ?? '(none)'}; see the usage at the top of council-cli.mjs`);
  }
}

async function main(argv) {
  const { options } = parseArgs(argv.slice(1));
  let store;
  try { store = openHarnessStore(resolveStorePath({ explicit: options.store, root: dirname(fileURLToPath(import.meta.url)) })); }
  catch (failure) { console.error(`council: ${failure.message}`); process.exitCode = 2; return; }
  try { console.log(JSON.stringify(runCouncilCli(argv.filter((a, i) => !(a === '--store' || argv[i - 1] === '--store')), { store }), null, 1)); }
  catch (failure) { console.error(`council: ${failure.message}`); process.exitCode = 2; }
  finally { store.close(); }
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main(process.argv.slice(2));

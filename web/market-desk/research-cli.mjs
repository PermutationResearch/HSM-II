// Explicitly produce a shareable aggregate from the owner's observation store. Never emit journal rows.
import { DatabaseSync } from 'node:sqlite';
import { resolve } from 'node:path';
import { researchRules } from './harness-research.mjs';

const usage = 'Usage: node research-cli.mjs STORE SYMBOL FROM_UNIX TO_UNIX [RULE_JSON] [SPLIT_UNIX] [EMBARGO_SECONDS] [SENSITIVITY_JSON]\nOutputs aggregate paper research as JSON. Use empty strings to omit intermediate optional arguments.';
const args = process.argv.slice(2);
if (args.length === 1 && ['--help', '-h'].includes(args[0])) {
  console.log(usage);
} else if (args.length < 4 || args.length > 8 || args[0]?.startsWith('-')) {
  console.error(`${usage}\nProvide the journal path, symbol and Unix-second interval.`);
  process.exitCode = 2;
} else {
  const [path, symbol, fromArg, toArg, ruleArg, splitArg, embargoArg, sensitivityArg] = args;
  let db;
  try {
  db = new DatabaseSync(resolve(path), { readOnly: true });
  const isArchive = db.prepare("SELECT value FROM meta WHERE key='schema'").get()?.value === 'research-pit/v1';
  const timeField = isArchive ? 'learned_at' : 'fetched_at';
  const latest = db.prepare(`SELECT id, source, kind, key, observed_at, ${timeField} AS fetched_at, max_age_s, value FROM observations WHERE kind = ? AND source = ? AND key = ? AND ${timeField} <= ? AND observed_at <= ? ORDER BY observed_at DESC, ${timeField} DESC, id DESC LIMIT 1`);
  const times = db.prepare(`SELECT ${timeField} AS fetched_at FROM observations WHERE kind = 'pool' AND source = 'robinhood-chain/eth_call' AND key = ? AND ${timeField} BETWEEN ? AND ? ORDER BY ${timeField} LIMIT 100001`);
  const store = {
    asOf(kind, key, at) {
      if (!['quote', 'pool', 'stock_flow_15m'].includes(kind)) return null;
      const row = latest.get(kind, kind === 'quote' ? 'robinhood/rhj/prices' : kind === 'pool' ? 'robinhood-chain/eth_call' : 'market-desk/stocks/flow', key, at, at);
      if (!row) return null;
      const age = at - row.observed_at;
      return { ...row, value: JSON.parse(row.value), age_s: age, fresh: age >= -60 && age <= row.max_age_s };
    },
    poolTimes(key, from, to) {
      const rows = times.all(key, from, to);
      if (rows.length > 100000) throw new Error('interval exceeds 100000 pool observations; narrow the interval');
      return rows.map(row => row.fetched_at);
    },
  };
  console.log(JSON.stringify(researchRules(store, symbol.toUpperCase(), { from: Number(fromArg), to: Number(toArg), rule: ruleArg ? JSON.parse(ruleArg) : null, sensitivity: sensitivityArg ? JSON.parse(sensitivityArg) : null, split: splitArg ? Number(splitArg) : null, embargo_seconds: embargoArg ? Number(embargoArg) : 0 }), null, 2));
  } catch (error) {
    console.error(`Research failed: ${error.message}`);
    process.exitCode = error instanceof TypeError || error instanceof SyntaxError ? 2 : 1;
  } finally { db?.close(); }
}

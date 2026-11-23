#!/usr/bin/env node
// Offline exploration of the captured public reference. No credentials or network access.
import { referenceFile } from './reference-files.mjs';
import { readFileSync } from 'node:fs';

const usage = `Usage: node web/market-desk/research/alphalab-reference-cli.mjs <command> [options]

Explore the saved Alpha Lab reference snapshot. No network connection is made.

Commands:
  summary       Show capabilities and inventory counts (default)
  capabilities  Show assets, goals, transforms and search settings
  metrics       Search metric definitions
  catalog       Search shared catalog entries
  tools         Search captured MCP tool schemas
  pulse         Show the captured market pulse

Options:
  --asset <symbol>  Filter metrics or catalog by asset
  --query <text>    Search metrics, catalog or tools
  --limit <number>  Maximum rows, 1–500 (default: 50)
  --json            Output JSON (the default)
  -h, --help        Show this help

Examples:
  node web/market-desk/research/alphalab-reference-cli.mjs metrics --asset BTC --query mvrv
  node web/market-desk/research/alphalab-reference-cli.mjs tools --query score_rule
`;

function run(argv) {
  if (argv.length === 1 && ['-h', '--help'].includes(argv[0])) { process.stdout.write(usage); return; }
  const [command = 'summary', ...args] = argv;
  if (!['summary', 'capabilities', 'metrics', 'catalog', 'tools', 'pulse'].includes(command)) throw new TypeError(`Unknown command: ${command}`);
  if (args.length === 1 && ['-h', '--help'].includes(args[0])) { process.stdout.write(usage); return; }
  const allowed = command === 'metrics' || command === 'catalog' ? ['--asset', '--query', '--limit', '--json']
    : command === 'tools' ? ['--query', '--limit', '--json'] : ['--json'];
  const options = {};
  for (let i = 0; i < args.length; i++) {
    const key = args[i];
    if (!allowed.includes(key) || Object.hasOwn(options, key)) throw new TypeError(`Invalid option for ${command}: ${key}`);
    if (key === '--json') { options[key] = true; continue; }
    if (args[i + 1] === undefined || args[i + 1].startsWith('--')) throw new TypeError(`Missing value for ${key}`);
    options[key] = args[++i];
  }
  const asset = options['--asset']?.toUpperCase(), query = options['--query']?.toLowerCase();
  const limit = options['--limit'] === undefined ? 50 : Number(options['--limit']);
  if (!Number.isInteger(limit) || limit < 1 || limit > 500) throw new TypeError('Limit must be between 1 and 500');
  const snapshot = JSON.parse(readFileSync(referenceFile('alphalab-reference-2026-11-06.json'), 'utf8'));
  const schema = JSON.parse(readFileSync(referenceFile('alphalab-mcp-tools-2026-11-06.json'), 'utf8'));
  const calls = snapshot.calls;
  let value;
  if (command === 'summary') value = { capabilities: calls.capabilities.value, all_metrics: calls.metrics_all.value.length, btc_metrics: calls.metrics_btc.value.length, shared_catalog_rows: calls.shared_catalog.value.length, mcp_tools: schema.tools.length };
  else if (command === 'capabilities') value = calls.capabilities.value;
  else if (['metrics', 'catalog', 'tools'].includes(command)) {
    const rows = command === 'metrics' ? calls.metrics_all.value : command === 'catalog' ? calls.shared_catalog.value : schema.tools;
    const filtered = rows.filter(row => (!asset || (command === 'metrics' ? row.assets?.includes(asset) : row.asset === asset)) && (!query || JSON.stringify(row).toLowerCase().includes(query)));
    value = { total: filtered.length, returned: Math.min(limit, filtered.length), rows: filtered.slice(0, limit) };
  } else value = calls.market_pulse.value;
  console.log(JSON.stringify({ source: 'offline snapshot; not live data', captured_at: snapshot.captured_at, data: value }, null, 2));
}
try { run(process.argv.slice(2)); }
catch (error) {
  if (error instanceof TypeError) { console.error(`${error.message}\nRun with --help for usage.`); process.exitCode = 2; }
  else { console.error(`Unable to read the reference snapshot: ${error.message}`); process.exitCode = 1; }
}

// The hosted Research MCP's merged tool surface (research/hosted-surface.mjs, build plan S3, 2026-11-26): the ~120
// offered research tools served as about 37 named, labelled tools. The real tool list is built in-process (source
// clients are constructed but no data source is called); routing is checked on stand-in tools.
import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { createResearchJobs } from '../research-jobs.mjs';
import { createSourceClients, researchTools } from '../research-mcp.mjs';
import { hostedSourceIds } from '../research/hosted-catalog.mjs';
import { offeredTools } from '../research/hosted-mcp-server.mjs';
import { RUN_TOOLS } from '../research/hosted-runs.mjs';
import { LEFT_OUT, SURFACE, hostedSurface, surfaceClasses } from '../research/hosted-surface.mjs';

const home = mkdtempSync(join(tmpdir(), 'hosted-surface-'));
const jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite') });
const { lookups, runs } = offeredTools(researchTools(jobs, {}, createSourceClients()), hostedSourceIds());
const offered = [...lookups, ...runs];
const byName = new Map(offered.map(t => [t.name, t]));
const merged = hostedSurface(offered);
const reached = entry => (entry.tool ? [entry.tool] : Object.values(entry.of));
test.after(async () => { await jobs.close?.(); rmSync(home, { recursive: true, force: true }); });

test('every offered tool is reached by exactly one merged tool, or left out with a reason', () => {
  const seen = new Map();
  for (const entry of SURFACE) for (const name of reached(entry)) seen.set(name, [...(seen.get(name) ?? []), entry.name]);
  for (const [name, why] of Object.entries(LEFT_OUT)) {
    assert.ok(byName.has(name), `${name} is left out but not offered`);
    assert.ok(why.length > 20, `${name} needs a reason`);
    assert.equal(seen.has(name), false, `${name} is both left out and reached`);
  }
  for (const tool of offered)
    if (!Object.hasOwn(LEFT_OUT, tool.name)) assert.deepEqual(seen.get(tool.name)?.length, 1, `${tool.name} is reached by ${JSON.stringify(seen.get(tool.name) ?? [])}`);
  for (const name of seen.keys()) assert.ok(byName.has(name), `${name} is not an offered tool`);
});

test('the surface is 30 to 40 namespaced tools, each with a title and explicit labels', () => {
  assert.ok(merged.length >= 30 && merged.length <= 40, `${merged.length} tools`);
  assert.equal(new Set(merged.map(t => t.name)).size, merged.length, 'names are unique');
  for (const tool of merged) {
    assert.match(tool.name, /^(market|perp|options|spot|thalex|prediction|onchain|defi|solana|lending|coin|news|research)_[a-z_]+$/, tool.name);
    assert.ok(tool.title?.length > 3, `${tool.name} has a title`);
    for (const hint of ['readOnlyHint', 'destructiveHint', 'openWorldHint'])
      assert.equal(typeof tool.annotations?.[hint], 'boolean', `${tool.name} sets ${hint}`);
    assert.ok(!['load_tools', 'call_tool'].includes(tool.name));
  }
});

test('no merged tool mixes price classes or reads with writes', () => {
  const classOf = name => RUN_TOOLS[name] ?? 'lookup';
  for (const entry of SURFACE) {
    const tools = reached(entry).map(n => byName.get(n));
    assert.equal(new Set(tools.map(t => classOf(t.name))).size, 1, `${entry.name} mixes price classes`);
    assert.equal(new Set(tools.map(t => t.annotations?.readOnlyHint === true)).size, 1, `${entry.name} mixes reads and writes`);
    const tool = merged.find(t => t.name === entry.name);
    const labelledRead = tools[0].annotations?.readOnlyHint === true;
    if (tool.annotations.readOnlyHint !== labelledRead)
      assert.equal(classOf(tools[0].name), 'free', `${entry.name}: only reads of the account's own saved work may be relabelled read-only`);
  }
});

test('Sentinel gets one price class per merged tool, and none for the old meta-tools', () => {
  const classes = surfaceClasses({ lookups, runs });
  assert.deepEqual(Object.keys(classes).sort(), merged.map(t => t.name).sort());
  for (const entry of SURFACE) assert.equal(classes[entry.name], RUN_TOOLS[reached(entry)[0]] ?? 'lookup', entry.name);
  assert.equal(classes.research_save_experiment, 'run');
  assert.equal(classes.research_list_experiments, 'free');
  assert.equal(classes.market_coins, 'lookup');
});

test('a merged tool runs the chosen tool without the choice, and checks that tool\'s own arguments', async () => {
  const calls = [];
  const stand = (name, properties, required) => ({ name, description: `${name} reads it. More words.`, inputSchema: { type: 'object', properties, required, additionalProperties: false }, annotations: { readOnlyHint: true }, handler: args => { calls.push([name, args]); return { name }; } });
  const tools = hostedSurface([
    stand('search_coingecko_coins', { query: { type: 'string' }, limit: { type: 'integer' } }, ['query']),
    stand('get_coingecko_quotes', { ids: { type: 'array', items: { type: 'string' } }, currency: { type: 'string' } }, ['ids']),
  ]);
  const coins = tools.find(t => t.name === 'market_coins');
  assert.deepEqual(coins.inputSchema.properties.view.enum, ['search', 'prices']);
  assert.deepEqual(coins.inputSchema.required, ['view']);
  assert.deepEqual(await coins.handler({ view: 'prices', ids: ['bitcoin'] }), { name: 'get_coingecko_quotes' });
  assert.deepEqual(calls, [['get_coingecko_quotes', { ids: ['bitcoin'] }]]);
  await assert.rejects(() => coins.handler({ view: 'search', ids: ['bitcoin'] }), /view "search": missing required argument "query"/);
  await assert.rejects(() => coins.handler({ view: 'prices', ids: ['bitcoin'], query: 'x' }), /view "prices": unknown argument "query"; accepted: ids, currency/);
  assert.match(coins.description, /"search": search_coingecko_coins reads it\. \(query\*, limit\)/);
});

test('the list a client receives stays within its budget, so a call fits the desk\'s peak-context budget', () => {
  // Every call carries the whole list (S4, 2026-11-27: at 65.5 KB the merged list cost twice the input tokens per
  // correct pick of the starter list). 56,000 characters leaves room for the question under the 60,000 peak budget.
  const wire = merged.map(({ name, title, description, inputSchema, annotations }) => ({ name, title, description, inputSchema, annotations }));
  const chars = JSON.stringify(wire).length;
  assert.ok(chars <= 56_000, `the merged list is ${chars} characters`);
});

test('a long choice sentence is cut at a clause, never inside a parenthesis', () => {
  const long = 'Read the most recent public fills for one perpetual on Hyperliquid (default; coins such as BTC, ETH, or builder markets) or Backpack: time and size. More.';
  const [tool] = hostedSurface([
    { name: 'search_coingecko_coins', description: long, inputSchema: { type: 'object', properties: {} }, annotations: { readOnlyHint: true }, handler: () => ({}) },
    { name: 'get_coingecko_quotes', description: 'Short. More.', inputSchema: { type: 'object', properties: {} }, annotations: { readOnlyHint: true }, handler: () => ({}) },
  ]);
  const line = tool.description.match(/"search": ([^"]*?) \(/)[1];
  assert.equal(line, 'Read the most recent public fills for one perpetual on Hyperliquid…');
});

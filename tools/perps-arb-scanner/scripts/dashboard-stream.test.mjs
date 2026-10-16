import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import vm from 'node:vm';

const html = readFileSync(new URL('../src/dashboard.html', import.meta.url), 'utf8');
const subscribeSource = html.slice(html.indexOf('async function subscribe('), html.indexOf('const esc ='));
const refreshAllSource = html.match(/function refreshAll\(\) \{[^\n]+\}/)[0];

test('refreshing the dashboard reloads signals for clients without stream permission', () => {
  let signals = 0;
  const context = vm.createContext({ refreshSignals: () => signals++, refreshStatus() {}, refreshStrategies() {}, refreshRoutes() {} });
  vm.runInContext(refreshAllSource + '\nrefreshAll();', context);
  assert.equal(signals, 1, 'read-only clients need a REST signal refresh');
});

test('each successful SSE connection requests a recovery snapshot', async () => {
  const end = new Error('end test');
  let ready = 0;
  let received = 0;
  const context = vm.createContext({
    headers: () => ({}), storedToken: () => '', $: () => ({}), TextDecoder,
    fetch: async () => new Response('event: signal\ndata: {"market":"SOL"}\n\n', { headers: { 'content-type': 'text/event-stream' } }),
    setTimeout: () => { throw end; },
  });
  vm.runInContext(subscribeSource, context);
  await assert.rejects(context.subscribe('/v1/stream', { ready: () => ready++, signal: () => received++ }), error => error === end);
  assert.equal(received, 1);
  assert.equal(ready, 1, 'reconnecting must recover observations missed during disconnect');
});

test('HTTP error bodies cannot publish stream observations', async () => {
  const end = new Error('end test');
  let received = 0;
  const context = vm.createContext({
    headers: () => ({}), storedToken: () => '', $: () => ({}), TextDecoder,
    fetch: async () => new Response('event: signal\ndata: {"market":"SOL"}\n\n', { status: 503, headers: { 'content-type': 'text/plain' } }),
    setTimeout: () => { throw end; },
  });
  vm.runInContext(subscribeSource, context);
  await assert.rejects(context.subscribe('/v1/stream', { signal: () => received++ }), error => error === end);
  assert.equal(received, 0, 'only successful event-stream responses may publish signals');
});

const signalRefreshSource = html.slice(html.indexOf('let signalsRefreshing ='), html.indexOf('function refreshAll()'));

test('REST recovery keeps concurrent stream events and removes replay duplicates', async () => {
  let complete;
  const initial = { route_key: 'a', observed_at_unix_ms: 10 };
  const concurrent = { route_key: 'b', observed_at_unix_ms: 20 };
  const context = vm.createContext({
    rows: [initial], MAX_ROWS: 500, renderSignals() {},
    api: () => new Promise(resolve => { complete = resolve; }),
  });
  vm.runInContext(signalRefreshSource, context);
  const refresh = context.refreshSignals();
  context.rows = [concurrent, initial];
  complete([{ ...concurrent }, { ...initial }]);
  await refresh;
  assert.deepEqual(Array.from(context.rows, row => row.route_key), ['b', 'a']);
  const second = context.refreshSignals();
  const newer = { route_key: 'c', observed_at_unix_ms: 30 };
  context.rows = [newer, ...context.rows];
  complete([{ ...concurrent }, { ...initial }]);
  await second;
  assert.deepEqual(Array.from(context.rows, row => row.route_key), ['c', 'b', 'a']);
});

test('stream permission rejection waits for a credential change before retrying', async () => {
  const end = new Error('end test');
  let token = 'read-only';
  let fetches = 0;
  let waits = 0;
  let ready = 0;
  const context = vm.createContext({
    headers: () => ({}), storedToken: () => token, $: () => ({}), TextDecoder,
    fetch: async () => {
      fetches++;
      return fetches === 1 ? new Response('', { status: 403 })
        : new Response('', { headers: { 'content-type': 'text/event-stream' } });
    },
    setTimeout: (resolve) => {
      waits++;
      if (waits === 2) token = 'stream-enabled';
      if (waits === 3) throw end;
      resolve();
    },
  });
  vm.runInContext(subscribeSource, context);
  await assert.rejects(context.subscribe('/v1/stream', { ready: () => ready++ }), error => error === end);
  assert.equal(fetches, 2, 'no repeated forbidden requests with unchanged credentials');
  assert.equal(ready, 1, 'new credentials can start the stream');
});

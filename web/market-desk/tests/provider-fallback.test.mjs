// Provider fallback: a turn whose provider is out of quota continues on the next signed-in provider, the limit is
// remembered until the reset time, and other errors are not hidden. Providers are fakes; the clock is injected.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createProviderRouter, isQuotaError, resetTime } from '../research/provider-fallback.mjs';

const LIMIT = 'Codex turn did not complete: You’ve hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at Nov 12th, 2026 3:36 PM.';
const NOW = Date.parse('Nov 8, 2026 9:00 AM');

function setup({ codex2 = false } = {}) {
  let clock = NOW;
  const calls = [];
  const fake = (name, behaviour) => async input => { calls.push(name); return behaviour(input); };
  const router = createProviderRouter({
    now: () => clock,
    available: name => name !== 'codex2' || codex2,
    calls: { codex: fake('codex', () => { throw new Error(LIMIT); }), codex2: fake('codex2', () => ({ content: 'from codex2' })), claude: fake('claude', () => ({ content: 'from claude' })) },
  });
  return { router, calls, advance: ms => { clock += ms; } };
}

test('a usage-limit message is a quota error with a reset time; other failures are not', () => {
  assert.equal(isQuotaError(new Error(LIMIT)), true);
  assert.equal(isQuotaError(new Error('Claude request failed; check Claude login status')), false);
  assert.equal(resetTime(LIMIT, NOW), Date.parse('Nov 12, 2026 3:36 PM'));
  assert.equal(resetTime('try again later', NOW), null);
});

test('a turn on a rate-limited Codex continues on Claude, says so, and later turns skip Codex until the reset', async () => {
  const { router, calls, advance } = setup();
  const switches = [];
  const first = router.forTurn('codex', { onSwitch: s => switches.push(s) });
  assert.deepEqual(await first.call({ messages: [] }), { content: 'from claude' });
  assert.equal(first.provider(), 'claude');
  assert.deepEqual(calls, ['codex', 'claude'], 'the same request is retried on the next provider');
  assert.equal(switches[0].to, 'claude');
  assert.equal(switches[0].until, Date.parse('Nov 12, 2026 3:36 PM'));
  calls.length = 0;
  const second = router.forTurn('codex', { onSwitch: s => switches.push(s) });
  await second.call({ messages: [] });
  assert.deepEqual(calls, ['claude'], 'a known limit is not hit again');
  assert.equal(switches.at(-1).reason, 'limited');
  advance(5 * 86400_000);
  calls.length = 0;
  await assert.rejects(router.forTurn('codex').call({ messages: [] }).then(() => { throw new Error('codex should be tried again after the reset'); }), /usage limit|tried again/);
  assert.equal(calls[0], 'codex', 'after the reset time Codex is tried first again');
});

test('the second ChatGPT account comes before Claude when it is signed in', async () => {
  const { router, calls } = setup({ codex2: true });
  assert.deepEqual(await router.forTurn('codex').call({}), { content: 'from codex2' });
  assert.deepEqual(calls, ['codex', 'codex2']);
});

test('an error that is not about quota is reported, not routed around', async () => {
  const router = createProviderRouter({ calls: { codex: async () => { throw new Error('Codex returned an invalid research response'); }, claude: async () => ({ content: 'x' }) } });
  await assert.rejects(router.forTurn('codex').call({}), /invalid research response/);
});

// 2026-11-18: with Codex and Claude both at their limits a turn moved to the Claude API key and billed it per token
// without a word. A metered provider now takes a turn after a limit only where the host allows it.
function metered(options = {}) {
  const calls = [], limited = name => async () => { calls.push(name); throw new Error(LIMIT); };
  const router = createProviderRouter({ now: () => NOW, available: name => name !== 'codex2', ...options,
    calls: { codex: limited('codex'), claude: limited('claude'), anthropic: async () => { calls.push('anthropic'); return { content: 'from the API key' }; } } });
  return { router, calls };
}

test('a quota error does not move a turn to a metered API key unless the host allows it', async () => {
  const { router, calls } = metered();
  await assert.rejects(router.forTurn('codex').call({}), error => {
    assert.equal(isQuotaError(error), true, 'the person still sees the provider\'s limit');
    assert.match(error.message, /Claude API is set up but bills per token.*RESEARCH_METERED_FALLBACK=1/);
    return true;
  });
  assert.deepEqual(calls, ['codex', 'claude'], 'the API key was never called');
});

test('a metered provider the person chose answers, and the host can allow it after a limit', async () => {
  const chosen = metered();
  assert.deepEqual(await chosen.router.forTurn('anthropic').call({}), { content: 'from the API key' });
  assert.deepEqual(chosen.calls, ['anthropic']);
  const allowed = metered({ meteredFallback: true }), switches = [];
  assert.deepEqual(await allowed.router.forTurn('codex', { onSwitch: s => switches.push(s.to) }).call({}), { content: 'from the API key' });
  assert.deepEqual(allowed.calls, ['codex', 'claude', 'anthropic']);
  assert.deepEqual(switches, ['claude', 'anthropic'], 'each move is announced');
});

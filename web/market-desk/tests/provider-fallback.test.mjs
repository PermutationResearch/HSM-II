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

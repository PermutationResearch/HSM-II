// Provider settings (provider-settings.mjs): a person's own API key goes to the secret store and never comes back out
// except to the provider calls; the other settings are a 0600 file; the environment still wins; and a call that names
// no provider gets the one last used, else the first that is ready. The secret store here is the in-memory one, so no
// test touches the real Keychain. Every key in this file is a made-up test value.
import test from 'node:test';
import assert from 'node:assert/strict';
import { chmodSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { KEY_PROVIDERS, createProviderSettings, defaultProvider, onPath } from '../research/provider-settings.mjs';
import { memorySecretStore } from '../secret-store.mjs';

const TEST_KEY = 'test-key-not-real-0123456789';
function setup(t, env = {}) {
  const home = mkdtempSync(join(tmpdir(), 'provider-settings-')), secrets = memorySecretStore();
  t.after(() => rmSync(home, { recursive: true, force: true }));
  return { home, secrets, settings: createProviderSettings({ home, secrets, env }), again: () => createProviderSettings({ home, secrets, env }) };
}

test('a saved key reaches the provider calls and nothing else: not the settings file, not the description', t => {
  const { home, secrets, settings, again } = setup(t);
  assert.deepEqual(settings.describe('anthropic'), { key: 'none', fields: {} });
  settings.save('anthropic', { key: `  ${TEST_KEY}  ` });
  assert.equal(settings.overlay().ANTHROPIC_API_KEY, TEST_KEY, 'trimmed, and handed to the provider calls');
  assert.deepEqual(settings.describe('anthropic'), { key: 'stored', fields: {} });
  assert.deepEqual(secrets.get(KEY_PROVIDERS.anthropic.secret), { key: TEST_KEY }, 'the key is in the secret store');
  const file = join(home, 'provider-settings.json');
  assert.equal(readFileSync(file, 'utf8').includes(TEST_KEY), false, 'and not in the settings file');
  assert.equal(statSync(file).mode & 0o777, 0o600);
  assert.equal(again().overlay().ANTHROPIC_API_KEY, TEST_KEY, 'a restarted desk reads it back from the secret store');
  settings.clear('anthropic');
  assert.equal(settings.overlay().ANTHROPIC_API_KEY, undefined);
  assert.equal(secrets.get(KEY_PROVIDERS.anthropic.secret), null);
  assert.deepEqual(settings.describe('anthropic'), { key: 'none', fields: {} });
});

test('the OpenAI and xAI APIs need only a key; the model is optional and the description shows its default', t => {
  const { settings } = setup(t);
  assert.throws(() => settings.save('grok', {}), /Enter the key/);
  settings.save('gpt', { key: TEST_KEY });
  assert.equal(settings.overlay().OPENAI_API_KEY, TEST_KEY);
  assert.equal(settings.overlay().RESEARCH_GPT_MODEL, undefined, 'no model saved, so the provider default applies');
  assert.deepEqual(settings.describe('gpt'), { key: 'stored', fields: { model: '' }, defaults: { model: 'gpt-6.2-sol' } });
  settings.save('gpt', { model: 'gpt-other' });
  assert.equal(settings.overlay().RESEARCH_GPT_MODEL, 'gpt-other', 'a chosen model is kept, and the stored key still counts');
});

test('an OpenAI-compatible server needs its address and model; its key is optional and kept apart from them', t => {
  const { home, settings } = setup(t);
  assert.throws(() => settings.save('openai', { key: TEST_KEY }), /also needs its base url/);
  assert.throws(() => settings.save('openai', { base_url: 'ftp://example.test', model: 'm' }), /http:\/\/ or https:\/\//);
  assert.throws(() => settings.save('openai', { base_url: 'https://user:pass@example.test/v1', model: 'm' }), /without a user name or password/);
  settings.save('openai', { base_url: 'http://127.0.0.1:1234/v1/', model: 'local-model' });
  assert.deepEqual(settings.describe('openai'), { key: 'none', fields: { base_url: 'http://127.0.0.1:1234/v1', model: 'local-model' } }, 'a local server needs no key');
  settings.save('openai', { key: TEST_KEY });
  const env = settings.overlay();
  assert.deepEqual([env.RESEARCH_OPENAI_BASE_URL, env.RESEARCH_OPENAI_MODEL, env.RESEARCH_OPENAI_API_KEY], ['http://127.0.0.1:1234/v1', 'local-model', TEST_KEY], 'a later save keeps the fields it did not name');
  assert.equal(readFileSync(join(home, 'provider-settings.json'), 'utf8').includes(TEST_KEY), false);
});

test('a key that is not one printable line is refused, and so is an unknown provider', t => {
  const { settings, secrets } = setup(t);
  for (const bad of ['short', 'has a space in the key', 'line\nbreak-0123456789', 12345678, 'x'.repeat(401)]) assert.throws(() => settings.save('anthropic', { key: bad }), /one line of 8 to 400 characters/, String(bad).slice(0, 20));
  assert.throws(() => settings.save('anthropic', {}), /Enter the key/);
  assert.throws(() => settings.save('codex', { key: TEST_KEY }), /Choose one of: Claude API, OpenAI-compatible, OpenAI API, xAI API \(Grok\)/);
  assert.equal(secrets.get(KEY_PROVIDERS.anthropic.secret), null, 'nothing was stored');
});

test('a value set in the environment wins over a stored one and is reported as such', t => {
  const { settings } = setup(t, { ANTHROPIC_API_KEY: 'from-the-environment-000', RESEARCH_OPENAI_MODEL: 'env-model', EMPTY: '' });
  settings.save('anthropic', { key: TEST_KEY });
  settings.save('openai', { base_url: 'https://example.test/v1', model: 'stored-model' });
  const env = settings.overlay();
  assert.equal(env.ANTHROPIC_API_KEY, 'from-the-environment-000');
  assert.equal(env.RESEARCH_OPENAI_MODEL, 'env-model');
  assert.equal(env.RESEARCH_OPENAI_BASE_URL, 'https://example.test/v1');
  assert.equal(settings.describe('anthropic').key, 'environment');
  assert.equal('EMPTY' in env, false, 'an empty variable is not a setting');
});

test('a secret store that cannot be read leaves the provider without a key instead of failing the desk', t => {
  const home = mkdtempSync(join(tmpdir(), 'provider-settings-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const blind = createProviderSettings({ home, env: {}, secrets: { get() { throw new Error('Keychain not reachable'); }, set() { throw new Error('could not save anthropic-api-key to the Keychain'); }, delete() {} } });
  assert.equal(blind.overlay().ANTHROPIC_API_KEY, undefined);
  assert.equal(blind.describe('anthropic').key, 'none');
  assert.throws(() => blind.save('anthropic', { key: TEST_KEY }), error => { assert.match(error.message, /could not be saved to this computer's secret store/); assert.equal(error.message.includes('anthropic-api-key'), false, 'the store\'s own error text is not passed on'); return true; });
});

test('the provider last used is remembered, and a call that names none gets it only while it is ready', t => {
  const { settings, again } = setup(t);
  assert.equal(settings.remembered(), null);
  settings.remember('anthropic'); settings.remember('anthropic');
  assert.equal(again().remembered(), 'anthropic');
  const ready = set => name => set.includes(name);
  assert.equal(defaultProvider({ ready: ready(['codex', 'anthropic']), remembered: 'anthropic' }), 'anthropic');
  assert.equal(defaultProvider({ ready: ready(['claude', 'openai']), remembered: 'anthropic' }), 'claude', 'the remembered one is not ready: first ready in order');
  assert.equal(defaultProvider({ ready: ready(['openai', 'ollama']) }), 'openai', 'a key-only desk gets its key provider, not a subscription tool');
  assert.equal(defaultProvider({ ready: ready([]) }), 'codex', 'with nothing ready the old default stands, and the turn says what is missing');
});

test('a command-line tool counts as present only when it can be started', t => {
  const dir = mkdtempSync(join(tmpdir(), 'on-path-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const tool = join(dir, 'fake-cli'), plain = join(dir, 'not-executable');
  writeFileSync(tool, '#!/bin/sh\n'); chmodSync(tool, 0o755); writeFileSync(plain, 'x'); chmodSync(plain, 0o644);
  assert.equal(onPath('fake-cli', { PATH: `/nonexistent:${dir}` }), true);
  assert.equal(onPath('not-executable', { PATH: dir }), false);
  assert.equal(onPath('fake-cli', { PATH: '/nonexistent' }), false);
  assert.equal(onPath(tool, {}), true, 'an absolute path is checked as given');
  assert.equal(onPath('', { PATH: dir }), false);
});

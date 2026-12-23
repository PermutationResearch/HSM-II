// Provider settings (owner, 2026-11-18): each install runs on the user's own API key. Until then a key could reach the
// desk only as an environment variable set before start, and every background call defaulted to a subscription CLI.
//
// A key is a secret: it goes to the desk's secret store (the login Keychain on macOS, secret-store.mjs) and is never
// returned by any function here except `overlay`, which the provider calls read. The address and model of an
// OpenAI-compatible server are plain settings in <home>/provider-settings.json (0600), with the provider last used.
// A variable set in the environment always wins over a stored value, so an owner's own setup is not overridden.
import { accessSync, chmodSync, constants, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { delimiter, isAbsolute, join } from 'node:path';
import { PROVIDER_INFO } from '../../research/models/providers.mjs';

/** The providers a person sets up with a key, and where each value goes. */
export const KEY_PROVIDERS = Object.freeze({
  anthropic: { label: 'Claude API', secret: 'anthropic-api-key', keyEnv: 'ANTHROPIC_API_KEY', fields: {} },
  openai: { label: 'OpenAI-compatible', secret: 'openai-api-key', keyEnv: 'RESEARCH_OPENAI_API_KEY', fields: { base_url: 'RESEARCH_OPENAI_BASE_URL', model: 'RESEARCH_OPENAI_MODEL' } },
  // OpenAI's and xAI's own APIs (2026-11-22): only a key is needed; the model is optional, with the provider module's default.
  ...Object.fromEntries(['gpt', 'grok'].map(id => [id, { label: PROVIDER_INFO[id].label, secret: `${id}-api-key`, keyEnv: PROVIDER_INFO[id].keyEnv, fields: { model: PROVIDER_INFO[id].modelEnv }, defaults: { model: PROVIDER_INFO[id].model } }])),
});
// A key provider whose only required setting is its key: saving it without one, when none is stored, is refused.
const KEY_ONLY = new Set(['anthropic', 'gpt', 'grok']);
/** Tried in this order when nothing was chosen: what the person already signed in to, then keys, then a local model. */
export const PROVIDER_ORDER = Object.freeze(['codex', 'claude', 'grok-cli', 'anthropic', 'openai', 'gpt', 'grok', 'ollama']);

const KEY = /^[\x21-\x7e]{8,400}$/;
const cleanText = (value, max) => (typeof value === 'string' && value.trim() && value.trim().length <= max && !/[\x00-\x1f\x7f]/.test(value) ? value.trim() : null);
function cleanUrl(value) {
  const text = cleanText(value, 300); if (!text) return null;
  try { const url = new URL(text); return /^https?:$/.test(url.protocol) && !url.username && !url.password ? text.replace(/\/+$/, '') : null; } catch { return null; }
}

/** The provider a call uses when none was named: the one last used if it is ready, else the first ready one. */
export function defaultProvider({ ready, remembered = null, order = PROVIDER_ORDER, fallback = 'codex' }) {
  if (remembered && ready(remembered)) return remembered;
  return order.find(name => ready(name)) ?? fallback;
}

/** Whether a command-line tool can be started: an absolute path that is executable, or a name found on PATH. */
export function onPath(command, env = process.env) {
  const runnable = path => { try { accessSync(path, constants.X_OK); return true; } catch { return false; } };
  if (!command) return false;
  if (isAbsolute(command)) return runnable(command);
  return String(env.PATH ?? '').split(delimiter).filter(Boolean).some(dir => runnable(join(dir, command)));
}

export function createProviderSettings({ home, secrets, env = process.env }) {
  const file = join(home, 'provider-settings.json');
  const read = () => { try { const value = JSON.parse(readFileSync(file, 'utf8')); return value && typeof value === 'object' && !Array.isArray(value) ? value : {}; } catch { return {}; } };
  const write = value => { mkdirSync(home, { recursive: true, mode: 0o700 }); writeFileSync(file, JSON.stringify(value, null, 1) + '\n', { mode: 0o600 }); chmodSync(file, 0o600); };
  // One Keychain read per key per process, until it is saved or cleared here.
  const keys = new Map();
  const storedKey = id => {
    if (!keys.has(id)) { let key = null; try { key = secrets.get(KEY_PROVIDERS[id].secret)?.key ?? null; } catch { key = null; } keys.set(id, typeof key === 'string' && KEY.test(key) ? key : null); }
    return keys.get(id);
  };
  const known = id => { if (!Object.hasOwn(KEY_PROVIDERS, id)) throw new Error(`Choose one of: ${Object.values(KEY_PROVIDERS).map(p => p.label).join(', ')}`); return KEY_PROVIDERS[id]; };

  /** Saves a provider's key and settings. A field left out keeps its stored value; the key is never echoed back. */
  function save(id, { key, ...fields } = {}) {
    const provider = known(id), settings = read(), next = { ...(settings[id] ?? {}) };
    for (const name of Object.keys(provider.fields)) {
      if (fields[name] === undefined) continue;
      const value = name === 'base_url' ? cleanUrl(fields[name]) : cleanText(fields[name], 120);
      if (!value) throw new Error(name === 'base_url' ? 'Enter the server address as http:// or https://, without a user name or password' : `Enter a ${name} of up to 120 characters`);
      next[name] = value;
    }
    for (const name of Object.keys(provider.fields)) if (!next[name] && !env[provider.fields[name]] && !provider.defaults?.[name]) throw new Error(`${provider.label} also needs its ${name.replace('_', ' ')}`);
    if (key !== undefined) {
      if (typeof key !== 'string' || !KEY.test(key.trim())) throw new Error('Enter the key as one line of 8 to 400 characters, with no spaces');
      // The store's own error can quote the command it ran; say only that the save failed.
      try { secrets.set(provider.secret, { key: key.trim() }); } catch { throw new Error('The key could not be saved to this computer\'s secret store from the running desk'); }
      keys.set(id, key.trim());
    } else if (KEY_ONLY.has(id) && !storedKey(id) && !env[provider.keyEnv]) throw new Error('Enter the key');
    write({ ...settings, [id]: next });
  }

  /** Removes a provider's stored key and settings. Environment variables are not touched. */
  function clear(id) {
    const provider = known(id), settings = read();
    try { secrets.delete(provider.secret); } catch { /* nothing stored */ }
    keys.set(id, null); delete settings[id]; write(settings);
  }

  /** The environment the provider calls read: stored values first, then whatever the real environment sets. */
  function overlay() {
    const stored = {}, settings = read();
    for (const [id, provider] of Object.entries(KEY_PROVIDERS)) {
      const key = storedKey(id); if (key) stored[provider.keyEnv] = key;
      for (const [name, variable] of Object.entries(provider.fields)) if (settings[id]?.[name]) stored[variable] = settings[id][name];
    }
    return { ...stored, ...Object.fromEntries(Object.entries(env).filter(([, value]) => value !== undefined && value !== '')) };
  }

  /** What the page may know about a key provider: where its values come from, never the key. */
  function describe(id) {
    const provider = known(id), settings = read()[id] ?? {};
    return { key: env[provider.keyEnv] ? 'environment' : storedKey(id) ? 'stored' : 'none', fields: Object.fromEntries(Object.entries(provider.fields).map(([name, variable]) => [name, env[variable] || settings[name] || ''])), ...(provider.defaults ? { defaults: provider.defaults } : {}) };
  }

  // Read once and kept in memory: this is asked on every call that names no provider, including the wake of a
  // conversation the instant a background task ends, where a file read would sit between two steps a test watches.
  let last;
  const remembered = () => (last === undefined ? (last = cleanText(read().last_provider, 40)) : last);
  function remember(id) { const name = cleanText(id, 40); if (!name || name === remembered()) return; write({ ...read(), last_provider: name }); last = name; }
  return { save, clear, overlay, describe, remember, remembered };
}

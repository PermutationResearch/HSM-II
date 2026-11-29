// Hosted mode (2026-11-23, hosting plan Phase 2): one customer's desk on a hosted machine, reached only through Sentinel,
// the gateway that holds the account, the Research Chat credits and every model provider key.
//
// On with RESEARCH_HOSTED=1. A hosted desk:
// - thinks only through the gateway's model proxy (RESEARCH_MODEL_GATEWAY), on the desk token Sentinel issued
//   (RESEARCH_DESK_TOKEN). The token lives in memory, not in the environment, so nothing the desk starts inherits it.
//   Provider keys in the environment are refused: a hosted desk never holds one.
// - offers no plan sign-in (the Codex, Claude and Grok apps) and saves no keys: Anthropic forbids a server holding a
//   customer's Claude subscription, and the customer's machine is not this one.
// - is served at /<RESEARCH_GATEWAY_SECRET>/ instead of a token file, so only the gateway can reach it, and accepts
//   POSTs from the gateway's public address (RESEARCH_PUBLIC_ORIGIN) instead of 127.0.0.1.
// - leaves out every tool that reads the owner's own machine or accounts: the Trenches desk, Sextant, the Greeks.live
//   RFQ view, London Strategic Edge, THELMA, the daily forecast, V-Lab, and the Pinechart, Ironflow and flow-screener
//   tools. Which public sources a hosted desk may offer is a licence decision, not made here.
// - tells the person plainly when the account is out of credits (models/providers.mjs `creditsGateway`).

import { timingSafeEqual } from 'node:crypto';
import { SOURCE_MANIFESTS } from '../../research/sources/index.mjs';
import { memorySecretStore } from '../secret-store.mjs';
import { KEY_PROVIDERS } from './provider-settings.mjs';

/** The model providers a hosted desk can think with, in the order the desk picks one. */
export const HOSTED_PROVIDERS = Object.freeze(['anthropic', 'gpt', 'grok']);

/** The gateway's path for each provider; the desk appends /messages or /responses. */
const GATEWAY_PATHS = Object.freeze({ anthropic: '/anthropic', gpt: '/openai', grok: '/xai' });
const BASE_ENV = Object.freeze({ anthropic: 'RESEARCH_ANTHROPIC_BASE_URL', gpt: 'RESEARCH_GPT_BASE_URL', grok: 'RESEARCH_GROK_BASE_URL' });
const PROVIDER_KEY_ENV = Object.freeze(['ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'XAI_API_KEY', 'RESEARCH_OPENAI_API_KEY']);

/** Sources that read the owner's machine, accounts or private data. */
export const OWNER_SOURCES = Object.freeze(['desk-mcp', 'sextant', 'greeks-live-rfq', 'london-strategic-edge', 'daily-forecast', 'thelma']);
/** Host tools that read the owner's machine or accounts and belong to no source manifest. */
const OWNER_HOST_TOOLS = Object.freeze(['get_volatility', 'get_daily_crypto_forecast', 'flow_state', 'flow_screen', 'flow_watch']);
const OWNER_TOOL_PATTERN = /pinechart|ironflow/;

/** Page actions a hosted desk refuses: plan sign-in and saving keys. */
const REFUSED_POSTS = Object.freeze(['/sign-in', '/provider-settings', '/provider-settings-clear']);

const SECRET = /^[A-Za-z0-9_-]{32,128}$/;
const DESK_TOKEN = /^[\x21-\x7e]{20,400}$/;
// Plain http is allowed only to this machine: loopback, or the names a container runtime (Docker, colima/Lima) gives
// the developer's own computer from inside a container. Those names do not exist in public DNS.
const THIS_MACHINE = new Set(['127.0.0.1', 'localhost', '[::1]', 'host.docker.internal', 'host.lima.internal']);

/** An http(s) address without credentials; plain http only on this machine. */
function address(value, name, problems, { originOnly = false } = {}) {
  let url;
  try { url = new URL(String(value ?? '').trim()); } catch { problems.push(`${name} must be an address such as https://example.com`); return null; }
  const local = url.protocol === 'http:' && THIS_MACHINE.has(url.hostname);
  if ((url.protocol !== 'https:' && !local) || url.username || url.password) { problems.push(`${name} must be an https address without credentials (plain http only to this machine)`); return null; }
  if (originOnly && (url.pathname !== '/' || url.search || url.hash)) { problems.push(`${name} must be an origin only, such as https://chat.example.com`); return null; }
  return originOnly ? url.origin : url.href.replace(/\/+$/, '');
}

/**
 * The hosted settings, or null when RESEARCH_HOSTED is not 1. Every problem is reported at once, and the desk does
 * not start with any of them.
 */
export function hostedSettings(env = process.env) {
  if (env.RESEARCH_HOSTED !== '1') return null;
  const problems = [];
  if (env.RESEARCH_OWNER_DESK === '1') problems.push('RESEARCH_OWNER_DESK cannot be on in a hosted desk');
  const secret = String(env.RESEARCH_GATEWAY_SECRET ?? '').trim();
  if (!SECRET.test(secret)) problems.push('RESEARCH_GATEWAY_SECRET must be 32 to 128 letters, digits, - or _');
  const deskToken = String(env.RESEARCH_DESK_TOKEN ?? '').trim();
  if (!DESK_TOKEN.test(deskToken)) problems.push('RESEARCH_DESK_TOKEN must be the desk token the gateway issued');
  const publicOrigin = address(env.RESEARCH_PUBLIC_ORIGIN, 'RESEARCH_PUBLIC_ORIGIN', problems, { originOnly: true });
  const gateway = address(env.RESEARCH_MODEL_GATEWAY, 'RESEARCH_MODEL_GATEWAY', problems);
  for (const name of PROVIDER_KEY_ENV) if (String(env[name] ?? '').trim()) problems.push(`a hosted desk reaches models only through its desk token: unset ${name}`);
  if (problems.length) throw new Error(`Hosted desk settings: ${problems.join('; ')}`);
  return Object.freeze({ secret, deskToken, publicOrigin, gateway, listenHost: String(env.RESEARCH_LISTEN_HOST ?? '').trim() || '0.0.0.0' });
}

/** Base addresses that send each provider's calls to the gateway; they are not secret. */
export function hostedProviderEnv(settings) {
  return Object.fromEntries(HOSTED_PROVIDERS.map(id => [BASE_ENV[id], `${settings.gateway}${GATEWAY_PATHS[id]}`]));
}

/** A secret store holding the desk token as each hosted provider's key, in memory only. */
export function hostedSecretStore(settings) {
  const store = memorySecretStore();
  for (const id of HOSTED_PROVIDERS) store.set(KEY_PROVIDERS[id].secret, { key: settings.deskToken });
  return store;
}

/** Removes the settings that must not reach anything the desk starts. */
export function scrubHostedEnv(env = process.env) {
  delete env.RESEARCH_DESK_TOKEN;
  delete env.RESEARCH_GATEWAY_SECRET;
}

let ownerNames = null;
/** Every tool name that reads the owner's machine or accounts. */
export function ownerToolNames() {
  if (!ownerNames) {
    ownerNames = new Set(OWNER_HOST_TOOLS);
    for (const manifest of SOURCE_MANIFESTS)
      if (OWNER_SOURCES.includes(manifest.id)) for (const tool of manifest.tools ?? []) ownerNames.add(typeof tool === 'string' ? tool : tool.name);
  }
  return ownerNames;
}

export const isOwnerTool = name => ownerToolNames().has(name) || OWNER_TOOL_PATTERN.test(String(name));

/** Drops owner tools from the desk's own tool list in place, so every view of that list loses them. */
export function withoutOwnerTools(tools) {
  for (let i = tools.length - 1; i >= 0; i--) if (isOwnerTool(tools[i]?.name)) tools.splice(i, 1);
  return tools;
}

/** True when a request path starts with /<secret>/; compared in constant time. */
export function hostedPathAllowed(url, settings) {
  const path = String(url ?? '');
  if (!path.startsWith('/')) return false;
  const end = path.indexOf('/', 1);
  if (end < 0) return false;
  const given = Buffer.from(path.slice(1, end)), expected = Buffer.from(settings.secret);
  return given.length === expected.length && timingSafeEqual(given, expected);
}

/** True for a page action a hosted desk refuses, given the path after /<secret>. */
export const hostedRefusedPost = path => REFUSED_POSTS.includes(path);

/**
 * The page with only the hosted providers in its model picker: the plan apps' entries (Model A, Model B and any
 * second Codex account) go, and the first remaining entry is selected.
 */
export function hostedPage(page) {
  let text = String(page)
    .replace(/<option value="(?:codex|codex2|claude|grok-cli)">[^<]*<\/option>/g, '')
    .replace(/<button type="button" role="option" data-provider="(?:codex|codex2|claude|grok-cli)"[^>]*>[^<]*<span[^<]*<\/span><\/button>/g, '');
  let first = true;
  text = text.replace(/(<button type="button" role="option" data-provider="[^"]+") aria-selected="(?:true|false)"/g, (_, head) => {
    const selected = first; first = false;
    return `${head} aria-selected="${selected}"`;
  });
  return text;
}

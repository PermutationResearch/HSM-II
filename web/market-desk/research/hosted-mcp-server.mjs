// Hosted Research MCP (hosted Research MCP plan M1 and M3, 2026-11-24): the research chat's lookups and research runs
// for other people's assistants, as one shared service behind Sentinel. No model runs here: the customer's assistant
// does the thinking, and Sentinel holds the accounts, keys, credits and limits.
//
// Sentinel is the only caller. Every request needs `Authorization: Bearer <RESEARCH_MCP_GATEWAY_SECRET>` at /mcp, and a
// request with an Origin header (a browser page) is refused (createHearthMcpHttpServer, Streamable HTTP, stateless JSON).
// Each message names its account in `x-research-account`, which Sentinel sets from the customer's key.
//
// What is offered is decided once at start: read-only lookups whose every declared source is served
// (hosted-catalog.mjs), and the research runs (hosted-runs.mjs). Each account gets its own research home,
// accounts/<id>/research.sqlite, so the experiments it saves are its own; its tools are built on its first call, and
// the least recently used account is closed past OPEN_ACCOUNTS. Every account reads through one set of source clients
// (createSourceClients), because all calls leave from this one server: a client per account would multiply upstream
// requests and keep rate pacers that cannot see each other. Only an account's store is its own. The offered tools are
// served as one fixed list of merged tools (hosted-surface.mjs), each with a title and a read/write label, so there is
// nothing to load and no tool runs another by name. `research/tool_classes` gives Sentinel each tool's price class.
//
// Settings: RESEARCH_MCP_GATEWAY_SECRET (32 to 128 letters, digits, - or _; removed from the environment at start),
// RESEARCH_MCP_PORT (8132), RESEARCH_MCP_HOST (127.0.0.1), RESEARCH_HOSTED_SOURCES (hosted-catalog.mjs), and
// MARKET_DESK_HOME for the service's own folder.

import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { deskHome } from '../desk-home.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { createSourceClients, researchTools } from '../research-mcp.mjs';
import { handleMcpMessage } from '../../research/core/mcp-rpc.mjs';
import { createHearthMcpHttpServer } from './hearth-mcp-server.mjs';
import { hostedSourceIds, hostedTools } from './hosted-catalog.mjs';
import { hostedRunTools } from './hosted-runs.mjs';
import { hostedSurface, surfaceClasses } from './hosted-surface.mjs';

export const HOSTED_MCP_PATH = '/mcp';
export const DEFAULT_PORT = 8132;
/** Accounts whose tools and store stay open at once. */
export const OPEN_ACCOUNTS = 64;
/** What an account id may look like; it names a folder, so nothing else is accepted. */
export const ACCOUNT = /^[A-Za-z0-9_-]{1,64}$/;
const SECRET = /^[A-Za-z0-9_-]{32,128}$/;
const SERVER_INFO = Object.freeze({ name: 'research', version: '1' });
/** What the service tells a client in initialize; the routing eval sends the same. */
export const HOSTED_INSTRUCTIONS = 'Market data and research runs. Most tools name one choice argument (view, source, venue, family, check...); its values and the arguments each value takes are listed in the tool description, with * marking required ones.';

/** The offered tools of one research-tools set: the served lookups and the research runs. */
export function offeredTools(all, sourceIds) {
  const { offered: lookups, left } = hostedTools(all, sourceIds);
  const runs = hostedRunTools(all, sourceIds);
  return { lookups, runs, left, offered: [...lookups, ...runs] };
}

/** One research home and tool set per account, built on first use over the shared `clients`, least recently used closed past `limit`. */
export function createHostedAccounts({ home, sourceIds, clients = createSourceClients(), build = jobs => researchTools(jobs, {}, clients), open = createResearchJobs, limit = OPEN_ACCOUNTS }) {
  const held = new Map();
  return {
    forAccount(account) {
      if (!ACCOUNT.test(String(account))) throw new Error('unknown account');
      let entry = held.get(account);
      if (entry) held.delete(account);
      else {
        const jobs = open({ dbPath: join(home, 'accounts', account, 'research.sqlite') });
        const { offered } = offeredTools(build(jobs), sourceIds);
        entry = { jobs, offered, tools: hostedSurface(offered) };
        if (held.size >= limit) {
          const [oldest, gone] = held.entries().next().value;
          held.delete(oldest);
          gone.jobs.close?.();
        }
      }
      held.set(account, entry);
      return entry;
    },
    open: () => held.size,
    async close() { for (const entry of held.values()) await entry.jobs.close?.(); held.clear(); },
  };
}

/** Replies with each account's merged tools; callers share no state. */
export function createHostedResearchMcp({ accounts, classes }) {
  return async function respond(message, request) {
    if (message?.method === 'research/tool_classes') return { jsonrpc: '2.0', id: message.id ?? null, result: { classes } };
    const account = String(request?.headers?.['x-research-account'] ?? '');
    if (!ACCOUNT.test(account)) return message?.id === undefined ? null : { jsonrpc: '2.0', id: message.id, error: { code: -32602, message: 'This service answers only for an account' } };
    const { tools } = accounts.forAccount(account);
    return handleMcpMessage(message, { tools, serverInfo: SERVER_INFO, instructions: HOSTED_INSTRUCTIONS });
  };
}

/** The gateway secret from the environment, checked, then removed so nothing started later inherits it. */
export function gatewaySecret(env = process.env) {
  const secret = String(env.RESEARCH_MCP_GATEWAY_SECRET ?? '').trim();
  if (!SECRET.test(secret)) throw new Error('RESEARCH_MCP_GATEWAY_SECRET must be 32 to 128 letters, digits, - or _');
  delete env.RESEARCH_MCP_GATEWAY_SECRET;
  return secret;
}

async function main() {
  const secret = gatewaySecret();
  const sourceIds = hostedSourceIds(), home = deskHome();
  // The offer is the same for every account: work it out once from a tool set no account uses.
  const clients = createSourceClients();
  const template = createResearchJobs({ dbPath: join(home, 'template', 'research.sqlite') });
  const { lookups, runs, left } = offeredTools(researchTools(template, {}, clients), sourceIds);
  await template.close?.();
  const accounts = createHostedAccounts({ home, sourceIds, clients });
  const classes = surfaceClasses({ lookups, runs });
  const respond = createHostedResearchMcp({ accounts, classes });
  const http = createHearthMcpHttpServer({ token: secret, respond });
  const port = Number(process.env.RESEARCH_MCP_PORT ?? DEFAULT_PORT), host = process.env.RESEARCH_MCP_HOST ?? '127.0.0.1';
  http.listen(port, host, () => {
    const { port: bound } = http.address();
    process.stdout.write(`Research MCP (hosted): http://${host}:${bound}${HOSTED_MCP_PATH} · ${Object.keys(classes).length} tools over ${lookups.length} lookups and ${runs.length} research-run tools from ${sourceIds.length} sources · tools not offered as lookups ${JSON.stringify(left)}\n`);
  });
  const stop = () => http.close(async () => { await accounts.close(); process.exit(0); });
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main();

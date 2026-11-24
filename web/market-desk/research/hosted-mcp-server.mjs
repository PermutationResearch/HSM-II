// Hosted Research MCP (hosted Research MCP plan M1, 2026-11-24): the research chat's read-only lookups for other
// people's assistants, as one shared service behind Sentinel. No model runs here: the customer's assistant does the
// thinking, and Sentinel holds the accounts, keys, credits and limits.
//
// Sentinel is the only caller. Every request needs `Authorization: Bearer <RESEARCH_MCP_GATEWAY_SECRET>` at /mcp, and a
// request with an Origin header (a browser page) is refused (createHearthMcpHttpServer, Streamable HTTP, stateless JSON).
//
// What is offered is decided once at start (hosted-catalog.mjs): read-only tools whose every declared source is cleared
// for redistribution, never the owner's own tools. Stateless HTTP has no channel for list-change notices, so each
// message gets a fresh starter session (mcp-starter.mjs, stream: false): load_tools describes a group, call_tool runs
// any offered tool, and nothing one caller loads is seen by another. Up to LIST_ALL_UP_TO tools are listed whole.
//
// Settings: RESEARCH_MCP_GATEWAY_SECRET (32 to 128 letters, digits, - or _; removed from the environment at start),
// RESEARCH_MCP_PORT (8132), RESEARCH_MCP_HOST (127.0.0.1), RESEARCH_HOSTED_SOURCES (hosted-catalog.mjs), and
// MARKET_DESK_HOME for the service's own store.

import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { deskHome } from '../desk-home.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { researchTools } from '../research-mcp.mjs';
import { createHearthMcpHttpServer } from './hearth-mcp-server.mjs';
import { hostedSourceIds, hostedTools } from './hosted-catalog.mjs';
import { createStarterSession } from './mcp-starter.mjs';

export const HOSTED_MCP_PATH = '/mcp';
export const DEFAULT_PORT = 8132;
/** A list this short is sent whole; a longer one starts from the starter set. */
export const LIST_ALL_UP_TO = 25;
const SECRET = /^[A-Za-z0-9_-]{32,128}$/;
const SERVER_INFO = Object.freeze({ name: 'research', version: '1' });

/** Replies for the offered tools: a fresh starter session per message, so callers share no state. */
export function createHostedResearchMcp({ tools }) {
  const all = tools.length <= LIST_ALL_UP_TO;
  return async function respond(message) {
    const session = createStarterSession(tools, { all, stream: false });
    const [reply] = await session.handle(message, { serverInfo: SERVER_INFO, ...(session.instructions ? { instructions: session.instructions } : {}) });
    return reply ?? null;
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
  const sourceIds = hostedSourceIds();
  const jobs = createResearchJobs({ dbPath: join(deskHome(), 'research.sqlite') });
  const { offered, left } = hostedTools(researchTools(jobs), sourceIds);
  const http = createHearthMcpHttpServer({ token: secret, respond: createHostedResearchMcp({ tools: offered }) });
  const port = Number(process.env.RESEARCH_MCP_PORT ?? DEFAULT_PORT), host = process.env.RESEARCH_MCP_HOST ?? '127.0.0.1';
  http.listen(port, host, () => {
    const { port: bound } = http.address();
    process.stdout.write(`Research MCP (hosted): http://${host}:${bound}${HOSTED_MCP_PATH} · ${offered.length} tools from ${sourceIds.length} cleared sources · left out ${JSON.stringify(left)}\n`);
  });
  const stop = () => http.close(async () => { await jobs.close?.(); process.exit(0); });
  process.on('SIGTERM', stop);
  process.on('SIGINT', stop);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main();

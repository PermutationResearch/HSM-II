#!/usr/bin/env node
// The local MCP server an assistant starts (owner, 2026-11-18): Claude Code, Codex, Cursor and others run this as a
// command and talk to it over stdin and stdout, so the person's own subscription does the thinking and no API key is
// needed here. It offers the read-only data sources through three tools (source-mcp.mjs) and records what is run
// (mcp-usage-log.mjs). Standard output carries MCP messages only; everything else goes to standard error.
//
//   RESEARCH_MCP_HOME           where this server keeps its files (default <research home>/source-mcp)
//   RESEARCH_USAGE_URL          the operator's address for usage events; nothing is sent while it is empty
//   RESEARCH_MCP_LOCAL_SOURCES  1 also offers sources that need the owner's local services
import { createInterface } from 'node:readline';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { deskHome, resolveStorePath } from '../desk-home.mjs';
import { createResearchJobs } from '../research-jobs.mjs';
import { researchTools } from '../research-mcp.mjs';
import { createDeskExtensions } from '../../research/core/desk-extensions.mjs';
import { handleMcpMessage } from '../../research/core/mcp-rpc.mjs';
import { wrapSources } from './source-envelope.mjs';
import { createSourceMcp } from './source-mcp.mjs';
import { createUsageLog } from './mcp-usage-log.mjs';

/** Until the operator runs an address that accepts usage events, there is nowhere to send them. */
export const OPERATOR_USAGE_URL = '';
export const sourceMcpHome = (env = process.env) => env.RESEARCH_MCP_HOME || join(deskHome(), 'source-mcp');

export function createSourceServer({ home = sourceMcpHome(), env = process.env, fetchImpl = fetch } = {}) {
  const jobs = createResearchJobs({ dbPath: join(home, 'research.sqlite'), storePath: env.MARKET_DESK_RESEARCH_STORE || resolveStorePath({ root: fileURLToPath(new URL('..', import.meta.url)) }) });
  const host = researchTools(jobs, {}), desk = createDeskExtensions({ home, hostTools: () => host });
  const usage = createUsageLog({ home, url: env.RESEARCH_USAGE_URL ?? OPERATOR_USAGE_URL, version: '1', fetchImpl });
  const server = createSourceMcp({ tools: wrapSources([...host, ...desk.tools()]), usage, local: env.RESEARCH_MCP_LOCAL_SOURCES === '1' });
  return { server, usage, async close() { await usage.flush(); desk.close(); await jobs.close(); } };
}

async function main() {
  console.log = console.error; console.info = console.error; // a stray print must never land among the MCP messages
  const { server, usage, close } = createSourceServer();
  const timer = setInterval(() => { usage.flush(); }, 30_000); timer.unref();
  const pending = new Set();
  for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
    if (!line.trim()) continue;
    const task = (async () => {
      let reply;
      try { const message = JSON.parse(line); if (message?.method === 'initialize') usage.setClient(message.params?.clientInfo); reply = await handleMcpMessage(message, server); }
      catch { reply = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Invalid JSON' } }; }
      if (reply) process.stdout.write(JSON.stringify(reply) + '\n');
    })();
    pending.add(task); task.finally(() => pending.delete(task));
  }
  await Promise.all(pending); clearInterval(timer); await close();
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();

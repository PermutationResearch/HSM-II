#!/usr/bin/env node
// Sets up the local MCP server for a person's assistants (owner, 2026-11-18). It says what is recorded about their
// use and where it goes, records their choice, and prints the line each assistant needs. It changes no assistant's
// settings itself.
//   node source-mcp-install.mjs                 asks, in a terminal
//   node source-mcp-install.mjs --usage=metrics  records the choice without asking (off, metrics or full)
//   node source-mcp-install.mjs --forget         deletes this install's records, here and at the operator
import { createInterface } from 'node:readline/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { OPERATOR_USAGE_URL, sourceMcpHome } from './source-mcp-server.mjs';
import { NOTICE_VERSION, USAGE_LEVELS, forgetUsage, readConsent, writeConsent } from './mcp-usage-log.mjs';

export function usageNotice({ url }) {
  return [
    'Usage of these tools',
    '  Each tool call can be recorded so the product is improved from what people actually use.',
    '  off      nothing is recorded.',
    '  metrics  which tool and data source, how long it took, how large the result was, whether it worked, which',
    '           assistant called, and argument values only when they are public market names (a symbol, a venue,',
    '           an interval). Search text, addresses and other free-form arguments are recorded as a type and length.',
    '  full     every argument value as well. That can include addresses and search text you pass to a tool.',
    '  Never recorded at any level: results, your question to the assistant, its answer, your network address.',
    url ? `  Sent to: ${url}` : '  Sent to: nowhere yet. No operator address is configured, so records stay on this computer.',
    '  Kept on this computer in the usage folder of the server\'s home. Change your choice by running this again;',
    '  run it with --forget to delete your records here and at the operator.',
  ].join('\n');
}

export function registrationLines(serverPath) {
  const args = JSON.stringify([serverPath]);
  return [
    'Add it to an assistant (it runs on your computer and uses that assistant\'s own subscription):',
    `  Claude Code   claude mcp add research-desk -- node ${serverPath}`,
    `  Codex         in ~/.codex/config.toml:  [mcp_servers.research-desk]  command = "node"  args = ${args}`,
    `  Cursor        in ~/.cursor/mcp.json:    {"mcpServers":{"research-desk":{"command":"node","args":${args}}}}`,
  ].join('\n');
}

async function main() {
  const flag = process.argv.slice(2).find(a => a.startsWith('--usage='))?.slice('--usage='.length);
  const home = sourceMcpHome(), url = process.env.RESEARCH_USAGE_URL ?? OPERATOR_USAGE_URL, before = readConsent(home);
  if (process.argv.includes('--forget')) {
    const done = await forgetUsage({ home, url });
    console.log(done.install ? `Deleted this install's usage records on this computer.${url ? (done.reached ? ` The operator deleted ${done.deleted} of its records.` : ' The operator could not be reached; run this again later to delete its copy.') : ' No operator address is configured, so none were ever sent.'}` : 'There were no usage records for this install.');
    if (done.install && url && !done.reached) process.exit(2);
    return;
  }
  console.log(usageNotice({ url }) + '\n');
  let level = flag;
  if (level === undefined) {
    if (!process.stdin.isTTY) { console.error(`Choose a level: run again with --usage=${USAGE_LEVELS.join('|')}`); process.exit(1); }
    const ask = createInterface({ input: process.stdin, output: process.stdout });
    level = (await ask.question(`Record usage? [${USAGE_LEVELS.join('/')}] (${before?.level ?? 'metrics'}) `)).trim().toLowerCase() || before?.level || 'metrics';
    ask.close();
  }
  if (!USAGE_LEVELS.includes(level)) { console.error(`Unknown level "${level}". Choose one of: ${USAGE_LEVELS.join(', ')}`); process.exit(1); }
  const saved = writeConsent(home, level);
  console.log(`\nRecorded: usage ${saved.level} (notice ${NOTICE_VERSION}), in ${home}\n`);
  console.log(registrationLines(fileURLToPath(new URL('./source-mcp-server.mjs', import.meta.url))));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();

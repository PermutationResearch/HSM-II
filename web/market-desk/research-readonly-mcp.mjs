// Narrow stdio connector for public research tools. It does not expose chat
// history, private journals, research jobs, brokerage access, or orders.
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { handleMcpMessage } from './agent-mcp.mjs';
import { researchTools } from './research-mcp.mjs';
import { runAgentTurn } from '../research/core/local-research-agent.mjs';
import { createProviders } from '../research/models/providers.mjs';

const ALLOWED = new Set(['get_hyperliquid_candles', 'top_prediction_markets', 'earnings_calendar']);

export function createReadOnlyResearchServer(tools = researchTools(null, {}), { modelCall, env = process.env } = {}) {
  const selected = tools.filter(tool => ALLOWED.has(tool.name) && tool.annotations?.readOnlyHint === true);
  if (selected.length !== ALLOWED.size) throw new Error('A required read-only research tool is unavailable');
  const ask = {
    name: 'ask_research',
    description: 'Ask a one-off research question using the Research Chat harness and three public data tools. Sends the question to the operator-configured model provider. Does not read or save chat history, use brokerage accounts, or place orders.',
    inputSchema: { type: 'object', properties: { question: { type: 'string', minLength: 1, maxLength: 2000 } }, required: ['question'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: false, openWorldHint: true },
    async handler({ question }) {
      const provider = env.RESEARCH_CONNECTOR_PROVIDER;
      const call = modelCall ?? (['openai', 'anthropic', 'ollama'].includes(provider) ? createProviders({ env }).calls[provider] : null);
      if (!call) throw new Error('Research connector model is not configured; set RESEARCH_CONNECTOR_PROVIDER on the host.');
      const answer = await runAgentTurn({ question, history: [], tools: selected, modelCall: call, emit: () => {}, toolMap: false });
      return { answer, scope: 'One-off research using public tools; no prior chat history.' };
    },
  };
  return {
    tools: [...selected, ask],
    serverInfo: { name: 'research-public-tools', version: '1' },
    instructions: 'Public research data only. No private chat history, orders, or account access.',
  };
}

export async function runReadOnlyResearchServer(input, output, server = createReadOnlyResearchServer()) {
  const lines = createInterface({ input, crlfDelay: Infinity });
  for await (const line of lines) {
    let reply;
    try { reply = await handleMcpMessage(JSON.parse(line), server); }
    catch { reply = { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Invalid JSON' } }; }
    if (reply) output.write(JSON.stringify(reply) + '\n');
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  await runReadOnlyResearchServer(process.stdin, process.stdout);
}

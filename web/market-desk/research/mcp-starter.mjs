// Starter tools for the stdio research MCP (2026-11-23). A client used to get all 228 tools (167 KB) in its first
// tools/list. Now it gets a starter set plus load_tools, which brings in one of the research chat's tool groups
// (web/research/core/tool-map.mjs) at a time and tells the client the list changed. The groups, their authored text
// and the loader's group enum come from the tool map unchanged; this module only decides what is listed.
//
// Listing is not permission: tools/call reaches every tool, listed or not, as in the chat.
// Claude Code 2.1.220 refreshes on notifications/tools/list_changed; Codex 0.163 lists tools once per process and never
// again (both tried 2026-11-23). For such a client the starter set includes call_tool, which runs a read-only tool by
// name with the same argument check as tools/call. It refuses the 30 tools that save or change research state: Codex
// asks approval for those, and a proxy marked read-only would skip it. RESEARCH_MCP_TOOLS=all lists everything instead.
//
// The starter set was chosen from 543 recorded chat turns (~/.market-desk/traces.sqlite, 2026-11-09 to 11-23), the
// 113 routing-eval questions and the playbooks: one or two of the most used tools from each of the busiest groups,
// limited to tools that work without operator-configured recordings. Hints are added here, never in the tool map
// or in researchTools(), so the chat's routing text does not change.
import { GROUPS, groupOf, groupLines, loadToolsDefinition, MAX_GROUPS_PER_LOAD } from '../../research/core/tool-map.mjs';
import { handleMcpMessage, validateArguments } from '../../research/core/mcp-rpc.mjs';

/** Tool name → one line: when to use it and what to pass. Its keys are the starter set. */
export const STARTER_HINTS = Object.freeze({
  get_funding: 'Use for perp funding now or over time for one coin; call once per venue to compare. Pass symbol (BTC); optional venue (default hyperliquid), days.',
  get_hyperliquid_candles: 'Use for price history or candles of a crypto perp or a builder market such as xyz:GOLD. Pass coin (BTC); optional interval (1h|4h|1d), days.',
  get_macro_board: 'Use for a quick read of macro instruments (gold, oil, indices, FX) and their daily change. Pass nothing.',
  option_chain: 'Use for BTC or ETH option marks, IVs, greeks or the smile at one expiry. Pass optional underlying, exchange, expiry (YYYY-MM-DD or month_end) or days.',
  options_payoff: 'Use to price an option or a position\'s P&L and break-evens. Pass underlying with strategy (straddle|strangle|call|put), strike and days, or legs.',
  search_polymarket: 'Use for Polymarket odds on an event. Pass query words (fed rate cut); its token ids feed research_polymarket_history (group prediction).',
  top_prediction_markets: 'Use for what prediction markets trade most in the last 24 h. Pass optional venue (both|polymarket|kalshi), limit.',
  earnings_calendar: 'Use for who reports earnings soon, or when named companies report. Pass optional days (up to 21) or symbols (["NVDA"]).',
  protocol_state: 'Use for a DeFi protocol\'s TVL, amount borrowed, fees or revenue. Pass name as DefiLlama spells it (aave, uniswap).',
  list_data_catalog: 'Use to see which data sources exist and what they cover before a study. Pass nothing, or source for one full entry.',
  open_research_workspace: 'Use when the person wants the interactive workspace view (MCP App). Pass nothing.',
});
export const STARTER_TOOLS = Object.freeze(Object.keys(STARTER_HINTS));

const fmt = (name, rule = {}) => `${name} (${rule.enum ? rule.enum.slice(0, 4).join('|') + (rule.enum.length > 4 ? '|…' : '') : rule.type || 'value'})`;
/** A hint for a tool brought in by load_tools: its group, then what it needs. */
const passText = tool => { const props = tool.inputSchema?.properties || {}, req = tool.inputSchema?.required || [];
  return req.length ? `Pass ${req.map(n => fmt(n, props[n])).join(', ')}.` : Object.keys(props).length ? `No argument is required (optional: ${Object.keys(props).slice(0, 4).join(', ')}).` : 'Pass nothing.'; };
function generatedHint(tool) {
  const group = GROUPS.find(g => g.id === groupOf(tool.name));
  return `Use for ${group ? group.title.toLowerCase() : 'research'} questions. ${passText(tool)}`;
}
const withHint = tool => ({ ...tool, description: `${tool.description}\n${STARTER_HINTS[tool.name] ?? generatedHint(tool)}` });

/**
 * One client's view of `tools`: the starter set, load_tools and the groups it has loaded. `stream: false` is for a
 * server with no channel for notices (stateless HTTP): the list never changes there, so load_tools only describes a
 * group and call_tool runs its tools. `callable` says which tools call_tool may run: read-only ones unless a server that
 * owns the consequences (the hosted service, whose writes stay in the caller's own store) says otherwise.
 */
export function createStarterSession(tools, { all = false, stream = true, callable: mayCall = tool => !tool.annotations || tool.annotations.readOnlyHint === true } = {}) {
  const names = tools.map(t => t.name), byName = new Map(tools.map(t => [t.name, t])), loaded = new Set(), def = loadToolsDefinition(names);
  const groups = GROUPS.filter(g => def.inputSchema.properties.groups.items.enum.includes(g.id));
  const loader = {
    name: 'load_tools',
    description: `List more research tools: up to ${MAX_GROUPS_PER_LOAD} groups per call. The reply gives each group's scope and tools, ${stream ? 'then this server\'s tool list updates' : 'which you run with call_tool'}. Groups: ${groups.map(g => `${g.id} (${g.title})`).join(', ')}.\nUse when no listed tool fits the question. Pass groups (["options"]); optional why.`,
    inputSchema: { ...def.inputSchema, properties: { groups: def.inputSchema.properties.groups, why: def.inputSchema.properties.why }, required: ['groups'] },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false },
    handler: ({ groups: ids }) => {
      for (const id of ids) loaded.add(id);
      return { loaded: ids.map(id => { const { title, ask, not, gate, returns } = groups.find(g => g.id === id); return { id, title, ask, not, gate, returns, tools: groupLines(id, tools).map(line => `${line} ${passText(byName.get(line.slice(0, line.indexOf(':'))))}`) }; }),
        listed: listed().length, note: stream ? 'Sent notifications/tools/list_changed. If these tools do not appear in your tool list (Codex does not refresh it), run them with call_tool.' : 'This server cannot update your tool list: run these tools with call_tool.' };
    },
  };
  const caller = {
    name: 'call_tool',
    description: 'Run a read-only research tool by name with its arguments, for a tool load_tools listed that your client does not show (some clients, such as Codex, never refresh their tool list). Arguments are checked against that tool\'s inputs and the reply is that tool\'s reply. Tools that save or change research state are refused.\nUse when the tool you need is missing from your list. Pass name (list_threshold_experiments) and arguments (an object).',
    inputSchema: { type: 'object', properties: { name: { type: 'string', pattern: '^[a-z0-9_]{1,64}$' }, arguments: { type: 'object' } }, required: ['name'], additionalProperties: false },
    annotations: { readOnlyHint: true, destructiveHint: false, idempotentHint: false, openWorldHint: true },
    handler: ({ name, arguments: args = {} }) => {
      const tool = byName.get(name);
      if (!tool) throw Error(`unknown tool "${name}"; call load_tools to see a group's tools`);
      if (!mayCall(tool)) throw Error(`${name} saves or changes research state, so call_tool will not run it without your client's approval step. Restart the server with RESEARCH_MCP_TOOLS=all to call it directly.`);
      const problem = validateArguments(tool.inputSchema, args);
      if (problem) throw Error(`${problem}. ${passText(tool)}`);
      return tool.handler(args);
    },
  };
  const starter = new Set(STARTER_TOOLS);
  const listed = () => all ? tools.map(withHint) : [loader, caller, ...tools.filter(t => starter.has(t.name) || loaded.has(groupOf(t.name))).map(withHint)];
  const callable = [loader, caller, ...tools];
  return {
    instructions: all ? '' : `This server starts with ${tools.filter(t => starter.has(t.name)).length + 2} tools for common questions; call load_tools to list a group's tools, and call_tool to run one your client does not show. Groups:\n${groups.map(g => `${g.id}: ${g.ask}`).join('\n')}`,
    /** Replies to one message; returns the messages to write, a list-changed notification after a group loads. */
    async handle(message, server) {
      const method = message?.method;
      const reply = await handleMcpMessage(message, { ...server, tools: method === 'tools/call' ? callable : listed() });
      if (!reply) return [];
      if (method === 'initialize' && reply.result && !all && stream) reply.result.capabilities.tools.listChanged = true;
      const changed = stream && method === 'tools/call' && message.params?.name === 'load_tools' && reply.result?.isError === false;
      return changed ? [reply, { jsonrpc: '2.0', method: 'notifications/tools/list_changed' }] : [reply];
    },
  };
}

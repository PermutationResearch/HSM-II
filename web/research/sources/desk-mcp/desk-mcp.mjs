// The Robinhood Trenches desk server's public /mcp (2026-11-08): the same public Robinhood Chain data its pages show,
// read over JSON-RPC from the local collector (127.0.0.1:8123 by default). It holds no wallet, session or brokerage
// data. When the collector is not running, calls fail with that said plainly.
export function createDeskMcp({ url = process.env.MARKET_DESK_MCP_URL || 'http://127.0.0.1:8123/mcp', fetchImpl = fetch } = {}) {
  let id = 0;
  async function callTool(name, args = {}) {
    let response;
    try {
      response = await fetchImpl(url, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method: 'tools/call', params: { name, arguments: args } }), signal: AbortSignal.timeout(20000) });
    } catch (e) { throw new Error(`The desk collector at ${new URL(url).host} is not answering (${e.cause?.code || e.message}); install-desk-collectors.mjs status shows it`); }
    if (!response.ok) throw new Error(`The desk collector returned HTTP ${response.status}`);
    const body = await response.json();
    if (body.error) throw new Error(`Desk ${name}: ${String(body.error.message).slice(0, 200)}`);
    const result = body.result || {};
    if (result.isError) throw new Error(`Desk ${name}: ${String(result.content?.[0]?.text || 'failed').slice(0, 200)}`);
    if (result.structuredContent) return result.structuredContent;
    const text = result.content?.find(c => c.type === 'text')?.text;
    try { return JSON.parse(text); } catch { return { text }; }
  }
  return { callTool };
}

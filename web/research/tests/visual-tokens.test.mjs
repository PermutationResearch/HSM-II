// Reference tokens in a visual's arguments (live, 2026-11-12): a PDF report on BTC funding was built with
// "Hyperliquid … at {{value:ab}} percent" in its text. The answer resolves tokens; the visual tools received them raw,
// and the figure check let them through because a token holds no digits. Tokens issued this turn now become their
// exact values before the check; a token not issued this turn refuses the visual.
import test from 'node:test';
import assert from 'node:assert/strict';
import { runAgentTurn } from '../core/local-research-agent.mjs';

async function report(body) {
  let received = null, refusal = '', i = 0;
  const tools = [
    { name: 'get_funding', description: 'Funding.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => ({ kind: 'funding', venue: 'Hyperliquid', predicted_annualized_pct: 8.18 }) },
    { name: 'create_pdf_report', description: 'PDF.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: args => { received = args; return { kind: 'pdf_report' }; } },
  ];
  await runAgentTurn({ question: 'PDF on BTC funding', toolMap: false, tools, emit: e => { if (e.type === 'tool_progress' && e.status === 'failed') refusal = e.error ?? ''; },
    modelCall: async ({ messages }) => {
      const step = i++;
      if (step === 0) return { content: '', tool_calls: [{ function: { name: 'get_funding', arguments: {} } }] };
      if (step === 1) {
        const seen = messages.map(m => String(m.content)).join('\n'), token = seen.match(/"token":"(\{\{value:[a-z]+\}\})","path":"predicted_annualized_pct"/)?.[1];
        assert.ok(token, 'fixture: the funding result issued a token for the rate');
        return { content: '', tool_calls: [{ function: { name: 'create_pdf_report', arguments: { title: 'BTC funding', sections: [{ heading: 'Summary', body: body(token) }], sources: ['Hyperliquid'] } } }] };
      }
      return { content: 'Built.' };
    } });
  return { received, refusal };
}

test('a token issued this turn reaches the visual as its exact value', async () => {
  const { received, refusal } = await report(token => `Hyperliquid pays ${token} percent annualized.`);
  assert.equal(refusal, '');
  assert.equal(received?.sections[0].body, 'Hyperliquid pays 8.18 percent annualized.');
});

test('a token not issued this turn refuses the visual', async () => {
  const { received, refusal } = await report(() => 'Hyperliquid pays {{value:zz}} percent annualized.');
  assert.equal(received, null, 'the report was not built');
  assert.match(refusal, /\{\{value:zz\}\}/);
});

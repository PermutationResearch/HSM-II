import test from 'node:test';
import assert from 'node:assert/strict';
import {runAgentTurn} from '../core/local-research-agent.mjs';

test('the assistant is told when the displayed result has an interactive market selector', async () => {
  let calls = 0, context;
  const tool = {name:'vol_term_structure', description:'Term structure', inputSchema:{type:'object',properties:{underlying:{type:'string'}}}, handler:async()=>({kind:'vol_term_structure',underlying:'BTC',rows:[{expiry:'2026-12-25',atm_iv_pct:38}]})};
  await runAgentTurn({question:'Show BTC volatility',tools:[tool],toolMap:false,evidenceStore:{put:()=> 'ev_0123456789abcdef'},emit:()=>{},modelCall:async({messages})=>{
    if (!calls++) return {tool_calls:[{function:{name:'vol_term_structure',arguments:{underlying:'BTC'}}}]};
    context = JSON.parse(messages.at(-1).content);
    return {content:'The volatility view is displayed.'};
  }});
  assert.match(context.interactive_controls, /Change market/);
  assert.match(context.interactive_controls, /underlying/i);
});

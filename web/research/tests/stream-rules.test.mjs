import test from 'node:test';import assert from 'node:assert/strict';import {runAgentTurn} from '../core/local-research-agent.mjs';
test('matched stream rule clears the draft, aborts the call, and retries once',async()=>{const events=[];let calls=0,aborted=false;const answer=await runAgentTurn({question:'Hello',tools:[],toolMap:false,streamRules:[{pattern:'off script',correction:'Give a concise answer.'}],emit:e=>events.push(e),modelCall:async(_,{onDelta,signal})=>{calls++;if(calls===1){onDelta('{"content":"off script');aborted=signal.aborted;throw signal.reason}return {content:'Hello.'}}});assert.equal(answer,'Hello.');assert.equal(calls,2);assert.ok(aborted);assert.ok(events.some(e=>e.type==='preview_clear'));});
test('rules also repair a complete response when the provider emits no deltas',async()=>{let calls=0;const answer=await runAgentTurn({question:'Hello',tools:[],toolMap:false,streamRules:[{pattern:'wrong draft',correction:'Answer plainly.'}],emit:()=>{},modelCall:async()=>++calls===1?{content:'wrong draft'}:{content:'Correct.'}});assert.equal(answer,'Correct.');assert.equal(calls,2)});

test('preview rechecks replaced sentences and never trusts text after a blocked claim', async () => {
  const previews = [];
  const initial = 'Update. Funding rose quite steadily. Still quiet.';
  const blocked = 'Update. Funding rose twelve percent. Open interest rose five percent. End.';
  const corrected = 'Update. Funding is flat. Open interest rose five percent. End.';
  const final = 'Update. Funding is flat. Open interest is steady. End.';
  await runAgentTurn({
    question: 'Explain', tools: [],
    emit: event => { if (event.type === 'answer_preview') previews.push(event.text); },
    modelCall: async (_, { onDelta, onReset }) => {
      onDelta(JSON.stringify({ content: initial }));
      for (const content of [blocked, corrected, final]) {
        onReset();
        onDelta(JSON.stringify({ content }));
      }
      return { content: final };
    },
  });
  assert.deepEqual(previews, [initial, 'Update. ', 'Update. Funding is flat. ', final]);
});

test('stream rules still abort a tool selection step with draft previews disabled', async () => {
  const events = [];
  let calls = 0;
  const answer = await runAgentTurn({
    question: 'Hello', toolMap: false,
    tools: [{ name: 'get_funding', description: 'Funding', inputSchema: { type: 'object' } }],
    streamRules: [{ pattern: 'off script', correction: 'Answer plainly.' }],
    emit: event => events.push(event),
    modelCall: async ({ tools }, { onDelta, signal }) => {
      assert.ok(tools.some(tool => tool.function.name === 'get_funding'));
      if (++calls === 1) {
        onDelta('{"content":"A tentative answer. ');
        onDelta('off script');
        assert.ok(signal.aborted);
        throw signal.reason;
      }
      return { content: 'Correct.' };
    },
  });
  assert.equal(answer, 'Correct.');
  assert.equal(calls, 2);
  assert.ok(events.some(event => event.type === 'preview_clear'));
  assert.ok(!events.some(event => event.type === 'answer_preview'));
});

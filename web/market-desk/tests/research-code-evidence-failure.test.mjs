import test from 'node:test';
import assert from 'node:assert/strict';
import {createCodeRunner} from '../../research/core/code-runner.mjs';

for (const retention of ['throws', 'missing', 'retained']) {
  test(`run_code only releases a successful source result after evidence is ${retention}`, async () => {
    const events = [], writes = [];
    const runner = createCodeRunner({
      readOnlyTools: () => ['fixture'],
      runTool: async () => ({kind: 'fixture', value: 1234}),
      evidence: {put: row => {
        writes.push(row);
        if (retention === 'throws') throw Error('injected evidence write failure');
        return retention === 'retained' ? 'ev_0123456789abcdef' : null;
      }},
    });
    const result = await runner.runCode({code: "const source = await tool('fixture', {asset: 'ETH'}); return source.value * 2;", onTap: event => events.push(event)});
    assert.deepEqual(writes, [{tool: 'fixture', args: {asset: 'ETH'}, payload: {kind: 'fixture', value: 1234}}]);
    if (retention === 'retained') {
      assert.equal(result.ok, true);
      assert.equal(result.result, 2468);
      assert.equal(result.receipts[0].evidence_id, 'ev_0123456789abcdef');
    } else {
      assert.equal(result.ok, false);
      assert.equal(result.result, null);
      assert.match(result.error, /evidence/i);
      assert.equal(result.receipts[0].ok, false);
      assert.equal(result.receipts[0].evidence_id ?? null, null);
      assert.equal(events.at(-1).status, 'failed');
      assert.ok(!events.some(event => event.status === 'done'));
    }
  });
}

import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {measureSchemas, compareSchemas, currentSchemas} from '../research/schema-budget.mjs';

test('schema accounting measures UTF-8 JSON bytes and names changed, added and removed tools', () => {
  const before = measureSchemas([{name:'same', description:'é'}, {name:'removed', inputSchema:{type:'object'}}, {name:'changed', description:'one'}]);
  const after = measureSchemas([{name:'same', description:'é'}, {name:'added', inputSchema:{type:'object'}}, {name:'changed', description:'two'}]);
  assert.equal(before.bytes, Buffer.byteLength(JSON.stringify([{name:'same', description:'é'}, {name:'removed', inputSchema:{type:'object'}}, {name:'changed', description:'one'}]), 'utf8'));
  assert.ok(before.bytes > JSON.stringify([{name:'same', description:'é'}, {name:'removed', inputSchema:{type:'object'}}, {name:'changed', description:'one'}]).length);
  const delta = compareSchemas(before, after);
  assert.equal(delta.delta_bytes, after.bytes - before.bytes);
  assert.deepEqual(delta.changes.map(c => [c.name,c.kind]), [['added','added'],['changed','changed'],['removed','removed']]);
  assert.equal(delta.changes.find(c => c.name === 'changed').delta_bytes, 0, 'same-size description edits are detected');
  assert.equal(compareSchemas(before,before).changed, false);
  assert.throws(() => measureSchemas([{name:'x'},{name:'x'}]), /duplicate/);
});

test('current snapshot comes from the actual research MCP tools/list shape', async () => {
  const current = await currentSchemas();
  assert.ok(current.tool_count > 100);
  assert.ok(current.tools.some(t => t.name === 'research_hip4_wallet_maker'));
  assert.match(current.scope, /excludes workspace-only/);
  assert.ok(current.bytes > 10000);
});

test('tracked research MCP baseline matches the current serialized tool list', async () => {
  const baseline = JSON.parse(readFileSync(new URL('../research/schema-budget-baseline.json', import.meta.url), 'utf8'));
  const delta = compareSchemas(baseline, await currentSchemas());
  assert.equal(delta.changed, false, `MCP schema changed by ${delta.delta_bytes} UTF-8 bytes. Review with schema-budget.mjs --report, then update the baseline deliberately.`);
});

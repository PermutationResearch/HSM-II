import assert from 'node:assert/strict';
import test from 'node:test';
import { encodeOpenUISurface, decodeOpenUISurface } from '../app/lib/openui-surface-storage.ts';
const snapshot = { schema: 'company-os-openui.snapshot.v1', source: 'root = Form("details")', state: { details: { name: 'Ada', count: 3, agreed: true } } };
const encode = (value = snapshot) => encodeOpenUISurface(value, { title: 'Details', formIds: ['details'] });
const doc = (content) => ({ content });
test('JSON readback restores source, typed values and declared input nodes', () => {
  const content = JSON.parse(JSON.stringify(encode()));
  assert.deepEqual(decodeOpenUISurface(doc(content)), snapshot);
  assert.deepEqual(content.tree.children.at(-1), { key: 'form-details', type: 'input', label: 'details', maxLength: 4096 });
});
test('UTF-8 chunks preserve unicode across bounded code nodes', () => {
  const value = { ...snapshot, source: '🌎'.repeat(10000) };
  const content = encode(value);
  for (const child of content.tree.children.filter((item) => item.type === 'code')) assert.ok(Buffer.byteLength(child.text) <= 16384);
  assert.deepEqual(decodeOpenUISurface(doc(content)), value);
});
test('oversize and unsafe snapshot values are rejected', () => {
  assert.throws(() => encode({ ...snapshot, source: 'x'.repeat(100000) }));
  assert.throws(() => encode(JSON.parse('{"schema":"company-os-openui.snapshot.v1","source":"ok","state":{"__proto__":{"a":"b"}}}')));
  assert.throws(() => encode({ ...snapshot, state: { details: { nested: {} } } }));
  assert.throws(() => encodeOpenUISurface(snapshot, { title: 'Details', formIds: ['__proto__'] }));
});
test('corrupt, duplicate, missing and out-of-order chunks fail closed', () => {
  const original = encode({ ...snapshot, source: 'x'.repeat(20000) });
  for (const mutate of [
    (content) => { content.tree.children[0].text = '{'; },
    (content) => { content.tree.children.splice(1, 0, structuredClone(content.tree.children[0])); },
    (content) => { content.tree.children.splice(0, 1); },
    (content) => { [content.tree.children[0], content.tree.children[1]] = [content.tree.children[1], content.tree.children[0]]; },
    (content) => { content.tree.children[0].language = 'javascript'; },
  ]) {
    const content = structuredClone(original); mutate(content);
    assert.equal(decodeOpenUISurface(doc(content)), null);
  }
});

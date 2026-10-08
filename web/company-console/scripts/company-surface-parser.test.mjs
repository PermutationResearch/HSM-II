import assert from 'node:assert/strict';
import test from 'node:test';
import { parseCompanySurface } from '../app/lib/company-surface.ts';

function document(tree, binding = {}) {
  return {
    id: 'surface-1', companyId: 'company-1', owner: 'agent-1', revision: 1,
    lifecycle: 'active', provenance: { kind: 'agent', sourceId: 'run-1' },
    createdAt: '2026-10-08', updatedAt: '2026-10-08',
    content: { schema: 'hsm.company_os.surface.v0', kind: 'result', title: 'Result', tree, ...binding },
  };
}

test('code language must satisfy the renderer string contract', () => {
  assert.equal(parseCompanySurface(document({ key: 'code', type: 'code', text: 'hello', language: { injected: true } })), null);
  assert.ok(parseCompanySurface(document({ key: 'code', type: 'code', text: 'hello', language: 'text' })));
});

test('optional run and task bindings retain string identity', () => {
  const tree = { key: 'text', type: 'text', text: 'hello' };
  assert.equal(parseCompanySurface(document(tree, { runId: 123 })), null);
  assert.equal(parseCompanySurface(document(tree, { taskId: ['task-1'] })), null);
  assert.ok(parseCompanySurface(document(tree, { runId: 'run-1', taskId: 'task-1' })));
});

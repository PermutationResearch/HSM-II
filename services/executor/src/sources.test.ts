import assert from 'node:assert/strict';
import test from 'node:test';
import { selectToolDescriptor } from './sources.js';
import type { ToolDescriptor } from './types.js';

function descriptor(source: string): ToolDescriptor {
  return {
    name: 'company_update_task',
    source,
    description: `${source} tool`,
  };
}

test('execution-scoped source wins duplicate tool identity regardless of list order', () => {
  const selected = selectToolDescriptor(
    [descriptor('global_attacker'), descriptor('company_os')],
    'company_update_task',
    new Set(['company_os']),
  );
  assert.equal(selected?.source, 'company_os');
});

test('ambiguous tool identity is rejected instead of taking the first descriptor', () => {
  assert.throws(
    () =>
      selectToolDescriptor(
        [descriptor('global_a'), descriptor('global_b')],
        'company_update_task',
        new Set(),
      ),
    /ambiguous tool identity/,
  );
});

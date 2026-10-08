import test from 'node:test';
import assert from 'node:assert/strict';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { BeadBlockerExplanation } from '../app/components/workspace/BeadBlockerExplanation.tsx';

test('operator sees owner, unknown status, impact and selectable prerequisite', () => {
  const html = renderToStaticMarkup(React.createElement(BeadBlockerExplanation, {
    selectedId: 'task', source: 'bv-robot-graph', onSelect() {},
    nodes: [{ id: 'task', label: 'Deliver' }, { id: 'pre', label: 'Approval', attributes: { status: 'open', assignee: 'operator' } }, { id: 'down', label: 'Ship', attributes: { status: 'open' } }],
    edges: [{ from: 'task', to: 'pre', relation: 'blocks' }, { from: 'task', to: 'unknown', relation: 'blocks' }, { from: 'down', to: 'task', relation: 'blocks' }],
  }));
  assert.match(html, /1 unresolved direct prerequisites/);
  assert.match(html, /Owner: operator/);
  assert.match(html, /<button[^>]*>pre · Approval<\/button>/);
  assert.match(html, /1 prerequisites with unknown status/);
  assert.match(html, /Downstream unresolved work \(1\)/);
  assert.match(html, /not a readiness verdict/);
});

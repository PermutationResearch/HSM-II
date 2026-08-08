import assert from 'node:assert/strict'
import test from 'node:test'

import { DependencyDag, evaluateBeadsReadiness } from './lib/dependency-dag.mjs'

test('ancestor and descendant closures are cached within one graph revision', () => {
  const dag = new DependencyDag({
    nodes: ['a', 'b', 'c'],
    edges: [
      { from: 'a', to: 'b', type: 'blocks' },
      { from: 'b', to: 'c', type: 'blocks' },
    ],
  })

  assert.deepEqual([...dag.ancestorsOf('c')].sort(), ['a', 'b'])
  assert.deepEqual([...dag.ancestorsOf('c')].sort(), ['a', 'b'])
  assert.deepEqual([...dag.descendantsOf('a')].sort(), ['b', 'c'])
  assert.deepEqual([...dag.descendantsOf('a')].sort(), ['b', 'c'])
  assert.deepEqual(dag.cacheStats(), {
    revision: 0,
    ancestorComputations: 1,
    descendantComputations: 1,
    evaluationComputations: 0,
  })
})

test('adding an edge advances the revision and invalidates cached closures', () => {
  const dag = new DependencyDag({
    nodes: ['a', 'b', 'c'],
    edges: [{ from: 'a', to: 'b', type: 'blocks' }],
  })
  assert.deepEqual([...dag.ancestorsOf('b')], ['a'])

  dag.addEdge({ from: 'b', to: 'c', type: 'blocks' })

  assert.deepEqual([...dag.ancestorsOf('c')].sort(), ['a', 'b'])
  assert.equal(dag.cacheStats().revision, 1)
  assert.equal(dag.cacheStats().ancestorComputations, 2)
})

test('incremental cycle checks reject a back edge without rejecting an extension', () => {
  const dag = new DependencyDag({
    nodes: ['a', 'b', 'c', 'd'],
    edges: [
      { from: 'a', to: 'b', type: 'blocks' },
      { from: 'b', to: 'c', type: 'blocks' },
    ],
  })

  assert.equal(dag.wouldCreateCycle('c', 'a', 'blocks'), true)
  assert.equal(dag.wouldCreateCycle('c', 'd', 'blocks'), false)
  assert.equal(dag.wouldCreateCycle('a', 'a', 'blocks'), true)
})

test('shared prerequisite subgraphs are evaluated once per snapshot', () => {
  const dag = new DependencyDag({
    nodes: ['root', 'left', 'right', 'shared'],
    edges: [
      { from: 'root', to: 'left', type: 'blocks' },
      { from: 'root', to: 'right', type: 'blocks' },
      { from: 'left', to: 'shared', type: 'blocks' },
      { from: 'right', to: 'shared', type: 'blocks' },
    ],
  })
  const visits = new Map()
  const evaluator = (id, prerequisites) => {
    visits.set(id, (visits.get(id) ?? 0) + 1)
    return 1 + prerequisites.reduce((sum, value) => sum + value, 0)
  }

  assert.equal(dag.evaluateSubgraph('root', evaluator), 5)
  assert.equal(dag.evaluateSubgraph('root', evaluator), 5)
  assert.deepEqual(Object.fromEntries(visits), { shared: 1, left: 1, right: 1, root: 1 })
  assert.equal(dag.cacheStats().evaluationComputations, 4)
})

test('transitive reduction removes only redundant presentation edges', () => {
  const edges = [
    { from: 'a', to: 'b', type: 'blocks' },
    { from: 'b', to: 'c', type: 'blocks' },
    { from: 'a', to: 'c', type: 'blocks' },
  ]
  const dag = new DependencyDag({ nodes: ['a', 'b', 'c'], edges })

  const reduced = dag.transitiveReduction({ visibleIds: new Set(['a', 'b', 'c']) })

  assert.deepEqual(reduced.edges, edges.slice(0, 2))
  assert.deepEqual(reduced.metadata, {
    inputEdges: 3,
    displayEdges: 2,
    removedEdges: 1,
    cyclic: false,
    derivedAfterFiltering: true,
  })
  assert.deepEqual(dag.edges, edges)
})

test('transitive reduction filters nodes before deciding an edge is redundant', () => {
  const dag = new DependencyDag({
    nodes: ['a', 'b', 'c'],
    edges: [
      { from: 'a', to: 'b', type: 'blocks' },
      { from: 'b', to: 'c', type: 'blocks' },
      { from: 'a', to: 'c', type: 'blocks' },
    ],
  })

  const reduced = dag.transitiveReduction({ visibleIds: new Set(['a', 'c']) })

  assert.deepEqual(reduced.edges, [{ from: 'a', to: 'c', type: 'blocks' }])
  assert.equal(reduced.metadata.inputEdges, 1)
})

test('transitive reduction fails closed when the selected graph is cyclic', () => {
  const edges = [
    { from: 'a', to: 'b', type: 'blocks' },
    { from: 'b', to: 'a', type: 'blocks' },
  ]
  const dag = new DependencyDag({ nodes: ['a', 'b'], edges })

  const reduced = dag.transitiveReduction()

  assert.deepEqual(reduced.edges, edges)
  assert.equal(reduced.metadata.cyclic, true)
  assert.equal(reduced.metadata.removedEdges, 0)
})

test('readiness treats closed and tombstoned prerequisites as satisfied history', () => {
  const dependenciesByIssue = new Map([
    ['work', [
      { issue_id: 'work', depends_on_id: 'open-gate', type: 'blocks' },
      { issue_id: 'work', depends_on_id: 'closed-gate', type: 'blocks' },
      { issue_id: 'work', depends_on_id: 'retired-gate', type: 'blocks' },
    ]],
  ])
  const result = evaluateBeadsReadiness({
    issues: [
      { id: 'work', status: 'open', issue_type: 'task' },
      { id: 'open-gate', status: 'open', issue_type: 'task' },
      { id: 'closed-gate', status: 'closed', issue_type: 'task' },
      { id: 'retired-gate', status: 'tombstone', issue_type: 'task' },
    ],
    dependenciesByIssue,
  })

  assert.deepEqual(result.effectiveBlockersByIssue.get('work'), ['open-gate'])
  assert.equal(result.blockedIds.has('work'), true)
  assert.equal(result.readyIds.has('open-gate'), true)
})

test('readiness propagates an upstream blocker through parent relationships', () => {
  const parentChild = { issue_id: 'child', depends_on_id: 'parent', type: 'parent-child' }
  const parentBlocker = { issue_id: 'parent', depends_on_id: 'gate', type: 'blocks' }
  const result = evaluateBeadsReadiness({
    issues: [
      { id: 'parent', status: 'open', issue_type: 'feature' },
      { id: 'child', status: 'open', issue_type: 'task' },
      { id: 'gate', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['parent', [parentChild, parentBlocker]],
      ['child', [parentChild]],
      ['gate', [parentBlocker]],
    ]),
  })

  assert.deepEqual(result.effectiveBlockersByIssue.get('parent'), ['gate'])
  assert.deepEqual(result.effectiveBlockersByIssue.get('child'), ['parent'])
  assert.deepEqual([...result.blockedIds].sort(), ['child', 'parent'])
})

test('readiness blocks an epic on unfinished children without blocking the child', () => {
  const parentChild = { issue_id: 'child', depends_on_id: 'epic', type: 'parent-child' }
  const result = evaluateBeadsReadiness({
    issues: [
      { id: 'epic', status: 'open', issue_type: 'epic' },
      { id: 'child', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['epic', [parentChild]],
      ['child', [parentChild]],
    ]),
  })

  assert.deepEqual(result.effectiveBlockersByIssue.get('epic'), ['child'])
  assert.deepEqual(result.effectiveBlockersByIssue.get('child'), [])
  assert.equal(result.blockedIds.has('epic'), true)
  assert.equal(result.readyIds.has('child'), true)
})

test('readiness fails closed on cyclic parent relationships', () => {
  const firstParent = { issue_id: 'first', depends_on_id: 'second', type: 'parent-child' }
  const secondParent = { issue_id: 'second', depends_on_id: 'first', type: 'parent-child' }
  const result = evaluateBeadsReadiness({
    issues: [
      { id: 'first', status: 'open', issue_type: 'task' },
      { id: 'second', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['first', [firstParent, secondParent]],
      ['second', [firstParent, secondParent]],
    ]),
  })

  assert.deepEqual(result.cycles, [['first', 'second']])
  assert.deepEqual([...result.blockedIds].sort(), ['first', 'second'])
  assert.deepEqual(result.readyIds, new Set())
})

test('parent cycle discovery is exhaustive even when a direct blocker short-circuits readiness', () => {
  const firstParent = { issue_id: 'first', depends_on_id: 'second', type: 'parent-child' }
  const secondParent = { issue_id: 'second', depends_on_id: 'first', type: 'parent-child' }
  const directBlocker = { issue_id: 'first', depends_on_id: 'gate', type: 'blocks' }
  const result = evaluateBeadsReadiness({
    issues: [
      { id: 'first', status: 'open', issue_type: 'task' },
      { id: 'second', status: 'open', issue_type: 'task' },
      { id: 'gate', status: 'open', issue_type: 'task' },
    ],
    dependenciesByIssue: new Map([
      ['first', [firstParent, secondParent, directBlocker]],
      ['second', [firstParent, secondParent]],
      ['gate', [directBlocker]],
    ]),
  })

  assert.deepEqual(result.cycles, [['first', 'second']])
})

function referenceReadiness({ issues, dependenciesByIssue }) {
  const terminal = new Set(['closed', 'tombstone'])
  const issueById = new Map(issues.map((issue) => [issue.id, issue]))
  const edgesFor = (id) => dependenciesByIssue.get(id) ?? []
  const direct = (id) => edgesFor(id)
    .filter((edge) => edge.type === 'blocks' && edge.issue_id === id)
    .map((edge) => edge.depends_on_id)
  const parents = (id) => edgesFor(id)
    .filter((edge) => edge.type === 'parent-child' && edge.issue_id === id)
    .map((edge) => edge.depends_on_id)
  const children = (id) => edgesFor(id)
    .filter((edge) => edge.type === 'parent-child' && edge.depends_on_id === id)
    .map((edge) => edge.issue_id)
  const active = (id) => !terminal.has(issueById.get(id)?.status)
  const upstream = (id, seen = new Set()) => {
    if (seen.has(id)) return false
    const next = new Set(seen).add(id)
    return direct(id).some(active) || parents(id).some((parent) => upstream(parent, next))
  }
  return new Map(issues
    .filter((issue) => !terminal.has(issue.status))
    .map((issue) => [issue.id, [...new Set([
      ...direct(issue.id).filter(active),
      ...parents(issue.id).filter((parent) => upstream(parent)),
      ...(issue.issue_type === 'epic' ? children(issue.id).filter(active) : []),
    ])]]))
}

test('memoized readiness matches the recursive reference across generated DAG fixtures', () => {
  for (let seed = 1; seed <= 24; seed += 1) {
    let state = seed
    const random = () => {
      state = (state * 1664525 + 1013904223) >>> 0
      return state / 2 ** 32
    }
    const issues = Array.from({ length: 8 }, (_, index) => ({
      id: `n${index}`,
      status: index === 0 ? 'open' : random() < 0.15 ? 'closed' : random() < 0.08 ? 'tombstone' : 'open',
      issue_type: index % 3 === 0 ? 'epic' : 'task',
    }))
    const dependenciesByIssue = new Map(issues.map((issue) => [issue.id, []]))
    const addEdge = (edge) => {
      for (const id of new Set([edge.issue_id, edge.depends_on_id])) dependenciesByIssue.get(id).push(edge)
    }
    for (let index = 1; index < issues.length; index += 1) {
      if (random() < 0.65) {
        addEdge({
          issue_id: `n${index}`,
          depends_on_id: `n${Math.floor(random() * index)}`,
          type: 'blocks',
        })
      }
      if (random() < 0.45) {
        addEdge({
          issue_id: `n${index}`,
          depends_on_id: `n${Math.floor(random() * index)}`,
          type: 'parent-child',
        })
      }
    }

    const optimized = evaluateBeadsReadiness({ issues, dependenciesByIssue })
    const reference = referenceReadiness({ issues, dependenciesByIssue })
    assert.deepEqual(
      [...optimized.effectiveBlockersByIssue].map(([id, blockers]) => [id, [...blockers].sort()]),
      [...reference].map(([id, blockers]) => [id, [...blockers].sort()]),
      `fixture seed ${seed}`,
    )
  }
})

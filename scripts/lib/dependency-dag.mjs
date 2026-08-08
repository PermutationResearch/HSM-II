const DEFAULT_CAUSAL_TYPES = new Set(['blocks', 'parent-child', 'active_prerequisite'])

function nodeId(node) {
  return typeof node === 'string' ? node : node?.id
}

function cloneSet(values) {
  return new Set(values)
}

const TERMINAL_BEAD_STATUSES = new Set(['closed', 'tombstone'])

function cyclicComponents(nodes, adjacency) {
  let nextIndex = 0
  const indices = new Map()
  const lowLinks = new Map()
  const stack = []
  const onStack = new Set()
  const cycles = []
  const visit = (id) => {
    indices.set(id, nextIndex)
    lowLinks.set(id, nextIndex)
    nextIndex += 1
    stack.push(id)
    onStack.add(id)
    for (const target of adjacency.get(id) ?? []) {
      if (!indices.has(target)) {
        visit(target)
        lowLinks.set(id, Math.min(lowLinks.get(id), lowLinks.get(target)))
      } else if (onStack.has(target)) {
        lowLinks.set(id, Math.min(lowLinks.get(id), indices.get(target)))
      }
    }
    if (lowLinks.get(id) !== indices.get(id)) return
    const component = []
    let current
    do {
      current = stack.pop()
      onStack.delete(current)
      component.push(current)
    } while (current !== id)
    if (component.length > 1 || (adjacency.get(id) ?? []).includes(id)) cycles.push(component.sort())
  }
  for (const id of nodes) {
    if (!indices.has(id)) visit(id)
  }
  return cycles.sort((left, right) => left[0].localeCompare(right[0]))
}

export function evaluateBeadsReadiness({ issues, dependenciesByIssue }) {
  const issueById = new Map(issues.map((issue) => [issue.id, issue]))
  const directBlockersByIssue = new Map()
  const parentsByIssue = new Map()
  const childrenByIssue = new Map()
  for (const issue of issues) {
    const dependencies = dependenciesByIssue.get(issue.id) ?? []
    directBlockersByIssue.set(issue.id, dependencies
      .filter((edge) => edge.type === 'blocks' && edge.issue_id === issue.id)
      .map((edge) => edge.depends_on_id))
    parentsByIssue.set(issue.id, dependencies
      .filter((edge) => edge.type === 'parent-child' && edge.issue_id === issue.id)
      .map((edge) => edge.depends_on_id))
    childrenByIssue.set(issue.id, dependencies
      .filter((edge) => edge.type === 'parent-child' && edge.depends_on_id === issue.id)
      .map((edge) => edge.issue_id))
  }
  const effectiveBlockersByIssue = new Map()
  const readyIds = new Set()
  const blockedIds = new Set()
  const upstreamMemo = new Map()
  const visiting = new Set()
  const cycles = cyclicComponents(issues.map((issue) => issue.id), parentsByIssue)
  const cyclicIds = new Set(cycles.flat())
  let upstreamEvaluations = 0
  const isActive = (id) => !TERMINAL_BEAD_STATUSES.has(issueById.get(id)?.status)
  const hasUpstreamBlocker = (id) => {
    if (upstreamMemo.has(id)) return upstreamMemo.get(id)
    if (cyclicIds.has(id)) {
      upstreamMemo.set(id, true)
      upstreamEvaluations += 1
      return true
    }
    if (visiting.has(id)) return true
    visiting.add(id)
    const blocked = (directBlockersByIssue.get(id) ?? []).some(isActive)
      || (parentsByIssue.get(id) ?? []).some(hasUpstreamBlocker)
    visiting.delete(id)
    upstreamMemo.set(id, blocked)
    upstreamEvaluations += 1
    return blocked
  }

  for (const issue of issues) {
    if (TERMINAL_BEAD_STATUSES.has(issue.status)) continue
    const blockers = [
      ...(directBlockersByIssue.get(issue.id) ?? []).filter(isActive),
      ...(parentsByIssue.get(issue.id) ?? []).filter(hasUpstreamBlocker),
      ...(issue.issue_type === 'epic' ? (childrenByIssue.get(issue.id) ?? []).filter(isActive) : []),
    ]
    const uniqueBlockers = [...new Set(blockers)]
    effectiveBlockersByIssue.set(issue.id, uniqueBlockers)
    if (uniqueBlockers.length > 0) blockedIds.add(issue.id)
    else if (issue.status === 'open') readyIds.add(issue.id)
  }

  return {
    effectiveBlockersByIssue,
    readyIds,
    blockedIds,
    cycles,
    statistics: { upstreamEvaluations },
  }
}

export class DependencyDag {
  constructor({ nodes = [], edges = [], revision = 0, causalTypes = DEFAULT_CAUSAL_TYPES } = {}) {
    this.revision = revision
    this.causalTypes = new Set(causalTypes)
    this.nodes = new Set([...nodes].map(nodeId).filter(Boolean))
    this.edges = []
    this.outgoing = new Map()
    this.incoming = new Map()
    this.ancestorCache = new Map()
    this.descendantCache = new Map()
    this.evaluationCache = new Map()
    this.stats = {
      ancestorComputations: 0,
      descendantComputations: 0,
      evaluationComputations: 0,
    }

    for (const edge of edges) this.indexEdge(edge)
  }

  indexEdge(edge) {
    if (!edge?.from || !edge?.to) throw new Error('dependency edge requires from and to node ids')
    const normalized = { ...edge }
    this.edges.push(normalized)
    this.nodes.add(normalized.from)
    this.nodes.add(normalized.to)
    if (!this.causalTypes.has(normalized.type)) return
    if (!this.outgoing.has(normalized.from)) this.outgoing.set(normalized.from, new Set())
    if (!this.incoming.has(normalized.to)) this.incoming.set(normalized.to, new Set())
    this.outgoing.get(normalized.from).add(normalized.to)
    this.incoming.get(normalized.to).add(normalized.from)
  }

  addEdge(edge) {
    this.indexEdge(edge)
    this.revision += 1
    this.ancestorCache.clear()
    this.descendantCache.clear()
    this.evaluationCache.clear()
  }

  closureFrom(id, adjacency) {
    const found = new Set()
    const pending = [...(adjacency.get(id) ?? [])]
    while (pending.length > 0) {
      const current = pending.pop()
      if (found.has(current)) continue
      found.add(current)
      pending.push(...(adjacency.get(current) ?? []))
    }
    return found
  }

  ancestorsOf(id) {
    if (!this.ancestorCache.has(id)) {
      this.ancestorCache.set(id, this.closureFrom(id, this.incoming))
      this.stats.ancestorComputations += 1
    }
    return cloneSet(this.ancestorCache.get(id))
  }

  descendantsOf(id) {
    if (!this.descendantCache.has(id)) {
      this.descendantCache.set(id, this.closureFrom(id, this.outgoing))
      this.stats.descendantComputations += 1
    }
    return cloneSet(this.descendantCache.get(id))
  }

  wouldCreateCycle(from, to, type = 'blocks') {
    if (!this.causalTypes.has(type)) return false
    if (from === to) return true
    return this.descendantsOf(to).has(from)
  }

  evaluateSubgraph(root, evaluator) {
    if (typeof evaluator !== 'function') throw new TypeError('subgraph evaluator must be a function')
    if (!this.evaluationCache.has(evaluator)) this.evaluationCache.set(evaluator, new Map())
    const memo = this.evaluationCache.get(evaluator)
    const visiting = new Set()
    const evaluate = (id) => {
      if (memo.has(id)) return memo.get(id)
      if (visiting.has(id)) throw new Error(`dependency cycle detected while evaluating ${id}`)
      visiting.add(id)
      const prerequisites = [...(this.outgoing.get(id) ?? [])].map(evaluate)
      visiting.delete(id)
      const value = evaluator(id, prerequisites)
      memo.set(id, value)
      this.stats.evaluationComputations += 1
      return value
    }
    return evaluate(root)
  }

  transitiveReduction({ visibleIds = this.nodes, edgeTypes = this.causalTypes } = {}) {
    const visible = new Set(visibleIds)
    const selectedTypes = new Set(edgeTypes)
    const filtered = this.edges.filter((edge) => (
      visible.has(edge.from) && visible.has(edge.to) && selectedTypes.has(edge.type)
    ))
    const outgoing = new Map([...visible].map((id) => [id, new Set()]))
    const indegree = new Map([...visible].map((id) => [id, 0]))
    for (const edge of filtered) {
      if (!outgoing.has(edge.from)) outgoing.set(edge.from, new Set())
      if (!indegree.has(edge.from)) indegree.set(edge.from, 0)
      if (!indegree.has(edge.to)) indegree.set(edge.to, 0)
      if (!outgoing.get(edge.from).has(edge.to)) {
        outgoing.get(edge.from).add(edge.to)
        indegree.set(edge.to, indegree.get(edge.to) + 1)
      }
    }

    const queue = [...indegree].filter(([, degree]) => degree === 0).map(([id]) => id)
    const topological = []
    for (let cursor = 0; cursor < queue.length; cursor += 1) {
      const id = queue[cursor]
      topological.push(id)
      for (const target of outgoing.get(id) ?? []) {
        indegree.set(target, indegree.get(target) - 1)
        if (indegree.get(target) === 0) queue.push(target)
      }
    }
    const cyclic = topological.length !== indegree.size
    if (cyclic) {
      return {
        edges: filtered.map((edge) => ({ ...edge })),
        metadata: {
          inputEdges: filtered.length,
          displayEdges: filtered.length,
          removedEdges: 0,
          cyclic: true,
          derivedAfterFiltering: true,
        },
      }
    }

    const reachable = new Map([...indegree.keys()].map((id) => [id, new Set()]))
    for (const id of topological.reverse()) {
      for (const target of outgoing.get(id) ?? []) {
        reachable.get(id).add(target)
        for (const descendant of reachable.get(target) ?? []) reachable.get(id).add(descendant)
      }
    }
    const reduced = filtered.filter((edge) => ![...(outgoing.get(edge.from) ?? [])]
      .some((neighbor) => neighbor !== edge.to && reachable.get(neighbor)?.has(edge.to)))

    return {
      edges: reduced.map((edge) => ({ ...edge })),
      metadata: {
        inputEdges: filtered.length,
        displayEdges: reduced.length,
        removedEdges: filtered.length - reduced.length,
        cyclic: false,
        derivedAfterFiltering: true,
      },
    }
  }

  cacheStats() {
    return { revision: this.revision, ...this.stats }
  }
}

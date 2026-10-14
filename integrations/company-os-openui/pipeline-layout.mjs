// Pure layout for the Pipeline component: no React, safe for the server compiler.

/**
 * Orders steps so every edge points down the list. Depth is the longest chain
 * of predecessors, so parallel branches share a depth. Returns null when the
 * edges contain a cycle, because a pipeline must be a DAG.
 */
export function orderPipeline(steps, edges) {
  const ids = steps.map(step => step.id);
  const outgoing = new Map(ids.map(id => [id, []]));
  const indegree = new Map(ids.map(id => [id, 0]));
  for (const edge of edges) {
    if (!outgoing.has(edge.from) || !outgoing.has(edge.to) || edge.from === edge.to) continue;
    outgoing.get(edge.from).push(edge.to);
    indegree.set(edge.to, indegree.get(edge.to) + 1);
  }
  const depth = new Map(ids.map(id => [id, 0]));
  const queue = ids.filter(id => indegree.get(id) === 0);
  for (let head = 0; head < queue.length; head += 1) {
    const id = queue[head];
    for (const next of outgoing.get(id)) {
      depth.set(next, Math.max(depth.get(next), depth.get(id) + 1));
      indegree.set(next, indegree.get(next) - 1);
      if (indegree.get(next) === 0) queue.push(next);
    }
  }
  if (queue.length !== ids.length) return null;
  const byId = new Map(steps.map(step => [step.id, step]));
  return queue.map(id => ({ step: byId.get(id), depth: depth.get(id) }));
}

/**
 * Routes edges for the left gutter. An edge between adjacent rows is a
 * straight drop; an edge that skips rows is routed through a lane to the left,
 * and a lane is reused only after its previous edge has ended on an earlier
 * row, so two edges never share a lane at the same row.
 */
export function routePipelineEdges(rows, edges) {
  const index = new Map(rows.map((row, i) => [row.step.id, i]));
  const routed = edges
    .filter(edge => index.has(edge.from) && index.has(edge.to) && edge.from !== edge.to)
    .map(edge => ({ from: index.get(edge.from), to: index.get(edge.to) }))
    .sort((a, b) => a.from - b.from || a.to - b.to);
  const laneEnds = [];
  return routed.map(edge => {
    if (edge.to - edge.from === 1) return { ...edge, lane: null };
    let lane = laneEnds.findIndex(end => end < edge.from);
    if (lane === -1) lane = laneEnds.length;
    laneEnds[lane] = edge.to;
    return { ...edge, lane };
  });
}

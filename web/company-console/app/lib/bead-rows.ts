/**
 * Row layout for the Task graph: one row per task, ordered so every
 * prerequisite sits above the work it unblocks.
 */

export type BeadsFlowNode = {
  id: string;
  label: string;
  attributes?: Record<string, string | number | boolean | null | undefined>;
};

export type BeadsFlowEdge = {
  from: string;
  to: string;
  relation: string;
  attributes?: Record<string, string | number | boolean | null | undefined>;
};

export type BeadsFlowRow = {
  node: BeadsFlowNode;
  depth: number;
  inCycle: boolean;
};

/**
 * Orders tasks so every prerequisite (edge `from`) lands above the work it
 * unblocks (edge `to`). Depth is the longest prerequisite chain above a task,
 * so parallel branches share a depth. Tasks on a dependency cycle cannot be
 * ordered; they follow the acyclic rows and are flagged. Edges that name an
 * unknown task, and self-edges, are ignored.
 */
export function orderBeadRows(nodes: BeadsFlowNode[], edges: BeadsFlowEdge[]): BeadsFlowRow[] {
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const outgoing = new Map<string, string[]>();
  const indegree = new Map<string, number>(nodes.map((node) => [node.id, 0]));
  for (const edge of edges) {
    if (!byId.has(edge.from) || !byId.has(edge.to) || edge.from === edge.to) continue;
    outgoing.set(edge.from, [...(outgoing.get(edge.from) ?? []), edge.to]);
    indegree.set(edge.to, (indegree.get(edge.to) ?? 0) + 1);
  }

  const depth = new Map<string, number>(nodes.map((node) => [node.id, 0]));
  const queue = nodes.filter((node) => indegree.get(node.id) === 0).map((node) => node.id);
  const rows: BeadsFlowRow[] = [];
  const placed = new Set<string>();
  for (let head = 0; head < queue.length; head += 1) {
    const id = queue[head];
    const node = byId.get(id);
    if (!node) continue;
    placed.add(id);
    rows.push({ node, depth: depth.get(id) ?? 0, inCycle: false });
    for (const next of outgoing.get(id) ?? []) {
      depth.set(next, Math.max(depth.get(next) ?? 0, (depth.get(id) ?? 0) + 1));
      const remaining = (indegree.get(next) ?? 0) - 1;
      indegree.set(next, remaining);
      if (remaining === 0) queue.push(next);
    }
  }

  for (const node of nodes) {
    if (!placed.has(node.id)) {
      rows.push({ node, depth: depth.get(node.id) ?? 0, inCycle: true });
    }
  }
  return rows;
}

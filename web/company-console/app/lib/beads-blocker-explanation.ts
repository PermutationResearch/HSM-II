import { createGraph, getPredecessors, getSuccessors } from "@statelyai/graph";

export type DependencyNode = {
  id: string;
  label: string;
  attributes?: Record<string, string | number | boolean | null | undefined>;
};
export type DependencyEdge = { from: string; to: string; relation: string };
const SATISFIED = new Set(["closed", "done", "complete", "completed"]);
const UNRESOLVED = new Set(["open", "in_progress", "blocked", "deferred", "claimed"]);

/** BV's blocks edges point dependent -> prerequisite; fallback blocks arrays
 * point blocker -> dependent. Normalize both to dependent -> prerequisite.
 * Related and hierarchy edges never establish blocking authority.
 */
export function explainBeadDependencies(
  nodes: DependencyNode[],
  edges: DependencyEdge[],
  selectedId: string,
  source: "bv-robot-graph" | "fallback",
) {
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const state = (id: string) => {
    const status = String(byId.get(id)?.attributes?.status ?? "").trim().toLowerCase();
    return SATISFIED.has(status) ? "satisfied" : UNRESOLVED.has(status) ? "unresolved" : "unknown";
  };
  const dependencies = edges.flatMap((edge, index) => {
    const relation = edge.relation.toLowerCase();
    if (!["blocks", "depends_on", "blocked_by"].includes(relation)) return [];
    const reverse = relation === "blocks" && source === "fallback";
    return [{ id: String(index), sourceId: reverse ? edge.to : edge.from, targetId: reverse ? edge.from : edge.to }];
  });
  // Include dangling ids as explicit unknown records, rather than losing evidence.
  const ids = new Set([...byId.keys(), ...dependencies.flatMap((edge) => [edge.sourceId, edge.targetId])]);
  const graph = createGraph({ nodes: [...ids].map((id) => ({ id })), edges: dependencies });
  const direct = ids.has(selectedId) ? getSuccessors(graph, selectedId).map((node) => node.id) : [];
  const collect = (direction: "prerequisites" | "dependents") => {
    const visited = new Set([selectedId]);
    const found: string[] = [];
    const queue = [selectedId];
    let cycle = false;
    for (let cursor = 0; cursor < queue.length; cursor += 1) {
      const next = direction === "prerequisites" ? getSuccessors(graph, queue[cursor]) : getPredecessors(graph, queue[cursor]);
      for (const node of next) {
        if (node.id === selectedId) cycle = true;
        if (visited.has(node.id) || state(node.id) === "satisfied") continue;
        visited.add(node.id);
        found.push(node.id);
        queue.push(node.id);
      }
    }
    return { ids: found, cycle };
  };
  const prerequisites = collect("prerequisites");
  const dependents = collect("dependents");
  return {
    directBlockers: direct.filter((id) => state(id) === "unresolved"),
    satisfiedPrerequisites: direct.filter((id) => state(id) === "satisfied"),
    unknownPrerequisites: prerequisites.ids.filter((id) => state(id) === "unknown"),
    upstream: prerequisites.ids.filter((id) => state(id) === "unresolved"),
    downstream: state(selectedId) === "satisfied" ? [] : dependents.ids.filter((id) => state(id) === "unresolved"),
    cycle: state(selectedId) !== "satisfied" && prerequisites.cycle,
  };
}

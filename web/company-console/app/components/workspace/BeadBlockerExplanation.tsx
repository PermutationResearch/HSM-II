"use client";

import { useMemo } from "react";
import { explainBeadDependencies, type DependencyEdge, type DependencyNode } from "@/app/lib/beads-blocker-explanation";

export function BeadBlockerExplanation({ nodes, edges, selectedId, source, onSelect }: {
  nodes: DependencyNode[];
  edges: DependencyEdge[];
  selectedId: string;
  source: "bv-robot-graph" | "fallback";
  onSelect: (id: string) => void;
}) {
  const explanation = useMemo(() => explainBeadDependencies(nodes, edges, selectedId, source), [nodes, edges, selectedId, source]);
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const list = (ids: string[]) => ids.map((id) => {
    const node = byId.get(id);
    return <li key={id} className="py-1">
      <button type="button" onClick={() => onSelect(id)} className="text-left text-xs text-foreground underline decoration-muted-foreground/40 underline-offset-2 hover:decoration-foreground">
        {id} · {node?.label || "Record unavailable"}
      </button>
      <p className="text-[11px] text-muted-foreground">{String(node?.attributes?.status || "Status unknown")} · Owner: {String(node?.attributes?.assignee || "Not returned")}</p>
    </li>;
  });
  return <section aria-label="Blocker explanation" className="space-y-2 rounded-md border border-admin-border bg-background p-2">
    <h4 className="text-xs font-medium text-foreground">Explain this blocker</h4>
    <p className="text-[11px] text-muted-foreground">Analysis uses the returned projection, including tasks outside the camera. Missing records or status remain unknown; this is not a readiness verdict.</p>
    {explanation.cycle && <p className="text-xs text-red-400">Dependency cycle includes this task.</p>}
    <p className="text-xs text-foreground">{explanation.directBlockers.length} unresolved direct prerequisites · {explanation.satisfiedPrerequisites.length} satisfied</p>
    <ul>{list(explanation.directBlockers)}</ul>
    {explanation.directBlockers.length === 0 && <p className="text-xs text-muted-foreground">No unresolved direct prerequisites found in this projection.</p>}
    {explanation.unknownPrerequisites.length > 0 && <details><summary className="cursor-pointer text-xs text-amber-400">{explanation.unknownPrerequisites.length} prerequisites with unknown status</summary><ul>{list(explanation.unknownPrerequisites)}</ul></details>}
    <details><summary className="cursor-pointer text-xs text-muted-foreground">Upstream unresolved chain ({explanation.upstream.length})</summary><ul>{list(explanation.upstream)}</ul></details>
    <details><summary className="cursor-pointer text-xs text-muted-foreground">Downstream unresolved work ({explanation.downstream.length})</summary><p className="mt-1 text-[11px] text-muted-foreground">These tasks depend on this task through unresolved or unknown prerequisites. Other prerequisites may still block them.</p><ul>{list(explanation.downstream)}</ul></details>
  </section>;
}

"use client";

import { useMemo } from "react";
import { orderBeadRows, type BeadsFlowEdge, type BeadsFlowNode } from "@/app/lib/bead-rows";
import { isBooleanValue, isNumberValue, isStringValue } from "@/app/lib/json-value";

export type { BeadsFlowEdge, BeadsFlowNode, BeadsFlowRow } from "@/app/lib/bead-rows";

type BeadsFlowGraphProps = {
  nodes: BeadsFlowNode[];
  edges: BeadsFlowEdge[];
  selectedNodeId?: string | null;
  prerequisiteIds?: string[];
  dependentIds?: string[];
  showRelationshipLabels?: boolean;
  sizeMetric?: string;
  onSelectNode?: (nodeId: string) => void;
  onHoverNode?: (nodeId: string | null) => void;
};

function attrString(node: BeadsFlowNode, key: string): string | undefined {
  const value = node.attributes?.[key];
  if (isStringValue(value) && value.trim()) return value.trim();
  if (isNumberValue(value) && Number.isFinite(value)) return String(value);
  if (isBooleanValue(value)) return String(value);
  return undefined;
}

function attrNumber(node: BeadsFlowNode, key: string): number {
  const value = node.attributes?.[key];
  if (isNumberValue(value) && Number.isFinite(value)) return value;
  if (isStringValue(value) && value.trim()) {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return 0;
}

function statusColor(status?: string): string {
  const normalized = String(status ?? "").toLowerCase();
  if (normalized.includes("blocked")) return "#ef4444";
  if (normalized.includes("progress") || normalized.includes("claim")) return "#eab308";
  if (normalized.includes("closed") || normalized.includes("done") || normalized.includes("complete")) return "#22c55e";
  if (normalized.includes("defer")) return "#a855f7";
  return "#3b82f6";
}

function nodePriority(node: BeadsFlowNode): string {
  const priority = attrString(node, "priority");
  return priority ? `P${priority}` : "P?";
}

function nodeType(node: BeadsFlowNode): string {
  return attrString(node, "issue_type") ?? attrString(node, "type") ?? "task";
}

function formatMetric(value: number): string {
  return Number.isInteger(value) ? String(value) : value.toFixed(3);
}

function relationsFor(edges: BeadsFlowEdge[], id: string, side: "incoming" | "outgoing") {
  return edges.filter((edge) => (side === "incoming" ? edge.to === id : edge.from === id));
}

export function BeadsFlowGraph({
  nodes: inputNodes,
  edges: inputEdges,
  selectedNodeId,
  prerequisiteIds,
  dependentIds,
  showRelationshipLabels = false,
  sizeMetric = "pagerank",
  onSelectNode,
  onHoverNode,
}: BeadsFlowGraphProps) {
  const rows = useMemo(() => orderBeadRows(inputNodes, inputEdges), [inputNodes, inputEdges]);
  const metricMax = useMemo(
    () => Math.max(1, ...inputNodes.map((node) => attrNumber(node, sizeMetric))),
    [inputNodes, sizeMetric],
  );

  return (
    <div className="h-[520px] w-full overflow-auto bg-background">
      <table className="w-full min-w-[880px] border-collapse text-left text-xs">
        <thead className="sticky top-0 z-10 bg-background text-[10px] uppercase tracking-wide text-muted-foreground">
          <tr className="border-b border-admin-border">
            <th className="px-3 py-2 font-medium">Step</th>
            <th className="px-3 py-2 font-medium">ID</th>
            <th className="px-3 py-2 font-medium">Task</th>
            <th className="px-3 py-2 font-medium">Status</th>
            <th className="px-3 py-2 font-medium">Priority</th>
            <th className="px-3 py-2 font-medium">Type</th>
            <th className="px-3 py-2 text-right font-medium">{sizeMetric}</th>
            <th className="px-3 py-2 font-medium">Waits on</th>
            <th className="px-3 py-2 font-medium">Unblocks</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(({ node, depth, inCycle }) => {
            const status = attrString(node, "status");
            const selected = node.id === selectedNodeId;
            const prerequisite = prerequisiteIds?.includes(node.id) ?? false;
            const dependent = dependentIds?.includes(node.id) ?? false;
            const accent = selected
              ? "bg-white/10"
              : prerequisite
                ? "bg-orange-500/10"
                : dependent
                  ? "bg-blue-500/10"
                  : "hover:bg-white/5";
            const waitsOn = relationsFor(inputEdges, node.id, "incoming");
            const unblocks = relationsFor(inputEdges, node.id, "outgoing");
            const metric = attrNumber(node, sizeMetric);

            return (
              <tr
                key={node.id}
                tabIndex={0}
                aria-selected={selected}
                className={`cursor-pointer border-b border-admin-border/60 align-top outline-none focus-visible:ring-1 focus-visible:ring-white/60 ${accent}`}
                onClick={() => onSelectNode?.(node.id)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onSelectNode?.(node.id);
                  }
                }}
                onMouseEnter={() => onHoverNode?.(node.id)}
                onMouseLeave={() => onHoverNode?.(null)}
              >
                <td className="px-3 py-2 font-mono text-[10px] text-muted-foreground">
                  <span
                    className="inline-flex items-center gap-1.5"
                    style={{ paddingLeft: depth * 16 }}
                  >
                    {depth > 0 ? <span aria-hidden>└</span> : null}
                    <span
                      className="inline-block size-2 rounded-full"
                      style={{ backgroundColor: statusColor(status) }}
                      aria-hidden
                    />
                    {depth}
                  </span>
                </td>
                <td className="px-3 py-2 font-mono text-[11px] text-foreground">{node.id}</td>
                <td className="min-w-[220px] px-3 py-2">
                  <div className="font-medium text-foreground">{node.label || node.id}</div>
                  {inCycle ? (
                    <div className="mt-1 text-[10px] text-red-400">part of a dependency cycle</div>
                  ) : null}
                </td>
                <td className="whitespace-nowrap px-3 py-2 text-muted-foreground">
                  {status ?? "open"}
                </td>
                <td className="whitespace-nowrap px-3 py-2 font-mono text-[11px] text-muted-foreground">
                  {nodePriority(node)}
                </td>
                <td className="whitespace-nowrap px-3 py-2 text-muted-foreground">{nodeType(node)}</td>
                <td className="whitespace-nowrap px-3 py-2 text-right font-mono text-[11px] text-muted-foreground">
                  {formatMetric(metric)}
                  <span className="ml-1 text-[9px] text-muted-foreground/60">
                    {metric > 0 ? `${Math.round((metric / metricMax) * 100)}%` : ""}
                  </span>
                </td>
                <td className="px-3 py-2 font-mono text-[11px]">
                  <EdgeList edges={waitsOn} side="from" showRelations={showRelationshipLabels} />
                </td>
                <td className="px-3 py-2 font-mono text-[11px]">
                  <EdgeList edges={unblocks} side="to" showRelations={showRelationshipLabels} />
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function EdgeList({
  edges,
  side,
  showRelations,
}: {
  edges: BeadsFlowEdge[];
  side: "from" | "to";
  showRelations: boolean;
}) {
  if (edges.length === 0) return <span className="text-muted-foreground/60">—</span>;
  return (
    <ul className="space-y-0.5">
      {edges.map((edge, index) => {
        const blocking = edge.relation.toLowerCase().includes("block");
        return (
          <li
            key={`${edge.from}-${edge.to}-${edge.relation}-${index}`}
            className={blocking ? "text-red-400" : "text-muted-foreground"}
          >
            {side === "from" ? edge.from : edge.to}
            {showRelations ? <span className="ml-1 text-[10px] text-muted-foreground/70">({edge.relation})</span> : null}
          </li>
        );
      })}
    </ul>
  );
}

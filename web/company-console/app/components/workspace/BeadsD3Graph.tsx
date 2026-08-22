"use client";

import { useEffect, useMemo, useRef } from "react";
import * as d3 from "d3";
import { isBooleanValue, isNumberValue, isStringValue } from "@/app/lib/json-value";

export type BeadsD3Node = {
  id: string;
  label: string;
  attributes?: Record<string, string | number | boolean | null | undefined>;
};

export type BeadsD3Edge = {
  from: string;
  to: string;
  relation: string;
  attributes?: Record<string, string | number | boolean | null | undefined>;
};

type BeadsD3GraphProps = {
  nodes: BeadsD3Node[];
  edges: BeadsD3Edge[];
  selectedNodeId?: string | null;
  hoveredNodeId?: string | null;
  showRelationshipLabels?: boolean;
  sizeMetric?: string;
  onSelectNode?: (nodeId: string) => void;
  onHoverNode?: (nodeId: string | null) => void;
};

type SimNode = d3.SimulationNodeDatum & BeadsD3Node & {
  radius: number;
  targetX: number;
  targetY: number;
};

type SimEdge = d3.SimulationLinkDatum<SimNode> & {
  relation: string;
  source: string | SimNode;
  target: string | SimNode;
};

function attrString(node: BeadsD3Node, key: string): string | undefined {
  const value = node.attributes?.[key];
  if (isStringValue(value) && value.trim()) return value.trim();
  if (isNumberValue(value) && Number.isFinite(value)) return String(value);
  if (isBooleanValue(value)) return String(value);
  return undefined;
}

function attrNumber(node: BeadsD3Node, key: string): number {
  const value = node.attributes?.[key];
  if (isNumberValue(value) && Number.isFinite(value)) return value;
  if (isStringValue(value) && value.trim()) {
    const parsed = Number(value);
    if (Number.isFinite(parsed)) return parsed;
  }
  return 0;
}

function nodeStatusColor(status?: string): string {
  const value = status?.toLowerCase() ?? "";
  if (value.includes("blocked")) return "#f59e0b";
  if (value.includes("progress")) return "#38bdf8";
  if (value.includes("closed") || value.includes("done")) return "#94a3b8";
  return "#10b981";
}

function relationColor(relation?: string): string {
  const value = relation?.toLowerCase() ?? "";
  if (value.includes("block")) return "#f59e0b";
  if (value.includes("depend")) return "#38bdf8";
  if (value.includes("parent") || value.includes("child")) return "#a78bfa";
  return "#737373";
}

function roleStroke(node: BeadsD3Node): string {
  const role = attrString(node, "graph_role");
  if (role === "cycle") return "#ef4444";
  if (role === "bridge") return "#f59e0b";
  if (role === "hub") return "#38bdf8";
  if (role === "authority") return "#a78bfa";
  if (role === "keystone") return "#10b981";
  return nodeStatusColor(attrString(node, "status"));
}

function endpointCoordinate(endpoint: string | SimNode, axis: "x" | "y", fallback: number): number {
  if (isStringValue(endpoint)) return fallback;
  return endpoint[axis] ?? fallback;
}

export function BeadsD3Graph({
  nodes,
  edges,
  selectedNodeId,
  hoveredNodeId,
  showRelationshipLabels,
  sizeMetric = "pagerank",
  onSelectNode,
  onHoverNode,
}: BeadsD3GraphProps) {
  const svgRef = useRef<SVGSVGElement | null>(null);
  const selectedRef = useRef(selectedNodeId ?? null);
  const hoveredRef = useRef(hoveredNodeId ?? null);
  const width = 720;
  const height = 360;

  const focusedIds = useMemo(() => {
    const focus = hoveredNodeId ?? selectedNodeId;
    if (!focus) return new Set<string>();
    return new Set(edges.filter((edge) => edge.from === focus || edge.to === focus).flatMap((edge) => [edge.from, edge.to]));
  }, [edges, hoveredNodeId, selectedNodeId]);

  useEffect(() => {
    selectedRef.current = selectedNodeId ?? null;
    hoveredRef.current = hoveredNodeId ?? null;
  }, [selectedNodeId, hoveredNodeId]);

  useEffect(() => {
    const svgEl = svgRef.current;
    if (!svgEl) return;

    const svg = d3.select(svgEl);
    svg.selectAll("*").remove();

    if (nodes.length === 0) return;

    const hasEdges = edges.length > 0;
    const metricMax = Math.max(1, ...nodes.map((node) => attrNumber(node, sizeMetric)));
    const gridCols = Math.max(1, Math.ceil(Math.sqrt(nodes.length)));
    const gridRows = Math.max(1, Math.ceil(nodes.length / gridCols));
    const cellX = Math.min(170, width / Math.max(2, gridCols + 1));
    const cellY = Math.min(120, height / Math.max(2, gridRows + 1));
    const gridOriginX = width / 2 - ((gridCols - 1) * cellX) / 2;
    const gridOriginY = height / 2 - ((gridRows - 1) * cellY) / 2;

    const simNodes: SimNode[] = nodes.map((node, index) => {
      const angle = (index / Math.max(1, nodes.length)) * Math.PI * 2;
      const metric = attrNumber(node, sizeMetric);
      const normalized = metricMax > 0 ? metric / metricMax : 0;
      const col = index % gridCols;
      const row = Math.floor(index / gridCols);
      const targetX = hasEdges ? width / 2 + Math.cos(angle) * 130 : gridOriginX + col * cellX;
      const targetY = hasEdges ? height / 2 + Math.sin(angle) * 95 : gridOriginY + row * cellY;
      return {
        ...node,
        x: targetX,
        y: targetY,
        targetX,
        targetY,
        radius: Math.max(14, Math.min(30, 16 + normalized * 14)),
      };
    });
    const simEdges: SimEdge[] = edges.map((edge) => ({
      source: edge.from,
      target: edge.to,
      relation: edge.relation,
    }));

    svg
      .attr("viewBox", `0 0 ${width} ${height}`)
      .attr("role", "img")
      .attr("aria-label", `Interactive Beads dependency graph sized by ${sizeMetric}`);

    const stage = svg.append("g").attr("class", "beads-d3-stage");
    const linkLayer = stage.append("g");
    const labelLayer = stage.append("g");
    const nodeLayer = stage.append("g");

    const marker = svg.append("defs").selectAll("marker").data(["arrow"]).join("marker")
      .attr("id", "beads-d3-arrow")
      .attr("viewBox", "0 -5 10 10")
      .attr("refX", 18)
      .attr("refY", 0)
      .attr("markerWidth", 7)
      .attr("markerHeight", 7)
      .attr("orient", "auto");
    marker.append("path").attr("d", "M0,-5L10,0L0,5").attr("fill", "#737373");

    const link = linkLayer
      .selectAll("line")
      .data(simEdges)
      .join("line")
      .attr("stroke", (edge) => relationColor(edge.relation))
      .attr("stroke-width", 1.4)
      .attr("stroke-opacity", 0.42)
      .attr("marker-end", "url(#beads-d3-arrow)");

    const edgeLabel = labelLayer
      .selectAll("text")
      .data(showRelationshipLabels ? simEdges : [])
      .join("text")
      .attr("text-anchor", "middle")
      .attr("font-size", 9)
      .attr("font-family", "ui-monospace, SFMono-Regular, Menlo, monospace")
      .attr("fill", "currentColor")
      .attr("opacity", 0.68)
      .attr("class", "text-muted-foreground")
      .text((edge) => edge.relation.slice(0, 18));

    const node = nodeLayer
      .selectAll<SVGGElement, SimNode>("g")
      .data(simNodes, (nodeDatum) => nodeDatum.id)
      .join("g")
      .attr("tabindex", 0)
      .attr("role", "button")
      .attr("class", "cursor-pointer outline-none")
      .on("click", (_event, nodeDatum) => onSelectNode?.(nodeDatum.id))
      .on("mouseenter", (_event, nodeDatum) => onHoverNode?.(nodeDatum.id))
      .on("mouseleave", () => onHoverNode?.(null))
      .on("keydown", (event, nodeDatum) => {
        if (event.key === "Enter" || event.key === " ") onSelectNode?.(nodeDatum.id);
      })
      .call(
        d3.drag<SVGGElement, SimNode>()
          .on("start", (event, nodeDatum) => {
            if (!event.active) simulation.alphaTarget(0.3).restart();
            nodeDatum.fx = nodeDatum.x;
            nodeDatum.fy = nodeDatum.y;
          })
          .on("drag", (event, nodeDatum) => {
            nodeDatum.fx = event.x;
            nodeDatum.fy = event.y;
          })
          .on("end", (event, nodeDatum) => {
            if (!event.active) simulation.alphaTarget(0);
            nodeDatum.fx = null;
            nodeDatum.fy = null;
          }),
      );

    node.append("circle")
      .attr("r", (nodeDatum) => nodeDatum.radius + 7)
      .attr("fill", (nodeDatum) => roleStroke(nodeDatum))
      .attr("opacity", (nodeDatum) => attrString(nodeDatum, "graph_role") === "orphan" ? 0.04 : 0.1);

    node.append("circle")
      .attr("r", (nodeDatum) => nodeDatum.radius)
      .attr("fill", "var(--background)")
      .attr("stroke", (nodeDatum) => roleStroke(nodeDatum))
      .attr("stroke-dasharray", (nodeDatum) => attrString(nodeDatum, "cycle_member") === "true" ? "3 2" : null)
      .attr("stroke-width", (nodeDatum) => attrString(nodeDatum, "graph_role") === "bridge" ? 2.6 : 1.8);

    node.append("text")
      .attr("y", -3)
      .attr("text-anchor", "middle")
      .attr("font-size", 12)
      .attr("font-weight", 600)
      .attr("font-family", "ui-monospace, SFMono-Regular, Menlo, monospace")
      .attr("fill", "currentColor")
      .attr("class", "text-foreground")
      .text((nodeDatum) => nodeDatum.id.slice(0, 10));

    node.append("text")
      .attr("y", 14)
      .attr("text-anchor", "middle")
      .attr("font-size", 10)
      .attr("fill", "currentColor")
      .attr("class", "text-muted-foreground")
      .text((nodeDatum) => String(attrString(nodeDatum, "graph_role") ?? "bead").slice(0, 12));

    node.append("title").text((nodeDatum) => `${nodeDatum.label || nodeDatum.id}\n${sizeMetric}: ${attrNumber(nodeDatum, sizeMetric)}`);

    const refreshFocus = () => {
      const focus = hoveredRef.current ?? selectedRef.current;
      const neighbors = new Set(simEdges.filter((edge) => {
        const source = isStringValue(edge.source) ? edge.source : edge.source.id;
        const target = isStringValue(edge.target) ? edge.target : edge.target.id;
        return source === focus || target === focus;
      }).flatMap((edge) => [
        isStringValue(edge.source) ? edge.source : edge.source.id,
        isStringValue(edge.target) ? edge.target : edge.target.id,
      ]));

      node.attr("opacity", (nodeDatum) => !focus || neighbors.has(nodeDatum.id) ? 1 : 0.35);
      link.attr("stroke-opacity", (edge) => {
        if (!focus) return 0.42;
        const source = isStringValue(edge.source) ? edge.source : edge.source.id;
        const target = isStringValue(edge.target) ? edge.target : edge.target.id;
        return source === focus || target === focus ? 0.66 : 0.12;
      });
      edgeLabel.attr("opacity", (edge) => {
        if (!focus) return 0.68;
        const source = isStringValue(edge.source) ? edge.source : edge.source.id;
        const target = isStringValue(edge.target) ? edge.target : edge.target.id;
        return source === focus || target === focus ? 0.86 : 0.12;
      });
    };

    const simulation = d3.forceSimulation(simNodes)
      .force("link", d3.forceLink<SimNode, SimEdge>(simEdges).id((nodeDatum) => nodeDatum.id).distance(118).strength(hasEdges ? 0.72 : 0))
      .force("charge", d3.forceManyBody().strength(hasEdges ? -280 : -70))
      .force("center", d3.forceCenter(width / 2, height / 2))
      .force("collision", d3.forceCollide<SimNode>().radius((nodeDatum) => nodeDatum.radius + 10))
      .force("x", d3.forceX<SimNode>((nodeDatum) => hasEdges ? width / 2 : nodeDatum.targetX).strength(hasEdges ? 0.04 : 0.36))
      .force("y", d3.forceY<SimNode>((nodeDatum) => hasEdges ? height / 2 : nodeDatum.targetY).strength(hasEdges ? 0.04 : 0.36));

    simulation.on("tick", () => {
      link
        .attr("x1", (edge) => endpointCoordinate(edge.source, "x", width / 2))
        .attr("y1", (edge) => endpointCoordinate(edge.source, "y", height / 2))
        .attr("x2", (edge) => endpointCoordinate(edge.target, "x", width / 2))
        .attr("y2", (edge) => endpointCoordinate(edge.target, "y", height / 2));
      edgeLabel
        .attr("x", (edge) => (endpointCoordinate(edge.source, "x", width / 2) + endpointCoordinate(edge.target, "x", width / 2)) / 2)
        .attr("y", (edge) => (endpointCoordinate(edge.source, "y", height / 2) + endpointCoordinate(edge.target, "y", height / 2)) / 2);
      node.attr("transform", (nodeDatum) => `translate(${nodeDatum.x ?? width / 2},${nodeDatum.y ?? height / 2})`);
      refreshFocus();
    });

    return () => {
      simulation.stop();
    };
  }, [edges, nodes, onHoverNode, onSelectNode, showRelationshipLabels, sizeMetric]);

  useEffect(() => {
    const svgEl = svgRef.current;
    if (!svgEl) return;
    const focus = hoveredNodeId ?? selectedNodeId;
    const svg = d3.select(svgEl);
    svg.selectAll<SVGGElement, SimNode>("g[role='button']").attr("opacity", (nodeDatum) => {
      if (!focus) return 1;
      return focusedIds.has(nodeDatum.id) || nodeDatum.id === focus ? 1 : 0.35;
    });
    svg.selectAll<SVGLineElement, SimEdge>("line").attr("stroke-opacity", (edge) => {
      if (!focus) return 0.42;
      const source = isStringValue(edge.source) ? edge.source : edge.source.id;
      const target = isStringValue(edge.target) ? edge.target : edge.target.id;
      return source === focus || target === focus ? 0.66 : 0.12;
    });
  }, [focusedIds, hoveredNodeId, selectedNodeId]);

  return (
    <svg
      ref={svgRef}
      className="h-[360px] w-full touch-none select-none text-foreground"
      viewBox={`0 0 ${width} ${height}`}
    />
  );
}

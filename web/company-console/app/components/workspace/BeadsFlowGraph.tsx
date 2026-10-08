"use client";

import { useCallback, useEffect, useMemo } from "react";
import {
  Background,
  Controls,
  MiniMap,
  ReactFlow,
  useEdgesState,
  useNodesState,
  type Edge,
  type Node,
  type NodeChange,
  type NodeMouseHandler,
} from "@xyflow/react";
import { isBooleanValue, isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";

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

const STORAGE_KEY = "company-os-beads-flow-positions";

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

function statusBackground(status?: string): string {
  const normalized = String(status ?? "").toLowerCase();
  if (normalized.includes("blocked")) return "#451a1a";
  if (normalized.includes("progress") || normalized.includes("claim")) return "#422006";
  if (normalized.includes("closed") || normalized.includes("done") || normalized.includes("complete")) return "#052e16";
  if (normalized.includes("defer")) return "#2e1065";
  return "#172554";
}

function savedPositions(): Record<string, { x: number; y: number }> {
  const browserWindow = globalThis.window;
  if (!browserWindow) return {};
  try {
    const parsed = JSON.parse(browserWindow.localStorage.getItem(STORAGE_KEY) ?? "{}");
    if (!isRecordValue(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed).flatMap(([id, value]) => {
        if (!isRecordValue(value) || !isNumberValue(value.x) || !isNumberValue(value.y)) return [];
        return [[id, { x: value.x, y: value.y }]];
      }),
    );
  } catch {
    return {};
  }
}

function nodePriority(node: BeadsFlowNode): string {
  const priority = attrString(node, "priority");
  return priority ? `P${priority}` : "P?";
}

function nodeType(node: BeadsFlowNode): string {
  return attrString(node, "issue_type") ?? attrString(node, "type") ?? "task";
}

function buildFlowNodes(inputNodes: BeadsFlowNode[], sizeMetric = "pagerank"): Node[] {
  const positions = savedPositions();
  const metricMax = Math.max(1, ...inputNodes.map((node) => attrNumber(node, sizeMetric)));
  const cols = Math.max(1, Math.ceil(Math.sqrt(inputNodes.length)));
  return inputNodes.map((node, index) => {
    const metric = attrNumber(node, sizeMetric);
    const size = 148 + Math.min(64, (metric / metricMax) * 64);
    const status = attrString(node, "status");
    const position = positions[node.id] ?? {
      x: (index % cols) * 250,
      y: Math.floor(index / cols) * 145,
    };

    return {
      id: node.id,
      position,
      data: {
        label: (
          <div className="min-w-0 text-left">
            <div className="flex items-center gap-1.5">
              <span className="truncate font-mono text-[10px] text-white/70">{node.id}</span>
              <span className="rounded border border-white/15 px-1 font-mono text-[9px] text-white/70">{nodePriority(node)}</span>
            </div>
            <div className="mt-1 line-clamp-2 text-xs font-medium leading-snug text-white">{node.label || node.id}</div>
            <div className="mt-1 flex items-center gap-1.5 text-[10px] text-white/60">
              <span className="truncate">{status ?? "open"}</span>
              <span>/</span>
              <span className="truncate">{nodeType(node)}</span>
            </div>
          </div>
        ),
      },
      style: {
        width: size,
        minHeight: 76,
        borderRadius: 8,
        border: `1px solid ${statusColor(status)}`,
        background: statusBackground(status),
        boxShadow: "0 18px 40px rgba(0,0,0,0.24)",
        color: "white",
        padding: 10,
      },
    };
  });
}

function buildFlowEdges(inputEdges: BeadsFlowEdge[], showRelationshipLabels: boolean): Edge[] {
  return inputEdges.map((edge, index) => {
    const isBlocking = edge.relation.toLowerCase().includes("block");
    return {
      id: `${edge.from}-${edge.to}-${edge.relation}-${index}`,
      source: edge.from,
      target: edge.to,
      label: showRelationshipLabels ? edge.relation : undefined,
      animated: isBlocking,
      type: "smoothstep",
      style: {
        stroke: isBlocking ? "#ef4444" : "#64748b",
        strokeWidth: isBlocking ? 2.5 : 1.5,
      },
      labelStyle: {
        fill: "#94a3b8",
        fontSize: 10,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, monospace",
      },
    };
  });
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
  const flowNodes = useMemo(() => buildFlowNodes(inputNodes, sizeMetric), [inputNodes, sizeMetric]);
  const flowEdges = useMemo(() => buildFlowEdges(inputEdges, showRelationshipLabels), [inputEdges, showRelationshipLabels]);
  const [nodes, setNodes, onNodesChange] = useNodesState(flowNodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState(flowEdges);

  useEffect(() => {
    setNodes(flowNodes);
  }, [flowNodes, setNodes]);

  useEffect(() => {
    setEdges(flowEdges);
  }, [flowEdges, setEdges]);

  useEffect(() => {
    setNodes((current) =>
      current.map((node) => ({
        ...node,
        selected: node.id === selectedNodeId,
        style: {
          ...node.style,
          outline: node.id === selectedNodeId ? "2px solid rgba(255,255,255,0.92)" : prerequisiteIds?.includes(node.id) ? "3px solid #fb923c" : dependentIds?.includes(node.id) ? "3px solid #38bdf8" : "none",
        },
      })),
    );
  }, [selectedNodeId, prerequisiteIds, dependentIds, flowNodes, setNodes]);

  const handleNodesChange = useCallback(
    (changes: NodeChange[]) => {
      onNodesChange(changes);
      const browserWindow = globalThis.window;
      if (!browserWindow) return;
      const nextPositions = { ...savedPositions() };
      for (const change of changes) {
        if (change.type === "position" && change.position) {
          nextPositions[change.id] = change.position;
        }
      }
      browserWindow.localStorage.setItem(STORAGE_KEY, JSON.stringify(nextPositions));
    },
    [onNodesChange],
  );

  const handleNodeClick = useCallback<NodeMouseHandler>(
    (_event, node) => {
      onSelectNode?.(node.id);
    },
    [onSelectNode],
  );

  const handleNodeMouseEnter = useCallback<NodeMouseHandler>(
    (_event, node) => {
      onHoverNode?.(node.id);
    },
    [onHoverNode],
  );

  const resetLayout = useCallback(() => {
    if (globalThis.window) globalThis.window.localStorage.removeItem(STORAGE_KEY);
    setNodes(buildFlowNodes(inputNodes, sizeMetric));
  }, [inputNodes, setNodes, sizeMetric]);

  return (
    <div className="relative h-[520px] w-full overflow-hidden bg-background">
      <button
        type="button"
        className="absolute right-3 top-3 z-10 rounded-md border border-admin-border bg-card px-2 py-1 text-[11px] text-muted-foreground hover:text-foreground"
        onClick={resetLayout}
      >
        Reset layout
      </button>
      <ReactFlow
        nodes={nodes}
        edges={edges}
        onNodesChange={handleNodesChange}
        onEdgesChange={onEdgesChange}
        onNodeClick={handleNodeClick}
        onNodeMouseEnter={handleNodeMouseEnter}
        onNodeMouseLeave={() => onHoverNode?.(null)}
        fitView
        fitViewOptions={{ padding: 0.22 }}
        minZoom={0.15}
        maxZoom={3}
        nodesDraggable
        nodesConnectable={false}
        elementsSelectable
        proOptions={{ hideAttribution: true }}
      >
        <Background color="rgba(148,163,184,0.18)" gap={18} />
        <Controls position="bottom-left" />
        <MiniMap
          position="bottom-right"
          pannable
          zoomable
          nodeColor={(node) => String(node.style?.border ?? "#64748b").replace("1px solid ", "")}
          maskColor="rgba(2,6,23,0.52)"
        />
      </ReactFlow>
    </div>
  );
}

"use client";

import Link from "next/link";
import { ChevronDown, X } from "lucide-react";

import { ContextWindowGaugeBadge, ContextWindowGaugeBreakdown } from "@/app/components/console/ContextWindowGauge";
import { ExecutionLaneChip } from "@/app/components/console/ExecutionProfileControl";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@/app/components/ui/collapsible";
import type { ContextWindowUsage } from "@/app/lib/hsm-api-types";
import type { ExecutionBackend, ExecutionMode, ExecutionPhase, RunStatus } from "@/app/lib/runtime-contract";
import { cn } from "@/app/lib/utils";

export type WorkspaceLiveRun = {
  runId: string;
  skill: string;
  status: RunStatus;
  summary: string | null;
  taskId?: string | null;
  executionMode?: ExecutionMode;
  executionBackend?: ExecutionBackend;
  executionPhase?: ExecutionPhase;
  executionLabel?: string;
  executionVerified?: boolean;
  pendingInteractions?: Array<{
    kind?: "approval" | "elicitation";
    resume_token?: string;
    tool_name?: string;
    call_id?: string | null;
    message?: string;
    ts_ms?: number;
  }>;
  todoQueue?: Array<{
    id?: string;
    content?: string;
    status?: string;
    updated_at?: string;
  }>;
  subagentTasks?: Array<{
    id?: string;
    description?: string;
    subagent_type?: string;
    model?: string;
    status?: string;
    updated_at?: string;
  }>;
  bridgeProxy?: {
    mode?: string;
    status?: string;
    last_tool?: string | null;
    last_mcp_server?: string | null;
    last_mcp_tool?: string | null;
    call_count?: number;
    last_error?: string | null;
  } | null;
  executionLane?: string;
  executionProfileLabel?: string;
  executionProfileBlocked?: string | null;
  contextWindowUsage?: ContextWindowUsage | null;
};

export type WorkspaceRunTimelineEntry = {
  seq: number;
  runId: string;
  tsMs: number;
  phase: "run_start" | "tool_start" | "tool_complete" | "tool_error" | "checkpoint" | "resume" | "run_status";
  message: string;
  toolName?: string | null;
  callId?: string | null;
};

type WorkspaceAgentRunPanelProps = {
  edge: "top" | "bottom";
  open: boolean;
  liveRun: WorkspaceLiveRun;
  companyId: string;
  summaryText: string;
  actionBusy: boolean;
  actionError: string | null;
  needsApproval: boolean;
  timeline: WorkspaceRunTimelineEntry[];
  onOpenChange: (open: boolean) => void;
  onDismiss: () => void;
  onEscalate: () => void;
  onPromoteFollowup: () => void;
  onResume: () => void;
};

function timelineTone(event: WorkspaceRunTimelineEntry): string {
  if (event.phase === "tool_error" || event.phase === "checkpoint") return "text-amber-200";
  if (event.phase === "run_status" && /error|cancelled/i.test(event.message)) return "text-red-200";
  return "text-[#9bb4d0]";
}

export function WorkspaceAgentRunPanel({
  edge,
  open,
  liveRun,
  companyId,
  summaryText,
  actionBusy,
  actionError,
  needsApproval,
  timeline,
  onOpenChange,
  onDismiss,
  onEscalate,
  onPromoteFollowup,
  onResume,
}: WorkspaceAgentRunPanelProps) {
  if (!companyId) return null;
  const borderClass = edge === "top" ? "border-b border-[#1a1a1a]" : "border-t border-[#1a1a1a]";
  const actionLabel = actionBusy ? "Working…" : null;
  const terminalWithTask =
    (liveRun.status === "error" || liveRun.status === "cancelled" || liveRun.status === "success")
    && Boolean(liveRun.taskId);
  return (
    <Collapsible open={open} onOpenChange={onOpenChange} className={cn("shrink-0 bg-[#0a0a0c]", borderClass)}>
      <CollapsibleTrigger className="flex w-full items-center gap-2 px-4 py-2 text-left outline-none hover:bg-white/[0.03] [&[data-state=open]>svg:first-child]:rotate-180">
        <ChevronDown className="size-3.5 shrink-0 text-[#444444] transition-transform" aria-hidden />
        <Badge
          variant="outline"
          className={cn(
            "shrink-0 border font-mono text-[9px] uppercase",
            liveRun.status === "running" && "border-amber-500/50 text-amber-200",
            liveRun.status === "waiting" && "border-sky-500/50 text-sky-200",
            liveRun.status === "success" && "border-emerald-500/40 text-emerald-200",
            liveRun.status === "error" && "border-red-500/40 text-red-200",
            liveRun.status === "cancelled" && "border-[#444444] text-[#999999]",
          )}
        >
          {liveRun.status}
        </Badge>
        <ContextWindowGaugeBadge usage={liveRun.contextWindowUsage} />
        <span className="min-w-0 flex-1 truncate font-mono text-[10px] text-[#a8a8a8]">
          Run · {liveRun.skill}
          {liveRun.executionLabel ? <span className="text-[#555555]"> · {liveRun.executionLabel}</span> : null}
        </span>
      </CollapsibleTrigger>
      <CollapsibleContent className="space-y-2 border-t border-[#1a1a1a] px-3 pb-3 pt-2">
        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0 flex-1 space-y-1">
            <p className="font-mono text-[9px] text-[#777777]">
              mode {liveRun.executionLabel ?? liveRun.executionMode ?? "pending"}
              {liveRun.executionVerified ? " · verified" : " · unverified"}
              {liveRun.taskId ? (
                <> · <Link href={`/workspace/issues?focus=${encodeURIComponent(liveRun.taskId)}`} className="text-[#6b8cae] hover:underline">task {liveRun.taskId.slice(0, 8)}…</Link></>
              ) : null}
            </p>
            {liveRun.executionLane || liveRun.executionProfileLabel ? (
              <ExecutionLaneChip lane={liveRun.executionLane} profileLabel={liveRun.executionProfileLabel} blocked={liveRun.executionProfileBlocked} />
            ) : null}
            {summaryText ? (
              <p className="max-h-40 overflow-y-auto whitespace-pre-wrap break-words font-mono text-[9px] text-[#888888]" title={summaryText.length > 400 ? summaryText : undefined}>{summaryText}</p>
            ) : (
              <p className="font-mono text-[9px] text-[#555555]">Tool traces stream in the transcript above.</p>
            )}
          </div>
          <button type="button" title="Dismiss run panel" className="flex size-7 shrink-0 items-center justify-center rounded-md text-[#666666] hover:bg-white/[0.06] hover:text-[#e8e8e8]" onClick={onDismiss}>
            <X className="size-3.5" strokeWidth={1.5} />
          </button>
        </div>
        {terminalWithTask ? (
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="outline" size="xs" className="border-amber-500/40 bg-transparent font-mono text-[10px] text-amber-200 hover:bg-amber-500/10" disabled={actionBusy} onClick={onEscalate}>
              {actionLabel ?? "Needs Human"}
            </Button>
            <Button variant="outline" size="xs" className="border-[#3b82f6]/40 bg-transparent font-mono text-[10px] text-[#8cc2ff] hover:bg-[#3b82f6]/10" disabled={actionBusy} onClick={onPromoteFollowup}>
              {actionLabel ?? "Promote Follow-up"}
            </Button>
          </div>
        ) : null}
        {actionError ? <p className="font-mono text-[10px] uppercase tracking-wide text-[#D4A843]">[ERROR: {actionError}]</p> : null}
        {needsApproval ? (
          <div className="rounded border border-amber-500/30 bg-amber-500/5 px-2 py-1.5">
            <p className="font-mono text-[10px] text-amber-200">Blocked tool action queued for operator approval.</p>
            <div className="mt-1 flex flex-wrap items-center gap-2">
              <Link href="/workspace/approvals" className="font-mono text-[10px] text-amber-100 underline underline-offset-2">Open approvals inbox</Link>
              <Button variant="outline" size="xs" className="border-emerald-500/40 bg-transparent font-mono text-[10px] text-emerald-200 hover:bg-emerald-500/10" disabled={actionBusy} onClick={onResume}>
                {actionLabel ?? "Resume Run"}
              </Button>
            </div>
          </div>
        ) : null}
        <ContextWindowGaugeBreakdown usage={liveRun.contextWindowUsage} />
        {timeline.length > 0 ? (
          <div className="rounded border border-[#2b2b2b] bg-black/50 p-1.5">
            <p className="mb-1 font-mono text-[9px] uppercase tracking-wide text-[#8ea3bd]">Run timeline</p>
            <div className="max-h-36 space-y-0.5 overflow-y-auto">
              {timeline.map((event) => (
                <p key={`${event.runId}-${event.seq}`} className={cn("font-mono text-[9px]", timelineTone(event))}>
                  #{event.seq} [{event.phase}] {event.message}
                </p>
              ))}
            </div>
          </div>
        ) : null}
      </CollapsibleContent>
    </Collapsible>
  );
}

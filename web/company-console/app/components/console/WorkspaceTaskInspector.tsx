"use client";

import Link from "next/link";
import { Bot, X } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { isDoneTask, isPlanTask } from "@/app/lib/workspace-issue";
import { cn } from "@/app/lib/utils";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import { TaskDecisionRecommendations } from "./TaskDecisionRecommendations";

type WorkspaceTaskInspectorProps = {
  selection: { id: string; title?: string };
  task: HsmTaskRow | null;
  companySlug?: string;
  building: boolean;
  buildError: string | null;
  formatRunText: (text: string | null | undefined) => string;
  onClose: () => void;
  onBuildIssue: (task: HsmTaskRow) => void;
};

function taskStateDot(state: string | null | undefined): string {
  const normalized = (state ?? "").toLowerCase();
  if (normalized === "done" || normalized === "completed") return "bg-[#30d158]";
  if (normalized === "active" || normalized === "in_progress" || normalized === "running") {
    return "bg-[#0a84ff] nd-agent-status-dot--busy";
  }
  if (normalized === "failed" || normalized === "error" || normalized === "cancelled")
    return "bg-[#ff453a]";
  return "bg-[#636366]";
}

function runStatusTone(status: string | null | undefined): string {
  if (status === "done" || status === "completed") return "text-[#30d158]";
  if (status === "failed" || status === "error") return "text-[#ff453a]";
  return "text-[#8e8e93]";
}

function PreviewText({
  text,
  maxHeightClass,
  className,
}: {
  text: string;
  maxHeightClass: string;
  className: string;
}) {
  return (
    <p
      className={cn("overflow-y-auto whitespace-pre-wrap break-words", maxHeightClass, className)}
      title={text.length > 400 ? text : undefined}
    >
      {text}
    </p>
  );
}

export function WorkspaceTaskInspector({
  selection,
  task,
  companySlug,
  building,
  buildError,
  formatRunText,
  onClose,
  onBuildIssue,
}: WorkspaceTaskInspectorProps) {
  return (
    <div
      className="shrink-0 overflow-y-auto border-b border-[#2c2c2e] px-4 py-4"
      style={{ maxHeight: "60%" }}
    >
      <div className="mb-3 flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <p className="text-[11px] font-semibold uppercase tracking-wide text-[#636366]">Task</p>
          <p className="mt-1 font-sans text-[14px] font-semibold leading-snug text-[#ebebf5]">
            {selection.title ?? selection.id}
          </p>
        </div>
        <button
          type="button"
          onClick={onClose}
          className="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-md text-[#636366] transition-colors hover:bg-white/[0.08] hover:text-[#ebebf5]"
          title="Close"
        >
          <X className="size-3.5" />
        </button>
      </div>

      {task ? (
        <>
          <div className="mb-3 flex flex-wrap items-center gap-2">
            <span className="inline-flex items-center gap-1.5">
              <span className={cn("size-2 shrink-0 rounded-full", taskStateDot(task.state))} />
              <span className="font-sans text-[12px] font-medium text-[#8e8e93]">{task.state}</span>
            </span>
            {task.owner_persona ? (
              <span className="inline-flex items-center gap-1 rounded-md bg-white/[0.06] px-2 py-0.5">
                <Bot className="size-3 text-[#636366]" />
                <span className="font-sans text-[12px] text-[#8e8e93]">{task.owner_persona}</span>
              </span>
            ) : null}
            {isPlanTask(task) ? (
              <span className="rounded-md border border-violet-500/40 px-1.5 py-0.5 font-sans text-[11px] text-violet-400">
                plan
              </span>
            ) : null}
          </div>

          {task.run ? (
            <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] p-3">
              <p className="mb-2 text-[11px] font-semibold uppercase tracking-wide text-[#636366]">
                Run outcome
              </p>
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <span className="font-sans text-[12px] text-[#636366]">Tool calls</span>
                  <span
                    className={cn(
                      "font-sans text-[13px] font-medium",
                      (task.run.tool_calls ?? 0) > 0 ? "text-[#ebebf5]" : "text-[#636366]",
                    )}
                  >
                    {(task.run.tool_calls ?? 0) > 0
                      ? `${task.run.tool_calls} executed`
                      : "No tool calls executed"}
                  </span>
                </div>
                <div className="flex items-center justify-between">
                  <span className="font-sans text-[12px] text-[#636366]">Status</span>
                  <span
                    className={cn(
                      "font-sans text-[12px] font-medium",
                      runStatusTone(task.run.status),
                    )}
                  >
                    {task.run.status}
                  </span>
                </div>
                {task.run.finished_at ? (
                  <div className="flex items-center justify-between">
                    <span className="font-sans text-[12px] text-[#636366]">Finished</span>
                    <span className="font-sans text-[12px] text-[#8e8e93]">
                      {new Date(task.run.finished_at).toLocaleString(undefined, {
                        month: "short",
                        day: "numeric",
                        hour: "2-digit",
                        minute: "2-digit",
                      })}
                    </span>
                  </div>
                ) : null}
                {task.run.log_tail?.trim() ? (
                  <div className="mt-2 border-t border-[#2c2c2e] pt-2">
                    <p className="mb-1 text-[10px] font-semibold uppercase tracking-wide text-[#636366]">
                      Outcome
                    </p>
                    <PreviewText
                      text={formatRunText(task.run.log_tail)}
                      maxHeightClass="max-h-48"
                      className="font-sans text-[12px] leading-relaxed text-[#8e8e93]"
                    />
                  </div>
                ) : null}
              </div>
            </div>
          ) : (
            <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] px-3 py-2.5">
              <p className="font-sans text-[12px] text-[#636366]">No run data yet</p>
            </div>
          )}

          {task.specification?.trim() ? (
            <div className="mb-3">
              <p className="mb-1.5 text-[11px] font-semibold uppercase tracking-wide text-[#636366]">
                Objective
              </p>
              <PreviewText
                text={task.specification.trim()}
                maxHeightClass="max-h-40"
                className="font-sans text-[13px] leading-relaxed text-[#8e8e93]"
              />
            </div>
          ) : null}

          <TaskDecisionRecommendations taskId={task.id} />

          {isPlanTask(task) && isDoneTask(task) ? (
            <div className="mb-3">
              <Button
                variant="outline"
                size="xs"
                className="border-violet-500/50 bg-transparent font-sans text-[12px] text-violet-300 hover:bg-violet-500/10"
                disabled={building}
                onClick={() => onBuildIssue(task)}
              >
                {building ? "Building…" : "Build issue from plan"}
              </Button>
              {buildError ? <p className="mt-1 text-[11px] text-red-400">{buildError}</p> : null}
            </div>
          ) : null}
        </>
      ) : (
        <div className="mb-3 rounded-lg border border-[#2c2c2e] bg-[#1c1c1e] px-3 py-2.5">
          <p className="font-mono text-[11px] text-[#636366]">{selection.id}</p>
        </div>
      )}

      <div className="flex flex-wrap items-center gap-2">
        {task?.run?.run_id && companySlug ? (
          <Link
            href={companyScopedRunHref(companySlug, task.run.run_id)}
            className="flex-1 rounded-lg border border-[#3a3a3c] bg-transparent px-3 py-1.5 text-center font-sans text-[13px] font-medium text-[#8e8e93] transition-colors duration-[130ms] hover:bg-white/[0.06] hover:text-[#ebebf5]"
          >
            Open run story
          </Link>
        ) : null}
        <Link
          href={`/workspace/issues?focus=${encodeURIComponent(selection.id)}`}
          className="flex-1 rounded-lg border border-[#3a3a3c] bg-transparent px-3 py-1.5 text-center font-sans text-[13px] font-medium text-[#8e8e93] transition-colors duration-[130ms] hover:bg-white/[0.06] hover:text-[#ebebf5]"
        >
          View in Issues
        </Link>
      </div>
    </div>
  );
}

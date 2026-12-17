"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { RefreshCw } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/app/components/ui/sheet";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/app/components/ui/tabs";
import {
  formatMinutes,
  groupByHolder,
  parseAgentWork,
  type AgentWorkSnapshot,
  type HeldTask,
  type Pace,
} from "@/app/lib/agent-work";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

const LIST_LIMIT = 25;

const PACE_LABEL = {
  moving: "Moving",
  quiet: "Quiet",
  stalled: "Stalled",
  unknown: "No timing",
} satisfies Record<Pace, string>;

const PACE_DOT = {
  moving: "bg-emerald-400",
  quiet: "bg-amber-400",
  stalled: "bg-red-400",
  unknown: "bg-muted-foreground/40",
} satisfies Record<Pace, string>;

function stamp(value?: string) {
  if (!value) return "time not recorded";
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleString();
}

function plural(count: number, one: string, many = `${one}s`) {
  return `${count} ${count === 1 ? one : many}`;
}

function words(value?: string) {
  return value ? value.replaceAll("_", " ") : undefined;
}

function PaceMark({ pace }: { pace: Pace }) {
  return (
    <span className="inline-flex w-[4.75rem] shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
      <span aria-hidden className={`size-1.5 rounded-full ${PACE_DOT[pace]}`} />
      {PACE_LABEL[pace]}
    </span>
  );
}

function TaskId({ id }: { id: string }) {
  // Ids can be 50+ characters; let them break instead of pushing the row off screen.
  return <span className="min-w-0 break-all font-mono text-[11px] text-primary">{id}</span>;
}

function Stat({
  label,
  value,
  detail,
}: {
  label: string;
  value: number | undefined;
  detail?: string;
}) {
  return (
    <div className="bg-card px-4 py-3.5">
      <p className="text-xs text-muted-foreground">{label}</p>
      <p className="mt-1 text-2xl font-semibold tabular-nums tracking-tight text-foreground">
        {value ?? "–"}
      </p>
      {detail ? <p className="mt-0.5 text-xs text-muted-foreground">{detail}</p> : null}
    </div>
  );
}

function Empty({ children }: { children: React.ReactNode }) {
  return (
    <p className="rounded-lg border border-dashed border-admin-border px-5 py-10 text-sm text-muted-foreground">
      {children}
    </p>
  );
}

function Shortened({ shown, total, noun }: { shown: number; total: number; noun: string }) {
  if (total <= shown) return null;
  return (
    <p className="mt-3 text-xs text-muted-foreground">
      Showing {shown} of {total} {noun}. The{" "}
      <Link href="/workspace/beads" className="text-primary underline-offset-4 hover:underline">
        Ledger
      </Link>{" "}
      has the rest.
    </p>
  );
}

function HeldDetail({ task }: { task: HeldTask }) {
  const facts: Array<[string, string]> = [
    ["Held by", task.holder ?? "Nobody assigned"],
    ["Status", words(task.status) ?? "unknown"],
    [
      "Last update",
      task.updatedAt
        ? `${stamp(task.updatedAt)} (${formatMinutes(task.ageMinutes)} ago)`
        : "not recorded",
    ],
    ["Waits on", plural(task.dependsOn, "task")],
    ["Waiting on this", plural(task.blocks, "task")],
  ];
  if (task.priority !== undefined) facts.push(["Priority", `P${task.priority}`]);
  if (task.issueType) facts.push(["Type", task.issueType]);

  return (
    <div className="space-y-6 overflow-y-auto px-4 pb-6">
      <dl className="grid grid-cols-[7.5rem_minmax(0,1fr)] gap-x-3 gap-y-2 text-sm">
        {facts.map(([label, value]) => (
          <div key={label} className="contents">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="min-w-0 break-words text-foreground">{value}</dd>
          </div>
        ))}
      </dl>

      {task.labels.length > 0 ? (
        <div className="flex flex-wrap gap-1.5">
          {task.labels.map((label) => (
            <Badge key={label} variant="outline" className="font-normal">
              {label}
            </Badge>
          ))}
        </div>
      ) : null}

      <section>
        <h3 className="text-sm font-medium text-foreground">Ledger assessment</h3>
        <p className="mt-1 text-sm text-muted-foreground">
          {words(task.classification) ?? "No assessment recorded"}
          {task.recommendedAction ? ` · suggested next step: ${words(task.recommendedAction)}` : ""}
        </p>
        {task.evidenceSources.length > 0 ? (
          <p className="mt-1 text-xs text-muted-foreground">
            Based on {task.evidenceSources.map(words).join(", ")}.
          </p>
        ) : null}
      </section>

      <section>
        <h3 className="text-sm font-medium text-foreground">Latest notes</h3>
        {task.comments.length === 0 ? (
          <p className="mt-1 text-sm text-muted-foreground">No notes on this task yet.</p>
        ) : (
          <ol className="mt-2 space-y-4">
            {task.comments.map((comment, index) => (
              <li
                key={`${comment.createdAt ?? "note"}-${index}`}
                className="border-l border-admin-border pl-3"
              >
                <p className="text-xs text-muted-foreground">
                  <span className="font-medium text-foreground">{comment.author}</span> ·{" "}
                  {stamp(comment.createdAt)}
                </p>
                <p className="mt-1 whitespace-pre-wrap break-words text-sm leading-6 text-foreground">
                  {comment.text}
                </p>
              </li>
            ))}
          </ol>
        )}
      </section>
    </div>
  );
}

export default function AgentWorkPage() {
  const [snapshot, setSnapshot] = useState<AgentWorkSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<HeldTask | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const response = await fetch("/api/beads-viewer?mode=agents", { cache: "no-store" });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        const message =
          isRecordValue(payload) && isStringValue(payload.error) ? payload.error : null;
        throw new Error(message ?? `The ledger could not be read (HTTP ${response.status}).`);
      }
      setSnapshot(parseAgentWork(payload));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const groups = useMemo(() => groupByHolder(snapshot?.held ?? []), [snapshot]);
  const held = snapshot?.held ?? [];
  const stalled = held.filter((task) => task.pace === "stalled").length;
  const quiet = held.filter((task) => task.pace === "quiet").length;
  const thresholds = held.find(
    (task) => task.quietAfterMinutes !== undefined && task.stalledAfterMinutes !== undefined,
  );
  const ready = snapshot?.ready.slice(0, LIST_LIMIT) ?? [];
  const blocked = snapshot?.blocked.slice(0, LIST_LIMIT) ?? [];
  const closed = snapshot?.closed ?? [];

  return (
    <main
      data-testid="agent-work-surface"
      className="mx-auto max-w-6xl px-4 py-8 text-foreground sm:px-6"
    >
      <header className="flex flex-wrap items-end justify-between gap-4 border-b border-border pb-6">
        <div className="max-w-2xl">
          <p className="pc-page-eyebrow">Team</p>
          <h1 className="pc-page-title">Agent work</h1>
          <p className="pc-page-desc">
            Who holds each task in the ledger, how long since it last moved, and what finished
            recently.
          </p>
        </div>
        <div className="flex items-center gap-3">
          {snapshot?.generatedAt ? (
            <span className="text-xs text-muted-foreground">
              Read {stamp(snapshot.generatedAt)}
            </span>
          ) : null}
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => void load()}
            disabled={loading}
            title="Reads the ledger again. It does not start or change any work."
          >
            <RefreshCw aria-hidden className={`size-3.5 ${loading ? "animate-spin" : ""}`} />
            {loading ? "Reading" : "Refresh"}
          </Button>
        </div>
      </header>

      {error ? (
        <p
          role="alert"
          className="mt-5 border-l-2 border-red-400 bg-red-400/5 px-3 py-2 text-sm text-red-200"
        >
          {error}
        </p>
      ) : null}
      {snapshot?.problems.map((problem) => (
        <p
          key={problem.source}
          role="alert"
          className="mt-5 border-l-2 border-amber-400 bg-amber-400/5 px-3 py-2 text-sm text-amber-100"
        >
          {problem.source} is missing: {problem.message}
        </p>
      ))}

      {!snapshot && loading ? (
        <div className="mt-6 space-y-3" aria-busy="true" aria-label="Reading the ledger">
          <Skeleton className="h-20 w-full rounded-lg" />
          <Skeleton className="h-9 w-80 max-w-full rounded-lg" />
          <Skeleton className="h-64 w-full rounded-lg" />
        </div>
      ) : null}

      {snapshot ? (
        <>
          <div className="mt-6 grid grid-cols-2 gap-px overflow-hidden rounded-lg border border-admin-border bg-admin-border lg:grid-cols-4">
            <Stat
              label="Held"
              value={held.length}
              detail={held.length > 0 ? `${stalled} stalled · ${quiet} quiet` : "nothing claimed"}
            />
            <Stat label="Ready to pick up" value={snapshot.counts.ready ?? snapshot.readyTotal} />
            <Stat label="Blocked" value={snapshot.counts.blocked ?? snapshot.blockedTotal} />
            <Stat label="Closed" value={snapshot.counts.closed} detail="all time" />
          </div>

          <Tabs defaultValue="held" className="mt-6">
            <div className="overflow-x-auto">
              <TabsList className="w-max">
                <TabsTrigger value="held">Held by agent</TabsTrigger>
                <TabsTrigger value="ready">Ready</TabsTrigger>
                <TabsTrigger value="blocked">Blocked</TabsTrigger>
                <TabsTrigger value="closed">Recently closed</TabsTrigger>
              </TabsList>
            </div>

            <TabsContent value="held" className="mt-4">
              {groups.length === 0 ? (
                <Empty>
                  No agent is holding a task right now. Claimed and in-progress tasks appear here.
                </Empty>
              ) : (
                <div className="space-y-5">
                  {thresholds ? (
                    <p className="text-xs text-muted-foreground">
                      A task counts as quiet after {formatMinutes(thresholds.quietAfterMinutes)}{" "}
                      without an update and stalled after{" "}
                      {formatMinutes(thresholds.stalledAfterMinutes)}. Those limits come from the
                      ledger.
                    </p>
                  ) : null}
                  {groups.map((group) => (
                    <section
                      key={group.holder ?? "unassigned"}
                      data-testid="agent-work-holder"
                      className="overflow-hidden rounded-lg border border-admin-border bg-card"
                    >
                      <header className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-admin-border px-4 py-2.5">
                        <span
                          aria-hidden
                          className="flex size-6 items-center justify-center rounded-full bg-muted text-[11px] font-medium uppercase text-foreground"
                        >
                          {(group.holder ?? "?").slice(0, 1)}
                        </span>
                        <h2 className="text-sm font-medium text-foreground">
                          {group.holder ?? "Nobody assigned"}
                        </h2>
                        <span className="ml-auto text-xs text-muted-foreground">
                          {plural(group.tasks.length, "task")}
                          {group.stalled > 0 ? ` · ${group.stalled} stalled` : ""}
                          {group.quiet > 0 ? ` · ${group.quiet} quiet` : ""}
                        </span>
                      </header>
                      <ul className="divide-y divide-admin-border">
                        {group.tasks.map((task) => (
                          <li key={task.id}>
                            <button
                              type="button"
                              onClick={() => setSelected(task)}
                              className="flex w-full flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5 text-left transition-colors hover:bg-muted/60 focus-visible:bg-muted/60 focus-visible:outline-none"
                            >
                              <PaceMark pace={task.pace} />
                              <TaskId id={task.id} />
                              <span className="min-w-0 flex-1 basis-56 truncate text-sm text-foreground">
                                {task.title}
                              </span>
                              <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                                {formatMinutes(task.ageMinutes)} since update
                              </span>
                              <Badge variant="outline" className="shrink-0 font-normal">
                                {words(task.status)}
                              </Badge>
                            </button>
                          </li>
                        ))}
                      </ul>
                    </section>
                  ))}
                </div>
              )}
            </TabsContent>

            <TabsContent value="ready" className="mt-4">
              {ready.length === 0 ? (
                <Empty>
                  Nothing is ready to pick up. Tasks appear here once everything they wait on is
                  closed.
                </Empty>
              ) : (
                <ul className="divide-y divide-admin-border overflow-hidden rounded-lg border border-admin-border bg-card">
                  {ready.map((task) => (
                    <li
                      key={task.id}
                      className="flex flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2.5"
                    >
                      <TaskId id={task.id} />
                      <span className="min-w-0 flex-1 basis-56 truncate text-sm text-foreground">
                        {task.title}
                      </span>
                      {task.priority !== undefined ? (
                        <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                          P{task.priority}
                        </span>
                      ) : null}
                      <span className="shrink-0 text-xs text-muted-foreground">
                        {task.assignee ?? "Unclaimed"}
                      </span>
                    </li>
                  ))}
                </ul>
              )}
              <Shortened shown={ready.length} total={snapshot.readyTotal} noun="ready tasks" />
            </TabsContent>

            <TabsContent value="blocked" className="mt-4">
              {blocked.length === 0 ? (
                <Empty>Nothing is blocked.</Empty>
              ) : (
                <ul className="divide-y divide-admin-border overflow-hidden rounded-lg border border-admin-border bg-card">
                  {blocked.map((task) => (
                    <li key={task.id} className="px-4 py-2.5">
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                        <TaskId id={task.id} />
                        <span className="min-w-0 flex-1 basis-56 truncate text-sm text-foreground">
                          {task.title}
                        </span>
                        {task.priority !== undefined ? (
                          <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
                            P{task.priority}
                          </span>
                        ) : null}
                      </div>
                      <p className="mt-1 break-words text-xs text-muted-foreground">
                        Waiting on {plural(task.blockedByCount, "task")}
                        {task.blockedBy.length > 0 ? (
                          <>
                            :{" "}
                            <span className="font-mono">
                              {task.blockedBy.slice(0, 3).join(", ")}
                            </span>
                          </>
                        ) : null}
                        {task.blockedByCount > 3 ? ` and ${task.blockedByCount - 3} more` : ""}
                      </p>
                    </li>
                  ))}
                </ul>
              )}
              <Shortened
                shown={blocked.length}
                total={snapshot.blockedTotal}
                noun="blocked tasks"
              />
            </TabsContent>

            <TabsContent value="closed" className="mt-4">
              {closed.length === 0 ? (
                <Empty>No task has been closed yet.</Empty>
              ) : (
                <ul className="divide-y divide-admin-border overflow-hidden rounded-lg border border-admin-border bg-card">
                  {closed.map((task) => (
                    <li key={task.id} className="px-4 py-2.5">
                      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                        <TaskId id={task.id} />
                        <span className="min-w-0 flex-1 basis-56 truncate text-sm text-foreground">
                          {task.title}
                        </span>
                        <span className="shrink-0 text-xs text-muted-foreground">
                          {task.assignee ?? "No holder recorded"}
                        </span>
                        <time className="shrink-0 text-xs tabular-nums text-muted-foreground">
                          {stamp(task.closedAt)}
                        </time>
                      </div>
                      {task.closeReason ? (
                        <p
                          className="mt-1 line-clamp-2 break-words text-xs text-muted-foreground"
                          title={task.closeReason}
                        >
                          {task.closeReason}
                        </p>
                      ) : null}
                    </li>
                  ))}
                </ul>
              )}
            </TabsContent>
          </Tabs>
        </>
      ) : null}

      <Sheet
        open={selected !== null}
        onOpenChange={(open) => {
          if (!open) setSelected(null);
        }}
      >
        <SheetContent className="w-full gap-0 sm:max-w-lg">
          {selected ? (
            <>
              <SheetHeader>
                <SheetTitle className="pr-6 leading-snug">{selected.title}</SheetTitle>
                <SheetDescription className="flex flex-wrap items-center gap-2">
                  <TaskId id={selected.id} />
                  <PaceMark pace={selected.pace} />
                </SheetDescription>
              </SheetHeader>
              <HeldDetail task={selected} />
            </>
          ) : null}
        </SheetContent>
      </Sheet>
    </main>
  );
}

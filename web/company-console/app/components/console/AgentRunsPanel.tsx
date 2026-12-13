"use client";

import { useState } from "react";
import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, ArrowUpRight } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import {
  Card,
  CardContent,
  CardHeader,
  CardTitle,
  CardDescription,
} from "@/app/components/ui/card";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Textarea } from "@/app/components/ui/textarea";
import { Input } from "@/app/components/ui/input";
import { useSelfImprovementSummary } from "@/app/lib/hsm-queries";
import { formatRunExecutionLabel, parseRunExecution } from "@/app/lib/runtime-contract";
import { companyScopedAgentHref, companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import {
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

// ── API types ────────────────────────────────────────────────────────────────

type AgentRun = {
  id: string;
  company_id: string;
  task_id: string | null;
  company_agent_id: string | null;
  external_run_id: string | null;
  external_system: string;
  status: "running" | "waiting" | "success" | "error" | "cancelled";
  started_at: string;
  finished_at: string | null;
  summary: string | null;
  meta: JsonObject;
};

type FeedbackEvent = {
  id: string;
  run_id: string;
  step_index: number | null;
  actor: string;
  kind: "comment" | "correction" | "blocker" | "praise";
  body: string;
  created_at: string;
  spawned_task_id: string | null;
};

type RunArtifactFile = {
  path: string;
  call_count: number;
  tools: string[];
  last_tool: string;
  before_snapshot: string | null;
  after_snapshot: string | null;
  updated_at: string | null;
};

// ── Helpers ───────────────────────────────────────────────────────────────────

function statusVariant(
  status: AgentRun["status"],
): "default" | "secondary" | "destructive" | "outline" {
  if (status === "success") return "default";
  if (status === "running") return "secondary";
  if (status === "error") return "destructive";
  return "outline";
}

function kindVariant(
  kind: FeedbackEvent["kind"],
): "default" | "secondary" | "destructive" | "outline" {
  if (kind === "praise") return "default";
  if (kind === "comment") return "secondary";
  if (kind === "blocker") return "destructive";
  return "outline"; // correction
}

function fmtTs(ts: string | null): string {
  if (!ts) return "—";
  const millis = Date.parse(ts);
  if (!Number.isFinite(millis)) return ts;
  return new Date(millis)
    .toISOString()
    .replace("T", " ")
    .replace(/\.\d{3}Z$/, " UTC");
}

function executionModeLabel(run: AgentRun): string {
  const meta = isRecordValue(run.meta) ? run.meta : {};
  const status = isStringValue(run.status) ? run.status : undefined;
  const runStatus =
    status === "success" ||
    status === "error" ||
    status === "cancelled" ||
    status === "running" ||
    status === "waiting"
      ? status
      : undefined;
  return formatRunExecutionLabel(parseRunExecution(meta, runStatus));
}

function executionVerified(run: AgentRun): boolean {
  return run.meta?.execution_verified === true;
}

function parseRunArtifacts(meta: JsonObject): RunArtifactFile[] {
  const ro = meta?.run_artifacts;
  if (!isRecordValue(ro)) return [];
  const touched = ro.touched_files;
  if (!Array.isArray(touched)) return [];
  const out: RunArtifactFile[] = [];
  for (const item of touched) {
    if (!isRecordValue(item)) continue;
    const o = item;
    const path = isStringValue(o.path) ? o.path.trim() : "";
    if (!path) continue;
    const tools = Array.isArray(o.tools)
      ? o.tools.filter((x: JsonValue): x is string => isStringValue(x))
      : [];
    out.push({
      path,
      call_count: isNumberValue(o.call_count) ? o.call_count : 1,
      tools,
      last_tool: isStringValue(o.last_tool) ? o.last_tool : (tools[tools.length - 1] ?? "tool"),
      before_snapshot: isStringValue(o.before_snapshot) ? o.before_snapshot : null,
      after_snapshot: isStringValue(o.after_snapshot) ? o.after_snapshot : null,
      updated_at: isStringValue(o.updated_at) ? o.updated_at : null,
    });
  }
  return out;
}

function asRecord(value: JsonValue | undefined): JsonObject {
  return isRecordValue(value) ? value : {};
}

function metaString(meta: JsonObject, key: string): string | null {
  const value = meta[key];
  return isStringValue(value) && value.trim() ? value.trim() : null;
}

function contractField(meta: JsonObject, key: string): JsonObject {
  return asRecord(meta[key]);
}

function runWorkMode(meta: JsonObject): string {
  const plan = contractField(meta, "turn_plan");
  return isStringValue(plan.work_mode) ? plan.work_mode : "unknown";
}

function runTerminalOutcome(run: AgentRun): string {
  const grade = contractField(run.meta ?? {}, "artifact_grade");
  if (isStringValue(grade.terminal_outcome) && grade.terminal_outcome) {
    return grade.terminal_outcome;
  }
  if (run.status === "success") return "success";
  if (run.status === "running") return "pending";
  if (run.status === "waiting") return "waiting for operator";
  return run.status;
}

function runEvidenceArtifactState(meta: JsonObject): string {
  const grade = contractField(meta, "artifact_grade");
  if (grade.evidence_artifact_seen === true) return "artifact seen";
  const budget = contractField(contractField(meta, "turn_plan"), "context_budget");
  if (budget.requireEvidenceArtifact === false) return "not required";
  return "missing";
}

function nextOperatorDecision(run: AgentRun): string {
  const meta = run.meta ?? {};
  const grade = contractField(meta, "artifact_grade");
  const gate = contractField(meta, "promotion_gate");
  if (run.status === "running") return "Wait for terminal outcome.";
  if (run.status === "waiting")
    return "Waiting for operator input; review the blocked task and resume when ready.";
  if (run.status === "error" || run.status === "cancelled")
    return "Review failure and decide retry, block, or human escalation.";
  if (gate.promote_eligible === true) return "Review this trace for skill promotion.";
  if (grade.passed === true) return "Keep as successful evidence; repeat before promotion.";
  if (Object.keys(grade).length > 0)
    return "Add feedback or rerun with stronger artifact evidence.";
  return "Inspect run details before making a decision.";
}

function gradeVariant(
  passed: JsonValue | undefined,
): "default" | "secondary" | "destructive" | "outline" {
  if (passed === true) return "default";
  if (passed === false) return "destructive";
  return "outline";
}

// ── Run detail (feedback + promote) ──────────────────────────────────────────

function RunDetail({
  apiBase,
  companyId,
  companySlug,
  run,
  onPromoted,
}: {
  apiBase: string;
  companyId: string;
  companySlug?: string;
  run: AgentRun;
  onPromoted: () => void;
}) {
  const qc = useQueryClient();
  const runKey = ["hsm", "agent-run", apiBase, companyId, run.id];

  const { data, isLoading } = useQuery({
    queryKey: runKey,
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agent-runs/${run.id}`);
      if (!r.ok) throw new Error(`${r.status}`);
      // SAFETY: the Company OS agent-run detail route owns this response contract.
      return r.json() as Promise<{
        run: AgentRun;
        feedback: FeedbackEvent[];
        project_id?: string | null;
      }>;
    },
    refetchInterval: run.status === "running" ? 8000 : false,
  });

  const [feedBody, setFeedBody] = useState("");
  const [feedKind, setFeedKind] = useState<FeedbackEvent["kind"]>("comment");
  const [feedStep, setFeedStep] = useState("");
  const [promoteEventId, setPromoteEventId] = useState<string | null>(null);
  const [promoteTitle, setPromoteTitle] = useState("");
  const [promoteOwner, setPromoteOwner] = useState("");
  const [coachProject, setCoachProject] = useState(false);
  const feedback = data?.feedback ?? [];
  const selectedFeedback = feedback.find((event) => event.id === promoteEventId);
  const isCorrection = selectedFeedback?.kind === "correction";
  const coachingDisabled = !data?.project_id
    ? "Coaching requires a project on the original task."
    : isCorrection && new TextEncoder().encode(selectedFeedback.body).length > 4096
      ? "Coaching requires a correction of 4,096 bytes or less."
      : null;

  const invalidate = () => void qc.invalidateQueries({ queryKey: runKey });

  const addFeedback = useMutation({
    mutationFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/agent-runs/${run.id}/feedback`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            actor: "operator",
            body: feedBody.trim(),
            kind: feedKind,
            step_index: feedStep !== "" ? parseInt(feedStep, 10) : undefined,
          }),
        },
      );
      // SAFETY: feedback mutation responses use the Company OS error envelope.
      const j = (await r.json().catch(() => ({}))) as { error?: string };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      return j;
    },
    onSuccess: () => {
      setFeedBody("");
      setFeedStep("");
      invalidate();
    },
  });

  const promoteTask = useMutation({
    mutationFn: async (eventId: string) => {
      const owner = promoteOwner.trim();
      if (coachProject && (!isCorrection || coachingDisabled || !owner)) {
        throw new Error(
          coachingDisabled ?? "Choose an owner persona to coach with this correction.",
        );
      }
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/agent-runs/${run.id}/feedback/${eventId}/promote-task`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            title: promoteTitle.trim() || "Task from run feedback",
            owner_persona: owner || undefined,
            coach_project: coachProject || undefined,
          }),
        },
      );
      const result = asRecord(await r.json().catch(() => ({})));
      if (!r.ok)
        throw new Error(metaString(result, "error") ?? `Task creation failed (${r.status}).`);
      if (!metaString(asRecord(result.task), "id")) {
        throw new Error("Task creation was not confirmed. Refresh the run before trying again.");
      }
      return { owner, requested: coachProject, saved: result.coach_project === true };
    },
    retry: false,
    networkMode: "always",
    onSuccess: () => {
      setPromoteEventId(null);
      setPromoteTitle("");
      setPromoteOwner("");
      setCoachProject(false);
      invalidate();
      onPromoted();
    },
  });

  const liveRun = data?.run ?? run;
  const artifacts = parseRunArtifacts(liveRun.meta ?? {});
  const meta = liveRun.meta ?? {};
  const turnPlan = contractField(meta, "turn_plan");
  const contextBudget = contractField(turnPlan, "context_budget");
  const grade = contractField(meta, "artifact_grade");
  const promotionGate = contractField(meta, "promotion_gate");
  const workMode = runWorkMode(meta);
  const ownerOrDri =
    metaString(meta, "dri_key") ??
    metaString(meta, "owner_persona") ??
    (liveRun.company_agent_id ? `agent ${liveRun.company_agent_id.slice(0, 8)}…` : null);
  const recursiveReqPath = isStringValue(liveRun.meta?.recursive_requirements_path)
    ? liveRun.meta.recursive_requirements_path
    : null;
  const recursiveRunPath = isStringValue(liveRun.meta?.recursive_run_path)
    ? liveRun.meta.recursive_run_path
    : null;
  const recursiveHref =
    recursiveReqPath && liveRun.company_agent_id && companySlug
      ? companyScopedAgentHref(
          companySlug,
          liveRun.company_agent_id,
          `tab=workspace&path=${encodeURIComponent(recursiveReqPath)}`,
        )
      : null;

  return (
    <div className="space-y-4 px-1 pb-1 pt-2">
      {/* Meta strip */}
      <div className="flex flex-wrap gap-x-4 gap-y-1 text-[10px] text-muted-foreground font-mono">
        <span>started {fmtTs(run.started_at)}</span>
        {run.finished_at && <span>finished {fmtTs(run.finished_at)}</span>}
        <span>mode {executionModeLabel(run)}</span>
        <span>{executionVerified(liveRun) ? "verified execution" : "unverified execution"}</span>
        {run.summary && <span className="text-foreground/80">{run.summary}</span>}
        {run.external_run_id && (
          <span>
            {run.external_system}:{run.external_run_id}
          </span>
        )}
        {recursiveRunPath && <span>recursive {recursiveRunPath}</span>}
      </div>
      {recursiveHref ? (
        <div>
          <Link
            href={recursiveHref}
            className="rounded border border-admin-border px-2 py-0.5 font-mono text-[9px] text-muted-foreground hover:bg-white/5 hover:text-foreground"
          >
            Open recursive requirements
          </Link>
        </div>
      ) : null}

      {/* Company OS contract */}
      <div className="rounded border border-admin-border bg-black/10 p-3">
        <div className="mb-2 flex flex-wrap items-center gap-2">
          <p className="text-[11px] font-medium text-foreground/75">Company OS contract</p>
          <Badge variant="outline" className="font-mono text-[9px]">
            {workMode}
          </Badge>
          <Badge variant={gradeVariant(grade.passed)} className="font-mono text-[9px]">
            grade {grade.passed === true ? "pass" : grade.passed === false ? "fail" : "pending"}
          </Badge>
          <Badge
            variant={promotionGate.promote_eligible === true ? "default" : "outline"}
            className="font-mono text-[9px]"
          >
            promotion {promotionGate.promote_eligible === true ? "eligible" : "gated"}
          </Badge>
        </div>
        <div className="grid gap-2 md:grid-cols-3">
          <div className="rounded border border-admin-border/70 bg-black/20 p-2">
            <p className="text-[9px] uppercase text-muted-foreground">Intent / budget</p>
            <p className="mt-1 font-mono text-[10px] text-foreground">
              {isStringValue(turnPlan.operator_intent) ? turnPlan.operator_intent : "unknown"}
            </p>
            <p className="mt-1 font-mono text-[9px] text-muted-foreground">
              {isNumberValue(contextBudget.maxContextChars)
                ? `${contextBudget.maxContextChars} chars`
                : "budget n/a"}{" "}
              ·{" "}
              {isNumberValue(contextBudget.maxToolCalls)
                ? `${contextBudget.maxToolCalls} tools`
                : "tools n/a"}{" "}
              ·{" "}
              {isNumberValue(contextBudget.maxEvidenceItems)
                ? `${contextBudget.maxEvidenceItems} evidence`
                : "evidence n/a"}
            </p>
          </div>
          <div className="rounded border border-admin-border/70 bg-black/20 p-2">
            <p className="text-[9px] uppercase text-muted-foreground">Evidence / outcome</p>
            <p className="mt-1 font-mono text-[10px] text-foreground">
              {runEvidenceArtifactState(meta)}
            </p>
            <p className="mt-1 font-mono text-[9px] text-muted-foreground">
              terminal {runTerminalOutcome(liveRun)} ·{" "}
              {isNumberValue(grade.evidence_items) ? `${grade.evidence_items} items` : "ungraded"}
            </p>
          </div>
          <div className="rounded border border-admin-border/70 bg-black/20 p-2">
            <p className="text-[9px] uppercase text-muted-foreground">Owner / next decision</p>
            <p className="mt-1 font-mono text-[10px] text-foreground">
              {ownerOrDri ?? "DRI unresolved"}
            </p>
            <p className="mt-1 text-[10px] text-muted-foreground">
              {nextOperatorDecision(liveRun)}
            </p>
          </div>
        </div>
        {Array.isArray(grade.reasons) && grade.reasons.length > 0 ? (
          <p className="mt-2 font-mono text-[9px] text-amber-300">
            grade reasons: {grade.reasons.map(String).join(", ")}
          </p>
        ) : null}
        {isNumberValue(promotionGate.observed_successes) ? (
          <p className="mt-2 font-mono text-[9px] text-muted-foreground">
            repeated successes: {promotionGate.observed_successes}/
            {isNumberValue(promotionGate.min_successes) ? promotionGate.min_successes : 3}
          </p>
        ) : null}
      </div>

      {/* Run artifacts */}
      <div>
        <p className="mb-2 text-[11px] font-medium text-foreground/70">
          Run Artifacts ({artifacts.length})
        </p>
        {artifacts.length === 0 ? (
          <p className="text-[11px] text-muted-foreground">
            No touched-file artifacts captured for this run yet.
          </p>
        ) : (
          <div className="space-y-2">
            {artifacts.map((a, idx) => {
              const openHref =
                liveRun.company_agent_id != null && companySlug
                  ? companyScopedAgentHref(
                      companySlug,
                      liveRun.company_agent_id,
                      `tab=workspace&path=${encodeURIComponent(a.path)}`,
                    )
                  : null;
              const hasDiff =
                (a.before_snapshot?.length ?? 0) > 0 || (a.after_snapshot?.length ?? 0) > 0;
              const diffHref =
                openHref && hasDiff
                  ? `${openHref}&artifact_before=${encodeURIComponent(a.before_snapshot ?? "")}&artifact_after=${encodeURIComponent(a.after_snapshot ?? "")}`
                  : null;
              return (
                <div
                  key={`${a.path}-${idx}`}
                  className="rounded border border-admin-border bg-black/10 p-2"
                >
                  <p className="truncate font-mono text-[10px] text-foreground/90">{a.path}</p>
                  <div className="mt-1 flex flex-wrap items-center gap-2 font-mono text-[9px] text-muted-foreground">
                    <span>
                      {a.call_count} call{a.call_count === 1 ? "" : "s"}
                    </span>
                    <span>last: {a.last_tool}</span>
                    {a.tools.length > 0 ? <span>tools: {a.tools.join(", ")}</span> : null}
                    {a.updated_at ? <span>{fmtTs(a.updated_at)}</span> : null}
                  </div>
                  <div className="mt-2 flex flex-wrap items-center gap-2">
                    {openHref ? (
                      <Link
                        href={openHref}
                        className="rounded border border-admin-border px-2 py-0.5 font-mono text-[9px] text-muted-foreground hover:bg-white/5 hover:text-foreground"
                      >
                        Open in Files
                      </Link>
                    ) : null}
                    {diffHref ? (
                      <Link
                        href={diffHref}
                        className="rounded border border-[#3b82f6]/40 px-2 py-0.5 font-mono text-[9px] text-[#9ecbff] hover:bg-[#3b82f6]/10"
                      >
                        Before/After diff
                      </Link>
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Feedback thread */}
      <div>
        <p className="mb-2 text-[11px] font-medium text-foreground/70">
          Feedback ({feedback.length})
        </p>
        {isLoading ? (
          <Skeleton className="h-16 w-full" />
        ) : feedback.length === 0 ? (
          <p className="text-[11px] text-muted-foreground">
            No feedback yet. Add the first observation below.
          </p>
        ) : (
          <div className="space-y-2">
            {feedback.map((ev) => (
              <div key={ev.id} className="rounded border border-admin-border bg-black/10 p-2">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge variant={kindVariant(ev.kind)} className="text-[9px]">
                    {ev.kind}
                  </Badge>
                  {ev.step_index != null && (
                    <span className="font-mono text-[9px] text-muted-foreground">
                      step {ev.step_index}
                    </span>
                  )}
                  <span className="font-mono text-[9px] text-muted-foreground">
                    {ev.actor} · {fmtTs(ev.created_at)}
                  </span>
                  {ev.spawned_task_id ? (
                    <Badge variant="outline" className="text-[9px]">
                      → task {ev.spawned_task_id.slice(0, 8)}…
                    </Badge>
                  ) : (
                    <button
                      type="button"
                      className="ml-auto flex items-center gap-0.5 rounded border border-admin-border px-1.5 py-0.5 font-mono text-[9px] text-muted-foreground hover:bg-white/5 hover:text-foreground"
                      disabled={promoteTask.isPending}
                      onClick={() => {
                        promoteTask.reset();
                        setCoachProject(false);
                        setPromoteOwner("");
                        setPromoteEventId(ev.id);
                        setPromoteTitle(
                          ev.kind === "blocker"
                            ? `Fix blocker: ${ev.body.slice(0, 60)}`
                            : ev.body.slice(0, 80),
                        );
                      }}
                    >
                      <ArrowUpRight className="h-2.5 w-2.5" />
                      Promote to task
                    </button>
                  )}
                </div>
                <p className="mt-1 text-[11px] text-foreground/90">{ev.body}</p>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Promote form */}
      {promoteTask.data?.requested &&
        (promoteTask.data.saved ? (
          <p role="status" className="text-xs">
            Task created. Coaching saved for {promoteTask.data.owner} in this project.
          </p>
        ) : (
          <p role="alert" className="text-xs text-destructive">
            Task created. The server did not confirm coaching for this project.
          </p>
        ))}
      {promoteEventId && selectedFeedback && (
        <div className="rounded border border-[#3b82f6]/30 bg-[#3b82f6]/5 p-3 space-y-2">
          <p className="text-[11px] font-medium text-[#79b8ff]">Promote to task</p>
          <Input
            className="h-8 border-admin-border bg-black/20 font-mono text-xs"
            placeholder="Task title…"
            aria-label="Task title"
            disabled={promoteTask.isPending}
            value={promoteTitle}
            onChange={(e) => setPromoteTitle(e.target.value)}
          />
          <Input
            className="h-8 border-admin-border bg-black/20 font-mono text-xs"
            aria-label="Owner persona"
            placeholder={
              coachProject ? "Owner persona (required for coaching)" : "Owner persona (optional)"
            }
            required={coachProject}
            disabled={promoteTask.isPending}
            value={promoteOwner}
            onChange={(e) => setPromoteOwner(e.target.value)}
          />
          {isCorrection && (
            <div className="space-y-1 text-xs">
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={coachProject}
                  disabled={!!coachingDisabled || promoteTask.isPending}
                  onChange={(event) => setCoachProject(event.target.checked)}
                />
                Coach this persona on future tasks in this project
              </label>
              <p className="text-muted-foreground">
                {coachingDisabled ??
                  (coachProject && !promoteOwner.trim()
                    ? "Enter the owner persona above to enable coaching."
                    : "If selected, this correction becomes context for the named persona’s later tasks in this project.")}
              </p>
            </div>
          )}
          <div className="flex gap-2">
            <Button
              size="sm"
              variant="outline"
              className="h-7 border-[#3b82f6]/40 text-[11px] text-[#79b8ff]"
              disabled={
                !promoteTitle.trim() ||
                promoteTask.isPending ||
                (coachProject && (!promoteOwner.trim() || !!coachingDisabled))
              }
              onClick={() => promoteTask.mutate(promoteEventId)}
            >
              {promoteTask.isPending ? "Creating…" : "Create task"}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 text-[11px]"
              disabled={promoteTask.isPending}
              onClick={() => setPromoteEventId(null)}
            >
              Cancel
            </Button>
          </div>
          {promoteTask.error && (
            <p role="alert" className="text-xs text-destructive">
              {promoteTask.error instanceof Error ? promoteTask.error.message : "Failed"}
            </p>
          )}
        </div>
      )}

      {/* Add feedback */}
      <div className="space-y-2 rounded border border-admin-border p-3">
        <p className="text-[11px] font-medium text-foreground/70">Add observation</p>
        <div className="flex gap-2">
          {(["comment", "correction", "blocker", "praise"] as const).map((k) => (
            <button
              key={k}
              type="button"
              onClick={() => setFeedKind(k)}
              className={`rounded border px-2 py-0.5 font-mono text-[10px] transition-colors ${
                feedKind === k
                  ? "border-[#79b8ff]/50 bg-[#79b8ff]/10 text-[#79b8ff]"
                  : "border-admin-border text-muted-foreground hover:bg-white/5"
              }`}
            >
              {k}
            </button>
          ))}
          <Input
            className="h-7 w-20 border-admin-border bg-black/20 font-mono text-xs"
            placeholder="step #"
            value={feedStep}
            onChange={(e) => setFeedStep(e.target.value.replace(/\D/g, ""))}
          />
        </div>
        <Textarea
          className="min-h-[64px] border-admin-border bg-black/20 font-mono text-xs"
          placeholder="Describe what you observed…"
          value={feedBody}
          onChange={(e) => setFeedBody(e.target.value)}
        />
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="outline"
            className="h-7 border-admin-border text-xs"
            disabled={!feedBody.trim() || addFeedback.isPending}
            onClick={() => addFeedback.mutate()}
          >
            {addFeedback.isPending ? "Saving…" : "Add"}
          </Button>
          {addFeedback.error && (
            <p className="text-[11px] text-destructive">
              {addFeedback.error instanceof Error ? addFeedback.error.message : "Failed"}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}

// ── Main panel ────────────────────────────────────────────────────────────────

export function AgentRunsPanel({
  apiBase,
  companyId,
  agentId,
  companySlug,
}: {
  apiBase: string;
  companyId: string;
  agentId: string;
  companySlug?: string;
}) {
  const qc = useQueryClient();
  const [expanded, setExpanded] = useState<string | null>(null);
  const { data: selfImprove } = useSelfImprovementSummary(apiBase, companyId);

  const runsKey = ["hsm", "agent-runs", apiBase, companyId, agentId];

  const { data, isLoading, error } = useQuery({
    queryKey: runsKey,
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/agent-runs?company_agent_id=${agentId}&limit=50`,
      );
      if (!r.ok) throw new Error(`${r.status}`);
      // SAFETY: the Company OS agent-runs route owns this response contract.
      return r.json() as Promise<{ runs: AgentRun[] }>;
    },
    refetchInterval: 20_000,
  });

  const invalidateRuns = () => void qc.invalidateQueries({ queryKey: runsKey });

  const runs = data?.runs ?? [];

  if (!companyId) {
    return <p className="text-sm text-muted-foreground">Select a company to view runs.</p>;
  }

  return (
    <Card className="border-admin-border">
      <CardHeader className="pb-2">
        <CardTitle className="text-base">Agent runs</CardTitle>
        <CardDescription>
          Execution sessions for this agent. Expand a run to view the timeline, leave structured
          feedback, and promote observations to tasks.
        </CardDescription>
        <div className="mt-2 flex flex-wrap items-center gap-2 font-mono text-[10px] text-muted-foreground">
          <Badge variant="outline" className="text-[9px]">
            failure 7d: {selfImprove?.total_failures_7d ?? 0}
          </Badge>
          <Badge variant="outline" className="text-[9px]">
            first-pass: {Math.round((selfImprove?.first_pass_success_rate_7d ?? 1) * 100)}%
          </Badge>
          <Badge variant="outline" className="text-[9px]">
            applied fixes: {selfImprove?.proposals_applied_7d ?? 0}
          </Badge>
        </div>
      </CardHeader>
      <CardContent className="p-0">
        <ScrollArea className="h-[min(70vh,640px)]">
          <div className="min-w-[420px]">
            {/* Header */}
            <div className="pc-table-header grid-cols-[28px_1fr_90px_90px_100px]">
              <span />
              <span>Summary / run id</span>
              <span>Status</span>
              <span>Started</span>
              <span>System / Mode</span>
            </div>

            {isLoading ? (
              Array.from({ length: 5 }).map((_, i) => (
                <div key={i} className="flex gap-2 border-b border-admin-border px-3 py-3">
                  <Skeleton className="h-4 w-4" />
                  <Skeleton className="h-4 flex-1" />
                  <Skeleton className="h-4 w-20" />
                </div>
              ))
            ) : error ? (
              <p className="px-4 py-6 text-sm text-destructive">
                {error instanceof Error ? error.message : "Failed to load runs"}
              </p>
            ) : runs.length === 0 ? (
              <p className="px-4 py-8 text-sm text-muted-foreground">
                No runs recorded for this agent yet. Runs are created automatically when the agent
                starts working on a task, or manually via the API.
              </p>
            ) : (
              runs.map((run) => (
                <div key={run.id} className="border-b border-admin-border">
                  {/* Row */}
                  <button
                    type="button"
                    onClick={() => setExpanded(expanded === run.id ? null : run.id)}
                    className="pc-table-row grid w-full grid-cols-[28px_1fr_90px_90px_100px] gap-2 text-left hover:bg-white/3"
                  >
                    <span className="flex items-center justify-center text-muted-foreground">
                      {expanded === run.id ? (
                        <ChevronDown className="h-3 w-3" />
                      ) : (
                        <ChevronRight className="h-3 w-3" />
                      )}
                    </span>
                    <span className="min-w-0">
                      <p className="truncate text-xs text-foreground">{run.summary ?? run.id}</p>
                      {run.summary && (
                        <p className="font-mono text-[9px] text-muted-foreground">{run.id}</p>
                      )}
                    </span>
                    <span>
                      <Badge
                        variant={statusVariant(run.status)}
                        className={`text-[9px] ${
                          run.status === "waiting" ? "border-amber-500/50 text-amber-300" : ""
                        }`}
                      >
                        {run.status}
                      </Badge>
                    </span>
                    <span className="font-mono text-[10px] text-muted-foreground">
                      {fmtTs(run.started_at)}
                    </span>
                    <span className="font-mono text-[10px] text-muted-foreground">
                      {run.external_system}
                      <span className="block text-[9px] text-muted-foreground/80">
                        {executionModeLabel(run)}
                      </span>
                      {companySlug ? (
                        <Link
                          href={companyScopedRunHref(companySlug, run.id)}
                          className="mt-1 block text-[9px] text-primary underline-offset-4 hover:underline"
                          onClick={(event) => event.stopPropagation()}
                        >
                          Verified run
                        </Link>
                      ) : null}
                    </span>
                  </button>

                  {/* Expanded detail */}
                  {expanded === run.id && (
                    <div className="border-t border-admin-border/50 bg-black/10 px-4">
                      <RunDetail
                        apiBase={apiBase}
                        companyId={companyId}
                        companySlug={companySlug}
                        run={run}
                        onPromoted={invalidateRuns}
                      />
                    </div>
                  )}
                </div>
              ))
            )}
          </div>
        </ScrollArea>
      </CardContent>
    </Card>
  );
}

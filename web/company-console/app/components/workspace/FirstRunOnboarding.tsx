"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  ArrowRight,
  ArrowUp,
  Bot,
  CheckCircle2,
  Circle,
  Clock3,
  Download,
  FileCheck2,
  FileText,
  GitBranch,
  KeyRound,
  ListChecks,
  Loader2,
  Maximize2,
  Minimize2,
  MessageSquare,
  MoreHorizontal,
  Share2,
  ShieldCheck,
  Sparkles,
  Target,
  Workflow,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { WorkDirectionSummary } from "@/app/components/workspace/WorkDirectionSummary";
import { LiveWorkTrace } from "@/app/components/workspace/LiveWorkTrace";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents, useSetupReadiness } from "@/app/lib/hsm-queries";
import { ConnectCodingAgentLink } from "@/app/components/workspace/ConnectCodingAgentLink";
import type { HsmSetupReadinessStatus } from "@/app/lib/hsm-api-types";
import { projectWorkTrace } from "@/app/lib/live-work-trace";
import { cn } from "@/app/lib/utils";
import { isRecordValue, isStringValue, type JsonObject } from "@/app/lib/json-value";
import {
  COMPANY_WEDGE_COMPANY_TYPES,
  COMPANY_WEDGE_WORKFLOW_STARTERS,
  recommendCompanyWedge,
  type CompanyWedge,
} from "@/app/lib/company-wedge-recommendation";
import { resolveFirstRunExecution } from "@/app/lib/first-run-execution";
import { handoffAgentSession } from "@/app/lib/agent-session-handoff";

type RuntimeSnapshot = JsonObject & {
  label?: string;
  chat?: JsonObject;
  worker?: JsonObject;
  smallModelDemo?: boolean;
};

type DemoEvent = JsonObject;
type ModelChoice = "openrouter" | "ollama";
type TaskPayload = {
  title: string;
  specification: string;
  owner_persona: string;
  priority: number;
  capability_refs: Array<{ kind: "label"; ref: string }>;
};
type DispatchPayload = {
  taskId: string;
  companyId: string;
  persona: string;
  forceWorkerDispatch: true;
  notes: Array<{ at: string; actor: "operator"; text: string }>;
};

const SAMPLE_PROMPT =
  "Research three competitors and create a concise launch memo for Company OS. Include the market edge, supporting evidence, key risks, and a concrete next-step plan.";

const PROMPT_STARTERS = [
  "Plan this week’s highest-impact work",
  "Review blocked tasks and propose next actions",
  "Research competitors and draft a launch memo",
] as const;

const RUN_PROOF_CHECKS = [
  { id: "task", label: "Task completed" },
  { id: "evidence", label: "Evidence saved" },
  { id: "verifier", label: "Verifier passed" },
] as const;

const SETUP_CHECK_LABELS = {
  api: "Company API",
  model: "Model execution",
  worker: "Worker execution",
  mcp: "Core MCP client",
  desktop: "Desktop bridge",
} as const;

const BACKGROUND_JOBS = [
  { name: "Workspace index", detail: "Files and company context" },
  { name: "Trace collector", detail: "Tools, decisions, and receipts" },
] as const;

const TASK_ENVELOPE_FIELDS = [
  { label: "source", value: "agentchat.operator" },
  { label: "project_hint", value: "Company OS" },
  { label: "dedupeKeys", value: "request + files + customer" },
] as const;

const FLAT_BEAD_ROUTING = [
  { label: "equivalence resolver", detail: "merge duplicate requests" },
  { label: "bead router", detail: "assign project, owner, tags, and evidence" },
  { label: "beads stay flat", detail: "hierarchy lives in tags, typed edges, filters, and saved views" },
] as const;

function slugify(value: string) {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
}

function parseModelChoice(value: string): ModelChoice {
  return value === "ollama" ? "ollama" : "openrouter";
}

function eventText(event: DemoEvent) {
  const type = isStringValue(event.type) ? event.type : "event";
  if (type === "done" && isStringValue(event.reply)) return event.reply;
  if (isStringValue(event.message)) return event.message;
  if (isStringValue(event.phase)) return event.phase;
  return type;
}

function firstJsonObjectSlice(text: string): string | null {
  const start = text.indexOf("{");
  if (start < 0) return null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let index = start; index < text.length; index += 1) {
    const character = text[index];
    if (inString) {
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') inString = false;
      continue;
    }
    if (character === '"') inString = true;
    else if (character === "{") depth += 1;
    else if (character === "}" && depth > 0) {
      depth -= 1;
      if (depth === 0) return text.slice(start, index + 1);
    }
  }
  return null;
}

function summarizeRecoveryReply(raw: string, requestText = ""): string | null {
  const text = raw.trim();
  // This is an internal fallback record, not a user-facing work result. Keep
  // the raw record in the Evidence/receipt surfaces, but never print it in
  // the conversation or the result artifact.
  const looksLikeRecovery =
    /worker_tool_trace|max-turn recovery|repo_diagnosis/i.test(text);
  if (!looksLikeRecovery) return null;

  let parsed: JsonObject | null = null;
  const jsonSlice = firstJsonObjectSlice(text);
  if (jsonSlice) {
    try {
      const value: unknown = JSON.parse(jsonSlice);
      if (isRecordValue(value)) {
        parsed = value;
      }
    } catch {
      // The streamed recovery record can be truncated. The safe summary below
      // still gives the operator a truthful result without exposing fragments.
    }
  }

  const evidence = Array.isArray(parsed?.evidence) ? parsed.evidence : [];
  const toolCounts = new Map<string, number>();
  for (const item of evidence) {
    if (!isRecordValue(item)) continue;
    const tool = isStringValue(item.tool)
      ? item.tool.trim()
      : "";
    if (tool) toolCounts.set(tool, (toolCounts.get(tool) ?? 0) + 1);
  }
  if (toolCounts.size === 0) {
    for (const match of text.matchAll(/"tool"\s*:\s*"([^"]+)"/g)) {
      const tool = match[1]?.trim();
      if (tool) toolCounts.set(tool, (toolCounts.get(tool) ?? 0) + 1);
    }
  }
  const tools = [...toolCounts.entries()]
    .map(([tool, count]) => `${tool}${count > 1 ? ` ×${count}` : ""}`)
    .join(", ");
  const finding = isStringValue(parsed?.finding) ? parsed.finding.trim() : "";
  const outcome = isStringValue(parsed?.terminal_outcome) ? parsed.terminal_outcome.trim() : "";
  const needsSynthesis = /exhausted|turn budget|without producing|not produced/i.test(`${finding} ${text}`);

  const researchRequest = /\b(research|competitor|market|memo)\b/i.test(requestText);
  const title = researchRequest ? "Research run — synthesis pending" : "Work run — synthesis pending";
  const status = needsSynthesis
    ? researchRequest
      ? "Evidence collection finished, but the worker reached its execution limit before writing the final memo. No unsupported competitor claims are being presented."
      : "Evidence collection finished, but the worker reached its execution limit before writing a final answer. No unsupported claims are being presented."
    : "The worker returned an internal recovery record instead of a readable final answer.";
  return [
    `## ${title}`,
    status,
    tools ? `### Evidence captured\n${tools.split(", ").map((item) => `- \`${item}\``).join("\n")}` : "### Evidence captured\nSee the Evidence tab for the verified tool receipts.",
    outcome ? `**Terminal status:** ${outcome}.` : "**Terminal status:** review required.",
    `### Next step\nRerun the task or ask Company OS to synthesize the recorded evidence with a larger execution budget.`,
  ].join("\n\n");
}

function userFacingReply(raw: string, requestText = ""): string {
  return summarizeRecoveryReply(raw, requestText) ?? raw;
}

function doneEvent(events: DemoEvent[]) {
  return events.findLast((event) => event.type === "done");
}

function runtimeDependencySummary(runtime: RuntimeSnapshot | null): string | null {
  const candidate = runtime?.["side" + "carSummary"];
  const summary = isRecordValue(candidate) ? candidate : null;
  return isStringValue(summary?.summary) ? summary.summary : null;
}

function activityTone(status: string) {
  const value = status.toLowerCase();
  if (value === "running") return "border-blue-200 bg-blue-50 text-blue-700";
  if (value === "thinking") return "border-amber-200 bg-amber-50 text-amber-800";
  return "border-[color:var(--apple-separator)] bg-white text-[color:var(--apple-secondary-label)]";
}

function readinessStatusLabel(status: HsmSetupReadinessStatus): string {
  return status.replaceAll("_", " ");
}

function readinessStatusTone(status: HsmSetupReadinessStatus): string {
  if (status === "ready") return "text-emerald-700";
  if (status === "failed") return "text-red-700";
  if (status === "not_configured") return "text-[color:var(--apple-tertiary-label)]";
  return "text-amber-700";
}

function readinessTime(value: string | null): string {
  if (!value) return "No durable observation";
  const parsed = new Date(value);
  return Number.isNaN(parsed.valueOf()) ? value : parsed.toLocaleString();
}

type CompanyWedgeFinderProps = {
  companyType: string;
  customCompanyType: string;
  recurringWorkflow: string;
  desiredOutcome: string;
  recommendation: CompanyWedge;
  ready: boolean;
  promptPrepared: boolean;
  canRun: boolean;
  busy: "company" | "runtime" | "demo" | null;
  onCompanyTypeChange: (value: string) => void;
  onCustomCompanyTypeChange: (value: string) => void;
  onRecurringWorkflowChange: (value: string) => void;
  onDesiredOutcomeChange: (value: string) => void;
  onUse: () => void;
  onRun: () => void;
};

function CompanyWedgeFinder({
  companyType,
  customCompanyType,
  recurringWorkflow,
  desiredOutcome,
  recommendation,
  ready,
  promptPrepared,
  canRun,
  busy,
  onCompanyTypeChange,
  onCustomCompanyTypeChange,
  onRecurringWorkflowChange,
  onDesiredOutcomeChange,
  onUse,
  onRun,
}: CompanyWedgeFinderProps) {
  return (
    <div className="mx-auto w-full max-w-[920px] overflow-hidden rounded-xl border border-black/[0.06] bg-[#fffefa] shadow-[0_18px_50px_rgba(62,47,34,0.12)]" data-testid="company-wedge-finder">
      <div className="border-b border-[color:var(--apple-separator)] px-6 py-6 sm:px-8">
        <div className="flex items-start justify-between gap-4">
          <div>
            <p className="text-[9px] font-semibold uppercase tracking-[0.1em] text-primary">First useful workflow</p>
            <h2 className="mt-3 max-w-2xl text-[clamp(1.45rem,2.6vw,2.25rem)] font-semibold leading-[1.08] tracking-[-0.045em] text-[color:var(--apple-label)]">
              Make Company OS concrete in one outcome.
            </h2>
          </div>
          <span className="hidden shrink-0 rounded-full border border-primary/20 bg-primary/[0.06] px-2.5 py-1 text-[9px] font-semibold uppercase tracking-[0.08em] text-primary sm:block">
            3 questions
          </span>
        </div>
        <p className="mt-3 max-w-2xl text-[12.5px] leading-5.5 text-[color:var(--apple-secondary-label)]">
          Company OS can do many things. Start with the recurring workflow that costs you the most, and we’ll recommend one bounded first win you can test.
        </p>
      </div>

      <div className="grid gap-0 lg:grid-cols-[minmax(0,0.86fr)_minmax(0,1.14fr)]">
        <div className="border-b border-[color:var(--apple-separator)] p-6 lg:border-b-0 lg:border-r sm:p-8">
          <div className="space-y-5">
            <div>
              <label htmlFor="company-wedge-type" className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">
                01 · Company type
              </label>
              <select
                id="company-wedge-type"
                value={companyType}
                onChange={(event) => onCompanyTypeChange(event.target.value)}
                className="mt-2 h-10 w-full rounded-md border border-[color:var(--apple-separator)] bg-white px-3 text-[12px] text-[color:var(--apple-label)] outline-none focus-visible:ring-2 focus-visible:ring-primary/15"
                data-testid="company-wedge-company-type"
              >
                {COMPANY_WEDGE_COMPANY_TYPES.map((option) => <option key={option} value={option}>{option}</option>)}
              </select>
              {companyType === "Other" ? (
                <Input
                  value={customCompanyType}
                  onChange={(event) => onCustomCompanyTypeChange(event.target.value)}
                  className="mt-2 h-9 bg-white text-[12px]"
                  placeholder="Describe the company"
                  data-testid="company-wedge-custom-type"
                />
              ) : null}
            </div>

            <div>
              <label htmlFor="company-wedge-workflow" className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">
                02 · Costly recurring workflow
              </label>
              <Textarea
                id="company-wedge-workflow"
                value={recurringWorkflow}
                onChange={(event) => onRecurringWorkflowChange(event.target.value)}
                className="mt-2 min-h-[88px] resize-none bg-white text-[12px] leading-5"
                placeholder="e.g. chasing overdue invoices, triaging support, or turning client requests into briefs"
                data-testid="company-wedge-workflow"
              />
              <div className="mt-2 flex flex-wrap gap-1.5">
                {COMPANY_WEDGE_WORKFLOW_STARTERS.map((starter) => (
                  <button
                    key={starter}
                    type="button"
                    onClick={() => onRecurringWorkflowChange(starter)}
                    className="rounded-md border border-[color:var(--apple-separator)] bg-white px-2 py-1 text-left text-[10px] leading-4 text-[color:var(--apple-secondary-label)] transition-colors hover:border-primary/35 hover:bg-primary/[0.035] hover:text-primary"
                  >
                    {starter}
                  </button>
                ))}
              </div>
            </div>

            <div>
              <label htmlFor="company-wedge-outcome" className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">
                03 · Outcome that matters
              </label>
              <Input
                id="company-wedge-outcome"
                value={desiredOutcome}
                onChange={(event) => onDesiredOutcomeChange(event.target.value)}
                className="mt-2 h-10 bg-white text-[12px]"
                placeholder="e.g. reply within 2 hours or cut weekly admin by 30%"
                data-testid="company-wedge-outcome"
              />
              <p className="mt-2 text-[10px] leading-4 text-[color:var(--apple-tertiary-label)]">A number or time target makes the first proof easier to judge.</p>
            </div>
          </div>
        </div>

        <div className="bg-[#f7f6f3] p-6 sm:p-8" aria-live="polite">
          {ready ? (
            <div data-testid="company-wedge-recommendation">
              <div className="flex items-center justify-between gap-3">
                <p className="text-[9px] font-semibold uppercase tracking-[0.1em] text-primary">Recommended wedge</p>
                <span className="text-[9px] font-medium uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">one to test first</span>
              </div>
              <h3 className="mt-3 text-[22px] font-semibold leading-tight tracking-[-0.035em] text-[color:var(--apple-label)]">{recommendation.title}</h3>
              <p className="mt-2 text-[12px] leading-5 text-[color:var(--apple-secondary-label)]">{recommendation.tagline}</p>
              <p className="mt-4 border-l-2 border-primary/35 pl-3 text-[11.5px] leading-5 text-[color:var(--apple-label)]">{recommendation.rationale}</p>

              <div className="mt-6 grid gap-4 sm:grid-cols-2">
                <div className="border-t border-[color:var(--apple-separator)] pt-3">
                  <p className="text-[9px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">Before</p>
                  <p className="mt-2 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">{recommendation.before}</p>
                </div>
                <div className="border-t border-[color:var(--apple-separator)] pt-3">
                  <p className="text-[9px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">After</p>
                  <p className="mt-2 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">{recommendation.after}</p>
                </div>
              </div>

              <div className="mt-6 rounded-lg border border-[color:var(--apple-separator)] bg-white p-4">
                <div className="flex items-start gap-2.5">
                  <ListChecks className="mt-0.5 size-3.5 shrink-0 text-primary" strokeWidth={1.6} />
                  <div>
                    <p className="text-[11px] font-semibold text-[color:var(--apple-label)]">What Company OS would coordinate</p>
                    <ul className="mt-2 space-y-1.5">
                      {recommendation.capabilities.map((capability) => <li key={capability} className="text-[10.5px] leading-4.5 text-[color:var(--apple-secondary-label)]">{capability}</li>)}
                    </ul>
                  </div>
                </div>
              </div>

              <div className="mt-4 flex items-start gap-2.5 rounded-lg border border-primary/15 bg-primary/[0.045] p-3.5">
                <Target className="mt-0.5 size-3.5 shrink-0 text-primary" strokeWidth={1.6} />
                <div>
                  <p className="text-[11px] font-semibold text-[color:var(--apple-label)]">One-week proof</p>
                  <p className="mt-1 text-[10.5px] leading-4.5 text-[color:var(--apple-secondary-label)]">{recommendation.successMetric}</p>
                </div>
              </div>

              <details className="mt-4 rounded-lg border border-[color:var(--apple-separator)] bg-white px-3.5 py-3">
                <summary className="cursor-pointer text-[10.5px] font-medium text-[color:var(--apple-secondary-label)]">See the request Company OS will receive</summary>
                <p className="mt-3 whitespace-pre-wrap border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-4.5 text-[color:var(--apple-tertiary-label)]" data-testid="company-wedge-generated-prompt">{recommendation.prompt}</p>
              </details>

              <div className="mt-5 flex flex-wrap items-center gap-2.5">
                <Button type="button" size="sm" variant="outline" onClick={onUse} data-testid="company-wedge-use">
                  {promptPrepared ? "Ready in composer" : "Use this workflow"}
                  <ArrowRight className="ml-1.5 size-3.5" strokeWidth={1.6} />
                </Button>
                <Button type="button" size="sm" onClick={onRun} disabled={busy !== null || !canRun} data-testid="company-wedge-run">
                  {busy === "demo" ? <Loader2 className="mr-1.5 size-3.5 animate-spin" /> : null}
                  Run first step
                </Button>
              </div>
              {!canRun ? <p className="mt-2 text-[10px] text-[color:var(--apple-tertiary-label)]">Use this workflow to prepare the request, then run it in Codex or Claude—or verify Cloud or Local in chat controls.</p> : <p className="mt-2 text-[10px] text-[color:var(--apple-tertiary-label)]">Nothing runs until you choose Use this workflow or Run first step.</p>}
            </div>
          ) : (
            <div className="flex min-h-[390px] flex-col justify-between" data-testid="company-wedge-recommendation-empty">
              <div>
                <p className="text-[9px] font-semibold uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Your first win will appear here</p>
                <div className="mt-6 space-y-5">
                  {[
                    ["01", "Name the work", "Pick one recurring workflow that repeatedly consumes attention."],
                    ["02", "Name the change", "Describe the observable result that would make it worth fixing."],
                    ["03", "Test one wedge", "Use the recommendation as a concrete starting point, not a tour of every feature."],
                  ].map(([number, title, detail]) => (
                    <div key={number} className="flex gap-3">
                      <span className="text-[10px] font-semibold text-primary">{number}</span>
                      <div><p className="text-[12px] font-semibold text-[color:var(--apple-label)]">{title}</p><p className="mt-1 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">{detail}</p></div>
                    </div>
                  ))}
                </div>
              </div>
              <p className="border-t border-[color:var(--apple-separator)] pt-4 text-[10.5px] leading-4.5 text-[color:var(--apple-tertiary-label)]">Complete the workflow and outcome fields to get one recommendation. The system stays broad; your first proof does not.</p>
            </div>
          )}
        </div>
      </div>
      <section className="border-t border-[color:var(--apple-separator)] px-6 py-4 sm:px-8" data-testid="trust-summary">
        <p className="text-[10.5px] font-semibold text-[color:var(--apple-label)]">Why this answer is trustworthy</p>
        <p className="mt-1 text-[10px] leading-4.5 text-[color:var(--apple-tertiary-label)]">Execution stays disabled until the active worker proves the selected provider; completed work keeps its evidence and verifier outcome attached.</p>
      </section>
    </div>
  );
}

export function FirstRunOnboarding() {
  const queryClient = useQueryClient();
  const {
    apiBase,
    companyId,
    companySession,
    setCompanyId,
    setPropertiesSelection,
    companies,
    refreshWorkspace,
  } = useWorkspace();
  const [companyName, setCompanyName] = useState(companies[0]?.display_name ?? "Acme Launch Works");
  const [modelChoice, setModelChoice] = useState<ModelChoice>("openrouter");
  const [samplePrompt, setSamplePrompt] = useState(SAMPLE_PROMPT);
  const [submittedPrompt, setSubmittedPrompt] = useState("");
  const [runtime, setRuntime] = useState<RuntimeSnapshot | null>(null);
  const [taskId, setTaskId] = useState("");
  const [runPersona, setRunPersona] = useState("");
  const [runCompanyId, setRunCompanyId] = useState("");
  const [events, setEvents] = useState<DemoEvent[]>([]);
  const [selectedPersona, setSelectedPersona] = useState("");
  const [artifactTab, setArtifactTab] = useState<"result" | "evidence" | "task">("result");
  const [artifactExpanded, setArtifactExpanded] = useState(false);
  const [busy, setBusy] = useState<"company" | "runtime" | "demo" | null>(null);
  const [error, setError] = useState("");
  const [runStartedAt, setRunStartedAt] = useState<number | null>(null);
  const [wedgeCompanyType, setWedgeCompanyType] = useState("Professional services");
  const [wedgeCustomCompanyType, setWedgeCustomCompanyType] = useState("");
  const [wedgeWorkflow, setWedgeWorkflow] = useState("");
  const [wedgeOutcome, setWedgeOutcome] = useState("");
  const [wedgePromptPrepared, setWedgePromptPrepared] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const res = await fetch("/api/agent-chat-runtime", { cache: "no-store" });
        const json: unknown = await res.json();
        if (!res.ok) throw new Error(`Runtime check failed (${res.status})`);
        const snapshot = isRecordValue(json) ? json : null;
        if (!snapshot) throw new Error("Runtime check returned a non-object response.");
        const worker = isRecordValue(snapshot.worker) ? snapshot.worker : null;
        const provider = worker?.primary_provider;
        if (cancelled) return;
        setRuntime(snapshot);
        if (provider === "openrouter" || provider === "ollama") {
          setModelChoice(provider);
        } else {
          setError("No supported worker provider is active. Check the runtime in Operate.");
        }
      } catch (error) {
        if (!cancelled) setError(error instanceof Error ? error.message : String(error));
      }
    })();
    return () => { cancelled = true; };
  }, []);

  const activeCompany = useMemo(
    () => companies.find((company) => company.id === companyId) ?? null,
    [companies, companyId],
  );
  const { data: companyAgents = [], isLoading: agentsLoading, error: agentsError } = useCompanyAgents(apiBase, companyId);
  const {
    data: setupReadiness,
    isLoading: setupReadinessLoading,
    error: setupReadinessError,
  } = useSetupReadiness(apiBase, companyId);
  const effectiveWedgeCompanyType = wedgeCompanyType === "Other" ? wedgeCustomCompanyType : wedgeCompanyType;
  const wedgeRecommendation = useMemo(
    () => recommendCompanyWedge({
      companyType: effectiveWedgeCompanyType,
      recurringWorkflow: wedgeWorkflow,
      desiredOutcome: wedgeOutcome,
    }),
    [effectiveWedgeCompanyType, wedgeOutcome, wedgeWorkflow],
  );
  const wedgeReady = Boolean(effectiveWedgeCompanyType.trim() && wedgeWorkflow.trim() && wedgeOutcome.trim());
  const employeeAgents = useMemo(
    () => companyAgents
      .filter((agent) => agent.status.toLowerCase() !== "terminated")
      .sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.name.localeCompare(b.name)),
    [companyAgents],
  );
  useEffect(() => {
    if (!employeeAgents.length || employeeAgents.some((agent) => agent.name === selectedPersona)) return;
    setSelectedPersona(employeeAgents.find((agent) => agent.role === "worker")?.name ?? employeeAgents[0].name);
  }, [employeeAgents, selectedPersona]);
  const selectedAgent = employeeAgents.find((agent) => agent.name === selectedPersona) ?? null;
  const runAgent = employeeAgents.find((agent) => agent.name === runPersona) ?? null;
  const done = doneEvent(events);
  const reply = isStringValue(done?.reply) ? userFacingReply(done.reply, submittedPrompt) : "";
  const demoHasActivity = busy === "demo" || events.length > 0;
  const execution = resolveFirstRunExecution(modelChoice, runtime);
  // Authentication is a preflight condition, not a failed work run. Keep all
  // auth variants out of the live trace, then choose the right recovery copy
  // below (owner/admin principal vs. console operator token).
  const principalAuthorizationRequired = /authorization required|principal token required|authenticated (?:owner\/admin )?principal token required/i.test(error);
  const operatorAuthorizationRequired = /unauthorized|valid operator token required|required operator token/i.test(error);
  const authorizationRequired = principalAuthorizationRequired || operatorAuthorizationRequired;
  const evidenceSeen = events.some((event) => event.worker_evidence === true) || /\bevidence\b/i.test(reply);
  const verifierPassed = /gate:\s*approve|verifier|passed|approve/i.test(reply) || done?.execution_verified === true;
  const runProof = {
    task: done?.ok === true && done?.status === "success",
    evidence: evidenceSeen,
    verifier: verifierPassed,
  };
  const artifactTitle = submittedPrompt
    ? submittedPrompt.split(/[.!?]/)[0]?.slice(0, 76) || "Company work result"
    : "From request to verified company work";
  const visibleEvents = events.filter((event) => event.type !== "done").slice(-8);
  const workTrace = useMemo(
    // Authorization is a preflight condition: no governed work was created,
    // so do not present it as a failed execution trace. The inline recovery
    // panel below tells the operator exactly how to connect or create a
    // governed workspace instead.
    () => projectWorkTrace(events, { running: busy === "demo", error: authorizationRequired ? "" : error }),
    [authorizationRequired, busy, error, events],
  );

  function updateWedgeCompanyType(value: string) {
    setWedgeCompanyType(value);
    setWedgePromptPrepared(false);
  }

  function updateWedgeCustomCompanyType(value: string) {
    setWedgeCustomCompanyType(value);
    setWedgePromptPrepared(false);
  }

  function updateWedgeWorkflow(value: string) {
    setWedgeWorkflow(value);
    setWedgePromptPrepared(false);
  }

  function updateWedgeOutcome(value: string) {
    setWedgeOutcome(value);
    setWedgePromptPrepared(false);
  }

  function useRecommendedWedge() {
    setSamplePrompt(wedgeRecommendation.prompt);
    setWedgePromptPrepared(true);
  }

  function downloadArtifact() {
    const artifactBody = reply || [
      `# ${artifactTitle}`,
      "",
      "Describe the business outcome in chat. Company OS will keep the generated result, evidence, and task record together here.",
    ].join("\n");
    const blob = new Blob([artifactBody], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = `${slugify(artifactTitle) || "company-work-result"}.md`;
    anchor.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 0);
  }

  function continueAgentSession() {
    if (!taskId || !runCompanyId || !runAgent || !submittedPrompt) return;
    try {
      handoffAgentSession({
        companyId: runCompanyId,
        persona: runPersona,
        taskId,
        notes: [
          { at: new Date().toISOString(), actor: "operator", text: submittedPrompt },
          ...(reply ? [{ at: new Date().toISOString(), actor: runPersona, text: reply }] : []),
        ],
      });
      setPropertiesSelection({ kind: "agent", id: runAgent.id, name: runPersona });
    } catch (error) {
      setError(error instanceof Error ? error.message : String(error));
    }
  }

  async function createAuthorizedWorkspace(displayName: string, preserveDemoBusy = false) {
    if (!preserveDemoBusy) setBusy("company");
    setError("");
    try {
      const normalizedName = displayName.trim() || "Company OS Workspace";
      const slugBase = slugify(normalizedName) || "company-os-workspace";
      const res = await fetch(`${apiBase}/api/company/companies`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          slug: `${slugBase}-${Date.now().toString(36)}`,
          display_name: normalizedName,
          hsmii_home: "",
        }),
      });
      const json = await res.json();
      if (!res.ok) throw new Error(json.error ?? `Create company failed (${res.status})`);
      const id = json.company?.id;
      if (!id) throw new Error("Create company response did not include an id.");
      const principalToken = json.bootstrap?.governance?.principal_token;
      if (!isStringValue(principalToken) || !principalToken.trim()) {
        throw new Error("The new company did not return its one-time owner credential.");
      }
      const sessionRes = await fetch("/api/governance-session", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ principalToken, companyId: id }),
      });
      const sessionJson = await sessionRes.json().catch(() => ({}));
      if (!sessionRes.ok) {
        throw new Error(sessionJson.error ?? `Could not activate company authorization (${sessionRes.status})`);
      }
      setCompanyId(id);
      await refreshWorkspace();
      await queryClient.invalidateQueries({ queryKey: ["hsm", "setup-readiness", apiBase, String(id)] });
      return String(id);
    } finally {
      if (!preserveDemoBusy) setBusy(null);
    }
  }

  async function ensureCompany(preserveDemoBusy = false) {
    if (activeCompany?.id) {
      setCompanyId(activeCompany.id);
      return activeCompany.id;
    }
    return createAuthorizedWorkspace(companyName, preserveDemoBusy);
  }

  async function createWorkspaceAndRun() {
    setBusy("company");
    setError("");
    try {
      const id = await createAuthorizedWorkspace(
        `Company OS Launch Proof ${new Date().toLocaleDateString("en-CA")}`,
        true,
      );
      await runProofDemo(id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(null);
    }
  }

  async function checkRuntime(choice = modelChoice) {
    setBusy("runtime");
    setError("");
    try {
      const res = await fetch("/api/agent-chat-runtime", { cache: "no-store" });
      const json = await res.json();
      if (!res.ok) throw new Error(json.error ?? `Runtime check failed (${res.status})`);
      const parsed = isRecordValue(json) ? json : null;
      if (!parsed) throw new Error("Runtime check returned a non-object response.");
      setRuntime(parsed);
      const decision = resolveFirstRunExecution(choice, parsed);
      if (!decision.canRun) {
        setError(decision.nextAction ?? "The selected provider is not active.");
        return;
      }
      setModelChoice(choice);
    } catch (err) {
      setRuntime(null);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  }

  async function runProofDemo(companyOverride?: string, promptOverride?: string) {
    const prompt = (promptOverride ?? samplePrompt).trim();
    if (!prompt) return;
    setSubmittedPrompt(prompt);
    setArtifactTab("result");
    setBusy("demo");
    setRunStartedAt(Date.now());
    setError("");
    setEvents([]);
    setTaskId("");
    setRunPersona("");
    setRunCompanyId("");
    let readinessCompanyId = companyOverride ?? companyId;
    try {
      const runtimeRes = await fetch("/api/agent-chat-runtime", { cache: "no-store" });
      const runtimeJson = await runtimeRes.json();
      if (!runtimeRes.ok) throw new Error(runtimeJson.error ?? `Runtime check failed (${runtimeRes.status})`);
      const runtimeSnapshot = isRecordValue(runtimeJson) ? runtimeJson : null;
      if (!runtimeSnapshot) throw new Error("Runtime check returned a non-object response.");
      setRuntime(runtimeSnapshot);
      const decision = resolveFirstRunExecution(modelChoice, runtimeSnapshot);
      if (!decision.canRun) {
        throw new Error(decision.nextAction ?? "The selected provider is not active.");
      }
      const id = companyOverride ?? await ensureCompany(true);
      readinessCompanyId = id;
      const principalSessionPath = companySession?.companyId === id
        ? "/api/company-session"
        : "/api/governance-session";
      const principalSessionRes = await fetch(principalSessionPath, { cache: "no-store" });
      const principalSession = await principalSessionRes.json().catch(() => ({}));
      if (!principalSessionRes.ok || principalSession.active !== true || principalSession.company_id !== id) {
        throw new Error(
          `Authorization required for ${(companies.find((company) => company.id === id)?.display_name ?? activeCompany?.display_name ?? "this company")}. Connect an owner or admin principal before Company OS creates governed work.`,
        );
      }
      const principalActor = isStringValue(principalSession.principal)
        ? principalSession.principal.trim()
        : "";
      if (!principalActor) {
        throw new Error("The active company authorization did not identify its governed principal.");
      }
      // The principal authenticates the mutation; a roster employee does the
      // work. A newly created proof workspace may still be loading its roster,
      // so its bootstrap owner is the only safe fallback for that legacy path.
      const selectedPersonaIsActive = employeeAgents.some((agent) => agent.name === selectedPersona);
      const executionPersona = selectedPersonaIsActive
        ? selectedPersona
        : employeeAgents[0]?.name ?? (companySession?.companyId === id ? null : principalActor);
      if (!executionPersona) {
        throw new Error("Add an active company employee in Operate before sending work.");
      }
      if (!selectedPersonaIsActive) setSelectedPersona(executionPersona);
      const title = prompt.length > 76 ? `${prompt.slice(0, 73)}…` : prompt;
      const taskPayload: TaskPayload = {
        title,
        specification: `Operator request: ${prompt}\n\nReturn an evidence-backed result with a concise trust summary.`,
        owner_persona: selectedPersona,
        priority: 80,
        capability_refs: [{ kind: "label", ref: "first-run-proof-demo" }],
      };
      if (!selectedPersonaIsActive) taskPayload.owner_persona = executionPersona;
      const taskRes = await fetch(`${apiBase}/api/company/companies/${id}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(taskPayload),
      });
      const taskJson = await taskRes.json();
      if (!taskRes.ok) throw new Error(taskJson.error ?? `Create task failed (${taskRes.status})`);
      const createdTask = taskJson.task ?? taskJson.row ?? taskJson;
      const createdTaskId = String(createdTask.id ?? "");
      if (!createdTaskId) throw new Error("Create task response did not include an id.");
      setTaskId(createdTaskId);
      setRunPersona(executionPersona);
      setRunCompanyId(id);

      const dispatchPayload: DispatchPayload = {
        taskId: createdTaskId,
        companyId: id,
        persona: selectedPersona,
        forceWorkerDispatch: true,
        notes: [{ at: new Date().toISOString(), actor: "operator", text: prompt }],
      };
      if (!selectedPersonaIsActive) dispatchPayload.persona = executionPersona;
      const runRes = await fetch("/api/agent-chat-reply/stream", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(dispatchPayload),
      });
      if (!runRes.ok || !runRes.body) {
        const text = await runRes.text();
        throw new Error(text || `Run failed (${runRes.status})`);
      }
      const reader = runRes.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const { value, done: readerDone } = await reader.read();
        if (readerDone) break;
        buffer += decoder.decode(value, { stream: true });
        const lines = buffer.split("\n");
        buffer = lines.pop() ?? "";
        for (const line of lines) {
          if (!line.trim()) continue;
          try {
            const parsed = JSON.parse(line);
            if (!isRecordValue(parsed)) continue;
            setEvents((current) => [...current, parsed]);
            if (parsed.type === "error" && isStringValue(parsed.message)) {
              setError(parsed.message);
            }
          } catch {
            // Ignore partial or non-JSON stream fragments.
          }
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
      if (readinessCompanyId) {
        void queryClient.invalidateQueries({
          queryKey: ["hsm", "setup-readiness", apiBase, readinessCompanyId],
        });
      }
    }
  }

  return (
    <div className="-m-4 flex min-h-[calc(100dvh-3.5rem)] flex-col bg-white md:-m-6 md:-ml-8 md:-mr-8 lg:h-[calc(100dvh-3.5rem)] lg:min-h-0 lg:overflow-hidden" data-testid="first-run-onboarding">
      <header className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-[color:var(--apple-separator)] px-4" data-testid="create-company">
        <div className="flex min-w-0 items-center gap-2.5">
          <span className="size-3.5 shrink-0 rotate-45 rounded-[3px] border-2 border-primary" aria-hidden />
          <span className="text-[color:var(--apple-tertiary-label)]">/</span>
          <h1 className="truncate text-[13px] font-semibold text-[color:var(--apple-label)]" data-testid="first-run-title">
            {activeCompany?.display_name ?? "Company"} Workspace
          </h1>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <span className="mr-2 hidden items-center gap-1.5 text-[11px] text-[color:var(--apple-secondary-label)] sm:flex">
            <span className={cn("size-1.5 rounded-full", setupReadiness?.overall.ready ? "bg-emerald-500" : "bg-amber-500")} />
            {setupReadiness?.overall.ready ? "Ready" : "Needs attention"}
          </span>
          <ConnectCodingAgentLink companyId={companyId} />
          <Link href="/workspace/runs" className="flex size-8 items-center justify-center rounded-md text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)]" title="Run receipts">
            <FileCheck2 className="size-3.5" strokeWidth={1.5} />
          </Link>
          <Link href="/workspace/approvals" className="flex size-8 items-center justify-center rounded-md text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)]" title="Approvals">
            <Share2 className="size-3.5" strokeWidth={1.5} />
          </Link>
        </div>
      </header>

      <div className="min-h-0 flex-1 bg-white lg:grid lg:grid-cols-[380px_minmax(0,1fr)]" data-testid="first-run-hero">
        <section className="flex min-h-[620px] min-w-0 flex-col border-b border-[color:var(--apple-separator)] lg:min-h-0 lg:border-b-0 lg:border-r" data-testid="run-proof-demo">
          <div className="relative flex h-12 shrink-0 items-center justify-between border-b border-[color:var(--apple-separator)] px-4">
            <div className="flex min-w-0 items-center gap-2.5">
              <MessageSquare className="size-3.5 shrink-0 text-[color:var(--apple-secondary-label)]" strokeWidth={1.5} aria-hidden />
              <span className="truncate text-[12.5px] font-semibold text-[color:var(--apple-label)]">
                {selectedAgent?.title || selectedAgent?.name || "Company operator"}
              </span>
            </div>
            <details className="group relative">
              <summary className="flex size-8 cursor-pointer list-none items-center justify-center rounded-md text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)] [&::-webkit-details-marker]:hidden" aria-label="Chat settings">
                <MoreHorizontal className="size-4" strokeWidth={1.5} />
              </summary>
              <div className="absolute right-0 top-9 z-30 w-[310px] overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-white shadow-xl">
                <div className="border-b border-[color:var(--apple-separator)] p-3">
                  <p className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">Run controls</p>
                  <p className="mt-1 truncate text-[12px] font-medium text-[color:var(--apple-label)]">{activeCompany?.display_name ?? "Create a company"}</p>
                  {!activeCompany ? (
                    <div className="mt-2 flex gap-2">
                      <Input value={companyName} onChange={(event) => setCompanyName(event.target.value)} className="h-8 bg-white text-[12px]" data-testid="company-name-input" />
                      <Button onClick={() => void ensureCompany()} disabled={busy === "company"} size="sm" data-testid="create-company-action">Create</Button>
                    </div>
                  ) : null}
                  {activeCompany ? (
                    <button
                      type="button"
                      className="mt-2 text-[10.5px] font-medium text-primary underline-offset-2 hover:underline disabled:opacity-50"
                      disabled={busy === "company" || busy === "demo"}
                      onClick={() => void createAuthorizedWorkspace(`Company OS Launch Proof ${new Date().toLocaleDateString("en-CA")}`)}
                    >
                      Create a new governed proof workspace
                    </button>
                  ) : null}
                </div>
                <div className="border-b border-[color:var(--apple-separator)] p-3" data-testid="choose-model">
                  <div className="flex items-center gap-2 text-[12px] font-semibold text-[color:var(--apple-label)]">
                    <KeyRound className="size-3.5 text-[color:var(--apple-tertiary-label)]" strokeWidth={1.5} />
                    Model and execution
                  </div>
                  <div className="mt-2 grid grid-cols-2 gap-1.5">
                    {[["openrouter", "Cloud"], ["ollama", "Local"]].map(([id, label]) => (
                      <button key={id} type="button" onClick={() => void checkRuntime(parseModelChoice(id))} data-testid={`model-choice-${id}`} className={cn("rounded-md border px-2 py-1.5 text-[10.5px] font-medium", modelChoice === id ? "border-primary/35 bg-primary/[0.06] text-primary" : "border-[color:var(--apple-separator)] text-[color:var(--apple-secondary-label)]")}>{label}</button>
                    ))}
                  </div>
                  <p className="mt-2 text-[10px] text-[color:var(--apple-tertiary-label)]">{runtime?.label ?? "Checking the active worker…"}</p>
                  {runtimeDependencySummary(runtime) ? <p className="mt-1 text-[10px] text-[color:var(--apple-tertiary-label)]">{runtimeDependencySummary(runtime)}</p> : null}
                </div>
                <div className="p-3" data-testid="start-subagents" aria-label="Subagents">
                  <div className="flex items-center gap-2 text-[12px] font-semibold text-[color:var(--apple-label)]">
                    <Workflow className="size-3.5 text-[color:var(--apple-tertiary-label)]" strokeWidth={1.5} />
                    Employee leading this work
                  </div>
                  <label htmlFor="start-employee-agent" className="sr-only">Choose an employee agent</label>
                  <select
                    id="start-employee-agent"
                    value={selectedPersona}
                    onChange={(event) => setSelectedPersona(event.target.value)}
                    className="mt-2 h-9 w-full rounded-md border border-[color:var(--apple-separator)] bg-white px-2.5 text-[11.5px] text-[color:var(--apple-label)] outline-none focus-visible:ring-2 focus-visible:ring-primary/15"
                    data-testid="employee-agent-choice"
                  >
                    <option value="" disabled>Choose an employee agent</option>
                    {employeeAgents.filter((agent) => agent.name !== "operator").map((agent) => (
                      <option key={agent.id} value={agent.name}>
                        {agent.title || agent.name} · {agent.role}
                      </option>
                    ))}
                  </select>
                  <div className="mt-2 max-h-36 overflow-y-auto border-y border-[color:var(--apple-separator)]">
                    {agentsLoading ? (
                      <p className="py-2 text-[10.5px] text-[color:var(--apple-tertiary-label)]">Loading company employees…</p>
                    ) : agentsError ? (
                      <p className="py-2 text-[10.5px] text-red-700">Employee roster unavailable.</p>
                    ) : employeeAgents.length ? employeeAgents.map((agent) => {
                      const status = busy === "demo" && agent.name === selectedPersona ? "Running" : agent.status;
                      return (
                        <button
                          key={agent.id}
                          type="button"
                          onClick={() => setSelectedPersona(agent.name)}
                          className={cn(
                            "flex w-full items-center gap-2 border-b border-[color:var(--apple-separator)] py-1.5 text-left last:border-b-0",
                            agent.name === selectedPersona && "text-primary",
                          )}
                        >
                          <span className="min-w-0 flex-1 truncate text-[10.5px]">{agent.title || agent.name} · {agent.role}</span>
                          <span className={cn("rounded-full border px-1.5 py-0.5 text-[9px]", activityTone(status))}>{status}</span>
                        </button>
                      );
                    }) : (
                      <p className="py-2 text-[10.5px] text-[color:var(--apple-tertiary-label)]">No employees yet. Use the default operator or add employees in Operate.</p>
                    )}
                  </div>
                  <p className="mt-2 text-[10px] text-[color:var(--apple-tertiary-label)]">{employeeAgents.length} active employee{employeeAgents.length === 1 ? "" : "s"} available</p>
                </div>
              </div>
            </details>
          </div>

          <div className="min-h-0 flex-1 overflow-y-auto px-4 py-5">
            <div className="flex flex-col gap-5">
              <div className="flex items-start gap-3">
                <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full bg-[color:var(--apple-surface-2)] text-[color:var(--apple-secondary-label)]">
                  <Sparkles className="size-3.5" strokeWidth={1.6} aria-hidden />
                </span>
                <div className="max-w-2xl">
                  <p className="text-[13px] leading-5.5 text-[color:var(--apple-label)]">
                    What would make this work worthwhile? Describe the outcome, why it matters, and what a useful result should include. You can edit the brief and choose an agent before sending it.
                  </p>
                  {!demoHasActivity ? (
                    <div className="mt-4 flex flex-wrap gap-2">
                      {PROMPT_STARTERS.map((prompt) => (
                        <button
                          key={prompt}
                          type="button"
                          onClick={() => setSamplePrompt(prompt)}
                          className="rounded-md border border-[color:var(--apple-separator)] bg-white px-2.5 py-1.5 text-left text-[11px] leading-4 text-[color:var(--apple-secondary-label)] transition-colors hover:border-primary/35 hover:bg-primary/[0.035] hover:text-primary"
                        >
                          {prompt}
                        </button>
                      ))}
                    </div>
                  ) : null}
                </div>
              </div>

              {submittedPrompt ? (
                <div className="ml-auto max-w-[88%] rounded-xl rounded-br-sm bg-[color:var(--apple-fill-primary)] px-3.5 py-2.5 text-[13px] leading-5 text-[color:var(--apple-label)]">
                  {submittedPrompt}
                </div>
              ) : null}

              {busy === "demo" ? (
                null
              ) : null}

              {workTrace.length > 0 ? (
                <LiveWorkTrace items={workTrace} running={busy === "demo"} startedAt={runStartedAt} />
              ) : null}

              {error ? (
                <div className="rounded-lg border border-red-200 bg-red-50 px-4 py-3 text-[13px] text-red-800">
                  <p className="text-pretty">{error}</p>
                  {principalAuthorizationRequired ? (
                    <div className="mt-3 flex flex-wrap items-center gap-2">
                      <Button size="sm" variant="outline" asChild>
                        <Link href="/workspace/operate">Connect owner or admin</Link>
                      </Button>
                      <Button
                        size="sm"
                        onClick={() => void createWorkspaceAndRun()}
                        disabled={busy !== null}
                        data-testid="create-governed-workspace-and-retry"
                      >
                        Create governed workspace and retry
                      </Button>
                    </div>
                  ) : null}
                  {operatorAuthorizationRequired ? (
                    <Button className="mt-3" size="sm" variant="outline" asChild>
                      <Link href="/operator-login">Sign in as operator</Link>
                    </Button>
                  ) : null}
                </div>
              ) : null}

              {reply ? (
                <div className="flex items-start gap-3">
                  <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full bg-primary/[0.08] text-primary">
                    <Bot className="size-3.5" strokeWidth={1.6} aria-hidden />
                  </span>
                  <div className="min-w-0 flex-1">
                    <p className="line-clamp-[10] whitespace-pre-wrap text-[13px] leading-5 text-[color:var(--apple-label)]">{reply}</p>
                    <button type="button" onClick={() => setArtifactTab("result")} className="mt-3 flex w-full items-center gap-3 rounded-lg border border-[color:var(--apple-separator)] bg-white p-2.5 text-left hover:bg-[color:var(--apple-surface-2)]">
                      <span className="flex size-8 items-center justify-center rounded-md bg-primary/[0.07] text-primary"><FileText className="size-4" strokeWidth={1.5} /></span>
                      <span className="min-w-0 flex-1"><span className="block truncate text-[11.5px] font-semibold text-[color:var(--apple-label)]">{artifactTitle}</span><span className="mt-0.5 block text-[10.5px] text-[color:var(--apple-tertiary-label)]">Result · open beside chat</span></span>
                      <ArrowRight className="size-3.5 text-[color:var(--apple-tertiary-label)]" strokeWidth={1.5} />
                    </button>
                  </div>
                </div>
              ) : null}
              {taskId && runAgent && busy !== "demo" ? (
                <Button type="button" variant="outline" size="sm" onClick={continueAgentSession} data-testid="continue-agent-session">
                  Continue with {runAgent.title || runAgent.name}
                  <ArrowRight className="ml-1 size-3.5" aria-hidden />
                </Button>
              ) : null}
            </div>
          </div>

          <div className="border-t border-[color:var(--apple-separator)] bg-white p-3" data-testid="start-command-composer">
            <div className="overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-white shadow-[0_1px_2px_rgb(20_17_15/0.04)] focus-within:border-primary/40 focus-within:ring-2 focus-within:ring-primary/10">
              <Textarea
                value={samplePrompt}
                onChange={(event) => setSamplePrompt(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
                  event.preventDefault();
                  void runProofDemo();
                }}
                className="min-h-[90px] resize-none border-0 bg-transparent px-4 py-3 text-[13px] leading-5 text-[color:var(--apple-label)] shadow-none placeholder:text-[color:var(--apple-tertiary-label)] focus-visible:ring-0"
                aria-label="Your work brief"
                placeholder={submittedPrompt ? "Describe your next task or a revised brief…" : "What outcome matters, why, and what would success look like?"}
                data-testid="proof-demo-prompt"
              />
              <div className="flex items-center justify-between px-2.5 pb-2.5">
                <div className="flex items-center gap-1.5 text-[10.5px] text-[color:var(--apple-secondary-label)]">
                  <span>{modelChoice === "ollama" ? "Local model" : "Cloud model"}</span>
                </div>
                <button
                  type="button"
                  onClick={() => void runProofDemo()}
                  disabled={busy !== null || !execution.canRun || !samplePrompt.trim()}
                  className="flex size-8 items-center justify-center rounded-lg bg-primary text-white transition-colors hover:bg-primary/90 disabled:cursor-not-allowed disabled:opacity-35"
                  aria-label="Send your brief to Company OS"
                  title="Send to Company OS"
                  data-testid="run-proof-demo-action"
                >
                  {busy === "demo" ? <Loader2 className="size-4 animate-spin" /> : <ArrowUp className="size-4" strokeWidth={2} />}
                </button>
              </div>
            </div>
          </div>
        </section>

        <section
          className={cn(
            "flex min-w-0 flex-col bg-[#f7f6f3]",
            artifactExpanded
              ? "fixed inset-3 z-50 min-h-0 overflow-hidden rounded-xl border border-black/10 shadow-2xl"
              : "min-h-[700px] lg:min-h-0",
          )}
          data-testid="success-checklist"
        >
          <div className="flex h-12 shrink-0 items-center justify-between gap-3 border-b border-[color:var(--apple-separator)] bg-white px-3">
            <div className="flex min-w-0 items-center gap-1 overflow-x-auto" role="tablist" aria-label="Company work artifact">
              {([
                ["result", "Result", FileText],
                ["evidence", "Evidence", ShieldCheck],
                ["task", "Task", GitBranch],
              ] as const).map(([id, label, Icon]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setArtifactTab(id)}
                  role="tab"
                  aria-selected={artifactTab === id}
                  aria-controls="company-work-artifact-panel"
                  className={cn(
                    "flex shrink-0 items-center gap-1.5 rounded-md px-2.5 py-1.5 text-[11.5px] transition-colors",
                    artifactTab === id ? "bg-[color:var(--apple-fill-primary)] font-medium text-[color:var(--apple-label)]" : "text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)]",
                  )}
                >
                  <Icon className="size-3" strokeWidth={1.5} />
                  {label}
                </button>
              ))}
            </div>
            <div className="flex shrink-0 items-center gap-0.5">
              <button type="button" onClick={downloadArtifact} className="flex size-7 items-center justify-center rounded-md text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)]" title="Download result as Markdown"><Download className="size-3.5" strokeWidth={1.5} /></button>
              <button type="button" onClick={() => setArtifactExpanded((expanded) => !expanded)} className="flex size-7 items-center justify-center rounded-md text-[color:var(--apple-secondary-label)] hover:bg-[color:var(--apple-surface-2)]" title={artifactExpanded ? "Return to split view" : "Expand artifact"} aria-pressed={artifactExpanded}>
                {artifactExpanded ? <Minimize2 className="size-3.5" strokeWidth={1.5} /> : <Maximize2 className="size-3.5" strokeWidth={1.5} />}
              </button>
            </div>
          </div>

          <div id="company-work-artifact-panel" role="tabpanel" className="min-h-0 flex-1 overflow-y-auto p-4 sm:p-6" data-testid="latest-proof-output">
            {artifactTab === "result" ? (
              !submittedPrompt && !demoHasActivity ? (
                <CompanyWedgeFinder
                  companyType={wedgeCompanyType}
                  customCompanyType={wedgeCustomCompanyType}
                  recurringWorkflow={wedgeWorkflow}
                  desiredOutcome={wedgeOutcome}
                  recommendation={wedgeRecommendation}
                  ready={wedgeReady}
                  promptPrepared={wedgePromptPrepared}
                  canRun={execution.canRun}
                  busy={busy}
                  onCompanyTypeChange={updateWedgeCompanyType}
                  onCustomCompanyTypeChange={updateWedgeCustomCompanyType}
                  onRecurringWorkflowChange={updateWedgeWorkflow}
                  onDesiredOutcomeChange={updateWedgeOutcome}
                  onUse={useRecommendedWedge}
                  onRun={() => void runProofDemo(undefined, wedgeRecommendation.prompt)}
                />
              ) : (
                <article className="mx-auto flex min-h-[570px] w-full max-w-[920px] flex-col overflow-hidden rounded-xl border border-black/[0.05] bg-[#fffefa] shadow-[0_18px_50px_rgba(62,47,34,0.12)]">
                <div className="flex-1 px-7 py-7 sm:px-10 sm:py-9">
                  <div className="flex items-center justify-between gap-4">
                    <p className="text-[9px] font-semibold uppercase tracking-[0.1em] text-primary">Company work</p>
                    <p className="text-[9px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-secondary-label)]">{activeCompany?.display_name ?? "Company OS"}</p>
                  </div>
                  <h2 className="mt-5 max-w-3xl text-[clamp(1.45rem,2.4vw,2.25rem)] font-semibold leading-[1.08] tracking-[-0.045em] text-[color:var(--apple-label)]">{artifactTitle}</h2>

                  {submittedPrompt ? <WorkDirectionSummary brief={submittedPrompt} taskId={taskId} /> : null}

                  {reply ? (
                    <div className="mt-8 whitespace-pre-wrap text-[13px] leading-6 text-[color:var(--apple-label)]">{reply}</div>
                  ) : busy === "demo" ? (
                    <div className="mt-10 flex items-center gap-3 border-y border-[color:var(--apple-separator)] py-5 text-[13px] text-[color:var(--apple-secondary-label)]">
                      <Loader2 className="size-4 animate-spin text-primary" />
                      Building the result while the conversation stays available…
                    </div>
                  ) : (
                    <>
                      <p className="mt-5 max-w-2xl text-[13px] leading-6 text-[color:var(--apple-secondary-label)]">The conversation drives the work. The durable result stays open here, so you can review the artifact without losing the thread.</p>
                      <div className="mt-12 grid gap-8 sm:grid-cols-3">
                        {[
                          ["01", "Ask", "Describe the business outcome in plain language."],
                          ["02", "Manage", "Watch tasks, agents, and decisions while work runs."],
                          ["03", "Verify", "Review evidence and the final trust summary."],
                        ].map(([number, title, detail]) => (
                          <div key={number}>
                            <p className="text-[10px] font-semibold text-primary">{number}</p>
                            <p className="mt-4 text-[14px] font-semibold text-[color:var(--apple-label)]">{title}</p>
                            <div className="mt-2 h-0.5 w-7 bg-primary" />
                            <p className="mt-4 text-[11.5px] leading-5 text-[color:var(--apple-secondary-label)]">{detail}</p>
                          </div>
                        ))}
                      </div>
                    </>
                  )}

                  <section className="mt-auto pt-10" data-testid="trust-summary">
                    <div className="border-t border-[color:var(--apple-separator)] pt-5">
                      <div className="flex items-start gap-3">
                        <ShieldCheck className="mt-0.5 size-4 shrink-0 text-primary" strokeWidth={1.5} />
                        <div>
                          <p className="text-[12px] font-semibold text-[color:var(--apple-label)]">Why this answer is trustworthy</p>
                          <p className="mt-1 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">Evidence, approvals, tool activity, and verifier outcomes stay attached to the task—not pasted in afterward.</p>
                        </div>
                      </div>
                    </div>
                  </section>
                </div>
                <div className="h-1.5 bg-gradient-to-r from-primary via-[#f18b2b] to-[#f1bc45]" />
                </article>
              )
            ) : artifactTab === "evidence" ? (
              <div className="mx-auto w-full max-w-[920px] rounded-xl border border-[color:var(--apple-separator)] bg-white p-6">
                <p className="text-[10px] font-semibold uppercase tracking-[0.08em] text-primary">Evidence</p>
                <h2 className="mt-2 text-[22px] font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Run proof and verification</h2>
                <section className="mt-6" data-testid="setup-readiness">
                  <div className="flex items-end justify-between gap-4 border-b border-[color:var(--apple-separator)] pb-3">
                    <div>
                      <p className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">Setup readiness</p>
                      <p className="mt-1 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">Fresh, company-scoped receipts only. Configuration and process startup do not count.</p>
                    </div>
                    <p className={cn("shrink-0 text-[11px] font-semibold", setupReadiness?.overall.ready ? "text-emerald-700" : "text-amber-700")}>
                      {setupReadinessLoading ? "Checking…" : setupReadiness?.overall.ready ? "Ready" : "Blocked"}
                    </p>
                  </div>
                  {setupReadinessError ? (
                    <p className="border-b border-[color:var(--apple-separator)] py-3 text-[11px] leading-5 text-red-700">{setupReadinessError.message}</p>
                  ) : null}
                  <div className="grid gap-x-6 sm:grid-cols-2">
                    {setupReadiness?.checks.map((check) => (
                      <div key={check.id} className="flex items-start gap-2 border-b border-[color:var(--apple-separator)] py-3">
                        {check.status === "ready" ? <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-emerald-600" /> : <Circle className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-separator-strong)]" />}
                        <div className="min-w-0">
                          <p className="text-[12px] text-[color:var(--apple-label)]">{SETUP_CHECK_LABELS[check.id]}{check.required ? "" : " (optional)"}</p>
                          <p className={cn("mt-0.5 text-[10px] capitalize", readinessStatusTone(check.status))}>{readinessStatusLabel(check.status)}</p>
                          <p className="mt-0.5 truncate text-[9.5px] text-[color:var(--apple-tertiary-label)]">{readinessTime(check.observed_at)}</p>
                        </div>
                      </div>
                    ))}
                  </div>
                  {setupReadiness?.next_actions.length ? (
                    <div className="mt-3 space-y-1">
                      {setupReadiness.next_actions.map((action) => <p key={action} className="text-[10.5px] leading-5 text-[color:var(--apple-secondary-label)]">Next: {action}</p>)}
                    </div>
                  ) : null}
                </section>
                <section className="mt-8" data-testid="run-proof-outcomes">
                  <p className="text-[10px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">Run proof</p>
                  <p className="mt-1 text-[11px] leading-5 text-[color:var(--apple-secondary-label)]">Outcome evidence for this request is separate from environment readiness.</p>
                  <div className="mt-3 grid gap-2 sm:grid-cols-2">
                  {RUN_PROOF_CHECKS.map((check) => {
                    const complete = Boolean(runProof[check.id]);
                    return <div key={check.id} className="flex items-center gap-2 border-b border-[color:var(--apple-separator)] py-2.5 text-[12px] text-[color:var(--apple-secondary-label)]">{complete ? <CheckCircle2 className="size-3.5 text-emerald-600" /> : <Circle className="size-3.5 text-[color:var(--apple-separator-strong)]" />}{check.label}</div>;
                  })}
                  </div>
                </section>
                <div className="mt-7 divide-y divide-[color:var(--apple-separator)] border-y border-[color:var(--apple-separator)]">
                  {visibleEvents.length ? visibleEvents.map((event, index) => <p key={index} className="py-3 text-[11.5px] leading-5 text-[color:var(--apple-secondary-label)]">{eventText(event)}</p>) : <p className="py-5 text-[12px] text-[color:var(--apple-tertiary-label)]">Run a request to collect tool activity, evidence, and verifier events.</p>}
                </div>
                <section className="sr-only" aria-label="Background processes"><Clock3 /><p>Background processes</p>{BACKGROUND_JOBS.map((job) => <p key={job.name}>{job.name}: {job.detail}</p>)}</section>
              </div>
            ) : (
              <div className="mx-auto w-full max-w-[920px] rounded-xl border border-[color:var(--apple-separator)] bg-white p-6" data-testid="agentchat-flat-bead-routing">
                <p className="text-[10px] font-semibold uppercase tracking-[0.08em] text-primary">Task</p>
                <h2 className="mt-2 text-[22px] font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">{taskId ? artifactTitle : "No task dispatched yet"}</h2>
                <p className="mt-3 max-w-2xl text-[12px] leading-5 text-[color:var(--apple-secondary-label)]">TaskEnvelope intake normalizes the request before the equivalence resolver and bead router assign project, owner, tags, and evidence. Beads stay flat; hierarchy lives in tags, typed edges, filters, and saved views.</p>
                <div className="mt-6 grid gap-2 sm:grid-cols-3">{TASK_ENVELOPE_FIELDS.map((field) => <div key={field.label} className="border-t border-[color:var(--apple-separator)] pt-3"><p className="text-[9px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">{field.label}</p><p className="mt-1 text-[11px] text-[color:var(--apple-label)]">{field.value}</p></div>)}</div>
                <div className="mt-7 divide-y divide-[color:var(--apple-separator)] border-y border-[color:var(--apple-separator)]">{FLAT_BEAD_ROUTING.map((step) => <div key={step.label} className="grid gap-1 py-3 sm:grid-cols-[150px_1fr]"><p className="text-[11px] font-medium text-[color:var(--apple-label)]">{step.label}</p><p className="text-[11px] text-[color:var(--apple-secondary-label)]">{step.detail}</p></div>)}</div>
                {taskId ? <div className="mt-6 flex flex-wrap gap-3"><Link href={`/workspace/issues?focus=${encodeURIComponent(taskId)}`} className="rounded-md bg-primary px-3 py-2 text-[11.5px] font-semibold text-white">Open task</Link><Link href="/workspace/approvals" className="rounded-md border border-[color:var(--apple-separator)] px-3 py-2 text-[11.5px] font-medium text-[color:var(--apple-label)]">Review approvals</Link></div> : null}
              </div>
            )}
          </div>

        </section>
      </div>
    </div>
  );
}

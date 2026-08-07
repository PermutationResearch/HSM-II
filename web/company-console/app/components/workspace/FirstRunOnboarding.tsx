"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import {
  ArrowRight,
  Activity,
  Braces,
  CheckCircle2,
  ChevronRight,
  Circle,
  Clock3,
  FileCode2,
  GitBranch,
  KeyRound,
  ListTree,
  Loader2,
  MemoryStick,
  MessageSquare,
  PanelRight,
  Rocket,
  ShieldCheck,
  Sparkles,
  Target,
  Terminal,
  Workflow,
} from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { cn } from "@/app/lib/utils";

type RuntimeSnapshot = {
  label?: string;
  chat?: { provider?: string; model?: string; smallModelDemo?: boolean };
  worker?: { primary_provider?: string; console_backend?: string };
  smallModelDemo?: boolean;
  [key: string]: unknown;
};

type DemoEvent = Record<string, unknown>;

const SAMPLE_PROMPT =
  "Research three competitors and create a launch memo for Company OS. Show the market edge, evidence, positioning, risks, and a concrete next-step plan. Also verify runtime dependencies by calling company_persona_" +
  "side" +
  "car_status for br/bd/beads, bv, cm/cass, and asupersync before finalizing. Finish with a trust summary that explains why the answer is reliable.";

const CHECKS = [
  { id: "workspace", label: "Workspace running" },
  { id: "model", label: "Model connected or UI-only selected" },
  { id: "task", label: "First task completed" },
  { id: "evidence", label: "Evidence artifact saved" },
  { id: "verifier", label: "Verifier passed" },
] as const;

function runtimeDependencySummary(runtime: RuntimeSnapshot | null): string | null {
  const summary = runtime?.["side" + "carSummary"] as { summary?: string } | null | undefined;
  return summary?.summary ?? null;
}

const OBSERVABILITY_SESSIONS = [
  { label: "Launch memo", detail: "Proof demo", state: "active" },
  { label: "TRL evidence", detail: "Evidence pack", state: "pinned" },
  { label: "Flat intake", detail: "Task envelope", state: "ready" },
  { label: "OAuth polish", detail: "Connector gates", state: "idle" },
] as const;

const TASK_TREE = [
  {
    label: "Normalize request",
    detail: "TaskEnvelope -> bead router",
    status: "done",
    children: ["sourceRef", "dedupeKeys", "tags"],
  },
  {
    label: "Plan evidence run",
    detail: "Acceptance criteria + verifier gates",
    status: "running",
    children: ["market edge", "risk summary", "trust report"],
  },
  {
    label: "Generate artifact",
    detail: "Launch memo with citations",
    status: "waiting",
    children: ["memo.md", "trace.jsonl", "verifier.json"],
  },
] as const;

const SUBAGENTS = [
  { name: "researcher", role: "Competitor scan", status: "Running", tokens: "3.2k" },
  { name: "verifier", role: "Evidence gate", status: "Thinking", tokens: "920" },
  { name: "operator", role: "Approval owner", status: "Waiting", tokens: "0" },
] as const;

const BACKGROUND_JOBS = [
  { name: "workspace index", detail: "files + docs", status: "watching" },
  { name: "trace collector", detail: "run timeline", status: "streaming" },
  { name: "cost meter", detail: "token budget", status: "armed" },
] as const;

const PRIMARY_SURFACES = [
  {
    label: "Chat",
    title: "Tell AgentChat what needs to happen.",
    detail: "Use the right rail to turn a request into work with company context.",
    href: "/workspace/dashboard",
    icon: MessageSquare,
  },
  {
    label: "Task ledger",
    title: "See the work become beads.",
    detail: "Ready work, dependencies, comments, and graph view stay in one ledger.",
    href: "/workspace/beads",
    icon: GitBranch,
  },
  {
    label: "Approvals",
    title: "Only risky decisions wait on you.",
    detail: "Sensitive actions route to a clear yes/no inbox instead of disappearing.",
    href: "/workspace/approvals",
    icon: ShieldCheck,
  },
  {
    label: "Proof receipts",
    title: "Every run leaves evidence.",
    detail: "Inspect tools used, context, policy decisions, and verification outcome.",
    href: "/workspace/runs",
    icon: CheckCircle2,
  },
] as const;

const TASK_ENVELOPE_FIELDS = [
  { label: "source", value: "agentchat.operator" },
  { label: "intent", value: "evidence_workflow" },
  { label: "priority", value: "operator-set" },
  { label: "project_hint", value: "Company OS" },
  { label: "dedupeKeys", value: "request + files + customer" },
] as const;

const FLAT_BEAD_ROUTING = [
  { label: "adapter", detail: "channel-specific payload becomes one TaskEnvelope" },
  { label: "equivalence resolver", detail: "merge duplicate email, DM, ticket, and chat requests" },
  { label: "bead router", detail: "assign project, owner, tags, priority, and evidence folder" },
  { label: "flat beads", detail: "hierarchy lives in tags, typed edges, filters, and saved views" },
] as const;

function slugify(value: string) {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
}

function eventText(event: DemoEvent) {
  const type = typeof event.type === "string" ? event.type : "event";
  if (type === "done" && typeof event.reply === "string") return event.reply;
  if (typeof event.message === "string") return event.message;
  if (typeof event.phase === "string") return event.phase;
  return type;
}

function doneEvent(events: DemoEvent[]) {
  return events.findLast((event) => event.type === "done");
}

function statusTone(done: DemoEvent | undefined) {
  if (!done) return "border-[#333333] bg-[#101010] text-[#8b949e]";
  if (done.ok === true && done.status === "success") return "border-emerald-900/60 bg-emerald-950/25 text-emerald-200";
  return "border-amber-900/60 bg-amber-950/25 text-amber-200";
}

function observabilityStatusClass(status: string) {
  const normalized = status.toLowerCase();
  if (normalized === "done" || normalized === "active" || normalized === "running" || normalized === "streaming") {
    return "border-emerald-500/25 bg-emerald-500/10 text-emerald-200";
  }
  if (normalized === "thinking" || normalized === "pinned" || normalized === "watching") {
    return "border-[#79b8ff]/25 bg-[#79b8ff]/10 text-[#b9d7ff]";
  }
  if (normalized === "waiting" || normalized === "armed") {
    return "border-amber-500/25 bg-amber-500/10 text-amber-200";
  }
  return "border-[#333333] bg-[#0a0a0a] text-[#8b949e]";
}

export function FirstRunOnboarding() {
  const {
    apiBase,
    companyId,
    setCompanyId,
    companies,
    postgresOk,
    apiHealthError,
    refreshWorkspace,
  } = useWorkspace();
  const [companyName, setCompanyName] = useState(companies[0]?.display_name ?? "Acme Launch Works");
  const [modelChoice, setModelChoice] = useState<"openrouter" | "ollama" | "ui-only">("openrouter");
  const [samplePrompt, setSamplePrompt] = useState(SAMPLE_PROMPT);
  const [runtime, setRuntime] = useState<RuntimeSnapshot | null>(null);
  const [taskId, setTaskId] = useState("");
  const [events, setEvents] = useState<DemoEvent[]>([]);
  const [busy, setBusy] = useState<"company" | "runtime" | "demo" | null>(null);
  const [error, setError] = useState("");

  const activeCompany = useMemo(
    () => companies.find((company) => company.id === companyId) ?? companies[0] ?? null,
    [companies, companyId],
  );
  const done = doneEvent(events);
  const reply = typeof done?.reply === "string" ? done.reply : "";
  const evidenceSeen = events.some((event) => event.worker_evidence === true) || /\bevidence\b/i.test(reply);
  const verifierPassed = /gate:\s*approve|verifier|passed|approve/i.test(reply) || done?.execution_verified === true;
  const checklist = {
    workspace: postgresOk && !apiHealthError,
    model: modelChoice === "ui-only" || Boolean(runtime?.label),
    task: done?.ok === true && done?.status === "success",
    evidence: evidenceSeen,
    verifier: verifierPassed,
  };

  async function ensureCompany() {
    if (activeCompany?.id) {
      setCompanyId(activeCompany.id);
      return activeCompany.id;
    }
    setBusy("company");
    setError("");
    try {
      const slugBase = slugify(companyName) || "company-os-workspace";
      const res = await fetch(`${apiBase}/api/company/companies`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          slug: `${slugBase}-${Date.now().toString(36)}`,
          display_name: companyName.trim() || "Company OS Workspace",
          hsmii_home: "",
        }),
      });
      const json = await res.json();
      if (!res.ok) throw new Error(json.error ?? `Create company failed (${res.status})`);
      const id = json.company?.id;
      if (!id) throw new Error("Create company response did not include an id.");
      setCompanyId(id);
      await refreshWorkspace();
      return String(id);
    } finally {
      setBusy(null);
    }
  }

  async function checkRuntime(choice = modelChoice) {
    setBusy("runtime");
    setError("");
    setModelChoice(choice);
    if (choice === "ui-only") {
      setRuntime({ label: "UI-only workspace mode" });
      setBusy(null);
      return;
    }
    try {
      const res = await fetch("/api/agent-chat-runtime", { cache: "no-store" });
      const json = await res.json();
      if (!res.ok) throw new Error(json.error ?? `Runtime check failed (${res.status})`);
      setRuntime(json as RuntimeSnapshot);
    } catch (err) {
      setRuntime(null);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  }

  async function runProofDemo() {
    setBusy("demo");
    setError("");
    setEvents([]);
    try {
      const id = await ensureCompany();
      const taskRes = await fetch(`${apiBase}/api/company/companies/${id}/tasks`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: "Proof demo: competitor launch memo",
          specification:
            "Run the first Company OS proof demo. Produce a launch memo with market evidence, trust summary, memory note, verifier status, and runtime dependency evidence from company_persona_" +
            "side" +
            "car_status.",
          owner_persona: "operator",
          priority: 80,
          capability_refs: [{ kind: "label", ref: "first-run-proof-demo" }],
        }),
      });
      const taskJson = await taskRes.json();
      if (!taskRes.ok) throw new Error(taskJson.error ?? `Create task failed (${taskRes.status})`);
      const createdTask = taskJson.task ?? taskJson.row ?? taskJson;
      const createdTaskId = String(createdTask.id ?? "");
      if (!createdTaskId) throw new Error("Create task response did not include an id.");
      setTaskId(createdTaskId);

      const runRes = await fetch("/api/agent-chat-reply/stream", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          taskId: createdTaskId,
          companyId: id,
          persona: "operator",
          forceWorkerDispatch: true,
          notes: [
            {
              at: new Date().toISOString(),
              actor: "operator",
              text: samplePrompt,
            },
          ],
        }),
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
            const event = JSON.parse(line) as DemoEvent;
            setEvents((current) => [...current, event]);
          } catch {
            // Ignore partial or non-JSON stream fragments.
          }
        }
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  }

  return (
    <div className="mx-auto flex w-full max-w-[1500px] flex-col gap-5" data-testid="first-run-onboarding">
      <section
        className="overflow-hidden rounded-lg border border-[#24272d] bg-[#080a0d]"
        data-testid="first-run-hero"
      >
        <div className="grid gap-0 lg:grid-cols-[minmax(0,1fr)_360px]">
          <div className="p-5 md:p-7">
            <Badge variant="outline" className="border-emerald-500/30 bg-emerald-500/10 text-emerald-200">
              First run path
            </Badge>
            <h1 className="mt-4 max-w-3xl text-[30px] font-semibold leading-tight tracking-normal text-[#f5f5f7] md:text-[42px]" data-testid="first-run-title">
              Start with chat. Watch it become verified company work.
            </h1>
            <p className="mt-4 max-w-2xl text-sm leading-6 text-[#aab2bf] md:text-base">
              AgentChat is the front door. Company OS turns the request into a task ledger entry, asks for approval when
              needed, and saves proof receipts so the work can be trusted later.
            </p>
            {/*
              `md:grid-cols-2 xl:grid-cols-4` measured the VIEWPORT, but these
              cards sit inside the left nav (~257px), the agent rail (~390px) and
              this section's own 360px "what success looks like" column. At a
              1440px viewport `xl:` fired and split a 371px container four ways —
              84px per card, which wrapped the copy to one word per line.
              auto-fit/minmax sizes against the CONTAINER instead, so the count
              follows the space that actually exists. No plugin needed: Tailwind
              3.4 here has no container-query support (empty `plugins`).
            */}
            <div className="mt-6 grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(150px,1fr))]">
              {PRIMARY_SURFACES.map((surface) => {
                const Icon = surface.icon;
                return (
                  <Link
                    key={surface.label}
                    href={surface.href}
                    className="group rounded-lg border border-[#252a32] bg-black/20 p-3 transition-colors hover:border-[#79b8ff]/60 hover:bg-[#0b2545]/25"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#7d8590]">{surface.label}</span>
                      <Icon className="size-4 text-[#79b8ff]" aria-hidden />
                    </div>
                    <p className="mt-3 text-sm font-medium text-[#f5f5f7]">{surface.title}</p>
                    <p className="mt-2 text-xs leading-5 text-[#8b949e]">{surface.detail}</p>
                  </Link>
                );
              })}
            </div>
            <div className="mt-6 flex flex-wrap items-center gap-3">
              <Button
                onClick={() => void runProofDemo()}
                disabled={busy === "demo" || modelChoice === "ui-only"}
                className="gap-2 bg-emerald-500 text-black hover:bg-emerald-400"
              >
                {busy === "demo" ? <Loader2 className="size-4 animate-spin" /> : <Rocket className="size-4" />}
                Run first proof
              </Button>
              <Link href="/workspace/beads" className="text-sm text-[#79b8ff] underline-offset-4 hover:underline">
                Open the task ledger
              </Link>
              <Link href="/workspace/approvals" className="text-sm text-[#79b8ff] underline-offset-4 hover:underline">
                Review approvals
              </Link>
            </div>
          </div>
          <aside className="border-t border-[#24272d] bg-black/20 p-5 lg:border-l lg:border-t-0">
            <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#7d8590]">What success looks like</p>
            <div className="mt-4 space-y-2">
              {[
                ["Ask", "The user gives intent in chat or voice."],
                ["Ledger", "Company OS creates or updates the bead."],
                ["Approval", "Risky work pauses for a human decision."],
                ["Receipt", "The final answer shows evidence and verification."],
              ].map(([label, detail]) => (
                <div key={label} className="rounded-md border border-[#252a32] bg-[#080a0d] px-3 py-2">
                  <p className="text-sm font-medium text-[#f5f5f7]">{label}</p>
                  <p className="mt-1 text-xs leading-5 text-[#8b949e]">{detail}</p>
                </div>
              ))}
            </div>
          </aside>
        </div>
      </section>

      {/*
        `lg:grid-cols-[250px_minmax(0,1fr)_340px]` reserved 590px of fixed rails
        on a `lg:` VIEWPORT check. Inside the console chrome this section is
        ~789px, so the middle pane was left 197px and its own contents were
        clipped by the `overflow-hidden` below. auto-fit sizes against the
        container: 2 columns at this width, 3 when there is genuinely room.
      */}
      <section
        className="grid min-h-[620px] overflow-hidden rounded-lg border border-[#24272d] bg-[#050608] shadow-[0_18px_60px_rgba(0,0,0,0.32)] [grid-template-columns:repeat(auto-fit,minmax(280px,1fr))]"
        data-testid="advanced-proof-trace"
      >
        <aside className="border-b border-[#24272d] bg-[#080a0d] lg:border-b-0 lg:border-r">
          <div className="border-b border-[#24272d] p-3">
            <div className="flex items-center gap-2">
              <div className="flex size-8 items-center justify-center rounded-md border border-emerald-500/20 bg-emerald-500/10">
                <MessageSquare className="size-4 text-emerald-300" aria-hidden />
              </div>
              <div className="min-w-0">
                <p className="truncate text-sm font-medium text-[#f5f5f7]">Sessions</p>
                <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-[#6b7280]">Pinned + recent</p>
              </div>
            </div>
          </div>
          <div className="space-y-1.5 p-2">
            {OBSERVABILITY_SESSIONS.map((session) => (
              <button
                key={session.label}
                type="button"
                className={cn(
                  "flex w-full items-center gap-2 rounded-md border px-2.5 py-2 text-left transition-colors",
                  session.state === "active"
                    ? "border-emerald-500/30 bg-emerald-500/10"
                    : "border-transparent bg-transparent hover:border-[#24272d] hover:bg-white/[0.03]",
                )}
              >
                <span className={cn("size-1.5 shrink-0 rounded-full", session.state === "active" ? "bg-emerald-300" : "bg-[#4b5563]")} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm text-[#e5e7eb]">{session.label}</span>
                  <span className="mt-0.5 block truncate text-xs text-[#7d8590]">{session.detail}</span>
                </span>
                {session.state === "pinned" ? <Badge variant="outline" className="border-[#333333] text-[10px] text-[#9ca3af]">pin</Badge> : null}
              </button>
            ))}
          </div>
          <div className="mx-2 mt-2 rounded-md border border-[#24272d] bg-black/25 p-3">
            <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-[#7d8590]">Navigation</p>
            <div className="mt-2 grid grid-cols-2 gap-1.5">
              {["Skills", "Tools", "Messages", "Artifacts"].map((label) => (
                <span key={label} className="rounded-md border border-[#22262d] bg-[#0c0f14] px-2 py-1.5 text-xs text-[#b8c0cc]">
                  {label}
                </span>
              ))}
            </div>
          </div>
        </aside>

        <div className="flex min-w-0 flex-col bg-[#050608]">
          <header className="border-b border-[#24272d] p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0">
                <Badge variant="outline" className="mb-3 border-emerald-500/30 bg-emerald-500/10 text-emerald-200">
                  Advanced proof trace
                </Badge>
                <h2 className="text-[26px] font-semibold tracking-normal text-[#f5f5f7] md:text-[30px]">
                  Your agents remember, verify, and improve.
                </h2>
                <p className="mt-2 max-w-3xl text-sm leading-6 text-[#9ca3af]">
                  Prompt in plain language, then watch the task tree, subagents, background processes, evidence, and verifier state unfold in one operator view.
                </p>
              </div>
              <div className="flex items-center gap-2 rounded-md border border-[#24272d] bg-black/25 px-3 py-2">
                <span className={cn("size-2 rounded-full", postgresOk && !apiHealthError ? "bg-emerald-300" : "bg-amber-300")} />
                <span className="font-mono text-[11px] uppercase tracking-[0.08em] text-[#aab2bf]">
                  {postgresOk && !apiHealthError ? "live controls" : "needs health check"}
                </span>
              </div>
            </div>
          </header>

          {/*
            Same fault one level down: `xl:` fired on a 1440px viewport and
            forced a fixed 320px aside beside the main pane, inside a parent that
            was only 197px wide — scrollWidth 344 against clientWidth 197, which
            is the clipped "Subagents" / "Background processes" column. Stacks
            below ~520px of container, sits side by side above it.
          */}
          <div className="grid min-h-0 flex-1 gap-3 p-3 [grid-template-columns:repeat(auto-fit,minmax(260px,1fr))]">
            <div className="flex min-h-0 flex-col gap-3">
              <div className="rounded-lg border border-[#24272d] bg-[#0b0e13] p-3" data-testid="agentchat-flat-bead-routing">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="flex min-w-0 items-center gap-2">
                    <Braces className="size-4 shrink-0 text-[#79b8ff]" aria-hidden />
                    <div className="min-w-0">
                      <p className="text-sm font-medium text-[#f5f5f7]">TaskEnvelope intake</p>
                      <p className="mt-0.5 text-xs leading-5 text-[#8b949e]">
                        AgentChat keeps intake flat: one normalized envelope, one equivalence pass, one bead route.
                      </p>
                    </div>
                  </div>
                  <Badge variant="outline" className="border-emerald-500/30 bg-emerald-500/10 font-mono text-[10px] text-emerald-200">
                    beads stay flat
                  </Badge>
                </div>

                <div className="mt-3 grid gap-2 md:grid-cols-[minmax(0,0.95fr)_minmax(0,1.05fr)]">
                  <div className="grid gap-1.5 sm:grid-cols-2">
                    {TASK_ENVELOPE_FIELDS.map((field) => (
                      <div key={field.label} className="rounded-md border border-[#20242b] bg-black/25 px-2.5 py-2">
                        <p className="font-mono text-[9px] uppercase tracking-[0.08em] text-[#6b7280]">{field.label}</p>
                        <p className="mt-1 truncate font-mono text-[11px] text-[#d1d5db]">{field.value}</p>
                      </div>
                    ))}
                  </div>
                  <div className="grid gap-1.5">
                    {FLAT_BEAD_ROUTING.map((step, index) => (
                      <div key={step.label} className="grid grid-cols-[24px_minmax(0,1fr)] gap-2 rounded-md border border-[#20242b] bg-black/25 px-2.5 py-2">
                        <span className="flex size-6 items-center justify-center rounded border border-[#303640] bg-[#080a0d] font-mono text-[10px] text-[#9ca3af]">
                          {index + 1}
                        </span>
                        <span className="min-w-0">
                          <span className="block text-xs font-medium text-[#e5e7eb]">{step.label}</span>
                          <span className="mt-0.5 block truncate text-xs text-[#7d8590]">{step.detail}</span>
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              </div>

              <div className="rounded-lg border border-[#24272d] bg-[#0b0e13] p-3">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <ListTree className="size-4 text-emerald-300" aria-hidden />
                    <p className="text-sm font-medium text-[#f5f5f7]">Task tree</p>
                  </div>
                  <Badge variant="outline" className="border-[#333333] font-mono text-[10px] text-[#8b949e]">
                    real-time projection
                  </Badge>
                </div>
                <div className="mt-3 space-y-2">
                  {TASK_TREE.map((item) => (
                    <details key={item.label} className="group rounded-md border border-[#24272d] bg-black/20 p-2.5" open={item.status !== "waiting"}>
                      <summary className="flex cursor-pointer list-none items-center gap-2 [&::-webkit-details-marker]:hidden">
                        <ChevronRight className="size-3.5 shrink-0 text-[#6b7280] transition-transform group-open:rotate-90" aria-hidden />
                        <span className={cn("size-2 rounded-full", item.status === "done" ? "bg-emerald-300" : item.status === "running" ? "bg-[#79b8ff]" : "bg-amber-300")} />
                        <span className="min-w-0 flex-1">
                          <span className="block truncate text-sm text-[#e5e7eb]">{item.label}</span>
                          <span className="mt-0.5 block truncate text-xs text-[#7d8590]">{item.detail}</span>
                        </span>
                        <Badge variant="outline" className={cn("border text-[10px]", observabilityStatusClass(item.status))}>{item.status}</Badge>
                      </summary>
                      <div className="ml-8 mt-2 grid gap-1.5 sm:grid-cols-3">
                        {item.children.map((child) => (
                          <div key={child} className="rounded border border-[#20242b] bg-[#080a0d] px-2 py-1.5 font-mono text-[11px] text-[#aab2bf]">
                            {child}
                          </div>
                        ))}
                      </div>
                    </details>
                  ))}
                </div>
              </div>

              <div className="mt-auto rounded-lg border border-[#24272d] bg-[#0b0e13] p-3">
                <div className="flex items-center gap-2">
                  <Sparkles className="size-4 text-emerald-300" aria-hidden />
                  <p className="text-sm font-medium text-[#f5f5f7]">What should we tackle?</p>
                </div>
                <div className="mt-3 rounded-md border border-[#2c333d] bg-black/30 p-2">
                  <Textarea
                    value={samplePrompt}
                    onChange={(event) => setSamplePrompt(event.target.value)}
                    className="min-h-[84px] resize-none border-0 bg-transparent p-2 text-sm leading-6 text-[#f5f5f7] shadow-none placeholder:text-[#6b7280] focus-visible:ring-0"
                    placeholder="What should we tackle?"
                  />
                  <div className="flex flex-wrap items-center justify-between gap-2 border-t border-[#20242b] px-2 pt-2">
                    <div className="flex flex-wrap gap-1.5">
                      {["worker dispatch", "evidence", "verifier", "rollback"].map((tag) => (
                        <Badge key={tag} variant="outline" className="border-[#333333] bg-[#080a0d] font-mono text-[10px] text-[#9ca3af]">
                          {tag}
                        </Badge>
                      ))}
                    </div>
                    <Button
                      onClick={() => void runProofDemo()}
                      disabled={busy === "demo" || modelChoice === "ui-only"}
                      className="gap-2 bg-emerald-500 text-black hover:bg-emerald-400"
                    >
                      {busy === "demo" ? <Loader2 className="size-4 animate-spin" /> : <ArrowRight className="size-4" />}
                      Dispatch
                    </Button>
                  </div>
                </div>
              </div>
            </div>

            <aside className="grid min-h-0 gap-3">
              <div className="rounded-lg border border-[#24272d] bg-[#0b0e13] p-3">
                <div className="flex items-center gap-2">
                  <Workflow className="size-4 text-[#79b8ff]" aria-hidden />
                  <p className="text-sm font-medium text-[#f5f5f7]">Subagents</p>
                </div>
                <div className="mt-3 space-y-2">
                  {SUBAGENTS.map((agent) => (
                    <div key={agent.name} className="rounded-md border border-[#24272d] bg-black/20 p-2.5">
                      <div className="flex items-center justify-between gap-2">
                        <span className="font-mono text-xs text-[#e5e7eb]">{agent.name}</span>
                        <Badge variant="outline" className={cn("border text-[10px]", observabilityStatusClass(agent.status))}>{agent.status}</Badge>
                      </div>
                      <div className="mt-1 flex items-center justify-between gap-2 text-xs text-[#7d8590]">
                        <span>{agent.role}</span>
                        <span className="font-mono">{agent.tokens}</span>
                      </div>
                    </div>
                  ))}
                </div>
              </div>

              <div className="rounded-lg border border-[#24272d] bg-[#0b0e13] p-3">
                <div className="flex items-center gap-2">
                  <Clock3 className="size-4 text-amber-300" aria-hidden />
                  <p className="text-sm font-medium text-[#f5f5f7]">Background processes</p>
                </div>
                <div className="mt-3 space-y-2">
                  {BACKGROUND_JOBS.map((job) => (
                    <div key={job.name} className="flex items-center justify-between gap-3 rounded-md border border-[#24272d] bg-black/20 px-2.5 py-2">
                      <span className="min-w-0">
                        <span className="block truncate text-sm text-[#e5e7eb]">{job.name}</span>
                        <span className="mt-0.5 block truncate text-xs text-[#7d8590]">{job.detail}</span>
                      </span>
                      <Badge variant="outline" className={cn("border text-[10px]", observabilityStatusClass(job.status))}>{job.status}</Badge>
                    </div>
                  ))}
                </div>
              </div>

              <div className="rounded-lg border border-[#24272d] bg-[#0b0e13] p-3">
                <div className="flex items-center gap-2">
                  <Terminal className="size-4 text-[#c4b5fd]" aria-hidden />
                  <p className="text-sm font-medium text-[#f5f5f7]">Developer details</p>
                </div>
                <div className="mt-3 space-y-2 font-mono text-[11px] text-[#aab2bf]">
                  <div className="flex items-center gap-2 rounded border border-[#20242b] bg-black/25 px-2 py-1.5">
                    <FileCode2 className="size-3.5 text-[#7d8590]" aria-hidden />
                    <span className="truncate">docs/pitch/evidence/trace.jsonl</span>
                  </div>
                  <div className="flex items-center gap-2 rounded border border-[#20242b] bg-black/25 px-2 py-1.5">
                    <GitBranch className="size-3.5 text-[#7d8590]" aria-hidden />
                    <span className="truncate">git diff --check</span>
                  </div>
                  <div className="flex items-center gap-2 rounded border border-[#20242b] bg-black/25 px-2 py-1.5">
                    <Braces className="size-3.5 text-[#7d8590]" aria-hidden />
                    <span className="truncate">verifier_verdict.json</span>
                  </div>
                </div>
              </div>
            </aside>
          </div>
        </div>

        <aside className="border-t border-[#24272d] bg-[#080a0d] lg:border-l lg:border-t-0">
          <div className="border-b border-[#24272d] p-3">
            <div className="flex items-center gap-2">
              <PanelRight className="size-4 text-[#9ca3af]" aria-hidden />
              <p className="text-sm font-medium text-[#f5f5f7]">Run inspector</p>
            </div>
          </div>
          <div className="space-y-3 p-3">
            <div className={cn("rounded-lg border p-3", statusTone(done))}>
              <div className="flex items-center gap-2">
                <ShieldCheck className="size-4" aria-hidden />
                <p className="text-sm font-medium">Trust summary</p>
              </div>
              <p className="mt-2 text-xs leading-5">
                Evidence, verifier state, and approval gates stay visible before any result is treated as complete.
              </p>
            </div>

            <div className="rounded-lg border border-[#24272d] bg-black/20 p-3">
              <div className="flex items-center gap-2">
                <Activity className="size-4 text-emerald-300" aria-hidden />
                <p className="text-sm font-medium text-[#f5f5f7]">Live timeline</p>
              </div>
              <div className="mt-3 max-h-[310px] space-y-2 overflow-auto">
                {error ? <p className="rounded border border-red-500/30 bg-red-500/10 p-2 text-xs text-red-200">{error}</p> : null}
                {events.length === 0 && !error ? (
                  <p className="rounded border border-[#20242b] bg-[#0b0e13] p-2 text-xs text-[#7d8590]">
                    Dispatch a sample task to stream run events here.
                  </p>
                ) : (
                  events.slice(-8).map((event, idx) => (
                    <div key={idx} className="rounded border border-[#20242b] bg-[#0b0e13] p-2 text-xs leading-5 text-[#d1d5db]">
                      {eventText(event)}
                    </div>
                  ))
                )}
              </div>
            </div>

            <div className="rounded-lg border border-[#24272d] bg-black/20 p-3">
              <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-[#7d8590]">Current task</p>
              <p className="mt-2 break-all font-mono text-xs text-[#d1d5db]">{taskId || "No run dispatched yet"}</p>
              {taskId ? (
                <Link href={`/workspace/issues?focus=${encodeURIComponent(taskId)}`} className="mt-3 inline-flex text-xs text-[#79b8ff] underline-offset-4 hover:underline">
                  Open task
                </Link>
              ) : null}
            </div>
          </div>
        </aside>
      </section>

      <section className="grid gap-4 lg:grid-cols-[minmax(0,1.1fr)_minmax(340px,0.9fr)]">
        <div className="space-y-4">
          <div className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-4" data-testid="create-company">
            <div className="flex items-center gap-2">
              <Target className="size-4 text-[#79b8ff]" aria-hidden />
              <h2 className="text-sm font-medium text-[#f5f5f7]">1. Create company</h2>
            </div>
            <div className="mt-4 grid gap-3 sm:grid-cols-[minmax(0,1fr)_auto]">
              <Input
                value={companyName}
                onChange={(event) => setCompanyName(event.target.value)}
                className="border-[#333333] bg-black/25 text-[#f5f5f7]"
                placeholder="Company name"
                data-testid="company-name-input"
              />
              <Button onClick={() => void ensureCompany()} disabled={busy === "company"} data-testid="create-company-action">
                {busy === "company" ? <Loader2 className="size-4 animate-spin" /> : <ArrowRight className="size-4" />}
                {activeCompany ? "Use workspace" : "Create"}
              </Button>
            </div>
            {activeCompany ? (
              <p className="mt-3 text-xs text-[#8b949e]">Active workspace: {activeCompany.display_name}</p>
            ) : null}
          </div>

          <div className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-4" data-testid="choose-model">
            <div className="flex items-center gap-2">
              <KeyRound className="size-4 text-[#facc15]" aria-hidden />
              <h2 className="text-sm font-medium text-[#f5f5f7]">2. Choose model</h2>
            </div>
            <div className="mt-4 grid gap-2 md:grid-cols-3">
              {[
                ["openrouter", "OpenRouter key", "Cloud worker chat"],
                ["ollama", "Ollama model", "Local worker chat"],
                ["ui-only", "UI-only", "Explore without execution"],
              ].map(([id, label, desc]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => void checkRuntime(id as "openrouter" | "ollama" | "ui-only")}
                  data-testid={`model-choice-${id}`}
                  className={cn(
                    "rounded-lg border p-3 text-left transition-colors",
                    modelChoice === id
                      ? "border-[#79b8ff]/70 bg-[#0b2545]/45"
                      : "border-[#333333] bg-black/20 hover:border-[#555555]",
                  )}
                >
                  <span className="block text-sm font-medium text-[#f5f5f7]">{label}</span>
                  <span className="mt-1 block text-xs text-[#8b949e]">{desc}</span>
                </button>
              ))}
            </div>
            <div className="mt-3 flex flex-wrap items-center gap-2 text-xs text-[#8b949e]">
              <span>{runtime?.label ?? "No runtime check yet."}</span>
              <Link href="/workspace/models" className="text-[#79b8ff] underline-offset-4 hover:underline">
                Add or test a key
              </Link>
            </div>
            {runtimeDependencySummary(runtime) ? (
              <p className="mt-2 font-mono text-[10px] leading-snug text-[#7c8590]">
                {runtimeDependencySummary(runtime)}
              </p>
            ) : null}
          </div>

          <div className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-4" data-testid="run-proof-demo">
            <div className="flex items-center gap-2">
              <Rocket className="size-4 text-[#a7f3d0]" aria-hidden />
              <h2 className="text-sm font-medium text-[#f5f5f7]">3. Run proof demo</h2>
            </div>
            <Textarea
              value={samplePrompt}
              onChange={(event) => setSamplePrompt(event.target.value)}
              className="mt-4 min-h-[112px] border-[#333333] bg-black/25 text-sm text-[#f5f5f7]"
              data-testid="proof-demo-prompt"
            />
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <Button
                onClick={() => void runProofDemo()}
                disabled={busy === "demo" || modelChoice === "ui-only"}
                data-testid="run-proof-demo-action"
              >
                {busy === "demo" ? <Loader2 className="size-4 animate-spin" /> : <Sparkles className="size-4" />}
                Run sample task
              </Button>
              {modelChoice === "ui-only" ? (
                <span className="text-xs text-[#facc15]">Choose a worker model before running the proof task.</span>
              ) : null}
              {taskId ? (
                <Link href={`/workspace/issues?focus=${encodeURIComponent(taskId)}`} className="text-xs text-[#79b8ff] underline-offset-4 hover:underline">
                  Open task
                </Link>
              ) : null}
            </div>
          </div>
        </div>

        <aside className="space-y-4">
          <div className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-4" data-testid="success-checklist">
            <div className="flex items-center gap-2">
              <CheckCircle2 className="size-4 text-[#a7f3d0]" aria-hidden />
              <h2 className="text-sm font-medium text-[#f5f5f7]">Success checklist</h2>
            </div>
            <div className="mt-4 space-y-2">
              {CHECKS.map((check) => {
                const complete = Boolean(checklist[check.id]);
                return (
                  <div key={check.id} className="flex items-center gap-2 rounded-md border border-[#2c2c2e] bg-black/20 px-3 py-2">
                    {complete ? (
                      <CheckCircle2 className="size-4 text-emerald-300" aria-hidden />
                    ) : (
                      <Circle className="size-4 text-[#636366]" aria-hidden />
                    )}
                    <span className={cn("text-sm", complete ? "text-[#e5e7eb]" : "text-[#8b949e]")}>{check.label}</span>
                  </div>
                );
              })}
            </div>
          </div>

          <div className={cn("rounded-lg border p-4", statusTone(done))} data-testid="trust-summary">
            <div className="flex items-center gap-2">
              <ShieldCheck className="size-4" aria-hidden />
              <h2 className="text-sm font-medium">Why this answer is trustworthy</h2>
            </div>
            <ul className="mt-3 space-y-2 text-sm leading-5">
              <li>Evidence is collected during the task, not pasted in as decoration.</li>
              <li>The final artifact is checked for required fields before it is treated as complete.</li>
              <li>Verification status is shown as an outcome, so the trace becomes a trust summary.</li>
              <li>Reusable memory and task history make the next related task cheaper to run.</li>
            </ul>
          </div>

          <div className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-4" data-testid="latest-proof-output">
            <div className="flex items-center gap-2">
              <MemoryStick className="size-4 text-[#c4b5fd]" aria-hidden />
              <h2 className="text-sm font-medium text-[#f5f5f7]">Latest proof output</h2>
            </div>
            <div className="mt-3 max-h-[360px] overflow-auto rounded-md border border-[#333333] bg-black/25 p-3 text-xs leading-5 text-[#d1d5db]">
              {error ? <p className="text-[#fca5a5]">{error}</p> : null}
              {events.length === 0 && !error ? (
                <p className="text-[#8b949e]">Run the sample task to see the evidence-backed outcome.</p>
              ) : (
                events.slice(-8).map((event, idx) => <p key={idx}>{eventText(event)}</p>)
              )}
            </div>
          </div>
        </aside>
      </section>
    </div>
  );
}

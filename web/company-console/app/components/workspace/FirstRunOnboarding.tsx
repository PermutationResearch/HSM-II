"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import {
  ArrowRight,
  CheckCircle2,
  Circle,
  KeyRound,
  Loader2,
  MemoryStick,
  Rocket,
  ShieldCheck,
  Sparkles,
  Target,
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
};

type DemoEvent = Record<string, unknown>;

const SAMPLE_PROMPT =
  "Research three competitors and create a launch memo for Company OS. Show the market edge, evidence, positioning, risks, and a concrete next-step plan. Finish with a trust summary that explains why the answer is reliable.";

const CHECKS = [
  { id: "workspace", label: "Workspace running" },
  { id: "model", label: "Model connected or UI-only selected" },
  { id: "task", label: "First task completed" },
  { id: "evidence", label: "Evidence artifact saved" },
  { id: "verifier", label: "Verifier passed" },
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
            "Run the first Company OS proof demo. Produce a launch memo with market evidence, trust summary, memory note, and verifier status.",
          owner_persona: "operator",
          priority: 80,
          capability_refs: [{ kind: "workflow", ref: "first-run-proof-demo" }],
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
    <div className="mx-auto flex w-full max-w-7xl flex-col gap-5" data-testid="first-run-onboarding">
      <section className="rounded-lg border border-[#2c2c2e] bg-[#111111] p-5" data-testid="first-run-hero">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="max-w-3xl">
            <Badge variant="outline" className="mb-3 border-[#3a3a3c] bg-black/20 text-[#a7f3d0]">
              Company OS
            </Badge>
            <h1 className="text-[28px] font-semibold tracking-normal text-[#f5f5f7]" data-testid="first-run-title">
              Your agents remember, verify, and improve.
            </h1>
            <p className="mt-3 text-sm leading-6 text-[#9ca3af]">
              Start with one workspace, one model choice, and one proof task. The product path stays focused on tasks,
              evidence, verification, and reusable memory; advanced controls stay behind the operator settings.
            </p>
          </div>
          <div className="min-w-[240px] rounded-lg border border-[#333333] bg-black/25 p-3">
            <p className="text-xs font-medium uppercase text-[#8b949e]">Public front door</p>
            <code className="mt-2 block rounded-md border border-[#333333] bg-black px-3 py-2 text-xs text-[#d1d5db]">
              curl -fsSL .../install.sh | bash
            </code>
          </div>
        </div>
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

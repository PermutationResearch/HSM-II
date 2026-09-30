"use client";

import { useState, useRef, useCallback, useMemo, useEffect } from "react";
import {
  ClipboardList,
  BookOpen,
  Wrench,
  ArrowLeftRight,
  MessageSquare,
  Workflow,
  Check,
  ChevronDown,
  ArrowRight,
} from "lucide-react";
import { getApiBase, useCompanies, useCompanyAgents } from "@/app/lib/hsm-queries";
import type { PackConfig, EvalTask, KpiMap, Scorer } from "@/app/api/eval-run/route";

// ── KPIs an agent is measured on — real jobs the company pays for ────────────

const KPIS: {
  id: Scorer;
  Icon: typeof ClipboardList;
  name: string;
  job: string;
  humanMinutes: number;
  prompt: string;
  kpis: KpiMap;
}[] = [
  {
    id: "task_state",
    Icon: ClipboardList,
    name: "Triage & assign incidents",
    job: "Spin up the task, set priority, route it to the right owner with a deadline",
    humanMinutes: 25,
    prompt: "Create a high-priority task for the CTO to review the API rate limiter before Friday's deploy.",
    kpis: { task_created: true, has_due_at: true, priority_min: 70 },
  },
  {
    id: "memory_grounding",
    Icon: BookOpen,
    name: "Answer policy questions",
    job: "Find the right internal knowledge and answer correctly, with the source",
    humanMinutes: 15,
    prompt: "What is our incident response policy?",
    kpis: { memory_tool_called: true, grounded_in_memory: true },
  },
  {
    id: "tool_sequence",
    Icon: Wrench,
    name: "Run ops reports",
    job: "Find the right tools, run them, return a usable report",
    humanMinutes: 40,
    prompt: "Find what analytics tools are available and run a weekly report.",
    kpis: { tool_sequence_contains: ["company_tool_discover", "company_tool_call"], no_hallucinated_tool_key: true },
  },
  {
    id: "stigmergic",
    Icon: ArrowLeftRight,
    name: "Hand off work cleanly",
    job: "Review the work, close it out, leave a clear note for whoever picks it up",
    humanMinutes: 20,
    prompt: "Review the auth middleware work and leave notes for the next agent on what still needs attention.",
    kpis: { note_written: true, task_state_after: "done" },
  },
  {
    id: "answer_keywords",
    Icon: MessageSquare,
    name: "Draft status updates",
    job: "Synthesize current state into a clear, prioritized update",
    humanMinutes: 30,
    prompt: "What are the top 3 priorities this week? Give me a short ranked list.",
    kpis: { min_answer_length: 200 },
  },
  {
    id: "composite",
    Icon: Workflow,
    name: "Run workflows end to end",
    job: "Multi-step job: find the checklist, create the task, assign it, leave a note",
    humanMinutes: 90,
    prompt: "Search for our deployment checklist, create a task to run it before Friday, assign it, and leave a note with the first 3 items.",
    kpis: { memory_tool_called: true, task_created: true, note_written: true },
  },
];

const DEFAULT_KPIS: Scorer[] = ["task_state", "memory_grounding", "answer_keywords"];
const DEFAULT_RATE = 75;

type Cadence = "today" | "week";
const CADENCES = ["today", "week"] as const satisfies readonly Cadence[];

// ── Helpers ───────────────────────────────────────────────────────────────────

function slugify(s: string): string {
  return s.toLowerCase().trim().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
}
function money(n: number): string {
  if (n >= 1000) return `$${(n / 1000).toFixed(1)}k`;
  if (n >= 100) return `$${Math.round(n)}`;
  return `$${n.toFixed(2)}`;
}
function hrs(min: number): string {
  if (min < 60) return `${Math.round(min)} min`;
  const h = min / 60;
  return h >= 10 ? `${Math.round(h)} hrs` : `${h.toFixed(1)} hrs`;
}
function verdict(score: number) {
  if (score >= 0.8) return { word: "On target", color: "var(--nd-success)" };
  if (score >= 0.5) return { word: "Below target", color: "var(--nd-warning)" };
  return { word: "Missed", color: "var(--nd-accent)" };
}
// label = `${agentSlug}~${scorerId}~${ts}`
interface ScoreEntry {
  agent: string;
  scorer: string;
  score: number;
  failureType?: string;
  intervention?: string;
}
function parseScores(lines: string[]): ScoreEntry[] {
  const out: ScoreEntry[] = [];
  let lastEntry: ScoreEntry | null = null;
  for (const line of lines) {
    const m = line.match(/\[([^\]]+)\].*score[=:\s]+([0-9.]+)/i);
    if (m) {
      const [agent, scorer] = m[1].split("~");
      if (agent && scorer) {
        lastEntry = { agent, scorer, score: parseFloat(m[2]) };
        out.push(lastEntry);
      }
      continue;
    }
    // Parse failure taxonomy line: [eval] FAILURE: TOOL_INACTION → prompt_engineering
    const fm = line.match(/FAILURE:\s*(\w+)\s*→\s*(\w+)/);
    if (fm && lastEntry) {
      lastEntry.failureType = fm[1];
      lastEntry.intervention = fm[2];
    }
  }
  return out;
}

function Label({ children }: { children: React.ReactNode }) {
  return (
    <div className="font-mono text-[11px] uppercase tracking-[0.14em] text-[--nd-text-secondary]">
      {children}
    </div>
  );
}

// ── Page ──────────────────────────────────────────────────────────────────────

type Screen = "setup" | "running" | "done";

export default function EvalSetupPage() {
  const apiBase = useMemo(() => getApiBase(), []);
  const { data: companies = [], isLoading: loadingCompanies } = useCompanies(apiBase);

  const [companyId, setCompanyId] = useState<string | null>(null);
  const [cadence, setCadence] = useState<Cadence>("week");
  const [pickedAgents, setPickedAgents] = useState<Set<string>>(new Set());
  const [pickedKpis, setPickedKpis] = useState<Set<Scorer>>(new Set(DEFAULT_KPIS));
  const [rate, setRate] = useState<number>(DEFAULT_RATE);
  const [minutes, setMinutes] = useState<Record<string, number>>(() =>
    Object.fromEntries(KPIS.map((k) => [k.id, k.humanMinutes])),
  );
  const [screen, setScreen] = useState<Screen>("setup");
  const [lines, setLines] = useState<string[]>([]);
  const [scores, setScores] = useState<ScoreEntry[]>([]);
  const [elapsedSec, setElapsedSec] = useState<number>(0);
  const logRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!companyId && companies.length > 0) setCompanyId(companies[0].id);
  }, [companies, companyId]);

  const company = companies.find((c) => c.id === companyId) ?? null;
  const { data: agents = [] } = useCompanyAgents(apiBase, companyId);

  // Real roster → {slug, name, role}
  const roster = useMemo(
    () =>
      agents
        .map((a) => ({ slug: slugify(a.role || a.name), name: a.name || a.role, role: a.role || "" }))
        .filter((a) => a.slug),
    [agents],
  );

  // Default to reviewing the whole team once the roster loads.
  useEffect(() => {
    if (roster.length > 0 && pickedAgents.size === 0) {
      setPickedAgents(new Set(roster.map((r) => r.slug)));
    }
  }, [roster]); // eslint-disable-line react-hooks/exhaustive-deps

  const selKpis = KPIS.filter((k) => pickedKpis.has(k.id));
  const agentCount = pickedAgents.size;

  // Their economics: each picked agent is reviewed on each picked KPI.
  const minutesTotal =
    agentCount * selKpis.reduce((s, k) => s + (minutes[k.id] ?? k.humanMinutes), 0);
  const costTotal = (minutesTotal / 60) * rate;

  const periodWord = cadence === "today" ? "today" : "this week";

  const toggleAgent = (slug: string) =>
    setPickedAgents((s) => {
      const n = new Set(s);
      if (n.has(slug)) n.delete(slug);
      else n.add(slug);
      return n;
    });
  const toggleKpi = (id: Scorer) =>
    setPickedKpis((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  const run = useCallback(async () => {
    if (!company || agentCount === 0 || selKpis.length === 0) return;
    setScreen("running");
    setLines([]);
    setScores([]);
    setElapsedSec(0);
    const startedAt = Date.now();

    const agentSlugs = Array.from(pickedAgents);
    const tasks: EvalTask[] = [];
    for (const slug of agentSlugs) {
      for (const k of selKpis) {
        tasks.push({
          label: `${slug}~${k.id}~${Date.now()}${Math.random().toString(36).slice(2, 6)}`,
          persona: slug,
          prompt: k.prompt,
          scorer: k.id,
          weight: 1.0,
          kpis: k.kpis,
        });
      }
    }

    const pack: PackConfig = {
      company: { name: company.display_name, id: company.id, api_base: apiBase },
      personas: agentSlugs,
      tasks,
      scoring: { process_weight: 0.35, kpi_weight: 0.65, min_mean_score: -1, pareto_filter: true },
    };

    try {
      const res = await fetch("/api/eval-run", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(pack),
      });
      if (!res.ok || !res.body) {
        setLines([`Could not start the review (${res.status}). Is your Company OS running?`]);
        setScreen("done");
        return;
      }
      const reader = res.body.getReader();
      const dec = new TextDecoder();
      let buf = "";
      const all: string[] = [];
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        buf += dec.decode(value, { stream: true });
        const parts = buf.split("\n\n");
        buf = parts.pop() ?? "";
        for (const part of parts) {
          const dl = part.split("\n").find((l) => l.startsWith("data:"));
          if (!dl) continue;
          try {
            const { line } = JSON.parse(dl.slice(5));
            if (line === "__DONE__") continue;
            all.push(line);
            setLines([...all]);
            setTimeout(() => logRef.current?.scrollTo({ top: 99999, behavior: "smooth" }), 0);
          } catch {}
        }
      }
      setScores(parseScores(all));
    } catch (e) {
      setLines((l) => [...l, `Something went wrong: ${e}`]);
    } finally {
      setElapsedSec(Math.max(1, Math.round((Date.now() - startedAt) / 1000)));
      setScreen("done");
    }
  }, [company, pickedAgents, selKpis, agentCount, apiBase]);

  // ── Running / done ──────────────────────────────────────────────────────────

  if (screen === "running" || screen === "done") {
    const onTarget = scores.filter((s) => s.score >= 0.8).length;
    const aiTime = elapsedSec < 60 ? `${elapsedSec} sec` : `${Math.round(elapsedSec / 60)} min`;

    // Group results by agent.
    const byAgent = new Map<string, ScoreEntry[]>();
    for (const s of scores) {
      if (!byAgent.has(s.agent)) byAgent.set(s.agent, []);
      byAgent.get(s.agent)!.push(s);
    }

    // Dominant failure across all results
    const failureCounts: Record<string, number> = {};
    for (const s of scores) {
      if (s.failureType && s.failureType !== "PASS") {
        failureCounts[s.failureType] = (failureCounts[s.failureType] || 0) + 1;
      }
    }
    const dominantFailure = Object.entries(failureCounts).sort((a, b) => b[1] - a[1])[0];

    return (
      <div className="min-h-screen bg-[--nd-black] px-6 py-20">
        <div className="mx-auto max-w-md">
          {screen === "running" ? (
            <div className="space-y-10">
              <div className="space-y-3">
                <Label>{company?.display_name} · Review · {periodWord}</Label>
                <h1 className="text-3xl font-medium tracking-tight text-[--nd-text-display]">
                  Reviewing the team
                </h1>
                <p className="text-[15px] leading-relaxed text-[--nd-text-secondary]">
                  {agentCount} {agentCount === 1 ? "agent" : "agents"} · {selKpis.length} KPIs · run against
                  your live workspace and verified against what actually changed.
                </p>
              </div>
              <div className="border border-[--nd-border] bg-[--nd-surface]">
                <div className="border-b border-[--nd-border] px-4 py-2.5">
                  <span className="font-mono text-[10px] uppercase tracking-[0.16em] text-[--nd-text-disabled]">
                    Live output
                  </span>
                </div>
                <div ref={logRef} className="h-72 overflow-y-auto p-4 space-y-1">
                  {lines.map((line, i) => {
                    const err = /error|fail|could not|wrong/i.test(line);
                    const sc = /score[=:]/i.test(line);
                    return (
                      <div
                        key={i}
                        className="font-mono text-[11px] leading-5 break-all whitespace-pre-wrap"
                        style={{ color: err ? "var(--nd-accent)" : sc ? "var(--nd-warning)" : "var(--nd-text-secondary)" }}
                      >
                        {line}
                      </div>
                    );
                  })}
                  <span className="inline-block font-mono text-[11px] text-[--nd-text-disabled] animate-pulse">▌</span>
                </div>
              </div>
            </div>
          ) : (
            <div className="space-y-12">
              <div className="space-y-5">
                <Label>{company?.display_name} · Scorecard · {periodWord}</Label>
                <div className="flex items-end gap-3">
                  <span className="font-mono text-[64px] font-medium leading-none tracking-tight text-[--nd-text-display] tabular-nums">
                    {money(costTotal)}
                  </span>
                  <span className="pb-2 font-mono text-[11px] uppercase tracking-[0.14em] text-[--nd-text-disabled]">
                    of work, {periodWord}
                  </span>
                </div>
                <p className="text-[15px] leading-relaxed text-[--nd-text-secondary]">
                  This is what your team's workload {periodWord} costs in paid human time
                  (<span className="text-[--nd-text-primary]">{hrs(minutesTotal)}</span> at ${rate}/hr).
                  Your AI agents hit{" "}
                  <span className="text-[--nd-text-primary]">
                    {onTarget} of {scores.length}
                  </span>{" "}
                  KPIs on target in <span className="text-[--nd-text-primary]">{aiTime}</span>.
                </p>
                {dominantFailure && (
                  <div className="mt-4 border border-[--nd-border] bg-[--nd-surface] px-4 py-3">
                    <div className="font-mono text-[10px] uppercase tracking-[0.14em] text-[--nd-text-disabled] mb-1">
                      Diagnosis
                    </div>
                    <p className="text-[13px] leading-relaxed text-[--nd-text-primary]">
                      {dominantFailure[1]} of {scores.length} misses are{" "}
                      <span className="font-mono text-[--nd-accent]">
                        {dominantFailure[0].replace(/_/g, " ")}
                      </span>
                      {dominantFailure[0] === "TOOL_INACTION" && " — agents aren't calling their tools. The fix is prompt engineering or worker dispatch config."}
                      {dominantFailure[0] === "TOOL_SELECTION" && " — agents use the wrong tools. The fix is tool catalog injection or few-shot examples."}
                      {dominantFailure[0] === "TOOL_PARAM_HALLUC" && " — agents hallucinate tool parameters. The fix is schema guardrails."}
                      {dominantFailure[0] === "CONTEXT_LOSS" && " — agents retrieve data but don't use it in answers. The fix is grounding instructions."}
                      {dominantFailure[0] === "TIMEOUT_INFRA" && " — agents time out without executing. The fix is infrastructure (worker process, queue)."}
                      {dominantFailure[0] === "REASONING_FAILURE" && " — agents use tools correctly but draw wrong conclusions. The fix is chain-of-thought prompting."}
                    </p>
                  </div>
                )}
              </div>

              {byAgent.size > 0 && (
                <div className="space-y-3">
                  <Label>By agent</Label>
                  <div className="border border-[--nd-border] bg-[--nd-surface] divide-y divide-[--nd-border]">
                    {Array.from(byAgent.entries()).map(([slug, rows]) => {
                      const name = roster.find((r) => r.slug === slug)?.name ?? slug;
                      const hit = rows.filter((r) => r.score >= 0.8).length;
                      const pct = rows.length ? hit / rows.length : 0;
                      const col = pct >= 0.8 ? "var(--nd-success)" : pct >= 0.5 ? "var(--nd-warning)" : "var(--nd-accent)";
                      return (
                        <div key={slug} className="px-4 py-4">
                          <div className="flex items-center gap-3">
                            <span className="flex-1 text-[15px] font-medium text-[--nd-text-primary]">{name}</span>
                            <span className="font-mono text-[13px] tabular-nums" style={{ color: col }}>
                              {hit}/{rows.length} on target
                            </span>
                          </div>
                          <div className="mt-3 space-y-1.5">
                            {rows.map((r, i) => {
                              const k = KPIS.find((k) => k.id === r.scorer);
                              const v = verdict(r.score);
                              return (
                                <div key={i} className="flex items-center gap-3">
                                  <span className="flex-1 text-[12px] text-[--nd-text-secondary]">
                                    {k?.name ?? r.scorer}
                                  </span>
                                  {r.failureType && r.failureType !== "PASS" && (
                                    <span className="font-mono text-[9px] uppercase tracking-[0.08em] px-1.5 py-0.5 border border-[--nd-border] text-[--nd-text-disabled]">
                                      {r.failureType.replace(/_/g, " ")}
                                    </span>
                                  )}
                                  <span className="font-mono text-[10px] uppercase tracking-[0.1em]" style={{ color: v.color }}>
                                    {v.word}
                                  </span>
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                  <p className="font-mono text-[10px] uppercase tracking-[0.12em] text-[--nd-text-disabled]">
                    KPI results verified live · this scorecard is available to the improvement review queue
                  </p>
                </div>
              )}

              <details className="group">
                <summary className="flex cursor-pointer list-none items-center gap-2 font-mono text-[10px] uppercase tracking-[0.16em] text-[--nd-text-disabled] transition-colors hover:text-[--nd-text-secondary]">
                  <ChevronDown size={12} className="transition-transform group-open:rotate-180" />
                  Technical log
                </summary>
                <div className="mt-3 border border-[--nd-border] bg-[--nd-surface]">
                  <div className="h-56 overflow-y-auto p-4 space-y-1">
                    {lines.map((line, i) => {
                      const err = /error|fail|could not|wrong/i.test(line);
                      const sc = /score[=:]/i.test(line);
                      return (
                        <div
                          key={i}
                          className="font-mono text-[11px] leading-5 break-all whitespace-pre-wrap"
                          style={{ color: err ? "var(--nd-accent)" : sc ? "var(--nd-warning)" : "var(--nd-text-secondary)" }}
                        >
                          {line}
                        </div>
                      );
                    })}
                  </div>
                </div>
              </details>

              <button
                onClick={() => setScreen("setup")}
                className="w-full border border-[--nd-border-visible] py-3.5 font-mono text-[11px] uppercase tracking-[0.16em] text-[--nd-text-secondary] transition-colors hover:text-[--nd-text-primary]"
              >
                Adjust &amp; run again
              </button>
            </div>
          )}
        </div>
      </div>
    );
  }

  // ── Setup ───────────────────────────────────────────────────────────────────

  const noRoster = !loadingCompanies && roster.length === 0;

  return (
    <div className="min-h-screen bg-[--nd-black] px-6 py-20">
      <div className="mx-auto max-w-md space-y-14">

        {/* Hero */}
        <div className="space-y-4">
          <Label>AI team · Performance review</Label>
          <h1 className="text-[38px] font-medium leading-[1.12] tracking-tight text-[--nd-text-display]">
            Set your AI team&apos;s targets. Measure what they deliver.
          </h1>
          <p className="text-[15px] leading-relaxed text-[--nd-text-secondary]">
            Pick the agents, set the KPIs they own for the period, and run a
            review against your live workspace — scored against your own cost
            of labor. Every result is available to the review queue for improvement proposals.
          </p>
        </div>

        {/* Period */}
        <div className="space-y-3">
          <Label>Review period</Label>
          <div className="flex gap-2">
            {CADENCES.map((c) => {
              const on = cadence === c;
              return (
                <button
                  key={c}
                  onClick={() => setCadence(c)}
                  className="flex-1 border py-3 font-mono text-[11px] uppercase tracking-[0.14em] transition-colors"
                  style={{
                    borderColor: on ? "var(--nd-text-display)" : "var(--nd-border)",
                    color: on ? "var(--nd-text-display)" : "var(--nd-text-disabled)",
                    background: on ? "var(--nd-surface)" : "transparent",
                  }}
                >
                  {c === "today" ? "Today" : "This week"}
                </button>
              );
            })}
          </div>
        </div>

        {/* Company */}
        <div className="space-y-3">
          <Label>Company</Label>
          <div className="border border-[--nd-border] bg-[--nd-surface] px-4 py-4">
            {loadingCompanies ? (
              <span className="font-mono text-[12px] uppercase tracking-[0.12em] text-[--nd-text-disabled]">
                Finding company…
              </span>
            ) : companies.length === 0 ? (
              <p className="text-[14px] leading-relaxed text-[--nd-text-secondary]">
                No company found. Start your Company OS, then refresh.
              </p>
            ) : companies.length === 1 ? (
              <div className="flex items-center gap-3">
                <span className="text-[15px] font-medium text-[--nd-text-primary]">{company?.display_name}</span>
                <span className="ml-auto flex items-center gap-1.5">
                  <span className="h-1.5 w-1.5 rounded-full" style={{ background: "var(--nd-success)" }} />
                  <span className="font-mono text-[10px] uppercase tracking-[0.14em]" style={{ color: "var(--nd-success)" }}>
                    Connected
                  </span>
                </span>
              </div>
            ) : (
              <div className="relative flex items-center">
                <select
                  value={companyId ?? ""}
                  onChange={(e) => setCompanyId(e.target.value)}
                  className="w-full cursor-pointer appearance-none bg-transparent pr-6 text-[15px] font-medium text-[--nd-text-primary] focus:outline-none"
                >
                  {companies.map((c) => (
                    <option key={c.id} value={c.id}>{c.display_name}</option>
                  ))}
                </select>
                <ChevronDown size={15} className="pointer-events-none absolute right-0 text-[--nd-text-disabled]" />
              </div>
            )}
          </div>
        </div>

        {/* Agents under review */}
        <div className="space-y-3">
          <div className="flex items-baseline justify-between">
            <Label>Agents under review</Label>
            <span className="font-mono text-[10px] uppercase tracking-[0.14em] text-[--nd-text-disabled]">
              {agentCount} selected
            </span>
          </div>
          <div className="border border-[--nd-border] bg-[--nd-surface] divide-y divide-[--nd-border]">
            {noRoster ? (
              <div className="px-4 py-5">
                <p className="text-[14px] leading-relaxed text-[--nd-text-secondary]">
                  No agents yet. Connect your Company OS and add agents to your
                  roster — they&apos;ll appear here to review.
                </p>
              </div>
            ) : roster.length === 0 ? (
              <div className="px-4 py-5">
                <span className="font-mono text-[12px] uppercase tracking-[0.12em] text-[--nd-text-disabled]">
                  Loading roster…
                </span>
              </div>
            ) : (
              roster.map((a) => {
                const on = pickedAgents.has(a.slug);
                return (
                  <button
                    key={a.slug}
                    onClick={() => toggleAgent(a.slug)}
                    className="flex w-full items-center gap-4 px-4 py-4 text-left transition-opacity"
                    style={{ opacity: on ? 1 : 0.45 }}
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-[15px] font-medium text-[--nd-text-primary]">{a.name}</div>
                      {a.role && (
                        <div className="mt-0.5 font-mono text-[11px] uppercase tracking-[0.1em] text-[--nd-text-disabled]">
                          {a.role}
                        </div>
                      )}
                    </div>
                    <span
                      className="flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-full border transition-colors"
                      style={{
                        borderColor: on ? "var(--nd-text-display)" : "var(--nd-border-visible)",
                        background: on ? "var(--nd-text-display)" : "transparent",
                      }}
                    >
                      {on && <Check size={13} strokeWidth={2.5} className="text-[--nd-black]" />}
                    </span>
                  </button>
                );
              })
            )}
          </div>
        </div>

        {/* Cost of labor */}
        <div className="space-y-3">
          <Label>Your cost of labor</Label>
          <div className="flex items-center gap-3 border border-[--nd-border] bg-[--nd-surface] px-4 py-4">
            <span className="text-[15px] text-[--nd-text-secondary]">$</span>
            <input
              type="number"
              value={rate}
              min={1}
              onChange={(e) => setRate(Math.max(1, Number(e.target.value) || 0))}
              className="w-20 bg-transparent text-[22px] font-medium tabular-nums text-[--nd-text-display] focus:outline-none"
            />
            <span className="font-mono text-[11px] uppercase tracking-[0.14em] text-[--nd-text-disabled]">
              per hour, fully loaded
            </span>
          </div>
        </div>

        {/* KPIs */}
        <div className="space-y-3">
          <div className="flex items-baseline justify-between">
            <Label>KPIs they own</Label>
            <span className="font-mono text-[10px] uppercase tracking-[0.14em] text-[--nd-text-disabled]">
              {money(costTotal)} / {periodWord}
            </span>
          </div>
          <div className="border border-[--nd-border] bg-[--nd-surface] divide-y divide-[--nd-border]">
            {KPIS.map((k) => {
              const on = pickedKpis.has(k.id);
              return (
                <div key={k.id} className="px-4 py-4" style={{ opacity: on ? 1 : 0.45 }}>
                  <button onClick={() => toggleKpi(k.id)} className="flex w-full items-start gap-4 text-left">
                    <k.Icon size={18} strokeWidth={1.5} className="mt-0.5 shrink-0 text-[--nd-text-secondary]" />
                    <div className="min-w-0 flex-1">
                      <div className="text-[15px] font-medium text-[--nd-text-primary]">{k.name}</div>
                      <div className="mt-0.5 text-[13px] leading-snug text-[--nd-text-secondary]">{k.job}</div>
                    </div>
                    <span
                      className="mt-0.5 flex h-[22px] w-[22px] shrink-0 items-center justify-center rounded-full border transition-colors"
                      style={{
                        borderColor: on ? "var(--nd-text-display)" : "var(--nd-border-visible)",
                        background: on ? "var(--nd-text-display)" : "transparent",
                      }}
                    >
                      {on && <Check size={13} strokeWidth={2.5} className="text-[--nd-black]" />}
                    </span>
                  </button>
                  {on && (
                    <div className="mt-3 flex items-center gap-2 pl-[34px]">
                      <span className="font-mono text-[10px] uppercase tracking-[0.12em] text-[--nd-text-disabled]">
                        A person:
                      </span>
                      <input
                        type="number"
                        value={minutes[k.id] ?? k.humanMinutes}
                        min={1}
                        onChange={(e) =>
                          setMinutes((m) => ({ ...m, [k.id]: Math.max(1, Number(e.target.value) || 0) }))
                        }
                        className="w-12 border-b border-[--nd-border-visible] bg-transparent pb-0.5 text-center text-[13px] tabular-nums text-[--nd-text-primary] focus:border-[--nd-text-primary] focus:outline-none"
                      />
                      <span className="font-mono text-[10px] uppercase tracking-[0.12em] text-[--nd-text-disabled]">
                        min each · {money(((minutes[k.id] ?? k.humanMinutes) / 60) * rate)} per agent
                      </span>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </div>

        {/* Run */}
        <div className="space-y-3">
          <button
            onClick={run}
            disabled={!company || agentCount === 0 || selKpis.length === 0}
            className="flex w-full items-center justify-center gap-2.5 rounded-full bg-[--nd-text-display] py-4 text-[15px] font-medium text-[--nd-black] transition-opacity hover:opacity-90 disabled:opacity-25"
          >
            Run the {cadence === "today" ? "daily" : "weekly"} review
            <ArrowRight size={17} strokeWidth={2} />
          </button>
          <p className="text-center font-mono text-[10px] uppercase tracking-[0.14em] text-[--nd-text-disabled]">
            {agentCount === 0
              ? "Select at least one agent"
              : selKpis.length === 0
              ? "Select at least one KPI"
              : `${agentCount} ${agentCount === 1 ? "agent" : "agents"} × ${selKpis.length} KPIs · ${hrs(minutesTotal)} · ${money(costTotal)}`}
          </p>
        </div>

      </div>
    </div>
  );
}

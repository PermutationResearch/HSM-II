"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import { Bot, CheckCircle2, ChevronRight, Loader2, Sparkles, Users, Zap } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmCompanyAgentRow, HsmSkillBankEntry } from "@/app/lib/hsm-api-types";
import { fetchSkillBankEntry, useCompanyAgents, useSkillBank } from "@/app/lib/hsm-queries";
import { cn } from "@/app/lib/utils";
import { AGENT_TEMPLATES, DEFAULT_AGENT_RUNTIME, fmtMoney } from "@/app/lib/agent-templates";
import { companyScopedAgentHref } from "@/app/lib/company-scoped-routes";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

function humanizeAgentName(name: string): string {
  return name
    .replace(/[_-]/g, " ")
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase())
    .join(" ");
}

function initials(value: string): string {
  return value
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

function budgetLabel(cents?: number | null): string | null {
  if (cents == null) return null;
  return `$${(cents / 100).toFixed(0)}/mo`;
}

type ReputationSnapshot = {
  score: number | null;
  verdict: string;
  route: "ready" | "review" | "approval";
};

function scoreFromPayload(payload: JsonValue | null): number | null {
  const obj = isRecordValue(payload) ? payload : null;
  if (!obj) return null;
  for (const key of ["score", "reputation", "confidence", "trust_score"]) {
    const value = obj[key];
    if (isNumberValue(value) && Number.isFinite(value)) return Math.max(0, Math.min(1, value));
  }
  return null;
}

function routeFromReputation(score: number | null, verdict: string): ReputationSnapshot["route"] {
  const v = verdict.toLowerCase();
  if (score != null && score < 0.4) return "approval";
  if (["blocked", "untrusted", "risky", "low"].includes(v)) return "approval";
  if (score != null && score < 0.7) return "review";
  return "ready";
}

function ReputationBadge({ query }: { query: string }) {
  const [rep, setRep] = useState<ReputationSnapshot | null>(null);

  useEffect(() => {
    let cancelled = false;
    const ctrl = new AbortController();
    const timer = window.setTimeout(() => ctrl.abort(), 2_000);
    void fetch(`/api/sentinel/reputation/reputation?query=${encodeURIComponent(query)}`, {
      cache: "no-store",
      signal: ctrl.signal,
    })
      .then(async (res) => {
        const payload = await res.json().catch(() => null);
        const payloadObject = isRecordValue(payload) ? payload : null;
        const score = scoreFromPayload(payload);
        const verdict = isStringValue(payloadObject?.verdict) ? payloadObject.verdict : res.ok ? "unknown" : "unavailable";
        if (!cancelled) setRep({ score, verdict, route: routeFromReputation(score, verdict) });
      })
      .catch(() => {
        if (!cancelled) setRep({ score: null, verdict: "unavailable", route: "review" });
      })
      .finally(() => window.clearTimeout(timer));
    return () => {
      cancelled = true;
      ctrl.abort();
      window.clearTimeout(timer);
    };
  }, [query]);

  const tone =
    rep?.route === "approval"
      ? "border-red-500/20 bg-red-500/10 text-red-300"
      : rep?.route === "review"
        ? "border-amber-500/20 bg-amber-500/10 text-amber-300"
        : "border-emerald-500/20 bg-emerald-500/10 text-emerald-300";
  const score = rep?.score == null ? "n/a" : rep.score.toFixed(2);
  return (
    <span className={cn("rounded-full border px-2 py-0.5 font-mono text-[10px] uppercase", tone)}>
      rep {score}
    </span>
  );
}

function linkedSkillCount(agent: HsmCompanyAgentRow, skillBank: { connected_skill_refs: Record<string, string[]> }): number {
  const refs = new Set<string>();
  for (const [slug, agents] of Object.entries(skillBank.connected_skill_refs)) {
    if (agents.includes(agent.name)) refs.add(slug);
  }
  return refs.size;
}

function StatusDot({ status }: { status: string }) {
  const s = (status ?? "").toLowerCase();
  const isActive = s === "active" || s === "idle";
  const isPaused = s === "paused";
  return (
    <span
      className={cn(
        "size-2 shrink-0 rounded-full",
        isActive ? "bg-[#30d158]" : isPaused ? "bg-[#ff9f0a]" : "bg-[#636366]",
      )}
      title={status}
    />
  );
}

function AgentRow({
  agent,
  skillBank,
  onSelect,
  companySlug,
}: {
  agent: HsmCompanyAgentRow;
  skillBank: { connected_skill_refs: Record<string, string[]> };
  onSelect: () => void;
  companySlug: string;
}) {
  const displayName = humanizeAgentName(agent.name);
  const skillCount = linkedSkillCount(agent, skillBank);
  const budget = budgetLabel(agent.budget_monthly_cents);

  return (
    <Link
      href={companyScopedAgentHref(companySlug, agent.id, "tab=workspace")}
      onClick={onSelect}
      className="group flex items-center gap-3 rounded-lg px-3 py-3 transition-colors duration-[130ms] hover:bg-muted/70"
    >
      {/* Avatar */}
      <div className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-muted font-sans text-[13px] font-semibold text-muted-foreground">
        {initials(displayName)}
      </div>

      {/* Body */}
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <p className="truncate font-sans text-[14px] font-medium text-[#ebebf5]">{displayName}</p>
          <StatusDot status={agent.status} />
          <ReputationBadge query={`agent:${agent.name}`} />
        </div>
        <p className="mt-0.5 truncate font-sans text-[12px] text-[#636366]">
          {agent.title || agent.role || "No role set"}
          {skillCount > 0 ? <span className="ml-2 text-[#4a4a4e]">·</span> : null}
          {skillCount > 0 ? <span className="ml-2">{skillCount} skills</span> : null}
          {budget ? <span className="ml-2 text-[#4a4a4e]">·</span> : null}
          {budget ? <span className="ml-2">{budget}</span> : null}
        </p>
      </div>

      {/* Arrow */}
      <ChevronRight className="size-4 shrink-0 text-[#3a3a3c] transition-transform duration-[130ms] group-hover:translate-x-0.5 group-hover:text-[#636366]" />
    </Link>
  );
}

function SkillRow({
  skill,
  selected,
  onSelect,
}: {
  skill: HsmSkillBankEntry;
  selected: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onSelect}
      className={cn(
        "flex w-full items-start gap-3 rounded-xl px-3 py-2.5 text-left transition-colors duration-[130ms]",
        selected ? "bg-muted text-foreground" : "hover:bg-muted/70",
      )}
    >
      <Zap className={cn("mt-0.5 size-3.5 shrink-0", selected ? "text-[#0a84ff]" : "text-[#636366]")} strokeWidth={1.5} />
      <div className="min-w-0 flex-1">
        <p className={cn("font-sans text-[13px] font-medium truncate", selected ? "text-[#ebebf5]" : "text-[#8e8e93]")}>
          {skill.name || skill.slug}
        </p>
        <p className="mt-0.5 line-clamp-1 font-mono text-[11px] text-[#4a4a4e]">/{skill.slug}</p>
      </div>
      {(skill.linked_agent_count ?? 0) > 0 ? (
        <span className="shrink-0 rounded-md bg-muted px-1.5 py-0.5 font-sans text-[11px] text-muted-foreground">
          {skill.linked_agent_count}
        </span>
      ) : null}
    </button>
  );
}

function SkillBankPanel({
  apiBase,
  companyId,
  skillBank,
}: {
  apiBase: string;
  companyId: string;
  skillBank: {
    current_skills: HsmSkillBankEntry[];
    recommended_skills: HsmSkillBankEntry[];
    active_agent_count: number;
  };
}) {
  type SkillTab = "installed" | "recommended";
  const [tab, setTab] = useState<SkillTab>("installed");
  const [selectedSlug, setSelectedSlug] = useState<string | null>(skillBank.current_skills[0]?.slug ?? null);
  const [selectedSkillBody, setSelectedSkillBody] = useState<string | null>(null);

  const listForTab = tab === "installed" ? skillBank.current_skills : skillBank.recommended_skills;
  const selectedSkill =
    skillBank.current_skills.find((s) => s.slug === selectedSlug) ??
    skillBank.recommended_skills.find((s) => s.slug === selectedSlug) ??
    null;

  useEffect(() => {
    let cancelled = false;
    const load = async () => {
      if (!selectedSkill || selectedSkill.body) {
        setSelectedSkillBody(selectedSkill?.body ?? null);
        return;
      }
      try {
        const entry = await fetchSkillBankEntry(apiBase, companyId, selectedSkill.slug);
        if (!cancelled) setSelectedSkillBody(entry.body ?? null);
      } catch {
        if (!cancelled) setSelectedSkillBody(null);
      }
    };
    void load();
    return () => { cancelled = true; };
  }, [apiBase, companyId, selectedSkill]);

  const TABS: { id: SkillTab; label: string; count: number }[] = [
    { id: "installed", label: "Installed", count: skillBank.current_skills.length },
    { id: "recommended", label: "Recommended", count: skillBank.recommended_skills.length },
  ];

  return (
    <div className="rounded-2xl border border-[#2c2c2e] bg-[#1c1c1e]">
      {/* Header */}
      <div className="flex items-center justify-between border-b border-[#2c2c2e] px-5 py-4">
        <div className="flex items-center gap-2.5">
          <Sparkles className="size-4 shrink-0 text-[#0a84ff]" strokeWidth={1.5} />
          <p className="font-sans text-[15px] font-semibold text-[#ebebf5]">Skill bank</p>
          <span className="rounded-md bg-muted px-2 py-0.5 font-sans text-[12px] text-muted-foreground">
            {skillBank.active_agent_count} active agents
          </span>
        </div>
      </div>

      {/* Tab strip */}
      <div className="flex items-center gap-1 border-b border-[#2c2c2e] px-4 py-2">
        {TABS.map((t) => (
          <button
            key={t.id}
            type="button"
            onClick={() => setTab(t.id)}
            className={cn(
              "flex items-center gap-1.5 rounded-lg px-3 py-1.5 font-sans text-[13px] font-medium transition-colors duration-[130ms]",
              tab === t.id ? "bg-muted text-foreground" : "text-muted-foreground hover:bg-muted/70 hover:text-foreground",
            )}
          >
            {t.label}
            <span className={cn(
              "rounded px-1 font-sans text-[11px]",
              tab === t.id ? "text-[#636366]" : "text-[#4a4a4e]",
            )}>
              {t.count}
            </span>
          </button>
        ))}
      </div>

      {/* Content: list + detail */}
      <div className="grid lg:grid-cols-[1fr_1.1fr]">
        {/* Skill list */}
        <div className="max-h-72 overflow-y-auto border-b border-[#2c2c2e] px-2 py-2 lg:border-b-0 lg:border-r">
          {listForTab.length === 0 ? (
            <p className="px-3 py-4 font-sans text-[13px] text-[#4a4a4e]">
              {tab === "installed" ? "No skills installed yet." : "No cross-company recommendations yet."}
            </p>
          ) : (
            listForTab.map((skill) => (
              <SkillRow
                key={skill.slug}
                skill={skill}
                selected={selectedSkill?.slug === skill.slug}
                onSelect={() => setSelectedSlug(skill.slug)}
              />
            ))
          )}
        </div>

        {/* Detail pane */}
        <div className="px-5 py-4">
          {selectedSkill ? (
            <>
              <p className="font-sans text-[15px] font-semibold text-[#ebebf5]">
                {selectedSkill.name || selectedSkill.slug}
              </p>
              <p className="mt-0.5 font-mono text-[11px] text-[#4a4a4e]">/{selectedSkill.slug}</p>
              <p className="mt-3 font-sans text-[13px] leading-relaxed text-[#8e8e93]">
                {selectedSkill.description || "No description yet."}
              </p>
              {selectedSkill.linked_agents?.length ? (
                <div className="mt-4">
                  <p className="mb-1.5 text-[11px] font-semibold uppercase tracking-wide text-[#636366]">Linked agents</p>
                  <div className="flex flex-wrap gap-1.5">
                    {selectedSkill.linked_agents.map((agentName, i) => (
                      <span
                        key={`${agentName}-${i}`}
                        className="rounded-lg border border-[#2c2c2e] px-2 py-0.5 font-sans text-[12px] text-[#8e8e93]"
                      >
                        {agentName}
                      </span>
                    ))}
                  </div>
                </div>
              ) : null}
              {selectedSkillBody ? (
                <div className="mt-4 rounded-xl border border-[#2c2c2e] bg-[#161618] p-3">
                  <p className="mb-2 text-[10px] font-semibold uppercase tracking-wide text-[#636366]">Preview</p>
                  <pre className="max-h-48 overflow-auto whitespace-pre-wrap font-mono text-[11px] leading-relaxed text-[#636366]">
                    {selectedSkillBody}
                  </pre>
                </div>
              ) : null}
            </>
          ) : (
            <p className="font-sans text-[13px] text-[#4a4a4e]">Select a skill to inspect its details.</p>
          )}
        </div>
      </div>
    </div>
  );
}

// ─── Role picker (shown when roster is empty) ─────────────────────────────────

function RolePickerEmptyState({
  apiBase,
  companyId,
}: {
  apiBase: string;
  companyId: string;
}) {
  const router = useRouter();
  const qc = useQueryClient();
  const { data: existingAgents = [] } = useCompanyAgents(apiBase, companyId);

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [hiring, setHiring] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const existingNames = new Set(existingAgents.map((a) => a.name.toLowerCase()));

  function toggle(id: string) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  async function hireSelected() {
    if (!companyId || selected.size === 0) return;
    setHiring(true);
    setErr(null);
    const toHire = AGENT_TEMPLATES.filter((t) => selected.has(t.id) && !existingNames.has(t.name));

    for (const t of toHire) {
      try {
        const r = await fetch(`${apiBase}/api/company/companies/${companyId}/agents`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            name: t.name,
            role: t.role,
            title: t.title,
            capabilities: t.capabilities,
            briefing: t.briefing,
            adapter_type: DEFAULT_AGENT_RUNTIME,
          }),
        });
        const payload = await r.json().catch(() => null);
        const j = isRecordValue(payload) ? payload : null;
        if (!r.ok) throw new Error(isStringValue(j?.error) ? j.error : `${r.status}`);
      } catch (e) {
        setErr(`Failed to hire ${t.name}: ${e instanceof Error ? e.message : String(e)}`);
        setHiring(false);
        return;
      }
    }

    await qc.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
    setHiring(false);
    router.push("/workspace/automations");
  }

  const totalSavings = AGENT_TEMPLATES.filter((t) => selected.has(t.id)).reduce(
    (s, t) => s + t.replacesMonthly - t.pricePerMonth,
    0,
  );

  return (
    <div className="space-y-5 px-1 py-4">
      {/* Heading */}
      <div className="flex items-start gap-3">
        <div className="flex size-9 shrink-0 items-center justify-center rounded-xl bg-white/[0.04]">
          <Users className="size-4.5 text-[#636366]" strokeWidth={1.5} />
        </div>
        <div>
          <p className="font-sans text-[15px] font-semibold text-[#ebebf5]">Build your AI team</p>
          <p className="mt-0.5 font-sans text-[13px] text-[#636366]">
            Pick the roles you need — each agent costs{" "}
            <span className="text-[#ebebf5]">$5/mo</span> and starts working immediately.
          </p>
        </div>
      </div>

      {/* Compact role tiles */}
      <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
        {AGENT_TEMPLATES.map((t) => {
          const hired = existingNames.has(t.name);
          const sel = selected.has(t.id);
          return (
            <button
              key={t.id}
              type="button"
              onClick={() => !hired && toggle(t.id)}
              disabled={hired}
              className={cn(
                "group flex flex-col gap-2.5 rounded-xl border p-3.5 text-left transition-all duration-130",
                hired
                  ? "cursor-default border-[#2c2c2e] bg-white/[0.02] opacity-50"
                  : sel
                    ? "border-[#0a84ff]/50 bg-[#0a84ff]/10 ring-1 ring-[#0a84ff]/20"
                    : "border-[#2c2c2e] bg-[#1c1c1e] hover:border-[#3a3a3c] hover:bg-white/[0.04]",
              )}
            >
              {/* Avatar + name row */}
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2.5">
                  <div
                    className={cn(
                      "flex size-8 shrink-0 items-center justify-center rounded-full text-[13px] font-semibold text-white",
                      t.color,
                    )}
                  >
                    {t.name.charAt(0).toUpperCase()}
                  </div>
                  <div>
                    <p className="font-sans text-[13px] font-semibold capitalize text-[#ebebf5]">{t.name}</p>
                    <p className="font-sans text-[11px] text-[#636366]">{t.title}</p>
                  </div>
                </div>
                {hired ? (
                  <CheckCircle2 className="size-4 shrink-0 text-[#30d158]" />
                ) : sel ? (
                  <span className="flex size-4 shrink-0 items-center justify-center rounded-full bg-[#0a84ff]">
                    <CheckCircle2 className="size-3 text-white" />
                  </span>
                ) : (
                  <span className="size-4 shrink-0 rounded-full border border-[#3a3a3c]" />
                )}
              </div>

              {/* Tagline */}
              <p className="font-sans text-[11px] leading-snug text-[#636366]">{t.tagline}</p>

              {/* Savings chip */}
              <p className="font-sans text-[10px] font-medium text-emerald-400">
                est. {fmtMoney(t.replacesMonthly - t.pricePerMonth)}/mo saved vs. assumed cost
              </p>
            </button>
          );
        })}
      </div>

      {/* Error */}
      {err ? (
        <p className="rounded-xl border border-[#ff453a]/30 bg-[#ff453a]/10 px-4 py-2.5 font-sans text-[13px] text-[#ff453a]">
          {err}
        </p>
      ) : null}

      {/* CTA row */}
      <div className="flex items-center gap-3">
        <button
          type="button"
          disabled={selected.size === 0 || hiring}
          onClick={hireSelected}
          className={cn(
            "inline-flex items-center gap-2 rounded-xl px-4 py-2.5 font-sans text-[13px] font-semibold transition-all duration-130",
            selected.size === 0
              ? "cursor-default bg-white/[0.04] text-[#636366]"
              : "bg-[#0a84ff] text-white hover:bg-[#0a84ff]/90 active:scale-[0.98]",
          )}
        >
          {hiring ? (
            <>
              <Loader2 className="size-3.5 animate-spin" />
              Hiring…
            </>
          ) : (
            <>
              Hire {selected.size > 0 ? `${selected.size} agent${selected.size !== 1 ? "s" : ""}` : "agents"}
              {totalSavings > 0 && !hiring ? (
                <span className="ml-0.5 text-[11px] font-normal opacity-80">
                  · est. {fmtMoney(totalSavings)}/mo saved vs. assumed cost
                </span>
              ) : null}
              <ChevronRight className="size-3.5" />
            </>
          )}
        </button>
        <Link
          href="/workspace/hire"
          className="font-sans text-[12px] text-[#636366] underline underline-offset-2 hover:text-[#8e8e93]"
        >
          Browse all roles
        </Link>
      </div>
    </div>
  );
}

export default function WorkspaceAgentsPage() {
  const { apiBase, companyId, companies, setPropertiesSelection } = useWorkspace();
  const { data: agents = [], isLoading, error } = useCompanyAgents(apiBase, companyId);
  const { data: skillBank, isLoading: skillBankLoading, isError: skillBankError } = useSkillBank(apiBase, companyId);
  const [statusFilter, setStatusFilter] = useState<"all" | "active" | "paused">("all");

  const rows = useMemo(
    () =>
      agents
        .filter((agent) => agent.status !== "terminated")
        .filter((agent) => (statusFilter === "all" ? true : agent.status === statusFilter)),
    [agents, statusFilter],
  );

  const counts = useMemo(
    () => ({
      all: agents.filter((a) => a.status !== "terminated").length,
      active: agents.filter((a) => a.status === "active" || a.status === "idle").length,
      paused: agents.filter((a) => a.status === "paused").length,
    }),
    [agents],
  );

  if (!companyId) {
    return <p className="font-sans text-[14px] text-[#636366]">Select a company in the header.</p>;
  }

  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  if (!companySlug) {
    return <p className="font-sans text-[14px] text-[#636366]">Company scope is unavailable; agent links are paused.</p>;
  }

  if (error) {
    return (
      <div className="rounded-xl border border-[#ff453a]/30 bg-[#ff453a]/10 p-4 font-sans text-[13px] text-[#ff453a]">
        {error instanceof Error ? error.message : String(error)}
      </div>
    );
  }

  return (
    <div className="space-y-8">
      {/* Page header */}
      <div className="border-b border-border pb-5">
        <p className="pc-page-eyebrow">Team</p>
        <h1 className="pc-page-title">Agents</h1>
        <p className="pc-page-desc">
          See who is active, what they know, and where to open their workspace.
        </p>
      </div>

      {/* Skill bank — only show when loaded and has content */}
      {skillBankLoading ? null : skillBankError || !skillBank ? null : (skillBank.current_skills.length > 0 || skillBank.recommended_skills.length > 0) ? (
        <SkillBankPanel apiBase={apiBase} companyId={companyId} skillBank={skillBank} />
      ) : null}

      {/* Roster */}
      <div>
        <div className="mb-4 flex items-center justify-between">
          <h2 className="font-sans text-[17px] font-semibold text-[#ebebf5]">Roster</h2>
          {/* Filter pills */}
          <div className="flex items-center gap-1">
            {(["all", "active", "paused"] as const).map((f) => (
              <button
                key={f}
                type="button"
                onClick={() => setStatusFilter(f)}
                className={cn(
                  "flex items-center gap-1.5 rounded-lg px-3 py-1.5 font-sans text-[13px] font-medium transition-colors duration-[130ms]",
                  statusFilter === f
                    ? "bg-muted text-foreground"
                    : "text-muted-foreground hover:bg-muted/70 hover:text-foreground",
                )}
              >
                {f === "all" ? "All" : f === "active" ? "Active" : "Paused"}
                <span className={cn("font-sans text-[11px]", statusFilter === f ? "text-[#636366]" : "text-[#4a4a4e]")}>
                  {counts[f]}
                </span>
              </button>
            ))}
          </div>
        </div>

        <div className="rounded-2xl border border-[#2c2c2e] bg-[#1c1c1e]">
          {isLoading ? (
            <div className="space-y-px px-2 py-2">
              {Array.from({ length: 4 }).map((_, i) => (
                <div key={i} className="flex items-center gap-3 rounded-xl px-3 py-3">
                  <div className="size-9 animate-pulse rounded-xl bg-white/[0.04]" />
                  <div className="flex-1 space-y-1.5">
                    <div className="h-3 w-32 animate-pulse rounded bg-white/[0.04]" />
                    <div className="h-2.5 w-48 animate-pulse rounded bg-white/[0.04]" />
                  </div>
                </div>
              ))}
            </div>
          ) : rows.length === 0 ? (
            statusFilter !== "all" ? (
              <div className="flex flex-col items-center gap-2 px-6 py-10 text-center">
                <Bot className="size-8 text-[#3a3a3c]" strokeWidth={1} />
                <p className="font-sans text-[14px] text-[#636366]">No {statusFilter} agents.</p>
              </div>
            ) : (
              <RolePickerEmptyState apiBase={apiBase} companyId={companyId} />
            )
          ) : (
            <div className="px-2 py-2">
              {rows.map((agent, i) => (
                <div key={agent.id}>
                  {i > 0 ? <div className="mx-3 h-px bg-[#2c2c2e]" /> : null}
                  <AgentRow
                    agent={agent}
                    skillBank={skillBank ?? { current_skills: [], recommended_skills: [], connected_skill_refs: {}, active_agent_count: 0 }}
                    onSelect={() => setPropertiesSelection({ kind: "agent", id: agent.id, name: agent.name })}
                    companySlug={companySlug}
                  />
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

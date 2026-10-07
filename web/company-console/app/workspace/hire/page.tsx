"use client";

import { Suspense, useEffect, useRef, useState } from "react";
import { useRouter, useSearchParams } from "next/navigation";
import { CheckCircle2, ChevronRight, Loader2, Users } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyAgents } from "@/app/lib/hsm-queries";
import { useQueryClient } from "@tanstack/react-query";
import { cn } from "@/app/lib/utils";
import { AGENT_TEMPLATES, DEFAULT_AGENT_RUNTIME, fmtMoney } from "@/app/lib/agent-templates";
import type { AgentTemplate } from "@/app/lib/agent-templates";

const TEMPLATES = AGENT_TEMPLATES;
const fmt = fmtMoney;

type IndustryPackRosterEntry = {
  template_id: string;
  title?: string;
  workflow?: string;
  purpose?: string;
};

type IndustryPack = {
  id: string;
  label?: string;
  starter_roster?: IndustryPackRosterEntry[];
};

// ─── Role card ────────────────────────────────────────────────────────────────

function RoleCard({
  template,
  selected,
  onToggle,
  alreadyHired,
}: {
  template: AgentTemplate;
  selected: boolean;
  onToggle: () => void;
  alreadyHired: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onToggle}
      disabled={alreadyHired}
      className={cn(
        "group relative flex w-full flex-col gap-4 rounded-2xl border p-5 text-left transition-all duration-150",
        alreadyHired
          ? "cursor-default border-admin-border bg-muted/30 opacity-60"
          : selected
            ? "border-foreground bg-card shadow-md ring-1 ring-foreground/10"
            : "border-admin-border bg-card hover:border-foreground/30 hover:shadow-sm",
      )}
    >
      {/* Header row */}
      <div className="flex items-start justify-between gap-3">
        <div className="flex items-center gap-3">
          <div
            className={cn(
              "flex size-10 shrink-0 items-center justify-center rounded-full text-sm font-semibold text-white",
              template.color,
            )}
          >
            {template.name.charAt(0).toUpperCase()}
          </div>
          <div>
            <p className="text-[15px] font-semibold capitalize text-foreground">{template.name}</p>
            <p className="text-xs font-medium text-muted-foreground">{template.title}</p>
          </div>
        </div>

        {alreadyHired ? (
          <span className="inline-flex items-center gap-1 rounded-full border border-emerald-500/30 bg-emerald-500/10 px-2 py-0.5 text-[10px] font-medium text-emerald-600 dark:text-emerald-400">
            <CheckCircle2 className="size-3" />
            On team
          </span>
        ) : selected ? (
          <span className="inline-flex size-5 shrink-0 items-center justify-center rounded-full bg-foreground text-background">
            <CheckCircle2 className="size-3.5" />
          </span>
        ) : (
          <span className="inline-flex size-5 shrink-0 items-center justify-center rounded-full border border-admin-border" />
        )}
      </div>

      {/* Tagline */}
      <p className="text-sm text-muted-foreground">{template.tagline}</p>

      {/* Does bullets */}
      <ul className="space-y-1">
        {template.does.map((item) => (
          <li key={item} className="flex items-start gap-1.5 text-[12px] text-muted-foreground">
            <span className="mt-[3px] shrink-0 size-1 rounded-full bg-muted-foreground/50" />
            {item}
          </li>
        ))}
      </ul>

      {/* Cost comparison */}
      <div className="mt-auto flex items-end justify-between gap-2 border-t border-admin-border pt-3">
        <div>
          <p className="text-[10px] uppercase tracking-wider text-muted-foreground">Replaces</p>
          <p className="text-xs font-medium text-foreground">{template.replaces}</p>
        </div>
        <div className="text-right">
          <p className="text-[10px] uppercase tracking-wider text-muted-foreground">Est. savings</p>
          <p className="text-xs font-semibold text-emerald-600 dark:text-emerald-400">
            {fmt(template.replacesMonthly - template.pricePerMonth)}/mo
          </p>
        </div>
      </div>
    </button>
  );
}

// ─── Cost banner ──────────────────────────────────────────────────────────────

function CostBanner({
  selected,
  templates,
}: {
  selected: Set<string>;
  templates: AgentTemplate[];
}) {
  const picked = templates.filter((t) => selected.has(t.id));
  const teamCost = picked.length * 5;
  const payrollReplaced = picked.reduce((s, t) => s + t.replacesMonthly, 0);
  const savings = payrollReplaced - teamCost;

  if (picked.length === 0) return null;

  return (
    <div className="sticky top-4 z-10 rounded-2xl border border-foreground/10 bg-background/95 px-5 py-4 shadow-lg backdrop-blur-sm">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="flex flex-wrap items-center gap-6">
          <div>
            <p className="text-[10px] uppercase tracking-wider text-muted-foreground">Team cost</p>
            <p className="text-xl font-semibold tabular-nums text-foreground">
              {fmt(teamCost)}
              <span className="text-sm font-normal text-muted-foreground">/mo</span>
            </p>
          </div>
          <div className="h-8 w-px bg-border" />
          <div>
            <p className="text-[10px] uppercase tracking-wider text-muted-foreground">Payroll replaced</p>
            <p className="text-xl font-semibold tabular-nums text-muted-foreground line-through">
              {fmt(payrollReplaced)}
              <span className="text-sm font-normal">/mo</span>
            </p>
          </div>
          <div className="h-8 w-px bg-border" />
          <div>
            <p className="text-[10px] uppercase tracking-wider text-muted-foreground">Est. savings (assumed cost)</p>
            <p className="text-xl font-semibold tabular-nums text-emerald-600 dark:text-emerald-400">
              {fmt(savings)}
              <span className="text-sm font-normal">/mo</span>
            </p>
          </div>
        </div>
        <p className="text-xs text-muted-foreground">
          {picked.length} agent{picked.length !== 1 ? "s" : ""} selected
        </p>
      </div>
    </div>
  );
}

// ─── Page ─────────────────────────────────────────────────────────────────────

function WorkspaceHireContent() {
  const { apiBase, companyId } = useWorkspace();
  const router = useRouter();
  const qc = useQueryClient();
  const searchParams = useSearchParams();
  const packId = searchParams.get("pack")?.trim() || undefined;
  const { data: existingAgents = [] } = useCompanyAgents(apiBase, companyId);

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [hiring, setHiring] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hired, setHired] = useState<string[]>([]);
  const [pack, setPack] = useState<IndustryPack | null>(null);
  const packPreselected = useRef(false);

  const existingNames = new Set(existingAgents.map((a) => a.name.toLowerCase()));

  useEffect(() => {
    if (!packId) return;
    let cancelled = false;
    void (async () => {
      try {
        const r = await fetch(`${apiBase}/api/company/passports/industry-packs`);
        if (!r.ok) return;
        // SAFETY: server-authored pack manifest; only the fields typed here are read.
        const body = (await r.json()) as { packs?: IndustryPack[] };
        const match = body.packs?.find((p) => p.id === packId) ?? null;
        if (!cancelled) setPack(match);
      } catch {
        // Pack preselection is a convenience; the grid works without it.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [apiBase, packId]);

  useEffect(() => {
    if (!pack?.starter_roster?.length || packPreselected.current) return;
    const rosterIds = pack.starter_roster
      .map((entry) => entry.template_id)
      .filter((id) => {
        const template = TEMPLATES.find((t) => t.id === id);
        return template !== undefined && !existingNames.has(template.name);
      });
    if (rosterIds.length === 0) return;
    packPreselected.current = true;
    setSelected((prev) => (prev.size > 0 ? prev : new Set(rosterIds)));
    // existingNames is derived per render; the ref guard makes this effect one-shot.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pack, existingAgents]);

  function toggle(id: string) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  function selectAll() {
    const hireable = TEMPLATES.filter((t) => !existingNames.has(t.name)).map((t) => t.id);
    setSelected(new Set(hireable));
  }

  /** True when the current selection is exactly the pack's not-yet-hired roster,
   *  so the atomic server-side hire-pack verb can take the whole batch. */
  function selectionIsPackRoster(): boolean {
    if (!pack?.starter_roster?.length) return false;
    const hireableRoster = new Set(
      pack.starter_roster
        .map((entry) => entry.template_id)
        .filter((id) => {
          const template = TEMPLATES.find((t) => t.id === id);
          return template !== undefined && !existingNames.has(template.name);
        }),
    );
    if (hireableRoster.size === 0 || hireableRoster.size !== selected.size) return false;
    return [...selected].every((id) => hireableRoster.has(id));
  }

  async function hireSelected() {
    if (!companyId || selected.size === 0) return;
    setHiring(true);
    setError(null);

    if (pack && selectionIsPackRoster()) {
      try {
        const r = await fetch(`${apiBase}/api/company/companies/${companyId}/hire-pack`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ pack_id: pack.id }),
        });
        // SAFETY: this endpoint's envelope is owned by the hire-pack route; only these fields are read.
        const j = (await r.json().catch(() => ({}))) as {
          error?: string;
          hired?: Array<{ name: string }>;
        };
        if (!r.ok) throw new Error(j.error ?? `${r.status}`);
        const names = (j.hired ?? []).map((a) => a.name);
        setHired((prev) => [...prev, ...names]);
        setSelected(new Set());
        await qc.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
        setHiring(false);
        if (names.length > 0) router.push("/workspace/agents");
        return;
      } catch (e) {
        setError(
          `Failed to hire the ${pack.label ?? pack.id} starter team: ${e instanceof Error ? e.message : String(e)}`,
        );
        setHiring(false);
        return;
      }
    }

    const toHire = TEMPLATES.filter((t) => selected.has(t.id) && !existingNames.has(t.name));
    const results: string[] = [];
    let failed = false;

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
        // SAFETY: this endpoint's error envelope is owned by the hire route and only reads its optional string error.
        const j = (await r.json().catch(() => ({}))) as { error?: string };
        if (!r.ok) throw new Error(j.error ?? `${r.status}`);
        results.push(t.name);
      } catch (e) {
        failed = true;
        setError(`Failed to hire ${t.name}: ${e instanceof Error ? e.message : String(e)}`);
        break;
      }
    }

    setHired((prev) => [...prev, ...results]);
    setSelected(new Set());
    await qc.invalidateQueries({ queryKey: ["hsm", "agents", apiBase, companyId] });
    setHiring(false);

    if (results.length > 0 && !failed) {
      router.push("/workspace/agents");
    }
  }

  if (!companyId) {
    return (
      <div className="flex h-64 items-center justify-center text-sm text-muted-foreground">
        Select a company to hire agents.
      </div>
    );
  }

  const hireableCount = TEMPLATES.filter((t) => !existingNames.has(t.name)).length;

  return (
    <div className="space-y-8">
      {/* Page header */}
      <div className="space-y-2">
        <p className="pc-page-eyebrow">Build your AI department</p>
        <h1 className="pc-page-title">Hire your team</h1>
        <p className="pc-page-desc">
          Each agent costs{" "}
          <span className="font-semibold text-foreground">$5/mo</span> and is meant to replace work
          we assume costs{" "}
          <span className="font-semibold text-foreground">$2,000–$6,000/mo</span> in payroll or
          contractors. Pick the roles you need, hire in one click, and assign tasks immediately.
        </p>
      </div>

      {/* Industry pack starter team */}
      {pack?.starter_roster?.length ? (
        <div className="flex flex-wrap items-center gap-2 rounded-2xl border border-primary/25 bg-primary/[0.05] px-5 py-4">
          <Users className="size-4 shrink-0 text-primary" />
          <p className="text-sm text-foreground">
            Starter team for <span className="font-semibold">{pack.label ?? pack.id}</span> preselected —{" "}
            {pack.starter_roster.map((entry) => entry.title ?? entry.template_id).join(", ")}. Adjust
            the selection, then hire in one click.
          </p>
        </div>
      ) : null}

      {/* Cost comparison strip */}
      <div className="flex flex-wrap items-center gap-3 rounded-2xl border border-admin-border bg-muted/30 px-5 py-4">
        <div className="flex items-baseline gap-1.5">
          <span className="text-2xl font-bold text-foreground">$5</span>
          <span className="text-sm text-muted-foreground">/ agent / month</span>
        </div>
        <span className="text-muted-foreground">vs</span>
        <div className="flex items-baseline gap-1.5">
          <span className="text-2xl font-bold text-muted-foreground line-through">$50+</span>
          <span className="text-sm text-muted-foreground">/ hr for a human</span>
        </div>
        <div className="ml-auto flex items-center gap-2">
          {hireableCount > 0 ? (
            <Button type="button" variant="outline" size="sm" onClick={selectAll}>
              Select all {hireableCount}
            </Button>
          ) : null}
        </div>
      </div>

      {/* Sticky cost banner */}
      <CostBanner selected={selected} templates={TEMPLATES} />

      {/* Error */}
      {error ? (
        <div className="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {error}
        </div>
      ) : null}

      {/* Success toast */}
      {hired.length > 0 ? (
        <div className="flex items-center gap-2 rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-4 py-3 text-sm text-emerald-700 dark:text-emerald-300">
          <CheckCircle2 className="size-4 shrink-0" />
          Hired: {hired.join(", ")}. Now{" "}
          <button
            type="button"
            className="underline underline-offset-2 hover:no-underline"
            onClick={() => router.push("/workspace/automations")}
          >
            assign tasks
          </button>
          .
        </div>
      ) : null}

      {/* Role grid */}
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4">
        {TEMPLATES.map((template) => (
          <RoleCard
            key={template.id}
            template={template}
            selected={selected.has(template.id)}
            onToggle={() => toggle(template.id)}
            alreadyHired={existingNames.has(template.name)}
          />
        ))}
      </div>

      {/* Hire CTA — sticky bottom bar when something is selected */}
      {selected.size > 0 ? (
        <div className="sticky bottom-6 flex justify-center">
          <div className="flex items-center gap-3 rounded-2xl border border-foreground/10 bg-background/95 px-6 py-4 shadow-xl backdrop-blur-sm">
            <div className="flex items-center gap-2 text-sm text-muted-foreground">
              <Users className="size-4" />
              {selected.size} agent{selected.size !== 1 ? "s" : ""} selected
            </div>
            <Button
              type="button"
              size="default"
              disabled={hiring}
              onClick={() => void hireSelected()}
              className="gap-2"
            >
              {hiring ? (
                <>
                  <Loader2 className="size-4 animate-spin" />
                  Hiring…
                </>
              ) : (
                <>
                  Hire {selected.size === 1 ? TEMPLATES.find((t) => selected.has(t.id))?.name : `${selected.size} agents`}
                  <ChevronRight className="size-4" />
                </>
              )}
            </Button>
          </div>
        </div>
      ) : null}
    </div>
  );
}

export default function WorkspaceHirePage() {
  return (
    <Suspense
      fallback={
        <div className="flex h-64 items-center justify-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" />
          Loading hiring options…
        </div>
      }
    >
      <WorkspaceHireContent />
    </Suspense>
  );
}

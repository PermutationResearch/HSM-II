"use client";

import { useState } from "react";
import { useRouter } from "next/navigation";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  BarChart2,
  BookOpen,
  CheckCircle2,
  ChevronRight,
  Code2,
  GitPullRequest,
  Loader2,
  Package,
  Radio,
  TrendingUp,
  type LucideIcon,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { cn } from "@/app/lib/utils";

// ─── Automation catalogue ─────────────────────────────────────────────────────

type AutomationCategory =
  | "status_reports"
  | "release_prep"
  | "incidents_triage"
  | "code_quality"
  | "repo_maintenance"
  | "growth";

type Automation = {
  id: string;
  category: AutomationCategory;
  title: string;
  description: string;
  /** Full task specification sent as the agent's assignment. */
  prompt: string;
  /** Default owner persona. */
  persona: string;
  icon: LucideIcon;
};

const AUTOMATIONS: Automation[] = [
  // ── Status reports ──────────────────────────────────────────────────────────
  {
    id: "standup_summary",
    category: "status_reports",
    title: "Standup summary",
    description: "Summarize yesterday's git activity for the morning standup.",
    prompt:
      "Summarize yesterday's git activity for standup. Include: commits by author, branches changed, PRs opened or merged, and any CI failures. Keep it under one page.",
    persona: "cto",
    icon: Radio,
  },
  {
    id: "weekly_update",
    category: "status_reports",
    title: "Weekly engineering update",
    description: "Synthesize this week's PRs, rollouts, incidents, and reviews into a weekly update.",
    prompt:
      "Synthesize this week's PRs, rollouts, incidents, and reviews into a weekly engineering update. Group by theme, call out any open risks, and list the top 3 wins. Use bullet points.",
    persona: "cto",
    icon: Radio,
  },
  {
    id: "pr_summary_by_teammate",
    category: "status_reports",
    title: "PR summary by teammate",
    description: "Summarize last week's PRs by teammate and theme; highlight risks.",
    prompt:
      "Summarize last week's merged and open PRs grouped by teammate and theme. For each PR note the scope, current state (merged, open, draft), and any identified risk or blocking dependency. Flag anything that looks stale or risky.",
    persona: "cto",
    icon: GitPullRequest,
  },

  // ── Release prep ────────────────────────────────────────────────────────────
  {
    id: "release_notes",
    category: "release_prep",
    title: "Draft release notes",
    description: "Draft weekly release notes from merged PRs, with links where available.",
    prompt:
      "Draft weekly release notes from all PRs merged to main this week. For each change: one-line user-facing summary, PR link if available, and category (feature, fix, improvement, deprecation). Sort by impact.",
    persona: "cto",
    icon: BookOpen,
  },
  {
    id: "pre_tag_checklist",
    category: "release_prep",
    title: "Pre-tag verification",
    description: "Before tagging, verify changelog, migrations, feature flags, and tests.",
    prompt:
      "Before tagging the next release: verify the CHANGELOG is up to date, check for any pending database migrations that aren't marked as applied, list feature flags that need to be flipped, and confirm the full test suite is passing on main. Report any blockers.",
    persona: "cto",
    icon: CheckCircle2,
  },
  {
    id: "changelog_update",
    category: "release_prep",
    title: "Update changelog",
    description: "Update the changelog with this week's highlights and key PR links.",
    prompt:
      "Update CHANGELOG.md with this week's highlights. Pull the most significant merged PRs, group them under the correct version heading (feature / fix / chore), add PR links, and open a draft PR with just the changelog change.",
    persona: "cto",
    icon: BookOpen,
  },

  // ── Incidents & triage ──────────────────────────────────────────────────────
  {
    id: "ci_failures_summary",
    category: "incidents_triage",
    title: "CI failure digest",
    description: "Summarize CI failures and flaky tests from the last CI window; suggest top fixes.",
    prompt:
      "Summarize CI failures and flaky tests from the last CI run window. Group failures by likely root cause, identify the top 3 most impactful fixes, and suggest the smallest code or config change that would resolve each. Include links to failing jobs if accessible.",
    persona: "cto",
    icon: AlertCircle,
  },
  {
    id: "ci_root_cause",
    category: "incidents_triage",
    title: "CI root-cause grouping",
    description: "Check CI failures; group by likely root cause and suggest minimal fixes.",
    prompt:
      "Check the latest CI failures. Group them by likely root cause (flaky test, dependency change, env issue, regression). For each group, suggest the minimal change needed to fix or stabilise it. Prioritise by blast radius.",
    persona: "cto",
    icon: AlertCircle,
  },
  {
    id: "issue_triage",
    category: "incidents_triage",
    title: "Triage new issues",
    description: "Triage new issues; suggest owner, priority, and labels.",
    prompt:
      "Review all issues created in the last 48 hours. For each: suggest an owner persona, a priority (critical / high / medium / low), and up to 3 relevant labels. Note any issues that look like duplicates or that need more information before triaging.",
    persona: "cto",
    icon: AlertCircle,
  },

  // ── Code quality ────────────────────────────────────────────────────────────
  {
    id: "bug_scan",
    category: "code_quality",
    title: "Bug scan recent commits",
    description: "Scan recent commits (last 24 h) for likely bugs and propose minimal fixes.",
    prompt:
      "Scan commits from the last 24 hours for likely bugs: off-by-one errors, missing error handling, unguarded null paths, race conditions, and incorrect assumptions. For each finding: file + line, severity, and a minimal suggested fix. Keep explanations concise.",
    persona: "cto",
    icon: Code2,
  },
  {
    id: "test_coverage_gaps",
    category: "code_quality",
    title: "Test coverage gaps",
    description: "Identify untested paths from recent changes; add focused tests.",
    prompt:
      "Identify code paths changed in the last week that have no test coverage. For each gap: describe the untested path, explain why it matters, and write a focused unit or integration test. Use the existing test framework and conventions. Open draft PRs for the tests using $yeet if available.",
    persona: "cto",
    icon: Code2,
  },
  {
    id: "benchmark_regressions",
    category: "code_quality",
    title: "Benchmark regression check",
    description: "Compare recent changes to benchmarks or traces and flag regressions early.",
    prompt:
      "Compare recent code changes to available benchmarks or performance traces. Identify any functions or endpoints where throughput, latency, or memory usage has regressed. For each regression: size of change, likely cause, and recommended investigation step.",
    persona: "cto",
    icon: BarChart2,
  },

  // ── Repo maintenance ────────────────────────────────────────────────────────
  {
    id: "dependency_drift",
    category: "repo_maintenance",
    title: "Dependency & SDK drift",
    description: "Detect dependency and SDK drift and propose a minimal alignment plan.",
    prompt:
      "Detect dependency and SDK drift across the repo: identify packages that are significantly behind their latest stable version, note any breaking changes in skipped versions, and propose a minimal upgrade plan ordered by risk and impact. Focus on security patches first.",
    persona: "cto",
    icon: Package,
  },
  {
    id: "dep_upgrades",
    category: "repo_maintenance",
    title: "Safe dependency upgrades",
    description: "Scan outdated dependencies; propose safe upgrades with minimal changes.",
    prompt:
      "Scan all package manifests for outdated dependencies. Propose safe patch and minor upgrades that are unlikely to introduce breaking changes. For each: current version, target version, and confidence level. Group by language / ecosystem.",
    persona: "cto",
    icon: Package,
  },
  {
    id: "update_agents_md",
    category: "repo_maintenance",
    title: "Update AGENTS.md",
    description: "Update AGENTS.md with newly discovered workflows and commands.",
    prompt:
      "Review recent commits, PRs, and scripts to identify new workflows, CLI commands, or developer patterns that aren't documented in AGENTS.md. Add concise entries for each discovery. Open a draft PR with only AGENTS.md changes.",
    persona: "cto",
    icon: BookOpen,
  },

  // ── Growth & exploration ────────────────────────────────────────────────────
  {
    id: "skill_suggestions",
    category: "growth",
    title: "Skill deepening suggestions",
    description: "From recent PRs and reviews, suggest next skills to deepen.",
    prompt:
      "Analyse recent PRs and code review threads to identify recurring knowledge gaps or areas where the team spent the most time. Suggest the top 3 skills or topics to deepen next, with a short rationale and a concrete first step for each (article, kata, RFC, or spike task).",
    persona: "cto",
    icon: TrendingUp,
  },
  {
    id: "perf_regression_audit",
    category: "growth",
    title: "Performance regression audit",
    description: "Audit performance regressions and propose highest-leverage fixes.",
    prompt:
      "Audit the codebase and recent change history for performance regressions. Use profiling data, traces, or static analysis to identify the highest-leverage optimisation opportunities. For each: estimated impact, implementation effort, and a recommended approach.",
    persona: "cto",
    icon: BarChart2,
  },
];

const CATEGORY_META: Record<
  AutomationCategory,
  { label: string; description: string; icon: LucideIcon; color: string }
> = {
  status_reports: {
    label: "Status reports",
    description: "Standup summaries, weekly updates, and PR digests.",
    icon: Radio,
    color: "text-blue-600 dark:text-blue-400",
  },
  release_prep: {
    label: "Release prep",
    description: "Release notes, changelog, and pre-tag verification.",
    icon: BookOpen,
    color: "text-violet-600 dark:text-violet-400",
  },
  incidents_triage: {
    label: "Incidents & triage",
    description: "CI failures, flaky tests, and incoming issue triage.",
    icon: AlertCircle,
    color: "text-amber-600 dark:text-amber-400",
  },
  code_quality: {
    label: "Code quality",
    description: "Bug scans, test coverage gaps, and regression checks.",
    icon: Code2,
    color: "text-emerald-600 dark:text-emerald-400",
  },
  repo_maintenance: {
    label: "Repo maintenance",
    description: "Dependency drift, safe upgrades, and docs upkeep.",
    icon: Package,
    color: "text-orange-600 dark:text-orange-400",
  },
  growth: {
    label: "Growth & exploration",
    description: "Skill gaps from reviews and performance opportunity audits.",
    icon: TrendingUp,
    color: "text-sky-600 dark:text-sky-400",
  },
};

const CATEGORY_ORDER: AutomationCategory[] = [
  "status_reports",
  "release_prep",
  "incidents_triage",
  "code_quality",
  "repo_maintenance",
  "growth",
];

// ─── Card ─────────────────────────────────────────────────────────────────────

function AutomationCard({
  automation,
  onRun,
  running,
}: {
  automation: Automation;
  onRun: (a: Automation) => void;
  running: boolean;
}) {
  const meta = CATEGORY_META[automation.category];
  const Icon = automation.icon;

  return (
    <div className="pc-panel group flex flex-col gap-3 p-4 transition-shadow hover:shadow-sm">
      <div className="flex items-start gap-3">
        <div className="mt-0.5 shrink-0 rounded-lg border border-admin-border bg-muted/40 p-1.5">
          <Icon className={cn("size-4", meta.color)} strokeWidth={1.7} />
        </div>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium leading-snug text-foreground">{automation.title}</p>
          <p className="mt-0.5 text-xs text-muted-foreground">{automation.description}</p>
        </div>
      </div>
      <Button
        type="button"
        size="sm"
        variant="outline"
        className="ml-auto h-7 gap-1.5 text-xs"
        disabled={running}
        onClick={() => onRun(automation)}
      >
        {running ? (
          <>
            <Loader2 className="size-3.5 animate-spin" />
            Creating…
          </>
        ) : (
          <>
            Run
            <ChevronRight className="size-3.5" />
          </>
        )}
      </Button>
    </div>
  );
}

// ─── Main panel ───────────────────────────────────────────────────────────────

export function AutomationSuggestionsPanel() {
  const { apiBase, companyId, companies } = useWorkspace();
  const router = useRouter();
  const qc = useQueryClient();

  const company = companies.find((c) => c.id === companyId);
  const defaultPersona = "cto";

  const [runningId, setRunningId] = useState<string | null>(null);
  const [lastError, setLastError] = useState<string | null>(null);

  const createTask = useMutation({
    mutationFn: async (automation: Automation) => {
      if (!companyId) throw new Error("No company selected.");
      const persona = automation.persona || defaultPersona;
      const r = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/tasks`),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            title: automation.title,
            specification: automation.prompt,
            owner_persona: persona,
            priority: 6,
          }),
        },
      );
      const j = (await r.json().catch(() => ({}))) as { error?: string; id?: string; task?: { id: string } };
      if (!r.ok) throw new Error(j.error ?? `${r.status}`);
      return j;
    },
    onSuccess: (data, automation) => {
      setRunningId(null);
      setLastError(null);
      void qc.invalidateQueries({ queryKey: ["hsm", "tasks", apiBase, companyId] });
      const taskId = (data as { id?: string; task?: { id: string } }).id
        ?? (data as { id?: string; task?: { id: string } }).task?.id;
      if (taskId) {
        router.push(`/workspace/issues?ids=${taskId}`);
      } else {
        router.push("/workspace/issues");
      }
    },
    onError: (err, automation) => {
      setRunningId(null);
      setLastError(err instanceof Error ? err.message : String(err));
    },
  });

  function handleRun(automation: Automation) {
    if (!companyId) {
      setLastError("Select a company first.");
      return;
    }
    setRunningId(automation.id);
    setLastError(null);
    createTask.mutate(automation);
  }

  if (!companyId) {
    return (
      <div className="flex h-40 items-center justify-center text-sm text-muted-foreground">
        Select a company to run automations.
      </div>
    );
  }

  return (
    <div className="space-y-8">
      {lastError ? (
        <div className="rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {lastError}
        </div>
      ) : null}

      {CATEGORY_ORDER.map((cat) => {
        const meta = CATEGORY_META[cat];
        const CategoryIcon = meta.icon;
        const items = AUTOMATIONS.filter((a) => a.category === cat);

        return (
          <section key={cat} className="space-y-3">
            <div className="flex items-center gap-2.5">
              <CategoryIcon className={cn("size-4 shrink-0", meta.color)} strokeWidth={1.7} />
              <div>
                <p className="text-sm font-semibold text-foreground">{meta.label}</p>
                <p className="text-xs text-muted-foreground">{meta.description}</p>
              </div>
            </div>
            <div className="grid gap-2.5 sm:grid-cols-2 xl:grid-cols-3">
              {items.map((automation) => (
                <AutomationCard
                  key={automation.id}
                  automation={automation}
                  onRun={handleRun}
                  running={runningId === automation.id}
                />
              ))}
            </div>
          </section>
        );
      })}
    </div>
  );
}

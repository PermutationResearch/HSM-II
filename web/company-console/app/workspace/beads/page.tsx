"use client";

import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  GitBranch,
  ListChecks,
  Loader2,
  Network,
  RefreshCw,
  Sparkles,
} from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/app/components/ui/card";
import { ScrollArea } from "@/app/components/ui/scroll-area";
import { Skeleton } from "@/app/components/ui/skeleton";
import { cn } from "@/app/lib/utils";

type JsonCommandResult = {
  ok: boolean;
  command: string;
  duration_ms: number;
  status?: number | null;
  data?: unknown;
  error?: string;
  stderr?: string;
  raw?: string;
};

type BeadsViewerSnapshot = {
  schema: string;
  generated_at: string;
  cwd: string;
  commands: {
    ready: JsonCommandResult;
    next: JsonCommandResult;
    triage: JsonCommandResult;
    graph: JsonCommandResult;
    metrics: JsonCommandResult;
  };
  reputation?: Record<string, ReputationSnapshot>;
  reputation_routing?: {
    approval: string[];
    review: string[];
    ready: string[];
  };
};

type ReputationSnapshot = {
  query: string;
  available: boolean;
  score: number | null;
  verdict: string;
  route: "ready" | "review" | "approval";
  reasons?: string[];
  error?: string;
};

type BeadRow = {
  id?: string;
  title?: string;
  status?: string;
  priority?: number;
  issue_type?: string;
  labels?: string[];
  score?: number;
  reasons?: string[];
  action?: string;
  reputation?: ReputationSnapshot;
};

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function asString(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value : undefined;
}

function asNumber(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

function toBeadRow(value: unknown): BeadRow {
  const row = asRecord(value) ?? {};
  return {
    id: asString(row.id),
    title: asString(row.title),
    status: asString(row.status),
    priority: asNumber(row.priority),
    issue_type: asString(row.issue_type ?? row.type),
    labels: asArray(row.labels).filter((label): label is string => typeof label === "string"),
    score: asNumber(row.score),
    reasons: asArray(row.reasons).filter((reason): reason is string => typeof reason === "string"),
    action: asString(row.action),
  };
}

function commandHealth(command: JsonCommandResult): "ready" | "blocked" {
  return command.ok ? "ready" : "blocked";
}

function scoreLabel(score?: number): string {
  return typeof score === "number" ? score.toFixed(3) : "n/a";
}

function reputationLabel(rep?: ReputationSnapshot): string {
  if (!rep) return "rep n/a";
  const score = typeof rep.score === "number" ? rep.score.toFixed(2) : "n/a";
  return `rep ${score} · ${rep.route}`;
}

function reputationTone(rep?: ReputationSnapshot): string {
  if (!rep) return "border-admin-border text-muted-foreground";
  if (rep.route === "approval") return "border-red-300 bg-red-50 text-red-700";
  if (rep.route === "review") return "border-amber-300 bg-amber-50 text-amber-700";
  return "border-emerald-300 bg-emerald-50 text-emerald-700";
}

function withReputation(row: BeadRow, snapshot: BeadsViewerSnapshot | null): BeadRow {
  if (!row.id) return row;
  return { ...row, reputation: snapshot?.reputation?.[row.id] };
}

function CommandBadge({ command }: { command: JsonCommandResult }) {
  const status = commandHealth(command);
  return (
    <Badge
      variant={status === "ready" ? "secondary" : "destructive"}
      className="gap-1 font-mono text-[10px] uppercase"
    >
      {status === "ready" ? <CheckCircle2 className="size-3" /> : <AlertTriangle className="size-3" />}
      {status}
    </Badge>
  );
}

function MetricCard({
  label,
  value,
  icon,
}: {
  label: string;
  value: string | number;
  icon: ReactNode;
}) {
  return (
    <Card className="border-admin-border bg-card">
      <CardContent className="flex h-24 items-center justify-between p-4">
        <div>
          <p className="text-[11px] font-medium uppercase tracking-[0.16em] text-muted-foreground">{label}</p>
          <p className="mt-2 font-mono text-2xl font-semibold text-foreground">{value}</p>
        </div>
        <div className="rounded-md border border-admin-border bg-background/40 p-2 text-primary">{icon}</div>
      </CardContent>
    </Card>
  );
}

function BeadList({
  title,
  rows,
  empty,
}: {
  title: string;
  rows: BeadRow[];
  empty: string;
}) {
  return (
    <Card className="border-admin-border bg-card">
      <CardHeader className="pb-2 pt-3">
        <CardTitle className="flex items-center gap-2 text-sm font-semibold">
          <ListChecks className="size-4 text-primary" strokeWidth={1.5} />
          {title}
          <Badge variant="outline" className="ml-auto font-mono text-[10px]">
            {rows.length}
          </Badge>
        </CardTitle>
      </CardHeader>
      <CardContent className="p-0">
        <ScrollArea className="h-[360px]">
          {rows.length === 0 ? (
            <p className="px-4 py-5 text-sm text-muted-foreground">{empty}</p>
          ) : (
            <div>
              {rows.map((row, index) => (
                <div key={`${row.id ?? "bead"}-${index}`} className="pc-table-row px-4 py-3">
                  <div className="flex min-w-0 items-start gap-3">
                    <span className="mt-0.5 min-w-16 font-mono text-[11px] text-primary">{row.id ?? "unknown"}</span>
                    <div className="min-w-0 flex-1">
                      <p className="truncate text-sm font-medium text-foreground">{row.title ?? "Untitled bead"}</p>
                      <div className="mt-2 flex flex-wrap items-center gap-1.5">
                        {row.status ? (
                          <Badge variant="outline" className="font-mono text-[9px] uppercase">
                            {row.status}
                          </Badge>
                        ) : null}
                        {row.priority != null ? (
                          <Badge variant="secondary" className="font-mono text-[9px] uppercase">
                            P{row.priority}
                          </Badge>
                        ) : null}
                        {row.issue_type ? (
                          <Badge variant="outline" className="font-mono text-[9px] uppercase">
                            {row.issue_type}
                          </Badge>
                        ) : null}
                        {row.reputation ? (
                          <Badge
                            variant="outline"
                            className={cn("font-mono text-[9px] uppercase", reputationTone(row.reputation))}
                          >
                            {reputationLabel(row.reputation)}
                          </Badge>
                        ) : null}
                        {row.labels?.slice(0, 4).map((label) => (
                          <Badge key={label} variant="outline" className="max-w-36 truncate text-[9px]">
                            {label}
                          </Badge>
                        ))}
                      </div>
                    </div>
                    <span className="font-mono text-[11px] text-muted-foreground">{scoreLabel(row.score)}</span>
                  </div>
                </div>
              ))}
            </div>
          )}
        </ScrollArea>
      </CardContent>
    </Card>
  );
}

function JsonPanel({ title, command }: { title: string; command: JsonCommandResult }) {
  const payload = command.ok ? command.data : { error: command.error, stderr: command.stderr, raw: command.raw };
  return (
    <Card className="border-admin-border bg-card">
      <CardHeader className="pb-2 pt-3">
        <CardTitle className="flex items-center gap-2 text-sm font-semibold">
          <Network className="size-4 text-primary" strokeWidth={1.5} />
          {title}
          <CommandBadge command={command} />
          <span className="ml-auto font-mono text-[10px] text-muted-foreground">{command.duration_ms}ms</span>
        </CardTitle>
      </CardHeader>
      <CardContent>
        <p className="mb-2 font-mono text-[10px] text-muted-foreground">{command.command}</p>
        <pre className="max-h-72 overflow-auto rounded-md border border-admin-border bg-background/60 p-3 text-[11px] leading-relaxed text-muted-foreground">
          {JSON.stringify(payload, null, 2)}
        </pre>
      </CardContent>
    </Card>
  );
}

export default function WorkspaceBeadsPage() {
  const [snapshot, setSnapshot] = useState<BeadsViewerSnapshot | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await fetch("/api/beads-viewer", { cache: "no-store" });
      if (!res.ok) throw new Error(`beads viewer ${res.status}`);
      setSnapshot((await res.json()) as BeadsViewerSnapshot);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load Beads Viewer snapshot");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const triage = asRecord(snapshot?.commands.triage.data)?.triage;
  const triageRecord = asRecord(triage);
  const quickRef = asRecord(triageRecord?.quick_ref);
  const projectHealth = asRecord(triageRecord?.project_health);
  const counts = asRecord(projectHealth?.counts);
  const graph = asRecord(projectHealth?.graph);
  const nextPick = withReputation(toBeadRow(snapshot?.commands.next.data), snapshot);
  const readyRows = useMemo(
    () => asArray(snapshot?.commands.ready.data).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [snapshot],
  );
  const topPicks = useMemo(
    () => asArray(quickRef?.top_picks).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [quickRef, snapshot],
  );
  const blockers = useMemo(
    () => asArray(triageRecord?.blockers_to_clear).map(toBeadRow).map((row) => withReputation(row, snapshot)),
    [triageRecord, snapshot],
  );

  const allCommands = snapshot ? Object.values(snapshot.commands) : [];
  const readyCommandCount = allCommands.filter((command) => command.ok).length;

  return (
    <div className="space-y-5">
      <div className="flex flex-col gap-3 md:flex-row md:items-end md:justify-between">
        <div>
          <p className="pc-page-eyebrow">Task ledger</p>
          <h1 className="pc-page-title">Beads Viewer</h1>
          <p className="pc-page-desc">Live `br` ledger rows and `bv` robot triage for this workspace.</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" size="sm" disabled={loading} onClick={() => void load()}>
            {loading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
            Refresh
          </Button>
          <Button type="button" variant="secondary" size="sm" asChild>
            <a href="/api/beads-viewer" target="_blank" rel="noreferrer">
              <ExternalLink className="size-3.5" />
              JSON
            </a>
          </Button>
        </div>
      </div>

      {error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive-foreground">
          {error}
        </div>
      ) : null}

      {loading && !snapshot ? (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
          {Array.from({ length: 4 }).map((_, index) => (
            <Skeleton key={index} className="h-24 rounded-lg" />
          ))}
        </div>
      ) : (
        <>
          <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-4">
            <MetricCard label="Ready beads" value={String(quickRef?.actionable_count ?? readyRows.length)} icon={<ListChecks className="size-4" />} />
            <MetricCard label="Blocked" value={String(quickRef?.blocked_count ?? counts?.blocked ?? 0)} icon={<AlertTriangle className="size-4" />} />
            <MetricCard label="Graph edges" value={String(graph?.edge_count ?? 0)} icon={<GitBranch className="size-4" />} />
            <MetricCard label="Robot feeds" value={`${readyCommandCount}/${allCommands.length}`} icon={<Sparkles className="size-4" />} />
          </div>

          <Card className="border-admin-border bg-card">
            <CardHeader className="pb-2 pt-3">
              <CardTitle className="flex items-center gap-2 text-sm font-semibold">
                <Sparkles className="size-4 text-primary" strokeWidth={1.5} />
                Next bead
                {snapshot ? <CommandBadge command={snapshot.commands.next} /> : null}
              </CardTitle>
            </CardHeader>
            <CardContent>
              <div className="flex flex-col gap-3 lg:flex-row lg:items-start lg:justify-between">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-mono text-xs text-primary">{nextPick.id ?? "none"}</span>
                    {nextPick.priority != null ? (
                      <Badge variant="secondary" className="font-mono text-[10px]">
                        P{nextPick.priority}
                      </Badge>
                    ) : null}
                    <Badge variant="outline" className="font-mono text-[10px]">
                      score {scoreLabel(nextPick.score)}
                    </Badge>
                    {nextPick.reputation ? (
                      <Badge
                        variant="outline"
                        className={cn("font-mono text-[10px] uppercase", reputationTone(nextPick.reputation))}
                      >
                        {reputationLabel(nextPick.reputation)}
                      </Badge>
                    ) : null}
                  </div>
                  <h2 className="mt-2 text-lg font-semibold tracking-tight text-foreground">
                    {nextPick.title ?? "No top pick returned"}
                  </h2>
                  {nextPick.action ? <p className="mt-1 text-sm text-muted-foreground">{nextPick.action}</p> : null}
                </div>
                <div className="grid gap-1.5 lg:w-[42%]">
                  {(nextPick.reasons ?? []).slice(0, 4).map((reason) => (
                    <div
                      key={reason}
                      className="rounded-md border border-admin-border bg-background/40 px-3 py-2 text-xs text-muted-foreground"
                    >
                      {reason}
                    </div>
                  ))}
                </div>
              </div>
            </CardContent>
          </Card>

          <div className="grid gap-4 xl:grid-cols-2">
            <BeadList title="Top picks" rows={topPicks.length ? topPicks : readyRows.slice(0, 8)} empty="No top picks returned." />
            <BeadList title="Blockers to clear" rows={blockers} empty="No blockers reported by bv." />
          </div>

          <div className={cn("grid gap-4", snapshot ? "xl:grid-cols-2" : "")}>
            {snapshot ? (
              <>
                <JsonPanel title="Robot triage" command={snapshot.commands.triage} />
                <JsonPanel title="Robot graph" command={snapshot.commands.graph} />
                <JsonPanel title="Ledger ready" command={snapshot.commands.ready} />
                <JsonPanel title="Robot metrics" command={snapshot.commands.metrics} />
              </>
            ) : null}
          </div>
        </>
      )}
    </div>
  );
}

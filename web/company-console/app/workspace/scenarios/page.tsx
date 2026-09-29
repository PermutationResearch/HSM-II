"use client";

import Link from "next/link";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BarChart3,
  BrainCircuit,
  CheckCircle2,
  Clock3,
  Database,
  GitBranch,
  Loader2,
  Play,
  Users,
} from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Textarea } from "@/app/components/ui/textarea";
import { WorkflowEconomicsReport } from "@/app/components/workspace/WorkflowEconomicsReport";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { readEconomicsReport } from "@/app/components/workspace/scenario-economics-model";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { isNumberValue, isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";
import { asObject } from "@/app/lib/runtime-contract";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { cn } from "@/app/lib/utils";

type ScenarioRecord = {
  id?: string;
  title?: string;
  prompt?: string;
  scenario_type?: string;
  status?: string;
  updated_at?: string;
  latest_report?: JsonValue;
  recent_runs?: JsonValue[];
};

const SCENARIO_TYPES = [
  { value: "what_if", label: "What if", detail: "Decision rehearsal with explicit assumptions." },
  { value: "forecast", label: "Forecast", detail: "Project likely outcomes and confidence." },
  { value: "risk", label: "Risk", detail: "Find failure modes, approval needs, rollback." },
  { value: "capacity", label: "Capacity", detail: "Stress-test staffing, queues, bottlenecks." },
  { value: "demand", label: "Demand", detail: "Estimate demand, pipeline, or support load." },
  { value: "decision", label: "Decision", detail: "Compare options and create next actions." },
];

const STARTER_PROMPT =
  "What if support tickets increase 30% next week? Simulate customer impact, staffing risk, approval needs, and the tasks we should create.";

function stringValue(input: JsonValue | undefined, fallback = ""): string {
  return isStringValue(input) && input.trim() ? input.trim() : fallback;
}

function numberValue(input: JsonValue | undefined, fallback = 0): number {
  return isNumberValue(input) && Number.isFinite(input) ? input : fallback;
}

function formatShortDate(input: JsonValue | undefined): string {
  const raw = stringValue(input);
  if (!raw) return "unknown";
  const date = new Date(raw);
  if (Number.isNaN(date.getTime())) return raw;
  return date.toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function itemLabel(input: JsonValue): string {
  const obj = asObject(input);
  if (!obj) return stringValue(input, JSON.stringify(input) ?? "");
  return (
    stringValue(obj.title) ||
    stringValue(obj.text) ||
    stringValue(obj.label) ||
    stringValue(obj.agent) ||
    stringValue(obj.kind) ||
    stringValue(obj.detail) ||
    JSON.stringify(obj)
  );
}

function itemDetail(input: JsonValue): string {
  const obj = asObject(input);
  if (!obj) return "";
  return (
    stringValue(obj.why) ||
    stringValue(obj.detail) ||
    stringValue(obj.signal) ||
    stringValue(obj.source) ||
    stringValue(obj.status)
  );
}

function jsonArray(input: JsonValue | undefined): JsonValue[] {
  return Array.isArray(input) ? input : [];
}

function scenarioRecords(input: JsonValue | undefined): ScenarioRecord[] {
  if (!Array.isArray(input)) return [];
  return input.filter(isRecordValue).map((record) => ({
    id: isStringValue(record.id) ? record.id : undefined,
    title: isStringValue(record.title) ? record.title : undefined,
    prompt: isStringValue(record.prompt) ? record.prompt : undefined,
    scenario_type: isStringValue(record.scenario_type) ? record.scenario_type : undefined,
    status: isStringValue(record.status) ? record.status : undefined,
    updated_at: isStringValue(record.updated_at) ? record.updated_at : undefined,
    latest_report: record.latest_report,
    recent_runs: Array.isArray(record.recent_runs) ? record.recent_runs : undefined,
  }));
}

function ProofList({
  title,
  icon,
  items,
  empty,
  taskLinks,
  id,
}: {
  title: string;
  icon: ReactNode;
  items: JsonValue[];
  empty: string;
  taskLinks?: boolean;
  id?: string;
}) {
  return (
    <section id={id} className="rounded-lg border border-admin-border bg-background/55 p-4">
      <div className="mb-3 flex items-center gap-2">
        <span className="text-muted-foreground">{icon}</span>
        <h2 className="text-sm font-semibold text-foreground">{title}</h2>
      </div>
      {items.length === 0 ? (
        <p className="text-sm text-muted-foreground">{empty}</p>
      ) : (
        <ul className="space-y-2">
          {items.map((item, index) => {
            const obj = asObject(item);
            const id = stringValue(obj?.id);
            const label = itemLabel(item);
            const detail = itemDetail(item);
            return (
              <li key={`${label}-${index}`} className="rounded-md border border-admin-border/70 bg-black/[0.03] p-3">
                <div className="flex items-start justify-between gap-3">
                  <p className="text-sm font-medium text-foreground">{label}</p>
                  {obj?.priority ? (
                    <Badge variant="outline" className="shrink-0 font-mono text-[10px]">
                      p{numberValue(obj.priority)}
                    </Badge>
                  ) : null}
                </div>
                {detail ? <p className="mt-1 text-xs leading-5 text-muted-foreground">{detail}</p> : null}
                {taskLinks && id ? (
                  <Link href={`/workspace/issues?focus=${encodeURIComponent(id)}`} className="mt-2 inline-flex text-xs font-medium text-primary hover:underline">
                    Open task
                  </Link>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export default function WorkspaceScenariosPage() {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const [prompt, setPrompt] = useState(STARTER_PROMPT);
  const [scenarioType, setScenarioType] = useState("what_if");
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const scenariosQuery = useQuery({
    queryKey: ["hsm", "company-scenarios", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/scenarios`));
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return scenarioRecords(asObject(json)?.scenarios);
    },
    refetchInterval: 20_000,
  });

  const scenarios = scenariosQuery.data ?? [];

  useEffect(() => {
    if (!selectedId && scenarios[0]?.id) setSelectedId(scenarios[0].id);
  }, [scenarios, selectedId]);

  const detailQuery = useQuery({
    queryKey: ["hsm", "company-scenario-detail", apiBase, companyId, selectedId],
    enabled: !!companyId && !!selectedId,
    queryFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/scenarios/${selectedId}`));
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
  });

  const runMutation = useMutation({
    mutationFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/scenarios/run`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          prompt,
          scenario_type: scenarioType,
          created_by: "operator",
          create_tasks: true,
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: (json) => {
      const scenario = asObject(asObject(json)?.scenario);
      const id = stringValue(scenario?.id);
      if (id) setSelectedId(id);
      queryClient.invalidateQueries({ queryKey: ["hsm", "company-scenarios", apiBase, companyId] });
      queryClient.invalidateQueries({ queryKey: ["hsm", "company-scenario-detail", apiBase, companyId, id] });
    },
  });

  const selectedScenario = useMemo(
    () => scenarios.find((scenario) => scenario.id === selectedId) ?? scenarios[0],
    [scenarios, selectedId],
  );
  const detail = asObject(detailQuery.data);
  const reports = jsonArray(detail?.reports);
  const latestReport = asObject(reports[0]);
  const latestRunProof = asObject(asObject(runMutation.data)?.proof);
  const proof = latestRunProof && selectedId === stringValue(asObject(asObject(runMutation.data)?.scenario)?.id)
    ? latestRunProof
    : asObject(latestReport?.proof);
  const assumptions = jsonArray(proof?.assumptions);
  const dataUsed = jsonArray(proof?.data_used);
  const agents = jsonArray(proof?.simulated_agents);
  const timeline = jsonArray(proof?.timeline);
  const recommendations = jsonArray(proof?.recommendations);
  const tasksCreated = jsonArray(proof?.tasks_created);

  // A scenario selection or a fresh run result from one company must never
  // survive a switch to another company's workspace.
  const runMutationReset = runMutation.reset;
  useEffect(() => {
    setSelectedId(null);
    runMutationReset();
  }, [companyId, runMutationReset]);

  // Economics runs get the dedicated deterministic report. Everything else keeps
  // the generic proof view, so this never renders an empty economics surface.
  // Passing companyId makes the model refuse a proof whose contract names a
  // different company than the active workspace.
  const economicsReport = useMemo(
    () => (companyId ? readEconomicsReport(proof, { companyId }) : null),
    [proof, companyId],
  );

  // Earlier reports of the same scenario are candidate comparison baselines. The
  // model refuses any pair produced under different rules.
  const comparableProofs = useMemo(
    () =>
      reports
        .slice(1)
        .map((entry, index) => {
          const record = asObject(entry);
          const candidate = asObject(record?.proof);
          if (!candidate || !companyId || !readEconomicsReport(candidate, { companyId })) {
            return null;
          }
          return {
            id: stringValue(record?.id) || `report-${index + 1}`,
            label: `${formatShortDate(record?.created_at ?? record?.updated_at)} · ${stringValue(record?.summary, "earlier run")}`,
            proof: candidate,
          };
        })
        .filter(
          (entry): entry is { id: string; label: string; proof: JsonObject } =>
            entry !== null,
        ),
    [reports, companyId],
  );

  // Wall-clock report age is resolved after mount so the server and client
  // markup match, and re-stamped every minute so a long-open tab does not show
  // a frozen "calculated 2m ago" on the freshness surface.
  const [nowIso, setNowIso] = useState<string | null>(null);
  useEffect(() => {
    setNowIso(new Date().toISOString());
    const timer = window.setInterval(() => setNowIso(new Date().toISOString()), 60_000);
    return () => window.clearInterval(timer);
  }, [selectedId, proof]);

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : scenariosQuery.error ? "degraded" : "ready",
    label: !companyId ? "Needs company" : scenariosQuery.error ? "Partial" : "Ready",
    detail: !companyId
      ? "Select a company before running decision rehearsal."
      : scenariosQuery.error
        ? "Scenario history could not load. New runs may still work if the API is healthy."
        : `${scenarios.length} scenario${scenarios.length === 1 ? "" : "s"} in the lab.`,
    primaryAction: { label: "Open tasks", href: "/workspace/issues" },
    requirements: [
      { label: "Company selected", met: !!companyId },
      {
        label: "Scenario API reachable",
        met: !scenariosQuery.error,
        detail: scenariosQuery.error ? "Check Company OS API health." : undefined,
      },
      { label: "Task ledger integration", met: true, detail: "Every run links or creates a task bead." },
    ],
    evidence: [
      {
        label: "Proof report",
        available: !!proof,
        detail: proof ? "Assumptions, data, agents, timeline, recommendations, and tasks are visible." : "Run a scenario to generate proof.",
      },
      {
        label: "Deterministic economics receipt",
        available: !!economicsReport,
        detail: economicsReport
          ? `${economicsReport.completenessLabel}; formula ${economicsReport.formulaVersion}.`
          : "This run is not a workflow economics run, so no calculator receipt applies.",
      },
      {
        label: "Tasks created",
        available: tasksCreated.length > 0,
        detail: tasksCreated.length ? `${tasksCreated.length} linked task bead${tasksCreated.length === 1 ? "" : "s"}` : "No scenario task beads selected yet.",
      },
    ],
    recovery: [
      { label: "Check runtime", href: "/workspace/runtime", detail: "Use this if Scenario Lab cannot reach the API." },
      { label: "Open Beads", href: "/workspace/beads", detail: "Inspect the task graph after a run." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Decision rehearsal"
      title="Scenario Lab"
      description="Simulate forecasts and what-if decisions (assumption-based, not validated predictions), then turn the outcome into task beads with assumptions, data, and recommendations."
      routeState={routeState}
    >
      <div className="grid gap-4 xl:grid-cols-[minmax(0,0.9fr)_minmax(0,1.35fr)]">
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <BrainCircuit className="size-4 text-muted-foreground" />
              Run a scenario
            </CardTitle>
            <CardDescription>Ask a forecast, risk rehearsal, or what-if. The run writes proof and tasks.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-4">
            <Textarea
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              className="min-h-[150px] resize-y bg-background/70 text-sm leading-6"
              placeholder="What if demand doubles next month?"
            />
            <div className="grid gap-3 sm:grid-cols-[220px_1fr]">
              <Select value={scenarioType} onValueChange={setScenarioType}>
                <SelectTrigger className="bg-background/70">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {SCENARIO_TYPES.map((type) => (
                    <SelectItem key={type.value} value={type.value}>
                      {type.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <p className="text-xs leading-5 text-muted-foreground">
                {SCENARIO_TYPES.find((type) => type.value === scenarioType)?.detail}
              </p>
            </div>
            <Button
              type="button"
              disabled={!companyId || runMutation.isPending || !prompt.trim()}
              onClick={() => runMutation.mutate()}
              className="w-full justify-center gap-2"
            >
              {runMutation.isPending ? <Loader2 className="size-4 animate-spin" /> : <Play className="size-4" />}
              Run scenario
            </Button>
            {runMutation.error ? (
              <p className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
                {runMutation.error instanceof Error ? runMutation.error.message : "Scenario run failed"}
              </p>
            ) : null}
          </CardContent>
        </Card>

        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <GitBranch className="size-4 text-muted-foreground" />
              Scenario history
            </CardTitle>
            <CardDescription>Recent rehearsals with their latest report and task ledger link.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-2">
            {!companyId ? (
              <p className="text-sm text-muted-foreground">Select a company to load scenarios.</p>
            ) : scenariosQuery.isLoading ? (
              Array.from({ length: 4 }).map((_, index) => <Skeleton key={index} className="h-16 w-full" />)
            ) : scenariosQuery.error ? (
              <p className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
                {scenariosQuery.error instanceof Error ? scenariosQuery.error.message : "Failed to load scenarios"}
              </p>
            ) : scenarios.length === 0 ? (
              <p className="text-sm text-muted-foreground">No scenarios yet. Run the first one from the form.</p>
            ) : (
              scenarios.map((scenario) => {
                const latest = asObject(scenario.latest_report);
                const active = scenario.id === selectedId;
                return (
                  <button
                    key={scenario.id}
                    type="button"
                    onClick={() => scenario.id && setSelectedId(scenario.id)}
                    className={cn(
                      "w-full rounded-lg border p-3 text-left transition-colors",
                      active
                        ? "border-primary/50 bg-primary/10"
                        : "border-admin-border bg-background/50 hover:border-primary/30 hover:bg-background",
                    )}
                  >
                    <div className="flex items-start justify-between gap-3">
                      <div className="min-w-0">
                        <p className="truncate text-sm font-medium text-foreground">{scenario.title ?? "Untitled scenario"}</p>
                        <p className="mt-1 line-clamp-2 text-xs leading-5 text-muted-foreground">
                          {stringValue(latest?.summary) || scenario.prompt || "No report summary yet."}
                        </p>
                      </div>
                      <Badge variant={active ? "default" : "outline"} className="shrink-0 font-mono text-[10px]">
                        {scenario.scenario_type ?? "scenario"}
                      </Badge>
                    </div>
                    <div className="mt-2 flex items-center gap-2 text-[11px] text-muted-foreground">
                      <Clock3 className="size-3" />
                      {formatShortDate(scenario.updated_at)}
                    </div>
                  </button>
                );
              })
            )}
          </CardContent>
        </Card>
      </div>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <BarChart3 className="size-4 text-muted-foreground" />
            Proof report
          </CardTitle>
          <CardDescription>
            {selectedScenario?.title
              ? selectedScenario.title
              : "Run or select a scenario to inspect the operational proof."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          {detailQuery.isLoading && selectedId ? (
            <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              {Array.from({ length: 6 }).map((_, index) => <Skeleton key={index} className="h-36 w-full" />)}
            </div>
          ) : !proof ? (
            <div className="rounded-lg border border-admin-border bg-background/55 p-6 text-sm text-muted-foreground">
              No proof report selected yet. Run a scenario to create the first assumptions, data, agent timeline, and task receipts.
            </div>
          ) : (
            <div className="space-y-5">
              {economicsReport ? (
                <>
                  <WorkflowEconomicsReport
                    key={selectedId ?? "no-scenario"}
                    proof={proof}
                    comparableProofs={comparableProofs}
                    nowIso={nowIso}
                    tasksCreated={tasksCreated}
                    tasksAnchorId="scenario-tasks-created"
                  />
                  <hr className="border-admin-border" />
                </>
              ) : null}
              <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
              <ProofList
                title="Assumptions"
                icon={<CheckCircle2 className="size-4" />}
                items={assumptions}
                empty="No assumptions recorded."
              />
              <ProofList
                title="Data used"
                icon={<Database className="size-4" />}
                items={dataUsed}
                empty="No data inputs recorded."
              />
              <ProofList
                title="Simulated agents"
                icon={<Users className="size-4" />}
                items={agents}
                empty="No simulated agents recorded."
              />
              <ProofList
                title="Timeline"
                icon={<Clock3 className="size-4" />}
                items={timeline}
                empty="No timeline recorded."
              />
              <ProofList
                title="Recommendations"
                icon={<BarChart3 className="size-4" />}
                items={recommendations}
                empty="No recommendations recorded."
              />
              <ProofList
                id="scenario-tasks-created"
                title="Tasks created"
                icon={<GitBranch className="size-4" />}
                items={tasksCreated}
                empty="No task beads created."
                taskLinks
              />
              </div>
            </div>
          )}
        </CardContent>
      </Card>
    </WorkspacePagePattern>
  );
}

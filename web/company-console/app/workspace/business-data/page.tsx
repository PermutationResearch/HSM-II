"use client";

import { useMemo, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BarChart3,
  CheckCircle2,
  Database,
  Loader2,
  PlugZap,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
} from "lucide-react";

import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Skeleton } from "@/app/components/ui/skeleton";
import { Textarea } from "@/app/components/ui/textarea";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { asArray, asObject } from "@/app/lib/runtime-contract";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { isNumberValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

const SOURCE_LANES = [
  { kind: "crm", label: "CRM" },
  { kind: "erp", label: "ERP" },
  { kind: "finance", label: "Finance" },
  { kind: "orders", label: "Orders" },
  { kind: "inventory", label: "Inventory" },
  { kind: "support", label: "Support" },
];

const ENTITY_LABELS = {
  customers: "Customers",
  products: "Products",
  suppliers: "Suppliers",
  orders: "Orders",
  tickets: "Tickets",
  invoices: "Invoices",
} satisfies Record<string, string>;

function stringValue(input: JsonValue | undefined, fallback = ""): string {
  return isStringValue(input) && input.trim() ? input.trim() : fallback;
}

function numberValue(input: JsonValue | undefined): number {
  return isNumberValue(input) && Number.isFinite(input) ? input : 0;
}

function statusVariant(status: string): "default" | "secondary" | "destructive" | "outline" {
  if (["healthy", "succeeded", "pass", "active"].includes(status)) return "default";
  if (["error", "failed", "fail"].includes(status)) return "destructive";
  if (["degraded", "partial", "warn", "needs_review"].includes(status)) return "secondary";
  return "outline";
}

function entityEntries(counts: JsonValue | undefined): Array<{ key: string; label: string; value: number }> {
  const obj = asObject(counts) ?? {};
  return Object.entries(ENTITY_LABELS).map(([key, label]) => ({
    key,
    label,
    value: numberValue(obj[key]),
  }));
}

function CompactList({
  items,
  empty,
  render,
}: {
  items: unknown[];
  empty: string;
  render: (item: JsonObject, index: number) => ReactNode;
}) {
  if (items.length === 0) {
    return <p className="rounded-md border border-admin-border bg-background/55 p-3 text-sm text-muted-foreground">{empty}</p>;
  }
  return <div className="space-y-2">{items.map((item, index) => render(asObject(item) ?? {}, index))}</div>;
}

export default function WorkspaceBusinessDataPage() {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const [definitionTitle, setDefinitionTitle] = useState("Net revenue");
  const [definitionText, setDefinitionText] = useState("Revenue after refunds, discounts, and payment failures.");

  const summaryQuery = useQuery({
    queryKey: ["hsm", "business-data-summary", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data`));
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    refetchInterval: 30_000,
  });

  const summary = asObject(summaryQuery.data) ?? {};
  const sources = asArray(summary.sources);
  const syncRuns = asArray(summary.sync_runs);
  const definitions = asArray(summary.definitions);
  const qualityChecks = asArray(summary.quality_checks);
  const analyticsSignals = asArray(summary.analytics_signals);
  const analyticsStore = asObject(summary.analytics_store);
  const configuredStores = asArray(analyticsStore?.configured_lanes);
  const entityCounts = useMemo(() => entityEntries(summary.canonical_entities), [summary.canonical_entities]);
  const totalEntities = entityCounts.reduce((sum, item) => sum + item.value, 0);

  const invalidate = () => {
    queryClient.invalidateQueries({ queryKey: ["hsm", "business-data-summary", apiBase, companyId] });
  };

  const sourceMutation = useMutation({
    mutationFn: async (sourceKind: string) => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data/sources`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          source_kind: sourceKind,
          name: sourceKind,
          status: "configured",
          sync_mode: "connector",
          config_summary: { prepared_for: `${sourceKind} connector or external adapter` },
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: invalidate,
  });

  const qualityMutation = useMutation({
    mutationFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data/quality/run`), {
        method: "POST",
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: invalidate,
  });

  const analyticsMutation = useMutation({
    mutationFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data/analytics/run`), {
        method: "POST",
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: invalidate,
  });

  const storeMutation = useMutation({
    mutationFn: async (engine: string) => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data/analytics-store`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          engine,
          status: engine === "postgres" ? "healthy" : "planned",
          config: { purpose: engine === "duckdb" ? "local analytical marts" : "high-volume analytical lane" },
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: invalidate,
  });

  const definitionMutation = useMutation({
    mutationFn: async () => {
      const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/intelligence/business-data/definitions`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          term_key: definitionTitle,
          title: definitionTitle,
          definition: definitionText,
          status: "active",
          source: "operator",
          tags: ["business_definition", "company_os"],
        }),
      });
      const json = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(String(asObject(json)?.error ?? res.statusText));
      return json;
    },
    onSuccess: invalidate,
  });

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : summaryQuery.error ? "degraded" : "ready",
    label: !companyId ? "Needs company" : summaryQuery.error ? "Partial" : "Ready",
    detail: !companyId
      ? "Select a company before loading canonical business data."
      : summaryQuery.error
        ? "Business data summary could not load. Check Company OS API health."
        : `${totalEntities} canonical business record${totalEntities === 1 ? "" : "s"} available.`,
    primaryAction: { label: "Run checks", href: "/workspace/business-data" },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Business data API reachable", met: !summaryQuery.error },
      { label: "Canonical entity model", met: true, detail: "Customers, products, suppliers, orders, tickets, and invoices." },
    ],
    evidence: [
      { label: "Sync lanes", available: sources.length > 0, detail: `${sources.length} configured source lane${sources.length === 1 ? "" : "s"}` },
      { label: "Quality checks", available: qualityChecks.length > 0, detail: `${qualityChecks.length} check${qualityChecks.length === 1 ? "" : "s"} recorded` },
      { label: "Analytics signals", available: analyticsSignals.length > 0, detail: `${analyticsSignals.length} forecast/anomaly/optimization signal${analyticsSignals.length === 1 ? "" : "s"}` },
    ],
    recovery: [
      { label: "Open connectors", href: "/workspace/credentials", detail: "Connect external systems and credentials." },
      { label: "Run Scenario Lab", href: "/workspace/scenarios", detail: "Scenario proof now cites canonical business data." },
    ],
  });

  const busy =
    sourceMutation.isPending ||
    qualityMutation.isPending ||
    analyticsMutation.isPending ||
    storeMutation.isPending ||
    definitionMutation.isPending;

  return (
    <WorkspacePagePattern
      eyebrow="Company intelligence"
      title="Business Data"
      description="Canonical CRM, ERP, finance, order, inventory, and support data for quality checks, definitions, analytics signals, and scenario proof."
      routeState={routeState}
    >
      <div className="grid gap-4 xl:grid-cols-[minmax(0,1.1fr)_minmax(320px,0.9fr)]">
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <Database className="size-4 text-muted-foreground" />
              Canonical entities
            </CardTitle>
            <CardDescription>One model for company facts that agents, scenarios, and receipts can share.</CardDescription>
          </CardHeader>
          <CardContent>
            {!companyId ? (
              <p className="text-sm text-muted-foreground">Select a company to load business data.</p>
            ) : summaryQuery.isLoading ? (
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {Array.from({ length: 6 }).map((_, index) => <Skeleton key={index} className="h-24 w-full" />)}
              </div>
            ) : summaryQuery.error ? (
              <p className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive">
                {summaryQuery.error instanceof Error ? summaryQuery.error.message : "Failed to load business data"}
              </p>
            ) : (
              <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {entityCounts.map((entity) => (
                  <div key={entity.key} className="rounded-lg border border-admin-border bg-background/55 p-4">
                    <p className="font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">{entity.label}</p>
                    <p className="mt-2 text-3xl font-semibold tracking-tight text-foreground">{entity.value}</p>
                  </div>
                ))}
              </div>
            )}
          </CardContent>
        </Card>

        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <PlugZap className="size-4 text-muted-foreground" />
              Live sync lanes
            </CardTitle>
            <CardDescription>Prepared write paths for CRM, ERP, finance, orders, inventory, and support adapters.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <div className="grid grid-cols-2 gap-2">
              {SOURCE_LANES.map((lane) => {
                const configured = sources.some((source) => stringValue(asObject(source)?.source_kind) === lane.kind);
                return (
                  <Button
                    key={lane.kind}
                    type="button"
                    variant={configured ? "secondary" : "outline"}
                    size="sm"
                    disabled={!companyId || busy}
                    onClick={() => sourceMutation.mutate(lane.kind)}
                    className="justify-between"
                  >
                    <span>{lane.label}</span>
                    {configured ? <CheckCircle2 className="size-3.5" /> : <PlugZap className="size-3.5" />}
                  </Button>
                );
              })}
            </div>
            <CompactList
              items={sources.slice(0, 6)}
              empty="No source lanes configured yet."
              render={(source, index) => (
                <div key={stringValue(source.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                  <div className="flex items-center justify-between gap-3">
                    <p className="text-sm font-medium text-foreground">{stringValue(source.name, "Unnamed source")}</p>
                    <Badge variant={statusVariant(stringValue(source.status))}>{stringValue(source.status, "configured")}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">
                    {stringValue(source.source_kind).toUpperCase()} / {stringValue(source.sync_mode, "manual")}
                  </p>
                </div>
              )}
            />
          </CardContent>
        </Card>
      </div>

      <div className="grid gap-4 xl:grid-cols-3">
        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <ShieldCheck className="size-4 text-muted-foreground" />
              Data quality
            </CardTitle>
            <CardDescription>Checks that keep downstream agents honest before forecasts or tasks are created.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <Button type="button" size="sm" disabled={!companyId || busy} onClick={() => qualityMutation.mutate()}>
              {qualityMutation.isPending ? <Loader2 className="size-4 animate-spin" /> : <RefreshCw className="size-4" />}
              Run quality checks
            </Button>
            <CompactList
              items={qualityChecks.slice(0, 6)}
              empty="No quality checks have run yet."
              render={(check, index) => (
                <div key={stringValue(check.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                  <div className="flex items-start justify-between gap-3">
                    <p className="text-sm font-medium text-foreground">{stringValue(check.title, "Untitled check")}</p>
                    <Badge variant={statusVariant(stringValue(check.status))}>{stringValue(check.status, "unknown")}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">{stringValue(check.entity_kind)} / {stringValue(check.severity, "medium")}</p>
                </div>
              )}
            />
          </CardContent>
        </Card>

        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <SlidersHorizontal className="size-4 text-muted-foreground" />
              Business definitions
            </CardTitle>
            <CardDescription>Shared terms agents can cite instead of guessing company meaning.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <div className="space-y-2">
              <Input value={definitionTitle} onChange={(event) => setDefinitionTitle(event.target.value)} placeholder="Metric or term" />
              <Textarea
                value={definitionText}
                onChange={(event) => setDefinitionText(event.target.value)}
                className="min-h-[86px] resize-y"
                placeholder="Definition"
              />
              <Button
                type="button"
                size="sm"
                disabled={!companyId || busy || !definitionTitle.trim() || !definitionText.trim()}
                onClick={() => definitionMutation.mutate()}
              >
                {definitionMutation.isPending ? <Loader2 className="size-4 animate-spin" /> : <CheckCircle2 className="size-4" />}
                Save definition
              </Button>
            </div>
            <CompactList
              items={definitions.slice(0, 4)}
              empty="No business definitions saved yet."
              render={(definition, index) => (
                <div key={stringValue(definition.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                  <div className="flex items-start justify-between gap-3">
                    <p className="text-sm font-medium text-foreground">{stringValue(definition.title, "Untitled term")}</p>
                    <Badge variant={statusVariant(stringValue(definition.status))}>{stringValue(definition.status, "draft")}</Badge>
                  </div>
                  <p className="mt-1 line-clamp-2 text-xs leading-5 text-muted-foreground">{stringValue(definition.definition)}</p>
                </div>
              )}
            />
          </CardContent>
        </Card>

        <Card className="pc-panel border-admin-border">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-base">
              <BarChart3 className="size-4 text-muted-foreground" />
              Analytics lane
            </CardTitle>
            <CardDescription>Operational Postgres plus planned DuckDB/ClickHouse lanes for serious analysis.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <div className="flex flex-wrap gap-2">
              {["postgres", "duckdb", "clickhouse"].map((engine) => (
                <Button
                  key={engine}
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!companyId || busy}
                  onClick={() => storeMutation.mutate(engine)}
                >
                  {engine}
                </Button>
              ))}
            </div>
            <Button type="button" size="sm" disabled={!companyId || busy} onClick={() => analyticsMutation.mutate()}>
              {analyticsMutation.isPending ? <Loader2 className="size-4 animate-spin" /> : <RefreshCw className="size-4" />}
              Run analytics signals
            </Button>
            <CompactList
              items={configuredStores.slice(0, 4)}
              empty="Postgres is the operational store. Add DuckDB or ClickHouse when analytics volume needs it."
              render={(store, index) => (
                <div key={stringValue(store.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                  <div className="flex items-center justify-between gap-3">
                    <p className="text-sm font-medium text-foreground">{stringValue(store.engine, "postgres")}</p>
                    <Badge variant={statusVariant(stringValue(store.status))}>{stringValue(store.status, "planned")}</Badge>
                  </div>
                </div>
              )}
            />
            <CompactList
              items={analyticsSignals.slice(0, 5)}
              empty="No forecast, anomaly, or optimization signals generated yet."
              render={(signal, index) => (
                <div key={stringValue(signal.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                  <div className="flex items-start justify-between gap-3">
                    <p className="text-sm font-medium text-foreground">{stringValue(signal.metric_key, "signal")}</p>
                    <Badge variant="outline">{stringValue(signal.signal_kind, "signal")}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">
                    {stringValue(signal.entity_kind)} / confidence {Math.round(numberValue(signal.confidence) * 100)}%
                  </p>
                </div>
              )}
            />
          </CardContent>
        </Card>
      </div>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <RefreshCw className="size-4 text-muted-foreground" />
            Latest sync receipts
          </CardTitle>
          <CardDescription>Every connector or adapter write should leave a bounded receipt here.</CardDescription>
        </CardHeader>
        <CardContent>
          <CompactList
            items={syncRuns.slice(0, 8)}
            empty="No sync runs recorded yet."
            render={(run, index) => (
              <div key={stringValue(run.id, String(index))} className="rounded-md border border-admin-border bg-background/55 p-3">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <p className="text-sm font-medium text-foreground">{stringValue(run.source_kind, "manual").toUpperCase()}</p>
                  <Badge variant={statusVariant(stringValue(run.status))}>{stringValue(run.status, "queued")}</Badge>
                </div>
                <p className="mt-1 text-xs text-muted-foreground">{JSON.stringify(asObject(run.entity_counts) ?? {})}</p>
              </div>
            )}
          />
        </CardContent>
      </Card>
    </WorkspacePagePattern>
  );
}

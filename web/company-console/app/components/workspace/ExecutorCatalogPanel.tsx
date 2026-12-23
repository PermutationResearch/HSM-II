"use client";

import { useMemo, useState } from "react";
import { ArrowUpRight, CheckCircle2, ExternalLink, Loader2, RefreshCw, Search } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { useExecutorStatus } from "@/app/lib/hsm-queries";
import {
  EXECUTOR_CATALOG,
  EXECUTOR_CATALOG_PROTOCOLS,
  type ExecutorCatalogEntry,
  type ExecutorCatalogProtocol,
} from "@/app/lib/executor-catalog";
import { ConnectorBrandMark } from "@/app/components/workspace/ConnectorBrandMark";
import { cn } from "@/app/lib/utils";

type Props = {
  apiBase: string;
};

type ProtocolStyleCatalog = { [protocol in ExecutorCatalogProtocol]: string };
type ProtocolCountCatalog = { [protocol in ExecutorCatalogProtocol]: number };

const PROTOCOL_STYLES: ProtocolStyleCatalog = {
  MCP: "border-sky-400/25 bg-sky-400/10 text-sky-200",
  OpenAPI: "border-amber-400/25 bg-amber-400/10 text-amber-200",
  GraphQL: "border-fuchsia-400/25 bg-fuchsia-400/10 text-fuchsia-200",
  "Google Discovery": "border-emerald-400/25 bg-emerald-400/10 text-emerald-200",
  "Microsoft Graph": "border-blue-400/25 bg-blue-400/10 text-blue-200",
};

function sourceAliases(entry: ExecutorCatalogEntry): string[] {
  const labelSlug = entry.label.toLowerCase().replace(/[^a-z0-9]+/g, "_");
  const idSlug = entry.id.split(".").slice(1).join("_");
  return [entry.brandKey, labelSlug, idSlug].filter(
    (value, index, values) => value && values.indexOf(value) === index,
  );
}

function isSourceConnected(entry: ExecutorCatalogEntry, sources: readonly string[]): boolean {
  const aliases = sourceAliases(entry);
  return sources.some((source) => {
    const normalized = source.trim().toLowerCase();
    return aliases.some((alias) => normalized === alias || normalized.endsWith(`__${alias}`));
  });
}

function countForProtocol(protocol: ExecutorCatalogProtocol): number {
  return EXECUTOR_CATALOG.filter((entry) => entry.protocol === protocol).length;
}

const EXECUTOR_INTEGRATION_SLUGS = {
  "google.calendar": "google_calendar",
  "google.gmail": "google_gmail",
  "google.drive": "google_drive",
  "google.sheets": "google_sheets",
  "google.docs": "google_docs",
  "google.slides": "google_slides",
  "google.youtube-data": "google_youtube_data",
  "microsoft.outlook-mail": "microsoft_mail",
} as const satisfies Readonly<Record<string, string>>;

type ExecutorIntegrationId = keyof typeof EXECUTOR_INTEGRATION_SLUGS;

function isExecutorIntegrationId(id: string): id is ExecutorIntegrationId {
  return Object.hasOwn(EXECUTOR_INTEGRATION_SLUGS, id);
}

function executorConfigureUrl(entry: ExecutorCatalogEntry, executorUrl: string): string {
  const integrationSlug = isExecutorIntegrationId(entry.id)
    ? EXECUTOR_INTEGRATION_SLUGS[entry.id]
    : undefined;
  return integrationSlug
    ? `${executorUrl.replace(/\/+$/, "")}/connect/${encodeURIComponent(integrationSlug)}?tab=accounts&addAccount=1`
    : executorUrl;
}

function ExecutorCatalogCard({
  entry,
  connected,
  index,
  executorUrl,
}: {
  entry: ExecutorCatalogEntry;
  connected: boolean;
  index: number;
  executorUrl: string;
}) {
  const configureUrl = executorConfigureUrl(entry, executorUrl);
  return (
    <article
      className={cn(
        "executor-catalog-card group relative overflow-hidden rounded-2xl border bg-card/70 p-4",
        "border-admin-border shadow-[inset_0_1px_0_rgba(255,255,255,0.045)]",
        "transition-[transform,border-color,background-color] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)]",
        "hover:-translate-y-0.5 hover:border-white/20 hover:bg-white/[0.055]",
      )}
      style={{ animationDelay: `${Math.min(index, 14) * 32}ms` }}
    >
      <div className="flex items-start gap-3">
        <ConnectorBrandMark brandKey={entry.brandKey} label={entry.label} size="lg" />
        <div className="min-w-0 flex-1">
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <h3 className="truncate text-sm font-semibold tracking-[-0.01em] text-foreground">
                {entry.label}
              </h3>
              <p className="mt-1 text-[11px] uppercase tracking-[0.12em] text-muted-foreground">
                {entry.category}
              </p>
            </div>
            {connected ? (
              <span
                className="inline-flex shrink-0 items-center gap-1 rounded-full border border-emerald-400/25 bg-emerald-400/10 px-2 py-1 text-[9px] font-medium uppercase tracking-[0.12em] text-emerald-200"
                title="A matching source is connected in Executor"
              >
                <CheckCircle2 className="size-3" aria-hidden />
                Connected
              </span>
            ) : null}
          </div>
          <p className="mt-3 min-h-10 text-xs leading-relaxed text-muted-foreground">
            {entry.description}
          </p>
        </div>
      </div>

      <div className="mt-4 flex items-center justify-between gap-3 border-t border-admin-border/80 pt-3">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          <span
            className={cn(
              "rounded-full border px-2 py-1 text-[9px] font-medium uppercase tracking-[0.11em]",
              PROTOCOL_STYLES[entry.protocol],
            )}
          >
            {entry.protocol}
          </span>
          {entry.local ? (
            <span className="rounded-full border border-white/10 bg-white/[0.04] px-2 py-1 text-[9px] font-medium uppercase tracking-[0.11em] text-muted-foreground">
              Local
            </span>
          ) : null}
        </div>
        <a
          href={configureUrl}
          target="_blank"
          rel="noopener noreferrer"
          className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-primary transition-[color,transform] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] hover:-translate-y-px hover:text-foreground"
          aria-label={`Open Executor to configure ${entry.label}`}
        >
          Configure
          <ArrowUpRight className="size-3.5" aria-hidden />
        </a>
      </div>
    </article>
  );
}

export function ExecutorCatalogPanel({ apiBase }: Props) {
  const [query, setQuery] = useState("");
  const [protocol, setProtocol] = useState<"All" | ExecutorCatalogProtocol>("All");
  const [connectedOnly, setConnectedOnly] = useState(false);
  const { data: executorStatus, isLoading, isFetching, refetch } = useExecutorStatus(apiBase);

  const connectedSources = executorStatus?.connected_sources ?? [];
  const filteredEntries = useMemo(() => {
    const normalizedQuery = query.trim().toLowerCase();
    return EXECUTOR_CATALOG.filter((entry) => {
      const matchesProtocol = protocol === "All" || entry.protocol === protocol;
      const matchesQuery =
        !normalizedQuery ||
        [entry.label, entry.category, entry.protocol, entry.description].some((value) =>
          value.toLowerCase().includes(normalizedQuery),
        );
      const matchesConnection = !connectedOnly || isSourceConnected(entry, connectedSources);
      return matchesProtocol && matchesQuery && matchesConnection;
    });
  }, [connectedOnly, connectedSources, protocol, query]);

  const protocolCounts = useMemo(
    () =>
      ({
        MCP: countForProtocol("MCP"),
        OpenAPI: countForProtocol("OpenAPI"),
        GraphQL: countForProtocol("GraphQL"),
        "Google Discovery": countForProtocol("Google Discovery"),
        "Microsoft Graph": countForProtocol("Microsoft Graph"),
      }) satisfies ProtocolCountCatalog,
    [],
  );

  const executorUrl = executorStatus?.url || "http://127.0.0.1:4788";

  return (
    <section className="space-y-5" aria-labelledby="executor-catalog-heading">
      <div className="relative overflow-hidden rounded-2xl border border-admin-border bg-card/60 p-5 shadow-[inset_0_1px_0_rgba(255,255,255,0.055)] sm:p-6">
        <div
          className="pointer-events-none absolute -right-10 -top-16 h-44 w-44 rounded-full bg-primary/[0.07] blur-3xl"
          aria-hidden
        />
        <div className="relative flex flex-col gap-5 lg:flex-row lg:items-end lg:justify-between">
          <div className="flex items-start gap-4">
            <ConnectorBrandMark brandKey="executor" label="Executor" size="lg" />
            <div className="max-w-2xl">
              <p className="pc-page-eyebrow">Executor registry</p>
              <h2
                id="executor-catalog-heading"
                className="mt-2 text-xl font-semibold tracking-[-0.03em] text-foreground sm:text-2xl"
              >
                Connect the tools your company already uses.
              </h2>
              <p className="mt-2 text-sm leading-relaxed text-muted-foreground">
                A visual index of the pinned Executor surfaces. Each one enters Company OS through
                the same model-neutral policy, approval, and receipt boundary.
              </p>
            </div>
          </div>

          <div className="flex shrink-0 flex-wrap items-center gap-2">
            <span
              className={cn(
                "inline-flex items-center gap-2 rounded-full border px-3 py-2 text-[10px] font-medium uppercase tracking-[0.12em]",
                executorStatus?.running
                  ? "border-emerald-400/25 bg-emerald-400/10 text-emerald-200"
                  : "border-amber-400/25 bg-amber-400/10 text-amber-200",
              )}
            >
              <span
                className={cn(
                  "size-1.5 rounded-full",
                  executorStatus?.running ? "bg-emerald-300" : "bg-amber-300",
                )}
                aria-hidden
              />
              {isLoading
                ? "Checking Executor"
                : executorStatus?.running
                  ? "Executor online"
                  : "Executor offline"}
            </span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="gap-1.5 border-admin-border bg-white/[0.03]"
              disabled={isFetching}
              onClick={() => void refetch()}
            >
              {isFetching ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <RefreshCw className="size-3.5" />
              )}
              Refresh
            </Button>
            <a
              href={executorUrl}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex items-center gap-1.5 rounded-md border border-primary/30 bg-primary/10 px-3 py-2 text-xs font-medium text-primary transition-[background-color,transform] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] hover:-translate-y-px hover:bg-primary/15 hover:text-foreground"
            >
              Open Executor
              <ExternalLink className="size-3.5" aria-hidden />
            </a>
          </div>
        </div>

        <div className="relative mt-5 grid gap-3 border-t border-admin-border/80 pt-4 sm:grid-cols-3">
          <div>
            <p className="font-mono text-xl text-foreground">{EXECUTOR_CATALOG.length}</p>
            <p className="mt-1 text-[10px] uppercase tracking-[0.14em] text-muted-foreground">
              Pinned surfaces
            </p>
          </div>
          <div>
            <p className="font-mono text-xl text-foreground">{connectedSources.length}</p>
            <p className="mt-1 text-[10px] uppercase tracking-[0.14em] text-muted-foreground">
              Connected sources
            </p>
          </div>
          <div>
            <p className="font-mono text-xl text-foreground">
              {EXECUTOR_CATALOG_PROTOCOLS.length - 1}
            </p>
            <p className="mt-1 text-[10px] uppercase tracking-[0.14em] text-muted-foreground">
              Protocol families
            </p>
          </div>
        </div>
      </div>

      <div className="space-y-3">
        <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
          <div className="relative min-w-0 flex-1 lg:max-w-md">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden
            />
            <Input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search Executor surfaces…"
              aria-label="Search Executor surfaces"
              className="h-10 border-admin-border bg-card/60 pl-9"
            />
          </div>
          <button
            type="button"
            aria-pressed={connectedOnly}
            onClick={() => setConnectedOnly((value) => !value)}
            className={cn(
              "inline-flex items-center justify-center gap-2 rounded-md border px-3 py-2 text-xs transition-[background-color,border-color,color,transform] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)]",
              connectedOnly
                ? "border-emerald-400/30 bg-emerald-400/10 text-emerald-200"
                : "border-admin-border bg-card/60 text-muted-foreground hover:-translate-y-px hover:text-foreground",
            )}
          >
            <CheckCircle2 className="size-3.5" aria-hidden />
            Connected only
          </button>
        </div>

        <div
          className="flex gap-1.5 overflow-x-auto pb-1"
          role="group"
          aria-label="Filter by protocol"
        >
          {EXECUTOR_CATALOG_PROTOCOLS.map((item) => {
            const active = protocol === item;
            const count = item === "All" ? EXECUTOR_CATALOG.length : protocolCounts[item];
            return (
              <button
                key={item}
                type="button"
                aria-pressed={active}
                onClick={() => setProtocol(item)}
                className={cn(
                  "inline-flex shrink-0 items-center gap-2 rounded-full border px-3 py-1.5 text-[10px] font-medium uppercase tracking-[0.11em] transition-[background-color,border-color,color,transform] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)]",
                  active
                    ? "border-primary/40 bg-primary/[0.12] text-primary"
                    : "border-admin-border bg-card/40 text-muted-foreground hover:-translate-y-px hover:border-white/20 hover:text-foreground",
                )}
              >
                {item}
                <span className="font-mono text-[9px] opacity-70">{count}</span>
              </button>
            );
          })}
        </div>
      </div>

      {filteredEntries.length > 0 ? (
        <div className="grid grid-cols-1 gap-3 md:grid-cols-2 xl:grid-cols-3">
          {filteredEntries.map((entry, index) => (
            <ExecutorCatalogCard
              key={entry.id}
              entry={entry}
              connected={isSourceConnected(entry, connectedSources)}
              index={index}
              executorUrl={executorUrl}
            />
          ))}
        </div>
      ) : (
        <div className="rounded-2xl border border-dashed border-admin-border bg-card/30 px-6 py-12 text-center">
          <p className="text-sm font-medium text-foreground">
            No Executor surfaces match that filter.
          </p>
          <p className="mt-1 text-xs text-muted-foreground">
            Try another service, protocol, or turn off Connected only.
          </p>
        </div>
      )}

      <div className="flex flex-col gap-2 border-t border-admin-border/80 pt-4 text-xs text-muted-foreground sm:flex-row sm:items-center sm:justify-between">
        <p>
          Long-tail services remain available through the governed Discovery tab and integrations.sh
          catalog.
        </p>
        <a
          href="/workspace/credentials?tab=discovery"
          className="inline-flex items-center gap-1 font-medium text-primary transition-[color,transform] duration-500 ease-[cubic-bezier(0.22,1,0.36,1)] hover:-translate-y-px hover:text-foreground"
        >
          Explore discovery
          <ArrowUpRight className="size-3.5" aria-hidden />
        </a>
      </div>
    </section>
  );
}

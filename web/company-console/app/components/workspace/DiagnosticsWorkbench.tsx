"use client";

import Link from "next/link";
import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertCircle,
  CheckCircle2,
  ChevronRight,
  CircleDot,
  ExternalLink,
  FileCode2,
  Filter,
  History,
  RefreshCw,
  Search,
  Sparkles,
  TriangleAlert,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  loadCompanyDiagnostics,
  type CompanyDiagnostic,
  type DiagnosticFilters,
  type DiagnosticSeverity,
  type DiagnosticStatus,
} from "@/app/lib/company-diagnostics";
import { cn } from "@/app/lib/utils";

const STATUSES: DiagnosticStatus[] = ["new", "recurring", "regressed", "fixed"];
const SEVERITIES: DiagnosticSeverity[] = ["error", "warning", "info", "note"];

const statusTone = {
  new: "border-blue-200 bg-blue-50 text-blue-700",
  recurring: "border-amber-200 bg-amber-50 text-amber-800",
  regressed: "border-red-200 bg-red-50 text-red-700",
  fixed: "border-emerald-200 bg-emerald-50 text-emerald-700",
} satisfies Record<DiagnosticStatus, string>;

const severityTone = {
  error: "text-red-700",
  warning: "text-amber-700",
  info: "text-blue-700",
  note: "text-[color:var(--apple-secondary-label)]",
} satisfies Record<DiagnosticSeverity, string>;

function sourceHref(diagnostic: CompanyDiagnostic) {
  const params = new URLSearchParams({
    path: diagnostic.primary_span.path,
    revision: diagnostic.source.revision,
    line: String(diagnostic.primary_span.start.line),
  });
  return `/workspace/files?${params}`;
}

function evidenceHref(reference: string) {
  return `/workspace/trace?evidence=${encodeURIComponent(reference)}`;
}

function groupDiagnostics(rows: CompanyDiagnostic[]) {
  const groups = new Map<string, { label: string; diagnostics: CompanyDiagnostic[] }>();
  for (const diagnostic of rows) {
    const key = diagnostic.root_cause?.key ?? `${diagnostic.producer.name}:${diagnostic.producer.rule_id}`;
    const label = diagnostic.root_cause?.label ?? diagnostic.producer.rule_id;
    const group = groups.get(key) ?? { label, diagnostics: [] };
    group.diagnostics.push(diagnostic);
    groups.set(key, group);
  }
  return [...groups.entries()].sort((left, right) => right[1].diagnostics.length - left[1].diagnostics.length);
}

export function DiagnosticsWorkbench() {
  const { apiBase, companyId } = useWorkspace();
  const [filters, setFilters] = useState<DiagnosticFilters>({});
  const [appliedFilters, setAppliedFilters] = useState<DiagnosticFilters>({});
  const [data, setData] = useState<Awaited<ReturnType<typeof loadCompanyDiagnostics>> | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async (signal?: AbortSignal) => {
    if (!companyId) return;
    setLoading(true);
    try {
      const next = await loadCompanyDiagnostics(apiBase, companyId, appliedFilters, signal);
      setData(next);
      setError(null);
    } catch (cause) {
      if (cause instanceof DOMException && cause.name === "AbortError") return;
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (!signal?.aborted) setLoading(false);
    }
  }, [apiBase, appliedFilters, companyId]);

  useEffect(() => {
    const controller = new AbortController();
    void load(controller.signal);
    return () => controller.abort();
  }, [load]);

  const groups = useMemo(() => groupDiagnostics(data?.diagnostics ?? []), [data]);
  const update = <K extends keyof DiagnosticFilters>(key: K, value: DiagnosticFilters[K]) => {
    setFilters((current) => ({ ...current, [key]: value }));
  };

  if (!companyId) {
    return <p className="pc-page-desc">Select a company to inspect revision-bound diagnostics.</p>;
  }

  return (
    <div className="space-y-4" data-testid="diagnostics-workbench">
      <section className="overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-white">
        <div className="grid lg:grid-cols-[1fr_auto]">
          <div className="p-5">
            <p className="pc-page-eyebrow">Diagnostic inbox</p>
            <h1 className="pc-page-title mt-1">Analyzer findings with proof.</h1>
            <p className="pc-page-desc mt-2 max-w-3xl">
              Every row is tied to an analyzer, complete run, and exact source revision. Agent commentary is shown separately as inference.
            </p>
          </div>
          <div className="flex items-center border-t border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] px-5 py-4 lg:border-l lg:border-t-0">
            <Button type="button" variant="outline" className="h-9" onClick={() => void load()} disabled={loading}>
              <RefreshCw className={cn("size-4", loading && "animate-spin")} />
              Refresh after rerun
            </Button>
          </div>
        </div>
        <div className="grid grid-cols-2 border-t border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] md:grid-cols-5">
          <Metric label="Tracked" value={data?.summary.total ?? 0} icon={CircleDot} />
          {STATUSES.map((status) => (
            <Metric key={status} label={status} value={data?.summary.by_status[status] ?? 0} icon={status === "fixed" ? CheckCircle2 : History} />
          ))}
        </div>
      </section>

      <section className="rounded-xl border border-[color:var(--apple-separator)] bg-white p-4" aria-label="Diagnostic filters">
        <div className="mb-3 flex items-center gap-2 text-[13px] font-semibold text-[color:var(--apple-label)]">
          <Filter className="size-4" /> Filter authoritative findings
        </div>
        <form
          className="grid gap-2 md:grid-cols-2 xl:grid-cols-6"
          onSubmit={(event) => { event.preventDefault(); setAppliedFilters(filters); }}
        >
          <FilterSelect label="Tool" value={filters.tool ?? ""} onChange={(value) => update("tool", value)} options={data?.facets.producers ?? []} />
          <FilterSelect label="Severity" value={filters.severity ?? ""} onChange={(value) => update("severity", SEVERITIES.find((option) => option === value) ?? "")} options={SEVERITIES} />
          <FilterSelect label="Status" value={filters.status ?? ""} onChange={(value) => update("status", STATUSES.find((option) => option === value) ?? "")} options={STATUSES} />
          <FilterSelect label="Package" value={filters.package ?? ""} onChange={(value) => update("package", value)} options={data?.facets.packages ?? []} />
          <Input aria-label="Rule ID" placeholder="Rule ID" value={filters.rule ?? ""} onChange={(event) => update("rule", event.target.value)} className="h-9" />
          <div className="flex gap-2">
            <Input aria-label="Task ID" placeholder="Task UUID" value={filters.taskId ?? ""} onChange={(event) => update("taskId", event.target.value)} className="h-9 min-w-0" />
            <Button type="submit" className="h-9 px-3"><Search className="size-4" /><span className="sr-only">Apply filters</span></Button>
          </div>
        </form>
      </section>

      {error ? (
        <div className="flex items-start gap-3 rounded-xl border border-red-200 bg-red-50 p-4 text-sm text-red-800">
          <AlertCircle className="mt-0.5 size-4 shrink-0" /> {error}
        </div>
      ) : null}

      {!error && !loading && groups.length === 0 ? (
        <div className="rounded-xl border border-dashed border-[color:var(--apple-separator-strong)] bg-white p-10 text-center">
          <CheckCircle2 className="mx-auto size-7 text-emerald-600" />
          <p className="mt-3 text-sm font-medium text-[color:var(--apple-label)]">No diagnostics match this view.</p>
          <p className="mt-1 text-xs text-[color:var(--apple-secondary-label)]">A producer must submit a complete snapshot before Company OS changes lifecycle state.</p>
        </div>
      ) : null}

      <div className="space-y-3" aria-live="polite" aria-busy={loading}>
        {groups.map(([key, group]) => (
          <details key={key} open className="group overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-white">
            <summary className="flex cursor-pointer list-none items-center gap-3 px-4 py-3 hover:bg-[color:var(--apple-surface-2)]">
              <ChevronRight className="size-4 shrink-0 transition-transform group-open:rotate-90" />
              <TriangleAlert className="size-4 shrink-0 text-amber-600" />
              <span className="min-w-0 flex-1 truncate text-[13px] font-semibold text-[color:var(--apple-label)]">{group.label}</span>
              <span className="rounded-full bg-[color:var(--apple-fill-secondary)] px-2 py-0.5 text-[11px] text-[color:var(--apple-secondary-label)]">
                {group.diagnostics.length} {group.diagnostics.length === 1 ? "finding" : "findings"}
              </span>
            </summary>
            <div className="divide-y divide-[color:var(--apple-separator)] border-t border-[color:var(--apple-separator)]">
              {group.diagnostics.map((diagnostic) => <DiagnosticRow key={diagnostic.id} diagnostic={diagnostic} companyId={companyId} />)}
            </div>
          </details>
        ))}
      </div>
    </div>
  );
}

function Metric({ label, value, icon: Icon }: { label: string; value: number; icon: typeof CircleDot }) {
  return (
    <div className="flex items-center gap-3 border-r border-[color:var(--apple-separator)] p-3.5 last:border-r-0">
      <Icon className="size-4 text-[color:var(--apple-tertiary-label)]" />
      <span><span className="block text-[9.5px] font-semibold uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">{label}</span><span className="text-lg font-semibold">{value}</span></span>
    </div>
  );
}

function FilterSelect({ label, value, options, onChange }: { label: string; value: string; options: readonly string[]; onChange: (value: string) => void }) {
  return (
    <select aria-label={label} value={value} onChange={(event) => onChange(event.target.value)} className="h-9 rounded-md border border-input bg-background px-3 text-sm">
      <option value="">All {label.toLowerCase()}s</option>
      {options.map((option) => <option key={option} value={option}>{option}</option>)}
    </select>
  );
}

function DiagnosticRow({ diagnostic, companyId }: { diagnostic: CompanyDiagnostic; companyId: string }) {
  const span = diagnostic.primary_span;
  const coordinate = `${span.path}:${span.start.line}:${span.start.column}`;
  return (
    <details className="group/row px-4 py-3">
      <summary className="flex cursor-pointer list-none items-start gap-3">
        <FileCode2 className={cn("mt-0.5 size-4 shrink-0", severityTone[diagnostic.severity])} />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-mono text-[12px] font-medium text-[color:var(--apple-label)]">{coordinate}</span>
            <span className={cn("rounded-md border px-1.5 py-0.5 text-[10px] font-semibold", statusTone[diagnostic.lifecycle.status])}>{diagnostic.lifecycle.status}</span>
            <span className="font-mono text-[10px] text-[color:var(--apple-tertiary-label)]">{diagnostic.producer.name}[{diagnostic.producer.rule_id}]</span>
          </div>
          <p className="mt-1 text-[12.5px] leading-5 text-[color:var(--apple-secondary-label)]">{diagnostic.message}</p>
        </div>
        <ChevronRight className="mt-1 size-4 shrink-0 transition-transform group-open/row:rotate-90" />
      </summary>
      <div className="ml-7 mt-3 space-y-3">
        {diagnostic.code_frame ? <CodeFrame diagnostic={diagnostic} /> : null}
        {diagnostic.explanation ? (
          <div className="rounded-lg border border-violet-200 bg-violet-50/70 p-3">
            <div className="flex items-center gap-2 text-[10px] font-semibold uppercase tracking-[0.08em] text-violet-700"><Sparkles className="size-3.5" /> Agent inference</div>
            <p className="mt-1.5 text-[12px] leading-5 text-violet-950">{diagnostic.explanation.text}</p>
            {diagnostic.explanation.proposed_patch_ref ? <Link className="mt-2 inline-flex items-center gap-1 text-[11px] font-medium text-violet-700 underline" href={evidenceHref(diagnostic.explanation.proposed_patch_ref)}>Proposed patch <ExternalLink className="size-3" /></Link> : null}
          </div>
        ) : null}
        {diagnostic.help.length ? <ul className="list-disc space-y-1 pl-5 text-[11.5px] text-[color:var(--apple-secondary-label)]">{diagnostic.help.map((help) => <li key={help}>{help}</li>)}</ul> : null}
        <div className="flex flex-wrap gap-x-4 gap-y-2 text-[11px]">
          <Link href={sourceHref(diagnostic)} className="inline-flex items-center gap-1 font-medium text-primary hover:underline">Source revision <ExternalLink className="size-3" /></Link>
          {diagnostic.links.agent_run_id ? <Link href={`/workspace/companies/${companyId}/runs/${diagnostic.links.agent_run_id}`} className="text-primary hover:underline">Run receipt</Link> : null}
          {diagnostic.links.task_id ? <Link href={`/workspace/issues?task=${diagnostic.links.task_id}`} className="text-primary hover:underline">Responsible task</Link> : null}
          {diagnostic.links.receipt_ref ? <Link href={evidenceHref(diagnostic.links.receipt_ref)} className="text-primary hover:underline">Command receipt</Link> : null}
          {diagnostic.links.raw_output_ref ? <Link href={evidenceHref(diagnostic.links.raw_output_ref)} className="text-primary hover:underline">Raw analyzer output</Link> : null}
          <span className="text-[color:var(--apple-tertiary-label)]">{diagnostic.source.revision} · seen {diagnostic.lifecycle.occurrence_count}×</span>
        </div>
      </div>
    </details>
  );
}

function CodeFrame({ diagnostic }: { diagnostic: CompanyDiagnostic }) {
  const frame = diagnostic.code_frame;
  if (!frame) return null;
  return (
    <div className="overflow-x-auto rounded-lg border border-[color:var(--apple-separator)] bg-[#111827] py-2 font-mono text-[11px] leading-5 text-slate-200">
      {frame.lines.map((line, index) => {
        const lineNumber = frame.start_line + index;
        const primary = lineNumber >= diagnostic.primary_span.start.line && lineNumber <= diagnostic.primary_span.end.line;
        return (
          <div key={lineNumber} className={cn("min-w-max px-3", primary && "bg-red-500/15 text-red-100")}>
            <div className="grid grid-cols-[3.5rem_1fr]">
              <span className="select-none pr-4 text-right text-slate-500">{lineNumber}</span>
              <code className="whitespace-pre">{line || " "}</code>
            </div>
            {lineNumber === diagnostic.primary_span.start.line ? (
              <div className="grid grid-cols-[3.5rem_1fr] text-red-300" aria-label={`Error starts at column ${diagnostic.primary_span.start.column}`}>
                <span />
                <code className="whitespace-pre">{" ".repeat(Math.max(0, diagnostic.primary_span.start.column - 1))}{"^"}{"~".repeat(Math.max(0, diagnostic.primary_span.end.column - diagnostic.primary_span.start.column - 1))}</code>
              </div>
            ) : null}
          </div>
        );
      })}
    </div>
  );
}

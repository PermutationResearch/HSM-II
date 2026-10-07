"use client";

import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Activity, ChevronDown, ChevronRight, CircleStop, DatabaseZap, Radio, Send } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import { isNumberValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";
import {
  fetchTraceQuery,
  LATEST_TRACE_STATEMENT,
  TRACE_RECIPES,
  traceSpansStatement,
  traceStatementForQuestion,
  traceValue,
  shouldRetryTraceQuery,
  type TraceQueryResult,
  type TraceRow,
} from "@/app/lib/trace-investigation";
import {
  consumeTraceStream,
  isCompanySessionAuthError,
  liveSpanResult,
  liveTraceRows,
  reduceTraceStreamEvent,
  traceStreamFailureAction,
  type LiveTraceRuns,
  type TraceStreamState,
} from "@/app/lib/trace-stream";
import { cn } from "@/app/lib/utils";

type Investigation = { id: number; question: string; result?: TraceQueryResult; error?: string; authFailure?: boolean };

function textValue(value: JsonValue | undefined, fallback = "—"): string {
  if (isStringValue(value) && value.trim()) return value;
  if (isNumberValue(value) || value === true || value === false) return String(value);
  return fallback;
}

function traceId(row: TraceRow): string {
  return textValue(traceValue(row, "traceId", "trace_id"), "");
}

function runId(row: TraceRow): string {
  return textValue(traceValue(row, "attributes.hsm.run_id", "run_id"), "");
}

function statusValue(row: TraceRow): string {
  return textValue(traceValue(row, "attributes.hsm.run_status", "status"), "unknown").toLowerCase();
}

function durationLabel(row: TraceRow): string {
  const nanoseconds = Number(traceValue(row, "durationInNanos", "duration_in_nanos"));
  if (!Number.isFinite(nanoseconds) || nanoseconds < 0) return "—";
  const seconds = nanoseconds / 1_000_000_000;
  if (seconds < 1) return `${Math.round(seconds * 1_000)} ms`;
  if (seconds < 60) return `${seconds.toFixed(seconds >= 10 ? 1 : 2)} s`;
  if (seconds < 3_600) return `${(seconds / 60).toFixed(1)} min`;
  return `${(seconds / 3_600).toFixed(1)} h`;
}

function timeLabel(value: JsonValue | undefined): string {
  if (!isStringValue(value)) return "—";
  const time = Date.parse(value);
  if (!Number.isFinite(time)) return value;
  return new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" }).format(time);
}

function statusTone(status: string): string {
  if (status === "success" || status === "completed") return "bg-emerald-500";
  if (status === "error" || status === "failed") return "bg-red-500";
  if (status === "cancelled" || status === "canceled") return "bg-amber-500";
  if (status === "running" || status === "waiting") return "bg-blue-500";
  return "bg-muted-foreground";
}

function GenericResultTable({ result }: { result: TraceQueryResult }) {
  const declared = result.columns.map((column) => column.name).slice(0, 12);
  const names = declared.length > 0 ? declared : Object.keys(result.rows[0] ?? {}).slice(0, 12);
  return (
    <div className="overflow-x-auto border-y border-admin-border">
      <table className="w-full min-w-[34rem] border-collapse text-left text-[12px]">
        <thead>
          <tr className="bg-muted/30 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
            {names.map((name) => <th key={name} className="whitespace-nowrap px-3 py-2 font-medium">{name}</th>)}
          </tr>
        </thead>
        <tbody>
          {result.rows.map((row, index) => (
            <tr key={`${traceId(row)}-${index}`} className="border-t border-admin-border align-top">
              {names.map((name) => (
                <td key={name} className="max-w-[22rem] whitespace-nowrap px-3 py-2 font-mono text-[11px] text-foreground/80">
                  <span className="block max-w-[22rem] truncate" title={textValue(row[name])}>{textValue(row[name])}</span>
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {result.rows.length === 0 ? <p className="px-3 py-6 text-center text-sm text-muted-foreground">No matching spans in this company.</p> : null}
    </div>
  );
}

function SpanSequence({ result }: { result: TraceQueryResult }) {
  return (
    <div className="border-t border-admin-border bg-muted/10 px-4 py-3 md:px-6">
      <p className="mb-2 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">Span sequence</p>
      <div className="space-y-px overflow-hidden rounded border border-admin-border bg-admin-border">
        {result.rows.map((span, index) => {
          const operation = textValue(traceValue(span, "attributes.gen_ai.operation.name"), "span");
          const tool = textValue(traceValue(span, "attributes.gen_ai.tool.name"), "");
          const error = textValue(traceValue(span, "attributes.hsm.error_code"), "");
          return (
            <div
              key={`${textValue(span.spanId)}-${index}`}
              className="grid gap-2 bg-card px-3 py-2 text-[12px] md:grid-cols-[7rem_minmax(12rem,1fr)_7rem_12rem]"
              style={{ paddingLeft: `${12 + (operation === "invoke_agent" ? 0 : 18)}px` }}
            >
              <span className="font-mono text-[10px] uppercase tracking-wide text-muted-foreground">{operation}</span>
              <span className="truncate text-foreground" title={textValue(span.name)}>{textValue(span.name)}</span>
              <span className="font-mono text-muted-foreground">{durationLabel(span)}</span>
              <span className={cn("truncate font-mono text-[10px]", error ? "text-red-400" : "text-muted-foreground")}>
                {error || tool || textValue(traceValue(span, "attributes.gen_ai.request.model"))}
              </span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function ExecutionTracePanel() {
  const { apiBase, companyId, companies } = useWorkspace();
  const scopedCompanyId = companyId ?? "";
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const [live, setLive] = useState(true);
  const [streamState, setStreamState] = useState<TraceStreamState>("connecting");
  const [liveRuns, setLiveRuns] = useState<LiveTraceRuns>(() => new Map());
  const [selectedTraceId, setSelectedTraceId] = useState<string | null>(null);
  const [question, setQuestion] = useState("");
  const [investigations, setInvestigations] = useState<Investigation[]>([]);
  const [asking, setAsking] = useState(false);
  const [checkingCompanyAccess, setCheckingCompanyAccess] = useState(false);
  const [companyAccessRecoveryError, setCompanyAccessRecoveryError] = useState<string | null>(null);
  const [streamRetryKey, setStreamRetryKey] = useState(0);

  const tracesQuery = useQuery({
    queryKey: ["hsm", "trace-flight-recorder", apiBase, companyId],
    enabled: !!companyId,
    queryFn: ({ signal }) => fetchTraceQuery({ apiBase, companyId: scopedCompanyId, statement: LATEST_TRACE_STATEMENT, limit: 100, signal }),
    retry: shouldRetryTraceQuery,
    // Historical reconciliation is deliberately slow. Running work arrives
    // through the authoritative SSE event stream below.
    refetchInterval: (query) => live && !isCompanySessionAuthError(query.state.error) ? 30_000 : false,
  });
  const selectedLiveRun = useMemo(
    () => [...liveRuns.values()].find((run) => run.traceId === selectedTraceId),
    [liveRuns, selectedTraceId],
  );
  const spanQuery = useQuery({
    queryKey: ["hsm", "trace-spans", apiBase, companyId, selectedTraceId],
    enabled: !!companyId && !!selectedTraceId && !selectedLiveRun,
    retry: shouldRetryTraceQuery,
    queryFn: ({ signal }) => fetchTraceQuery({
      apiBase, companyId: scopedCompanyId, statement: traceSpansStatement(selectedTraceId ?? ""), limit: 200, signal,
    }),
  });
  useEffect(() => {
    setLiveRuns(new Map());
    if (!companyId || !live) {
      setStreamState("paused");
      return;
    }
    let stopped = false;
    let controller: AbortController | null = null;
    let retry: ReturnType<typeof setTimeout> | null = null;
    let retryCount = 0;
    const connect = () => {
      if (stopped) return;
      controller = new AbortController();
      setStreamState((state) => state === "live" ? "reconnecting" : "connecting");
      void consumeTraceStream({
        apiBase,
        companyId,
        signal: controller.signal,
        onEvent: (event) => {
          retryCount = 0;
          setStreamState(event.kind === "error" ? "unavailable" : "live");
          setLiveRuns((current) => reduceTraceStreamEvent(current, event));
        },
      }).catch((error: Error) => {
        if (stopped || controller?.signal.aborted) return;
        const action = traceStreamFailureAction(error, retryCount);
        if (action.kind === "attention") {
          setStreamState("attention");
          return;
        }
        if (action.kind === "unavailable") {
          setStreamState("unavailable");
          return;
        }
        setStreamState("reconnecting");
        retryCount += 1;
        retry = setTimeout(connect, action.delayMs);
      });
    };
    connect();
    return () => {
      stopped = true;
      controller?.abort();
      if (retry) clearTimeout(retry);
    };
  }, [apiBase, companyId, live, streamRetryKey]);
  const rows = useMemo(() => {
    const liveRows = liveTraceRows(liveRuns);
    const activeRunIds = new Set(liveRows.map((row) => String(traceValue(row, "attributes.hsm.run_id"))));
    return [...liveRows, ...(tracesQuery.data?.rows ?? []).filter((row) => !activeRunIds.has(runId(row)))];
  }, [liveRuns, tracesQuery.data?.rows]);
  const displayedSpans = selectedLiveRun ? liveSpanResult(selectedLiveRun) : spanQuery.data;
  const runningCount = [...liveRuns.values()].filter((run) => run.status === "running").length;
  const observedLabel = useMemo(() => timeLabel(tracesQuery.data?.observedAt), [tracesQuery.data?.observedAt]);
  const companyAccessNeedsAttention = streamState === "attention"
    || isCompanySessionAuthError(tracesQuery.error)
    || isCompanySessionAuthError(spanQuery.error)
    || investigations.some((item) => item.authFailure === true);

  const ask = async (prompt = question) => {
    const clean = prompt.trim();
    if (!clean || !companyId || asking) return;
    const id = Date.now();
    setQuestion("");
    setAsking(true);
    setInvestigations((current) => [...current, { id, question: clean }]);
    try {
      const result = await fetchTraceQuery({ apiBase, companyId: scopedCompanyId, statement: traceStatementForQuestion(clean), limit: 100 });
      setInvestigations((current) => current.map((item) => item.id === id ? { ...item, result } : item));
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const authFailure = error instanceof Error && isCompanySessionAuthError(error);
      setInvestigations((current) => current.map((item) => item.id === id ? { ...item, error: message, authFailure } : item));
    } finally {
      setAsking(false);
    }
  };

  const reconnectCompanyAccess = async () => {
    if (checkingCompanyAccess) return;
    setCheckingCompanyAccess(true);
    setCompanyAccessRecoveryError(null);
    try {
      const response = await fetch("/api/company-session", {
        cache: "no-store",
        credentials: "include",
      });
      const raw: unknown = await response.json().catch(() => null);
      const body = isRecordValue(raw) ? raw : {};
      if (!response.ok || body.active !== true) {
        throw new Error(isStringValue(body.error)
          ? body.error
          : "We couldn’t verify this company session. Choose the company again or ask a company admin for help.");
      }
      const history = await tracesQuery.refetch();
      if (history.error) throw history.error;
      if (selectedTraceId && !selectedLiveRun) {
        const spans = await spanQuery.refetch();
        if (spans.error) throw spans.error;
      }
      setInvestigations((current) => current.map((item) => item.authFailure
        ? { ...item, authFailure: false, error: "Access is restored. Ask this question again to refresh its results." }
        : item));
      setStreamRetryKey((value) => value + 1);
    } catch (error) {
      setCompanyAccessRecoveryError(error instanceof Error ? error.message : String(error));
    } finally {
      setCheckingCompanyAccess(false);
    }
  };

  return (
    <div className="space-y-8">
      <section className="overflow-hidden rounded-lg border border-admin-border bg-card" aria-labelledby="live-traces-heading">
        <div className="flex flex-col gap-4 border-b border-admin-border px-4 py-4 md:flex-row md:items-center md:justify-between md:px-6">
          <div>
            <div className="flex items-center gap-2">
              <Radio className={cn("size-3.5", streamState === "live" ? "text-emerald-500" : streamState === "attention" ? "text-amber-400" : streamState === "unavailable" ? "text-red-400" : "text-muted-foreground")} aria-hidden />
              <h2 id="live-traces-heading" className="font-serif text-xl font-semibold tracking-tight">Flight recorder</h2>
            </div>
            <p className="mt-1 text-[12px] text-muted-foreground">
              {streamState === "connecting" ? "Connecting to live span stream…"
                : streamState === "reconnecting" ? "Reconnecting to live span stream…"
                  : streamState === "attention" ? "Company access needs attention"
                  : streamState === "unavailable" ? `Live span stream unavailable · ${rows.length} historical runs`
                    : `${rows.length} recent runs · ${runningCount} live · history observed ${observedLabel}`}
            </p>
          </div>
          <div className="flex items-center gap-2">
            <Button type="button" variant="outline" size="sm" onClick={() => setLive((value) => !value)}>
              {live ? <CircleStop className="mr-1.5 size-3.5" /> : <Activity className="mr-1.5 size-3.5" />}
              {live ? "Pause live" : "Resume live"}
            </Button>
            <Button type="button" variant="ghost" size="sm" onClick={() => void tracesQuery.refetch()} disabled={tracesQuery.isFetching}>Refresh</Button>
          </div>
        </div>

        {companyAccessNeedsAttention ? <div role="alert" className="mx-4 mt-4 flex flex-col gap-3 border border-amber-500/30 bg-amber-500/5 px-4 py-3 text-sm md:mx-6 md:flex-row md:items-center md:justify-between">
          <div>
            <p className="font-medium text-amber-100">Your company session needs attention</p>
            <p className="mt-1 max-w-2xl text-[12px] leading-relaxed text-amber-100/70">We tried renewing access once. Reconnect here to check your company membership and reload trace history. If access still fails, ask a company admin to confirm this device.</p>
            {companyAccessRecoveryError ? <p className="mt-2 text-[12px] text-amber-100">{companyAccessRecoveryError}</p> : null}
          </div>
          <Button type="button" variant="outline" size="sm" onClick={() => void reconnectCompanyAccess()} disabled={checkingCompanyAccess}>
            {checkingCompanyAccess ? "Checking access…" : "Reconnect access"}
          </Button>
        </div> : null}

        {!companyId ? (
          <p className="px-6 py-12 text-center text-sm text-muted-foreground">Select a company to open its trace recorder.</p>
        ) : tracesQuery.error ? (
          companyAccessNeedsAttention ? null : <div className="m-4 border border-amber-500/30 bg-amber-500/5 px-4 py-3 text-sm text-amber-200 md:m-6">
            <p className="font-medium">Trace projection unavailable</p>
            <p className="mt-1 text-amber-200/70">{tracesQuery.error instanceof Error ? tracesQuery.error.message : "OpenSearch could not be read."}</p>
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full min-w-[68rem] border-collapse text-left">
              <thead><tr className="bg-muted/30 font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
                <th className="w-10 px-4 py-2"><span className="sr-only">Open</span></th>
                {['Run / trace', 'Agent', 'State', 'Duration', 'Spans', 'Quality', 'Observed'].map((label) => (
                  <th key={label} className={cn("px-2 py-2 font-medium", label === 'Observed' && "px-4 text-right")}>{label}</th>
                ))}
              </tr></thead>
              <tbody>
                {rows.map((row, index) => {
                  const id = traceId(row); const run = runId(row); const expanded = id !== "" && selectedTraceId === id;
                  const status = statusValue(row);
                  const agent = textValue(traceValue(row, "attributes.gen_ai.agent.name"), textValue(row.name));
                  const verdict = textValue(traceValue(row, "attributes.eval.verdict"));
                  const score = traceValue(row, "attributes.eval.score");
                  return (
                    <tr key={`${id}-${index}`} className="group border-t border-admin-border"><td colSpan={8} className="p-0">
                      <div className="grid grid-cols-[2.5rem_minmax(14rem,1.4fr)_minmax(10rem,1fr)_8rem_7rem_5rem_8rem_8rem] items-center text-[12px] transition-colors group-hover:bg-muted/20">
                        <button type="button" className="flex h-12 items-center justify-center text-muted-foreground hover:text-foreground"
                          aria-expanded={expanded} aria-label={expanded ? `Close trace ${id}` : `Open trace ${id}`}
                          onClick={() => setSelectedTraceId(expanded ? null : id)} disabled={!/^[0-9a-f]{32}$/i.test(id)}>
                          {expanded ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                        </button>
                        <div className="min-w-0 px-2 py-2">
                          {run && companySlug ? <Link href={companyScopedRunHref(companySlug, run)} className="block truncate font-medium text-foreground hover:underline">{run}</Link>
                            : <span className="block truncate font-medium text-foreground">{run || textValue(row.name)}</span>}
                          <span className="block truncate font-mono text-[10px] text-muted-foreground">trace {id || "unavailable"}</span>
                        </div>
                        <span className="truncate px-2 text-foreground/80" title={agent}>{agent}</span>
                        <span className="flex items-center gap-2 px-2 font-mono text-[10px] uppercase tracking-wide"><span className={cn("size-1.5 rounded-full", statusTone(status))} />{status}</span>
                        <span className="px-2 font-mono text-muted-foreground">{durationLabel(row)}</span>
                        <span className="px-2 font-mono text-muted-foreground">{textValue(traceValue(row, "attributes.hsm.child_span_count"), "0")}</span>
                        <span className="px-2 font-mono text-[10px] uppercase text-muted-foreground">{verdict}{isNumberValue(score) ? ` · ${score.toFixed(2)}` : ""}</span>
                        <span className="px-4 text-right font-mono text-[10px] text-muted-foreground">{timeLabel(traceValue(row, "endTime"))}</span>
                      </div>
                      {expanded ? (!selectedLiveRun && spanQuery.isLoading) ? <div className="border-t border-admin-border px-6 py-4 text-sm text-muted-foreground">Loading span sequence…</div>
                        : spanQuery.error ? <div className="border-t border-admin-border px-6 py-4 text-sm text-red-400">{spanQuery.error instanceof Error ? spanQuery.error.message : "Span query failed"}</div>
                          : displayedSpans ? <SpanSequence result={displayedSpans} /> : null : null}
                    </td></tr>
                  );
                })}
              </tbody>
            </table>
            {!tracesQuery.isLoading && !tracesQuery.error && rows.length === 0 ? <div className="flex flex-col items-center px-6 py-16 text-center">
              <DatabaseZap className="size-6 text-muted-foreground" /><p className="mt-3 text-sm font-medium">No projected traces yet</p>
              <p className="mt-1 max-w-md text-[12px] leading-relaxed text-muted-foreground">Start a governed run. Running spans stream here immediately; completed history reconciles from OpenSearch.</p>
            </div> : null}
          </div>
        )}
      </section>

      <section className="overflow-hidden rounded-lg border border-admin-border bg-card" aria-labelledby="trace-debugger-heading">
        <div className="border-b border-admin-border px-4 py-4 md:px-6">
          <p className="pc-page-eyebrow">Chat debugger</p>
          <h2 id="trace-debugger-heading" className="mt-1 font-serif text-xl font-semibold tracking-tight">Ask the trace fleet</h2>
          <p className="mt-1 max-w-2xl text-[12px] leading-relaxed text-muted-foreground">Ask in plain language or paste a PPL pipeline. Results stay inside the selected company and can pivot into the authoritative run receipt.</p>
          <div className="mt-3 flex flex-wrap gap-2">{TRACE_RECIPES.map((recipe) => (
            <button key={recipe.id} type="button" className="rounded-full border border-admin-border px-3 py-1 font-mono text-[10px] uppercase tracking-wide text-muted-foreground transition-colors hover:border-foreground/30 hover:text-foreground"
              onClick={() => void ask(recipe.question)} disabled={!companyId || asking}>{recipe.label}</button>
          ))}</div>
        </div>
        <div className="max-h-[38rem] space-y-5 overflow-y-auto px-4 py-5 md:px-6" aria-live="polite">
          {investigations.length === 0 ? <div className="grid min-h-32 place-items-center border border-dashed border-admin-border px-6 text-center">
            <div><p className="text-sm font-medium">Start with a failure shape</p><p className="mt-1 text-[12px] text-muted-foreground">Try “Which traces called a model but no tool?” or paste a bounded PPL query.</p></div>
          </div> : investigations.map((item) => <div key={item.id} className="space-y-3">
            <div className="ml-auto max-w-[85%] rounded-lg bg-foreground px-3 py-2 text-sm text-background">{item.question}</div>
            <div className="max-w-full border-l-2 border-foreground/20 pl-3">
              {!item.result && !item.error ? <p className="font-mono text-[11px] text-muted-foreground">Tracing the evidence…</p>
                : item.error ? <p className="text-sm text-red-400">{item.error}</p>
                  : item.result ? <div className="space-y-2"><p className="text-sm text-foreground">Found {item.result.rowCount} matching row{item.result.rowCount === 1 ? "" : "s"} in the selected company.</p>
                    <GenericResultTable result={item.result} /><p className="font-mono text-[10px] text-muted-foreground">read-only · observed {timeLabel(item.result.observedAt)}{item.result.truncated ? " · bounded result" : ""}</p></div> : null}
            </div>
          </div>)}
        </div>
        <form className="flex gap-2 border-t border-admin-border bg-muted/10 p-3 md:px-6" onSubmit={(event) => { event.preventDefault(); void ask(); }}>
          <Input value={question} onChange={(event) => setQuestion(event.target.value)} placeholder="Ask why runs fail, loop, slow down, or skip tools…"
            className="h-10 flex-1 border-admin-border bg-background text-sm" aria-label="Trace investigation question" />
          <Button type="submit" className="h-10" disabled={!companyId || !question.trim() || asking}><Send className="mr-1.5 size-3.5" />Ask</Button>
        </form>
      </section>
    </div>
  );
}

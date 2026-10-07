"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronRight, LoaderCircle } from "lucide-react";
import {
  DELEGATED_CHILD_LOG_PAGE_SIZE,
  childLogReferenceMatchesCompany,
  fetchDelegatedChildLogPage,
  safeChildEventPayload,
  type ChildRunEvent,
  type DelegatedChildReceipt,
} from "@/app/lib/delegated-child-log";

function formatTimestamp(value: string | null): string | null {
  if (!value) return null;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? new Date(parsed).toLocaleString() : value;
}

function EventMetadata({ event }: { event: ChildRunEvent }) {
  const details = [
    event.phase ? `phase ${event.phase}` : null,
    event.toolName ? `tool ${event.toolName}` : null,
    event.lane,
    event.backend,
    event.model,
    event.provider,
    event.durationMs === null ? null : `${event.durationMs} ms`,
    event.errorCode ? `error ${event.errorCode}` : null,
    event.fallbackReason ? `fallback ${event.fallbackReason}` : null,
  ].filter((part): part is string => Boolean(part));
  const usage = event.totalTokens === null ? null : `${event.totalTokens.toLocaleString()} tokens`;
  const payload = safeChildEventPayload(event.payload);

  return (
    <article className="border-t border-[#252525] py-2.5 first:border-t-0">
      <div className="flex min-w-0 items-baseline gap-2">
        <span className="shrink-0 font-mono text-[10px] text-[#777777]">#{event.eventSeq}</span>
        <span className="min-w-0 truncate font-mono text-[11px] text-[#dedede]">{event.eventType}</span>
        {event.timestamp ? (
          <time
            dateTime={event.timestamp}
            className="ml-auto shrink-0 font-sans text-[10px] text-[#666666]"
          >
            {formatTimestamp(event.timestamp)}
          </time>
        ) : null}
      </div>
      {details.length > 0 || usage || event.costUsd !== null ? (
        <p className="mt-1 break-words font-sans text-[10px] leading-relaxed text-[#858585]">
          {[...details, usage, event.costUsd === null ? null : `$${event.costUsd.toFixed(4)}`]
            .filter((part): part is string => Boolean(part))
            .join(" · ")}
        </p>
      ) : null}
      {payload ? (
        <details className="mt-1.5 text-[10px] text-[#858585]">
          <summary className="w-fit cursor-pointer select-none underline decoration-[#454545] underline-offset-2 hover:text-[#c4c4c4]">
            Show event payload
          </summary>
          <pre className="mt-1 max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-sm bg-[#080808] p-2 font-mono text-[10px] leading-relaxed text-[#a9a9a9]">
            {payload}
          </pre>
        </details>
      ) : null}
    </article>
  );
}

export function DelegatedChildLogDisclosure({
  receipt,
  selectedCompanyId,
}: {
  receipt: DelegatedChildReceipt;
  selectedCompanyId: string | null;
}) {
  const reference = receipt.reference;
  const referenceKey = `${reference.companyId}:${reference.runId}:${reference.afterSeq}:${reference.throughSeq}`;
  const companyMatches = childLogReferenceMatchesCompany(reference, selectedCompanyId);
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loaded, setLoaded] = useState(false);
  const [events, setEvents] = useState<ChildRunEvent[]>([]);
  const [nextAfterSeq, setNextAfterSeq] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const controllerRef = useRef<AbortController | null>(null);

  useEffect(() => {
    controllerRef.current?.abort();
    setOpen(false);
    setLoading(false);
    setLoaded(false);
    setEvents([]);
    setNextAfterSeq(null);
    setError(null);
  }, [referenceKey, selectedCompanyId]);

  useEffect(() => () => controllerRef.current?.abort(), []);

  const loadPage = useCallback(async (afterSeq: number, replace: boolean) => {
    if (!companyMatches || loading) return;
    const controller = new AbortController();
    controllerRef.current?.abort();
    controllerRef.current = controller;
    setLoading(true);
    setError(null);
    try {
      const page = await fetchDelegatedChildLogPage(reference, selectedCompanyId, afterSeq, {
        signal: controller.signal,
        limit: DELEGATED_CHILD_LOG_PAGE_SIZE,
      });
      if (controller.signal.aborted) return;
      setEvents((current) => {
        const merged = replace ? page.events : [...current, ...page.events];
        return merged.sort((left, right) => left.eventSeq - right.eventSeq);
      });
      setNextAfterSeq(page.nextAfterSeq);
      setLoaded(true);
    } catch (requestError) {
      if (!controller.signal.aborted) {
        setError(requestError instanceof Error ? requestError.message : "Child log could not be loaded");
      }
    } finally {
      if (controllerRef.current === controller) {
        controllerRef.current = null;
        setLoading(false);
      }
    }
  }, [companyMatches, loading, reference, selectedCompanyId]);

  const runLabel = useMemo(() => `${reference.runId.slice(0, 8)}…${reference.runId.slice(-4)}`, [reference.runId]);

  return (
    <section className="ml-7 mt-2 w-full max-w-[min(100%,560px)] border-l border-[#393939] pl-3">
      {!companyMatches ? (
        <p className="py-1 font-sans text-[10px] text-amber-200/80">
          Child log unavailable because its company does not match the selected workspace.
        </p>
      ) : (
        <>
          <div className="flex min-w-0 items-center gap-2">
            <button
              type="button"
              aria-expanded={open}
              onClick={() => {
                const nextOpen = !open;
                setOpen(nextOpen);
                if (nextOpen && !loaded && !loading) void loadPage(reference.afterSeq, true);
              }}
              className="inline-flex min-w-0 items-center gap-1.5 py-1 font-sans text-[11px] text-[#c6c6c6] hover:text-white focus-visible:outline focus-visible:outline-1 focus-visible:outline-offset-2 focus-visible:outline-[#8b949e]"
            >
              <ChevronRight className={`size-3 shrink-0 transition-transform ${open ? "rotate-90" : ""}`} aria-hidden />
              <span>{open ? "Hide child log" : "View child log"}</span>
              <span className="font-mono text-[10px] text-[#747474]">{runLabel}</span>
            </button>
            <span className="ml-auto shrink-0 font-mono text-[9px] text-[#696969]">
              {reference.throughSeq === reference.afterSeq
                ? `empty range after #${reference.afterSeq}`
                : `seq ${reference.afterSeq + 1}–${reference.throughSeq}`}
            </span>
          </div>
          <p className="mb-1 font-sans text-[10px] leading-relaxed text-[#858585]">
            {receipt.workflowRole ?? receipt.role}: {receipt.summary}
          </p>
          {open ? (
            <div className="pb-2">
              {loading && events.length === 0 ? (
                <p className="flex items-center gap-1.5 py-2 font-sans text-[10px] text-[#828282]" role="status">
                  <LoaderCircle className="size-3 animate-spin" aria-hidden /> Loading child events…
                </p>
              ) : null}
              {error ? (
                <div className="flex items-center justify-between gap-3 py-2">
                  <p className="font-sans text-[10px] text-[#ff938a]" role="alert">{error}</p>
                  <button
                    type="button"
                    onClick={() => void loadPage(events.at(-1)?.eventSeq ?? reference.afterSeq, events.length === 0)}
                    className="shrink-0 font-sans text-[10px] text-[#c6c6c6] underline underline-offset-2"
                  >
                    Retry
                  </button>
                </div>
              ) : null}
              {loaded && events.length === 0 ? (
                <p className="py-2 font-sans text-[10px] text-[#777777]">No events in the captured range.</p>
              ) : null}
              {events.map((event) => <EventMetadata key={event.eventSeq} event={event} />)}
              {nextAfterSeq !== null ? (
                <button
                  type="button"
                  disabled={loading}
                  onClick={() => void loadPage(nextAfterSeq, false)}
                  className="mt-2 rounded-sm border border-[#343434] px-2 py-1 font-sans text-[10px] text-[#c6c6c6] hover:border-[#606060] hover:text-white disabled:cursor-wait disabled:opacity-50"
                >
                  {loading ? "Loading…" : `Load next ${DELEGATED_CHILD_LOG_PAGE_SIZE} events`}
                </button>
              ) : null}
              {loading && events.length > 0 ? (
                <span className="ml-2 font-sans text-[10px] text-[#777777]" role="status">Loading…</span>
              ) : null}
            </div>
          ) : null}
        </>
      )}
    </section>
  );
}

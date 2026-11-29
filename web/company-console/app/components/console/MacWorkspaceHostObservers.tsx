"use client";

import { useEffect, useState } from "react";
import { Badge } from "@/app/components/ui/badge";
import { macObserverDisplayStatus, type MacObserverObservation, type MacObserverReason, type MacObserverSource,
  type MacObserverStatus, type MacWorkspaceHostObservers as ObserverSnapshot } from "@/app/lib/macos-workspace-host-observers";

type Props = {
  companyId: string | null; snapshot?: ObserverSnapshot; loading: boolean; refreshing: boolean;
  error: string | null; nowMs?: number;
};

const SOURCE_LABELS = {
  owned_process_lifecycle: "Owned leader lifecycle", explicit_proxy_decisions: "Completed owned CONNECT requests",
} satisfies Record<MacObserverSource, string>;
const STATUS_LABELS = {
  reported: "Observing · host reported", stale: "Report stale", unavailable: "Observer unavailable",
  stopped: "Observer stopped", credential_inactive: "Credential inactive or expired",
} satisfies Record<MacObserverStatus, string>;
const REASON_LABELS = {
  source_missing: "Source missing", source_stale: "Source stale", source_scope_mismatch: "Source scope mismatch",
  source_replaced: "Source replaced", source_truncated: "Source truncated", source_malformed: "Source malformed",
  source_limit_exceeded: "Source limit exceeded", observer_failed: "Observer failed",
} satisfies Record<MacObserverReason, string>;

function eventLabel(observation: MacObserverObservation): string {
  if (observation.kind === "observer_status") return `${SOURCE_LABELS[observation.source]}: ${observation.state}`;
  if (observation.kind === "owned_process_lifecycle") {
    const role = observation.role === "workspace_leader" ? "Workspace leader" : "Proxy leader";
    return `${role} ${observation.phase === "spawned" ? "spawned" : `exited (${observation.exit_code})`} · PID ${observation.pid}`;
  }
  const labels = { connect_completed: "CONNECT completed", policy_denied: "Proxy policy denied", authentication_denied: "Proxy authentication denied", proxy_failed: "Proxy request failed" };
  return `${labels[observation.outcome]} · HTTP ${observation.http_status}`;
}

function ObservedTime({ milliseconds }: { milliseconds: number }) {
  const date = new Date(milliseconds);
  if (!Number.isFinite(date.getTime())) return <span>{milliseconds} ms (outside displayable date range)</span>;
  const iso = date.toISOString();
  return <time dateTime={iso}>{iso}</time>;
}

export function MacWorkspaceHostObservers({ companyId, snapshot, loading, refreshing, error, nowMs }: Props) {
  const [clockMs, setClockMs] = useState(() => Date.now());
  useEffect(() => {
    if (nowMs !== undefined) return;
    setClockMs(Date.now());
    const timer = setInterval(() => setClockMs(Date.now()), 1_000);
    return () => clearInterval(timer);
  }, [nowMs]);
  const unavailable = error || (snapshot && snapshot.companyId !== companyId);
  return <section aria-labelledby="mac-host-observers-title" aria-busy={loading || refreshing} className="border-t border-border pt-4">
    <h3 id="mac-host-observers-title" className="text-sm font-medium">Owned Mac observers</h3>
    {!companyId ? <p className="mt-2 text-xs text-muted-foreground">Select a company to inspect observer reports.</p>
      : loading || refreshing ? <p className="mt-2 text-xs text-muted-foreground" role="status">{refreshing ? "Refreshing observer reports…" : "Loading observer reports…"}</p>
        : unavailable || !snapshot ? <p className="mt-2 text-xs text-destructive" role="alert">Observer reports are unavailable. Refresh to retry.</p>
          : <div className="mt-3 space-y-3 text-xs">
            <p className="leading-5 text-muted-foreground">Coverage is limited to owned leader lifecycle and completed CONNECT requests through the owned proxy. Descendant exec/fork and system-wide process, file and network coverage are excluded. Authenticated host reports do not attest enforcement. Runtime integration remains blocked.</p>
            <p className="text-muted-foreground">Only listed source reports are available. Missing source reports do not establish coverage.</p>
            {snapshot.sources.length === 0 ? <p className="text-muted-foreground">No current observer report is available. Event history alone does not establish coverage.</p>
              : <ul className="space-y-2">{snapshot.sources.map(source => {
                const status = macObserverDisplayStatus(source, nowMs ?? clockMs);
                return <li key={`${source.workspaceId}:${source.hostId}:${source.observerSource}`} className="min-w-0 rounded border border-border p-3">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-medium">{SOURCE_LABELS[source.observerSource]}</span>
                    <Badge variant={status === "stale" || status === "unavailable" ? "destructive" : "outline"}>{STATUS_LABELS[status]}</Badge>
                  </div>
                  <p className="mt-2 break-all font-mono text-muted-foreground">Host {source.hostId} · Workspace {source.workspaceId}</p>
                  <p className="mt-1 break-all font-mono text-muted-foreground">Observer {source.observerId}</p>
                  <p className="mt-1 text-muted-foreground">Observed <ObservedTime milliseconds={source.observedAtMs} /> · Authenticated host report</p>
                  <p className="mt-1 text-muted-foreground">Received <time dateTime={source.receivedAt}>{source.receivedAt}</time></p>
                  {source.reason ? <p className="mt-1">{REASON_LABELS[source.reason]}</p> : null}
                  {!source.credentialActive ? <p className="mt-1 text-muted-foreground">Historical report · credential inactive or expired</p> : null}
                </li>;
              })}</ul>}
            <section aria-labelledby="mac-observer-history-title">
              <h4 id="mac-observer-history-title" className="font-medium">Recorded observer events</h4>
              {snapshot.events.length === 0 ? <p className="mt-2 text-muted-foreground">No observer events in this view. This does not establish that no activity occurred.</p>
                : <ol className="mt-2 divide-y divide-border">{snapshot.events.map(event => <li key={`${event.workspaceId}:${event.hostId}:${event.eventId}`} className="min-w-0 py-2">
                  <p className="font-medium">{eventLabel(event.observation)}</p>
                  <p className="mt-1 break-all font-mono text-muted-foreground">Host {event.hostId} · Observer {event.observation.observer_id}</p>
                  <p className="mt-1 text-muted-foreground"><ObservedTime milliseconds={event.observedAtMs} /> · Authenticated host report</p>
                  {event.observation.kind === "proxy_decision" ? <p className="mt-1 break-words text-muted-foreground">{event.observation.destination_host
                    ? `${event.observation.destination_host}:${event.observation.destination_port}` : "Destination omitted"} · Request {event.observation.request_bytes} bytes · Reply {event.observation.reply_bytes} bytes</p> : null}
                  {event.observation.kind === "observer_status" && event.observation.reason ? <p className="mt-1">{REASON_LABELS[event.observation.reason]}</p> : null}
                  {!event.credentialActive ? <p className="mt-1 text-muted-foreground">Historical report · credential inactive or expired</p> : null}
                </li>)}</ol>}
            </section>
            <p className="text-muted-foreground" role="note">View limit: {snapshot.completeness.limit} source states and {snapshot.completeness.limit} events. Showing {snapshot.completeness.sourceStatesReturned} source states and {snapshot.completeness.eventsReturned} events.
              {snapshot.completeness.sourceStatesTruncated ? " More source states are outside this bounded view." : " Source states are not truncated."}
              {snapshot.completeness.eventsTruncated ? " Older events are outside this bounded view." : " Event history is not truncated."}</p>
          </div>}
  </section>;
}

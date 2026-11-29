"use client";

import { Badge } from "@/app/components/ui/badge";
import type { MacHostGapReason, MacHostObservation, MacHostSyncStatus, MacWorkspaceHostStatus as HostStatus } from "@/app/lib/macos-workspace-host-status";

type Props = {
  companyId: string | null;
  snapshot?: HostStatus;
  loading: boolean;
  refreshing: boolean;
  error: string | null;
};

const STATUS_LABELS = {
  not_connected: "Not connected", reported: "Configuration reported", mismatch: "Configuration mismatch", stale: "Report stale",
} satisfies Record<MacHostSyncStatus, string>;
const GAP_LABELS = {
  process_observation_unavailable: "Process observation unavailable",
  proxy_observation_unavailable: "Proxy observation unavailable",
  policy_fetch_failed: "Policy fetch failed",
  artifact_read_failed: "Artifact read failed",
  upload_failed: "Report upload failed",
} satisfies Record<MacHostGapReason, string>;

function eventLabel(observation: MacHostObservation): string {
  switch (observation.kind) {
    case "collector_heartbeat": return "Collector heartbeat";
    case "policy_cached": return "Desired policy cached";
    case "observation_gap": return GAP_LABELS[observation.reason];
  }
}

export function MacWorkspaceHostStatus({ companyId, snapshot, loading, refreshing, error }: Props) {
  const unavailable = error || (snapshot && snapshot.companyId !== companyId);
  return <section aria-labelledby="mac-host-reports-title" aria-busy={loading || refreshing}
    className="border-t border-border pt-4">
    <h3 id="mac-host-reports-title" className="text-sm font-medium">Authenticated host reports</h3>
    {!companyId ? <p className="mt-2 text-xs text-muted-foreground">Select a company to inspect host reports.</p>
      : loading || refreshing ? <p className="mt-2 text-xs text-muted-foreground" role="status">{refreshing ? "Refreshing host reports…" : "Loading host reports…"}</p>
        : unavailable || !snapshot ? <p className="mt-2 text-xs text-destructive" role="alert">Host reports are unavailable. Refresh to retry.</p>
          : <div className="mt-3 space-y-4">
            <p className="text-xs leading-5 text-muted-foreground">These reports come from scoped host credentials. Reported configuration and cached policy do not establish that a Mac enforced them. Runtime integration remains blocked.</p>
            <section aria-labelledby="mac-host-sync-title">
              <h4 id="mac-host-sync-title" className="text-xs font-medium">Host policy acknowledgements</h4>
              {snapshot.sync.acks.length === 0 ? <p className="mt-2 text-xs text-muted-foreground">No authenticated host acknowledgement is available.</p>
                : <ul className="mt-2 space-y-2">{snapshot.sync.acks.map(ack => <li key={`${ack.workspaceId}:${ack.hostId}`}
                  className="min-w-0 rounded border border-border p-3 text-xs">
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="break-all font-mono">Host {ack.hostId}</span>
                    <Badge variant={ack.status === "mismatch" || ack.status === "stale" ? "destructive" : "outline"}>{STATUS_LABELS[ack.status]}</Badge>
                  </div>
                  {!ack.credentialActive ? <p className="mt-2 text-muted-foreground">Historical report · credential inactive or expired</p> : null}
                  <dl className="mt-2 grid gap-1 text-muted-foreground">
                    <div><dt>Workspace</dt><dd className="break-all font-mono">{ack.workspaceId}</dd></div>
                    <div><dt>Reported revision</dt><dd className="break-all font-mono">{ack.revisionId}</dd></div>
                    <div><dt>Policy digest</dt><dd className="break-all font-mono">{ack.policyDigest}</dd></div>
                    <div><dt>Received</dt><dd><time dateTime={ack.receivedAt}>{ack.receivedAt}</time></dd></div>
                  </dl>
                </li>)}</ul>}
            </section>
            <section aria-labelledby="mac-host-observations-title">
              <h4 id="mac-host-observations-title" className="text-xs font-medium">Host collector observations</h4>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">A heartbeat reports collector liveness. Process, file, network and proxy enforcement coverage is not established by this transport.</p>
              {snapshot.telemetry.events.length === 0 ? <p className="mt-2 text-xs text-muted-foreground">No host observations are available.</p>
                : <ol className="mt-2 divide-y divide-border">{snapshot.telemetry.events.map(event => <li
                  key={`${event.workspaceId}:${event.hostId}:${event.eventId}`} className="min-w-0 py-2 text-xs">
                  <p className="font-medium">{eventLabel(event.observation)}</p>
                  <p className="mt-1 break-all font-mono text-muted-foreground">Host {event.hostId}</p>
                  <p className="mt-1 text-muted-foreground"><time dateTime={new Date(event.observedAtMs).toISOString()}>{new Date(event.observedAtMs).toISOString()}</time> · Authenticated host report</p>
                  {!event.credentialActive ? <p className="mt-1 text-muted-foreground">Historical report · credential inactive or expired</p> : null}
                  {event.observation.kind === "policy_cached" ? <p className="mt-1 break-all font-mono text-muted-foreground">Cached revision {event.observation.revision_id}</p> : null}
                </li>)}</ol>}
            </section>
            {snapshot.completeness.truncated ? <p className="text-xs text-muted-foreground" role="note">Showing {snapshot.completeness.acksReturned} acknowledgements and {snapshot.completeness.eventsReturned} host observations; older records are outside this bounded view.</p> : null}
          </div>}
  </section>;
}

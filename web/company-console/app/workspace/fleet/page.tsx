"use client";

import { useCallback, useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";

type HeartbeatWorkers = {
  status?: string | null;
  registered?: number | null;
  failing?: number | null;
};

type Heartbeat = {
  uptime_seconds?: number;
  postgres_ok?: boolean;
  workers?: HeartbeatWorkers | null;
  runs_by_status?: Record<string, number>;
  profile?: string | null;
  image_digest?: string | null;
};

type FleetInstall = {
  install_id: string;
  first_seen_at: string;
  last_seen_at: string;
  app_version: string | null;
  os: string | null;
  arch: string | null;
  last_event_type: string | null;
  last_heartbeat: Heartbeat | null;
  event_count: number;
};

type FleetResponse = {
  schema: string;
  collector: boolean;
  totals: { installs: number; active_24h: number; events_24h: number };
  installs: FleetInstall[];
};

const STALE_AFTER_MS = 2 * 60 * 60 * 1000;

function ageLabel(iso: string, now: number): string {
  const ms = now - Date.parse(iso);
  if (!Number.isFinite(ms) || ms < 0) return "just now";
  const minutes = Math.floor(ms / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.floor(hours / 24)} d ago`;
}

function uptimeLabel(seconds: number | undefined): string {
  if (seconds === undefined) return "—";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min`;
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)} h`;
  return `${Math.floor(seconds / 86_400)} d`;
}

type HealthVerdict = { text: string; tone: string };

function healthLabel(install: FleetInstall, now: number): HealthVerdict {
  const stale = now - Date.parse(install.last_seen_at) > STALE_AFTER_MS;
  if (stale) return { text: "silent", tone: "text-muted-foreground" };
  const beat = install.last_heartbeat;
  if (!beat) return { text: "no heartbeat yet", tone: "text-muted-foreground" };
  if (beat.postgres_ok === false) return { text: "postgres down", tone: "text-destructive" };
  const failing = beat.workers?.failing ?? 0;
  if (failing > 0) return { text: `${failing} worker(s) failing`, tone: "text-amber-600" };
  return { text: "healthy", tone: "text-emerald-600" };
}

function runsSummary(runs: Record<string, number> | undefined): string {
  if (!runs) return "—";
  const entries = Object.entries(runs);
  if (entries.length === 0) return "0";
  return entries.map(([status, count]) => `${count} ${status}`).join(", ");
}

export default function WorkspaceFleetPage() {
  const { apiBase } = useWorkspace();
  const [data, setData] = useState<FleetResponse | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [now, setNow] = useState(() => Date.now());

  const load = useCallback(async () => {
    setErr(null);
    setLoading(true);
    try {
      const r = await fetch(`${apiBase}/api/fleet`);
      if (!r.ok) throw new Error(`fleet ${r.status}`);
      // SAFETY: `/api/fleet` proxies the Rust owner of hsm.fleet_telemetry.summary.v1 unchanged.
      const j = (await r.json()) as FleetResponse;
      setData(j);
      setNow(Date.now());
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
      setData(null);
    } finally {
      setLoading(false);
    }
  }, [apiBase]);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <div className="space-y-6 p-6">
      <div className="flex items-center justify-between">
        <div>
          <h1 className="text-2xl font-semibold">Fleet</h1>
          <p className="text-sm text-muted-foreground">
            Opted-in installs reporting anonymous health telemetry to this collector. Nothing here
            is content: versions, heartbeats, and counters only (see TELEMETRY.md).
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void load()} disabled={loading}>
          <RefreshCw className={`mr-2 h-4 w-4 ${loading ? "animate-spin" : ""}`} />
          Refresh
        </Button>
      </div>

      {err ? <p className="text-sm text-destructive">Could not load the fleet: {err}</p> : null}

      {data && !data.collector ? (
        <p className="rounded-md border border-dashed p-4 text-sm text-muted-foreground">
          This instance is not a telemetry collector (HSM_FLEET_TELEMETRY_INGEST is off), so it has
          no fleet to show. The vendor&apos;s collector instance renders installs here.
        </p>
      ) : null}

      {data ? (
        <div className="grid grid-cols-3 gap-4">
          <Stat label="Installs" value={data.totals.installs} />
          <Stat label="Active in 24 h" value={data.totals.active_24h} />
          <Stat label="Events in 24 h" value={data.totals.events_24h} />
        </div>
      ) : null}

      {data && data.installs.length > 0 ? (
        <div className="overflow-x-auto rounded-md border">
          <table className="w-full text-sm">
            <thead className="bg-muted/50 text-left">
              <tr>
                <th className="px-3 py-2 font-medium">Install</th>
                <th className="px-3 py-2 font-medium">Version</th>
                <th className="px-3 py-2 font-medium">Platform</th>
                <th className="px-3 py-2 font-medium">Health</th>
                <th className="px-3 py-2 font-medium">Uptime</th>
                <th className="px-3 py-2 font-medium">Runs (last interval)</th>
                <th className="px-3 py-2 font-medium">Last seen</th>
                <th className="px-3 py-2 font-medium text-right">Events</th>
              </tr>
            </thead>
            <tbody>
              {data.installs.map((install) => {
                const health = healthLabel(install, now);
                return (
                  <tr key={install.install_id} className="border-t">
                    <td className="px-3 py-2 font-mono text-xs" title={install.install_id}>
                      {install.install_id.slice(0, 8)}
                    </td>
                    <td className="px-3 py-2">
                      {install.app_version ?? "—"}
                      {install.last_heartbeat?.profile ? (
                        <span className="ml-1 text-xs text-muted-foreground">
                          {install.last_heartbeat.profile}
                        </span>
                      ) : null}
                    </td>
                    <td className="px-3 py-2">
                      {install.os ?? "—"}/{install.arch ?? "—"}
                    </td>
                    <td className={`px-3 py-2 ${health.tone}`}>{health.text}</td>
                    <td className="px-3 py-2">{uptimeLabel(install.last_heartbeat?.uptime_seconds)}</td>
                    <td className="px-3 py-2">{runsSummary(install.last_heartbeat?.runs_by_status)}</td>
                    <td className="px-3 py-2" title={install.last_seen_at}>
                      {ageLabel(install.last_seen_at, now)}
                    </td>
                    <td className="px-3 py-2 text-right">{install.event_count}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : data?.collector ? (
        <p className="text-sm text-muted-foreground">No install has reported yet.</p>
      ) : null}
    </div>
  );
}

function Stat({ label, value }: { label: string; value: number }) {
  return (
    <div className="rounded-md border p-4">
      <div className="text-xs uppercase tracking-wide text-muted-foreground">{label}</div>
      <div className="text-2xl font-semibold">{value}</div>
    </div>
  );
}

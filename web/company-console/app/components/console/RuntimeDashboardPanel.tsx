"use client";

/**
 * RuntimeDashboardPanel — Statica-style "Unified Runtime Dashboard".
 *
 * Lists local agent daemons that have registered with Company OS
 * (POST /runtime/daemons/register from hsm_daemon), showing:
 *   - Which machines are running daemons
 *   - Which AI CLIs each daemon detected (claude / codex / gemini / …)
 *   - Liveness based on last heartbeat
 *   - Aggregate CLI inventory across all online daemons
 */

import { useQuery } from "@tanstack/react-query";
import {
  AlertCircle,
  Cpu,
  Loader2,
  Power,
  RefreshCw,
  Terminal,
} from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { Badge } from "@/app/components/ui/badge";
import { cn } from "@/app/lib/utils";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

type Daemon = {
  id: string;
  device_id: string;
  agent_ref: string;
  host: string | null;
  platform: string | null;
  detected_clis: string[];
  poll_interval_secs: number;
  status: string;
  computed_status: "online" | "idle" | "offline" | "error";
  daemon_version: string | null;
  metadata: JsonObject;
  registered_at: string;
  last_heartbeat_at: string;
  seconds_since_heartbeat: number;
};

type DaemonResponse = {
  daemons: Daemon[];
  total: number;
  online: number;
  cli_inventory: string[];
};

type ReputationSnapshot = {
  score: number | null;
  verdict: string;
  route: "ready" | "review" | "approval";
};

function scoreFromPayload(payload: JsonValue | null): number | null {
  const obj = isRecordValue(payload) ? payload : null;
  if (!obj) return null;
  for (const key of ["score", "reputation", "confidence", "trust_score"]) {
    const value = obj[key];
    if (isNumberValue(value) && Number.isFinite(value)) return Math.max(0, Math.min(1, value));
  }
  return null;
}

function readJsonValue(response: Response): Promise<JsonValue | null> {
  return response.json().catch(() => null);
}

const DAEMON_STATUSES: ReadonlySet<string> = new Set(["online", "idle", "offline", "error"]);

function daemonStatus(value: JsonValue | undefined): Daemon["computed_status"] {
  if (!isStringValue(value) || !DAEMON_STATUSES.has(value)) return "offline";
  if (value === "online") return "online";
  if (value === "idle") return "idle";
  if (value === "error") return "error";
  return "offline";
}

function stringList(value: JsonValue | undefined): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => isStringValue(item)) : [];
}

function finiteNumber(value: JsonValue | undefined, fallback: number): number {
  return isNumberValue(value) && Number.isFinite(value) ? value : fallback;
}

function parseDaemon(value: JsonValue): Daemon {
  if (!isRecordValue(value) || !isStringValue(value.id) || !isStringValue(value.device_id) || !isStringValue(value.agent_ref)) {
    throw new Error("runtime daemon response contained an invalid daemon");
  }
  return {
    id: value.id,
    device_id: value.device_id,
    agent_ref: value.agent_ref,
    host: isStringValue(value.host) ? value.host : null,
    platform: isStringValue(value.platform) ? value.platform : null,
    detected_clis: stringList(value.detected_clis),
    poll_interval_secs: finiteNumber(value.poll_interval_secs, 0),
    status: isStringValue(value.status) ? value.status : "unknown",
    computed_status: daemonStatus(value.computed_status),
    daemon_version: isStringValue(value.daemon_version) ? value.daemon_version : null,
    metadata: isRecordValue(value.metadata) ? value.metadata : {},
    registered_at: isStringValue(value.registered_at) ? value.registered_at : "",
    last_heartbeat_at: isStringValue(value.last_heartbeat_at) ? value.last_heartbeat_at : "",
    seconds_since_heartbeat: finiteNumber(value.seconds_since_heartbeat, 0),
  };
}

function parseDaemonResponse(value: JsonValue | null): DaemonResponse {
  if (!isRecordValue(value) || !Array.isArray(value.daemons)) {
    throw new Error("runtime daemon response was malformed");
  }
  const daemons = value.daemons.map(parseDaemon);
  return {
    daemons,
    total: finiteNumber(value.total, daemons.length),
    online: finiteNumber(value.online, daemons.filter((daemon) => daemon.computed_status === "online").length),
    cli_inventory: stringList(value.cli_inventory),
  };
}

function useReputation(query: string, enabled: boolean) {
  return useQuery({
    queryKey: ["hsm", "sentinel", "reputation", query],
    queryFn: async () => {
      const r = await fetch(`/api/sentinel/reputation/reputation?query=${encodeURIComponent(query)}`, { cache: "no-store" });
      const payload = await readJsonValue(r);
      const payloadObject = isRecordValue(payload) ? payload : null;
      const score = scoreFromPayload(payload);
      const verdict = isStringValue(payloadObject?.verdict) ? payloadObject.verdict : r.ok ? "unknown" : "unavailable";
      const v = verdict.toLowerCase();
      const route =
        score != null && score < 0.4
          ? "approval"
          : ["blocked", "untrusted", "risky", "low"].includes(v)
            ? "approval"
            : score != null && score < 0.7
              ? "review"
              : "ready";
      return { score, verdict, route } satisfies ReputationSnapshot;
    },
    enabled,
    refetchInterval: 15_000,
  });
}

function useDaemons(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "runtime", "daemons", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(`${apiBase}/api/company/companies/${companyId}/runtime/daemons`);
      if (!r.ok) throw new Error(`daemons ${r.status}`);
      return parseDaemonResponse(await readJsonValue(r));
    },
    enabled: !!companyId,
    refetchInterval: 5_000,
  });
}

function StatusBadge({ status }: { status: Daemon["computed_status"] }) {
  const cfg = {
    online: { label: "Online", dot: "bg-emerald-500", text: "text-emerald-400" },
    idle: { label: "Idle", dot: "bg-blue-400", text: "text-blue-400" },
    offline: { label: "Offline", dot: "bg-gray-600", text: "text-gray-500" },
    error: { label: "Error", dot: "bg-red-500", text: "text-red-400" },
  }[status];
  return (
    <span className={cn("inline-flex items-center gap-1.5 text-[11px] font-medium", cfg.text)}>
      <span className={cn("w-1.5 h-1.5 rounded-full", cfg.dot)} />
      {cfg.label}
    </span>
  );
}

function formatAge(secs: number): string {
  if (secs < 60) return `${secs}s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86400)}d ago`;
}

function DaemonCard({ d }: { d: Daemon }) {
  const isOnline = d.computed_status === "online" || d.computed_status === "idle";
  return (
    <div
      className={cn(
        "bg-[#141414] border border-[#222] rounded-xl p-4",
        !isOnline && "opacity-60",
      )}
    >
      <div className="flex items-start justify-between mb-3">
        <div className="flex items-center gap-2">
          <div className="w-8 h-8 rounded-lg bg-indigo-600/20 border border-indigo-500/30 flex items-center justify-center">
            <Cpu className="w-4 h-4 text-indigo-400" />
          </div>
          <div>
            <p className="text-[13px] font-semibold text-gray-200">{d.device_id}</p>
            <p className="text-[11px] text-gray-500 mt-0.5">{d.host ?? "—"}</p>
          </div>
        </div>
        <StatusBadge status={d.computed_status} />
      </div>

      <div className="space-y-1.5 mb-3">
        <Row label="Agent ref">
          <span className="text-[12px] text-gray-300 font-mono">{d.agent_ref}</span>
        </Row>
        <Row label="Platform">
          <span className="text-[11px] text-gray-400">{d.platform ?? "—"}</span>
        </Row>
        <Row label="Version">
          <span className="text-[11px] text-gray-500 font-mono">{d.daemon_version ?? "—"}</span>
        </Row>
        <Row label="Last seen">
          <span className="text-[11px] text-gray-400">{formatAge(d.seconds_since_heartbeat)}</span>
        </Row>
        <Row label="Poll interval">
          <span className="text-[11px] text-gray-500">{d.poll_interval_secs}s</span>
        </Row>
      </div>

      {/* Detected CLIs */}
      <div>
        <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-1.5">
          Detected agents ({d.detected_clis.length})
        </p>
        {d.detected_clis.length === 0 ? (
          <p className="text-[11px] text-gray-600">No agent CLIs on PATH</p>
        ) : (
          <div className="flex flex-wrap gap-1.5">
            {d.detected_clis.map((cli) => (
              <span
                key={cli}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-[#1c1c1c] border border-[#2a2a2a] text-[10px] text-gray-300"
              >
                <Terminal className="w-2.5 h-2.5 text-gray-500" />
                {cli}
              </span>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex items-baseline gap-2">
      <span className="text-[10px] text-gray-500 uppercase tracking-wide w-20 flex-shrink-0">
        {label}
      </span>
      <div className="flex-1 min-w-0">{children}</div>
    </div>
  );
}

export function RuntimeDashboardPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const { data, isLoading, isError, refetch, isFetching } = useDaemons(apiBase, companyId);
  const sentinel = useReputation(`company:${companyId ?? "none"} security sentinel runtime`, !!companyId);

  if (isLoading) {
    return (
      <div className="flex items-center justify-center h-40 text-gray-500">
        <Loader2 className="w-5 h-5 animate-spin mr-2" />
        <span className="text-sm">Loading daemons…</span>
      </div>
    );
  }

  if (isError || !data) {
    return (
      <div className="flex flex-col items-center justify-center h-40 gap-2">
        <AlertCircle className="w-5 h-5 text-red-400" />
        <p className="text-sm text-gray-400">Failed to load runtime dashboard</p>
        <button
          onClick={() => refetch()}
          className="text-[11px] text-blue-400 hover:text-blue-300"
        >
          Retry
        </button>
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {/* Summary header */}
      <div className="flex items-start justify-between">
        <div>
          <h2 className="text-[15px] font-semibold text-gray-100">Runtime</h2>
          <p className="text-[12px] text-gray-500 mt-0.5">
            {data.online} of {data.total} daemon{data.total === 1 ? "" : "s"} online
            {data.cli_inventory.length > 0 && (
              <> · {data.cli_inventory.length} agent CLI{data.cli_inventory.length === 1 ? "" : "s"} available</>
            )}
          </p>
        </div>
        <button
          onClick={() => refetch()}
          disabled={isFetching}
          className="text-gray-500 hover:text-gray-300 transition-colors"
          title="Refresh"
        >
          <RefreshCw className={cn("w-3.5 h-3.5", isFetching && "animate-spin")} />
        </button>
      </div>

      <div className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-3">
        <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-2">Security / Sentinel reputation</p>
        <div className="flex flex-wrap items-center gap-2 text-[12px] text-gray-300">
          <Badge
            variant="secondary"
            className={cn(
              "font-mono text-[10px] uppercase",
              sentinel.data?.route === "approval"
                ? "bg-red-500/10 text-red-300 border-red-500/20"
                : sentinel.data?.route === "review"
                  ? "bg-amber-500/10 text-amber-300 border-amber-500/20"
                  : "bg-emerald-500/10 text-emerald-300 border-emerald-500/20",
            )}
          >
            reputation {sentinel.data?.score == null ? "n/a" : sentinel.data.score.toFixed(2)}
          </Badge>
          <span className="text-gray-500">
            {sentinel.isLoading ? "Checking reputation-api..." : `route: ${sentinel.data?.route ?? "review"}`}
          </span>
        </div>
      </div>

      {/* Aggregate CLI inventory */}
      {data.cli_inventory.length > 0 && (
        <div className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-3">
          <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-2">
            CLI inventory (across all online daemons)
          </p>
          <div className="flex flex-wrap gap-1.5">
            {data.cli_inventory.map((cli) => (
              <Badge
                key={cli}
                variant="secondary"
                className="bg-emerald-500/10 text-emerald-400 border-emerald-500/20 text-[10px]"
              >
                <Terminal className="w-2.5 h-2.5 mr-1" />
                {cli}
              </Badge>
            ))}
          </div>
        </div>
      )}

      {/* Daemon list */}
      {data.daemons.length === 0 ? (
        <div className="flex flex-col items-center justify-center py-12 px-4 bg-[#0e0e0e] border border-dashed border-[#222] rounded-xl">
          <Power className="w-8 h-8 text-gray-600 mb-3" />
          <p className="text-sm text-gray-400 mb-1">No daemons registered</p>
          <p className="text-[11px] text-gray-600 text-center max-w-md mb-3">
            Start a daemon on your machine to pick up tasks assigned to an agent ref:
          </p>
          <code className="text-[10px] bg-[#1a1a1a] border border-[#2a2a2a] rounded px-2 py-1 text-gray-400 font-mono">
            HSM_API_BASE=... HSM_COMPANY_ID=... HSM_DAEMON_AGENT_REF=... cargo run --bin hsm_daemon
          </code>
        </div>
      ) : (
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {data.daemons.map((d) => (
            <DaemonCard key={d.id} d={d} />
          ))}
        </div>
      )}
    </div>
  );
}

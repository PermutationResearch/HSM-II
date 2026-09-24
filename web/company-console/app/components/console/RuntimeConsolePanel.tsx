"use client";

import { useQuery } from "@tanstack/react-query";
import { AlertTriangle, Layers, ListOrdered, Server } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { cn } from "@/app/lib/utils";

type RuntimeConsolePayload = {
  services?: Array<{
    id: string;
    label: string;
    status: string;
    kind?: string;
    endpoint?: string | null;
  }>;
  optional_lanes?: Array<{
    id: string;
    label: string;
    role?: string;
    status: string;
    note?: string;
  }>;
  queues?: Array<{ view: string; count: number }>;
  last_errors?: Array<{
    kind: string;
    id?: string;
    title?: string;
    state?: string;
    log_tail?: string;
    at?: string;
  }>;
  postgres_ok?: boolean;
};

function useRuntimeConsole(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "runtime", "console", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/runtime/console`,
      );
      if (!r.ok) throw new Error(`runtime console ${r.status}`);
      // SAFETY: the runtime console endpoint owns and version-controls RuntimeConsolePayload.
      return r.json() as Promise<RuntimeConsolePayload>;
    },
    enabled: !!companyId,
    refetchInterval: 8_000,
  });
}

function statusColor(status: string) {
  if (status === "ok") return "text-emerald-400";
  if (status === "default" || status === "enabled") return "text-emerald-400";
  if (status === "offline" || status === "error") return "text-red-400";
  if (status === "missing_provider") return "text-red-400";
  if (status === "off" || status === "retired") return "text-gray-500";
  return "text-amber-400";
}

export function RuntimeConsolePanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const { data, isLoading, isError } = useRuntimeConsole(apiBase, companyId);

  if (!companyId) {
    return <p className="py-4 text-[12px] text-[#636366]">Select a company to inspect runtime services and optional lanes.</p>;
  }
  if (isLoading) {
    return (
      <p className="text-[12px] text-[#636366] py-4">Loading runtime console…</p>
    );
  }
  if (isError || !data) {
    return (
      <p className="text-[12px] text-red-400 py-4">Could not load runtime console.</p>
    );
  }

  return (
    <div className="grid grid-cols-1 lg:grid-cols-3 gap-3">
      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4">
        <div className="flex items-center gap-2 mb-3">
          <Server className="w-4 h-4 text-indigo-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Services</h3>
        </div>
        <ul className="space-y-2 max-h-64 overflow-y-auto">
          {(data.services ?? []).map((s) => (
            <li key={s.id} className="flex items-center justify-between gap-2 text-[11px]">
              <span className="text-gray-300 truncate">{s.label}</span>
              <span className={cn("font-medium shrink-0", statusColor(s.status))}>
                {s.status}
              </span>
            </li>
          ))}
        </ul>
        {data.postgres_ok === false && (
          <p className="mt-2 text-[10px] text-red-400">PostgreSQL unreachable</p>
        )}
      </section>

      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4 lg:col-span-3">
        <div className="flex items-center gap-2 mb-3">
          <Layers className="w-4 h-4 text-cyan-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Runtime lanes</h3>
        </div>
        <div className="grid gap-2 md:grid-cols-2 xl:grid-cols-3">
          {(data.optional_lanes ?? []).length === 0 ? (
            <p className="text-[11px] text-gray-500">No optional runtime lanes were reported.</p>
          ) : (data.optional_lanes ?? []).map((lane) => (
            <div key={lane.id} className="border border-[#1e1e1e] bg-black/10 p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <p className="truncate text-[12px] font-medium text-gray-200">{lane.label}</p>
                  <p className="mt-0.5 text-[10px] text-gray-500">{lane.role ?? "Optional lane"}</p>
                </div>
                <span className={cn("shrink-0 font-mono text-[10px] font-semibold", statusColor(lane.status))}>
                  {lane.status}
                </span>
              </div>
              {lane.note ? <p className="mt-2 text-[10px] text-gray-500">{lane.note}</p> : null}
            </div>
          ))}
        </div>
      </section>

      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4">
        <div className="flex items-center gap-2 mb-3">
          <ListOrdered className="w-4 h-4 text-blue-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Queues</h3>
        </div>
        <ul className="space-y-2">
          {(data.queues ?? []).map((q) => (
            <li
              key={q.view}
              className="flex items-center justify-between text-[11px] text-gray-300"
            >
              <span className="font-mono text-[10px]">{q.view}</span>
              <span className="text-gray-100 font-semibold tabular-nums">{q.count}</span>
            </li>
          ))}
        </ul>
      </section>

      <section className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4 lg:col-span-1">
        <div className="flex items-center gap-2 mb-3">
          <AlertTriangle className="w-4 h-4 text-amber-400" />
          <h3 className="text-[13px] font-semibold text-gray-100">Last errors</h3>
        </div>
        <ul className="space-y-2 max-h-64 overflow-y-auto">
          {(data.last_errors ?? []).length === 0 ? (
            <li className="text-[11px] text-gray-600">No recent failures (7d)</li>
          ) : (
            (data.last_errors ?? []).map((e, i) => (
              <li key={`${e.kind}-${e.id ?? i}`} className="border-b border-[#1a1a1a] pb-2">
                <p className="text-[11px] text-gray-200 truncate">{e.title ?? e.kind}</p>
                <p className="text-[10px] text-gray-500">{e.at ?? ""}</p>
                {e.log_tail ? (
                  <pre className="mt-1 text-[9px] text-gray-500 whitespace-pre-wrap font-mono line-clamp-3">
                    {e.log_tail}
                  </pre>
                ) : null}
              </li>
            ))
          )}
        </ul>
      </section>
    </div>
  );
}

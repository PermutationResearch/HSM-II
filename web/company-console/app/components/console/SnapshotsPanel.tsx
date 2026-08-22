"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Camera, Hash, Play, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  createSnapshot,
  getSnapshotReplay,
  listSnapshots,
  type SnapshotRow,
} from "@/app/lib/power-features-client";
import { cn } from "@/app/lib/utils";
import type { JsonObject } from "@/app/lib/json-value";

export function SnapshotsPanel() {
  const { companyId, apiBase } = useWorkspace();
  const qc = useQueryClient();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [replay, setReplay] = useState<JsonObject | null>(null);
  const [replayError, setReplayError] = useState<string | null>(null);

  const { data, isLoading, isError, refetch } = useQuery({
    queryKey: ["power", "snapshots", apiBase, companyId],
    queryFn: () => listSnapshots(apiBase, companyId!),
    enabled: !!companyId,
  });

  const createMut = useMutation({
    mutationFn: () =>
      createSnapshot(apiBase, companyId!, {
        workflow: "operator-console",
        source_system: "company-console",
        state: { note: "Manual snapshot from console", at: new Date().toISOString() },
        golden_labels: {},
        metadata: { created_via: "power_mode_console" },
      }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["power", "snapshots", apiBase, companyId] }),
  });

  async function handleReplay(row: SnapshotRow) {
    if (!companyId || !row.id) return;
    setSelectedId(row.id);
    setReplayError(null);
    try {
      const envelope = await getSnapshotReplay(apiBase, companyId, row.id);
      setReplay(envelope);
    } catch (e) {
      setReplayError(e instanceof Error ? e.message : "Replay failed");
      setReplay(null);
    }
  }

  if (!companyId) {
    return <p className="text-[13px] text-[#636366]">Select a company to manage snapshots.</p>;
  }

  const snapshots = data?.snapshots ?? [];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={createMut.isPending}
          onClick={() => createMut.mutate()}
        >
          <Camera className="size-3.5 mr-1" aria-hidden />
          Capture snapshot
        </Button>
        <Button type="button" size="sm" variant="ghost" onClick={() => refetch()}>
          <RefreshCw className="size-3.5 mr-1" aria-hidden />
          Refresh
        </Button>
        {createMut.isError ? (
          <span className="text-[11px] text-red-400">
            {createMut.error instanceof Error ? createMut.error.message : "Create failed"}
          </span>
        ) : null}
      </div>

      {isLoading ? <p className="text-[12px] text-[#636366]">Loading snapshots…</p> : null}
      {isError ? <p className="text-[12px] text-red-400">Could not load snapshots (is Postgres migrated?).</p> : null}

      <div className="grid gap-3 lg:grid-cols-2">
        <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
          <h3 className="mb-3 text-[13px] font-semibold text-gray-100">Snapshots ({snapshots.length})</h3>
          <ul className="max-h-96 space-y-2 overflow-y-auto">
            {snapshots.length === 0 ? (
              <li className="text-[12px] text-[#636366]">No snapshots yet. Capture one or run eval harnesses.</li>
            ) : (
              snapshots.map((row) => (
                <li
                  key={row.id}
                  className={cn(
                    "rounded-lg border border-[#1e1e1e] p-3 text-[11px]",
                    selectedId === row.id && "border-indigo-500/40 bg-indigo-500/5",
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0">
                      <p className="truncate font-medium text-gray-200">
                        {row.workflow || "workflow"} · v{row.version ?? "?"}
                      </p>
                      <p className="mt-0.5 truncate font-mono text-[10px] text-gray-500">{row.source_system}</p>
                      {row.hash ? (
                        <p className="mt-1 flex items-center gap-1 font-mono text-[10px] text-gray-500">
                          <Hash className="size-3 shrink-0" aria-hidden />
                          {row.hash.slice(0, 16)}…
                        </p>
                      ) : null}
                    </div>
                    <Button type="button" size="sm" variant="ghost" className="h-7 shrink-0 px-2" onClick={() => handleReplay(row)}>
                      <Play className="size-3" aria-hidden />
                      Replay
                    </Button>
                  </div>
                </li>
              ))
            )}
          </ul>
        </section>

        <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
          <h3 className="mb-3 text-[13px] font-semibold text-gray-100">Replay envelope</h3>
          {replayError ? <p className="text-[12px] text-red-400">{replayError}</p> : null}
          {replay ? (
            <pre className="max-h-96 overflow-auto rounded-lg bg-black/40 p-3 font-mono text-[10px] text-gray-300">
              {JSON.stringify(replay, null, 2)}
            </pre>
          ) : (
            <p className="text-[12px] text-[#636366]">Select a snapshot and click Replay to inspect frozen state.</p>
          )}
        </section>
      </div>
    </div>
  );
}

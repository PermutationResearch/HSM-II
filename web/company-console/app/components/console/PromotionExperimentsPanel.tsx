"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeftRight, Check, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  listPromotionExperiments,
  promoteExperiment,
  rollbackExperiment,
  type PromotionExperimentRow,
} from "@/app/lib/power-features-client";
import { cn } from "@/app/lib/utils";

function statusTone(status?: string) {
  if (status === "promoted") return "text-emerald-400";
  if (status === "rolled_back") return "text-amber-400";
  if (status === "pending") return "text-gray-400";
  return "text-gray-300";
}

export function PromotionExperimentsPanel() {
  const { companyId, apiBase } = useWorkspace();
  const qc = useQueryClient();
  const [reason, setReason] = useState("Operator approval from console");

  const { data, isLoading, isError, refetch } = useQuery({
    queryKey: ["power", "promotion", apiBase, companyId],
    queryFn: () => listPromotionExperiments(apiBase, companyId!),
    enabled: !!companyId,
  });

  const promoteMut = useMutation({
    mutationFn: (id: string) =>
      promoteExperiment(apiBase, companyId!, id, { actor: "operator", reason, metrics: {}, rollback: {} }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["power", "promotion", apiBase, companyId] }),
  });

  const rollbackMut = useMutation({
    mutationFn: (id: string) =>
      rollbackExperiment(apiBase, companyId!, id, { actor: "operator", reason, metrics: {}, rollback: {} }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["power", "promotion", apiBase, companyId] }),
  });

  if (!companyId) {
    return <p className="text-[13px] text-[#636366]">Select a company to view promotion experiments.</p>;
  }

  const experiments = data?.experiments ?? [];

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-end gap-3">
        <label className="flex min-w-[200px] flex-1 flex-col gap-1 text-[11px] text-[#636366]">
          Decision reason
          <input
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            className="h-8 rounded-lg border border-[#1e1e1e] bg-black/30 px-3 font-sans text-[13px] text-gray-200 outline-none focus-visible:ring-2 focus-visible:ring-indigo-500/30"
          />
        </label>
        <Button type="button" size="sm" variant="ghost" onClick={() => refetch()}>
          <RefreshCw className="size-3.5 mr-1" aria-hidden />
          Refresh
        </Button>
      </div>

      {isLoading ? <p className="text-[12px] text-[#636366]">Loading experiments…</p> : null}
      {isError ? (
        <p className="text-[12px] text-red-400">Could not load promotion experiments.</p>
      ) : null}

      <div className="overflow-hidden rounded-xl border border-[#1e1e1e]">
        <table className="w-full text-left text-[11px]">
          <thead className="bg-[#0e0e0e] text-[#636366]">
            <tr>
              <th className="px-4 py-2 font-medium">Candidate</th>
              <th className="px-4 py-2 font-medium">Status</th>
              <th className="px-4 py-2 font-medium">Created</th>
              <th className="px-4 py-2 font-medium">Actions</th>
            </tr>
          </thead>
          <tbody>
            {experiments.length === 0 ? (
              <tr>
                <td colSpan={4} className="px-4 py-6 text-[#636366]">
                  No experiments yet. Create via SDK or meta-harness promotion pipeline.
                </td>
              </tr>
            ) : (
              experiments.map((row: PromotionExperimentRow) => (
                <tr key={row.id} className="border-t border-[#1e1e1e]">
                  <td className="px-4 py-3">
                    <p className="font-medium text-gray-200">{row.candidate_slug}</p>
                    <p className="font-mono text-[10px] text-gray-500">{row.candidate_version}</p>
                  </td>
                  <td className={cn("px-4 py-3 font-mono font-semibold uppercase", statusTone(row.status))}>
                    {row.status ?? "unknown"}
                  </td>
                  <td className="px-4 py-3 font-mono text-[10px] text-gray-500">{row.created_at ?? "—"}</td>
                  <td className="px-4 py-3">
                    <div className="flex flex-wrap gap-1">
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="h-7 px-2"
                        disabled={!row.id || promoteMut.isPending || row.status === "promoted"}
                        onClick={() => row.id && promoteMut.mutate(row.id)}
                      >
                        <Check className="size-3 mr-1" aria-hidden />
                        Promote
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        className="h-7 px-2"
                        disabled={!row.id || rollbackMut.isPending || row.status === "rolled_back"}
                        onClick={() => row.id && rollbackMut.mutate(row.id)}
                      >
                        <ArrowLeftRight className="size-3 mr-1" aria-hidden />
                        Rollback
                      </Button>
                    </div>
                  </td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}

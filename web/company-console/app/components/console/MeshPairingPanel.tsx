"use client";

import { useMutation, useQuery } from "@tanstack/react-query";
import { Network } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import {
  dispatchTaskToGpuExecutor,
  executeViaController,
} from "@/app/lib/execution-controller-client";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";

type MeshNode = {
  device_id: string;
  agent_ref: string;
  mesh_role: string;
  online: boolean;
  execution_endpoint?: string | null;
};

type MeshPayload = {
  nodes?: MeshNode[];
  suggested_pairing?: {
    orchestrator_agent_ref?: string;
    executor_agent_ref?: string;
    pattern?: string;
  } | null;
};

function useMeshPairing(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["hsm", "runtime", "mesh", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/runtime/mesh-pairing`,
      );
      if (!r.ok) throw new Error(`mesh ${r.status}`);
      // SAFETY: the mesh-pairing route owns this optional node/pairing response envelope.
      return r.json() as Promise<MeshPayload>;
    },
    enabled: !!companyId,
    refetchInterval: 10_000,
  });
}

export function MeshPairingPanel({ taskId }: { taskId?: string | null }) {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const { data, isLoading } = useMeshPairing(apiBase, companyId);
  const runGpu = useMutation({
    mutationFn: async () => {
      if (!companyId || !taskId) throw new Error("Select a task first");
      await dispatchTaskToGpuExecutor(apiBase, companyId, taskId);
      return executeViaController(apiBase, taskId, {
        backend: "remote_daemon",
        actor: "operator",
      });
    },
  });

  if (isLoading) {
    return <p className="text-[12px] text-[#636366]">Loading mesh pairing…</p>;
  }

  const pairing = data?.suggested_pairing;

  return (
    <div className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4 space-y-3">
      <div className="flex items-center gap-2">
        <Network className="w-4 h-4 text-violet-400" />
        <h3 className="text-[13px] font-semibold text-gray-100">Mesh pairing</h3>
        <span className="text-[10px] text-gray-500">laptop orchestrates · GPU executes</span>
      </div>
      {pairing ? (
        <p className="text-[11px] text-gray-400">
          Suggested:{" "}
          <span className="font-mono text-gray-200">{pairing.orchestrator_agent_ref}</span>
          {" → "}
          <span className="font-mono text-emerald-400">{pairing.executor_agent_ref}</span>
        </p>
      ) : (
        <p className="text-[11px] text-gray-600">
          Register two daemons — set{" "}
          <code className="text-[10px]">metadata.capabilities.gpu</code> on the executor box.
        </p>
      )}
      {taskId ? (
        <div className="flex items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={runGpu.isPending || !companyId}
            onClick={() => runGpu.mutate()}
          >
            {runGpu.isPending ? "Dispatching…" : "Run on GPU (mesh)"}
          </Button>
          {runGpu.isError ? (
            <span className="text-[10px] text-red-400">
              {runGpu.error instanceof Error ? runGpu.error.message : String(runGpu.error)}
            </span>
          ) : null}
          {runGpu.isSuccess ? (
            <span className="text-[10px] text-emerald-400">Dispatched to executor</span>
          ) : null}
        </div>
      ) : (
        <p className="text-[10px] text-gray-600">
          Select a task in Issues to enable Run on GPU.
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {(data?.nodes ?? []).map((n) => (
          <Badge
            key={`${n.device_id}:${n.agent_ref}`}
            variant="secondary"
            className="text-[10px] font-mono"
          >
            {n.agent_ref} · {n.mesh_role}
            {!n.online && " (offline)"}
          </Badge>
        ))}
      </div>
    </div>
  );
}

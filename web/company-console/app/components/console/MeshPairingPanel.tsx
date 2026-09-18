"use client";

import { useQuery } from "@tanstack/react-query";
import { Network } from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { Badge } from "@/app/components/ui/badge";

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

/**
 * Presence-only view of registered daemons. Daemons register identity and
 * heartbeat; they no longer check out or execute tasks (the remote_daemon
 * execution backend is retired and the controller refuses it with 410).
 * Work runs through the governed execute-worker or external-adapter path.
 */
export function MeshPairingPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const { data, isLoading } = useMeshPairing(apiBase, companyId);

  if (isLoading) {
    return <p className="text-[12px] text-[#636366]">Loading mesh pairing…</p>;
  }

  const pairing = data?.suggested_pairing;

  return (
    <div className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl p-4 space-y-3">
      <div className="flex items-center gap-2">
        <Network className="w-4 h-4 text-violet-400" />
        <h3 className="text-[13px] font-semibold text-gray-100">Mesh presence</h3>
        <span className="text-[10px] text-gray-500">registered daemons · heartbeat only</span>
      </div>
      {pairing ? (
        <p className="text-[11px] text-gray-400">
          Paired:{" "}
          <span className="font-mono text-gray-200">{pairing.orchestrator_agent_ref}</span>
          {" · "}
          <span className="font-mono text-emerald-400">{pairing.executor_agent_ref}</span>
        </p>
      ) : (
        <p className="text-[11px] text-gray-600">
          No daemons registered. Daemons report presence for this dashboard only.
        </p>
      )}
      <p className="text-[10px] text-gray-600">
        Daemons are presence-only; they do not execute tasks. Dispatch work through
        the governed execute-worker from a task or operator chat.
      </p>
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

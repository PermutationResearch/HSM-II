"use client";

import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { RotateCcw, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";

type RewindPoint = {
  snapshot_id: string;
  phase_boundary: "signal" | "frame" | "execute" | "gate";
  repository_generation: number;
  workspace_generation: number;
  content_digest: string;
  artifact_key: string;
  backend: "git" | "jujutsu";
  vcs_commit_id: string;
  vcs_change_id: string | null;
  status: "active" | "restored" | "invalidated";
  created_at: string;
  restored_at: string | null;
  restored_by: string | null;
};

async function fetchRewindPoints(url: string): Promise<{ rewind_points: RewindPoint[] }> {
  const response = await fetch(url, { cache: "no-store" });
  // SAFETY: the run rewind-points route owns this optional points/error envelope after the request URL binds one run.
  const payload = (await response.json().catch(() => ({}))) as {
    rewind_points?: RewindPoint[];
    error?: string;
  };
  if (!response.ok) throw new Error(payload.error ?? String(response.status));
  return { rewind_points: payload.rewind_points ?? [] };
}

export function RunRewindPointsCard({ runId }: { runId: string }) {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const [capabilityHash, setCapabilityHash] = useState("");
  const queryKey = ["hsm", "run-rewind-points", apiBase, companyId, runId];
  const query = useQuery({
    queryKey,
    enabled: Boolean(companyId && runId),
    queryFn: () =>
      fetchRewindPoints(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/agent-runs/${encodeURIComponent(runId)}/rewind-points`,
        ),
      ),
  });
  const restore = useMutation({
    mutationFn: async (snapshotId: string) => {
      if (!companyId) throw new Error("Select a company first");
      const response = await fetch(
        companyOsUrl(
          apiBase,
          `/api/company/companies/${companyId}/agent-runs/${encodeURIComponent(runId)}/rewind-points/${encodeURIComponent(snapshotId)}/restore`,
        ),
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ capability_hash: capabilityHash }),
        },
      );
      // SAFETY: the restore mutation returns only the documented optional error envelope; success carries no fields used here.
      const payload = (await response.json().catch(() => ({}))) as { error?: string };
      if (!response.ok) throw new Error(payload.error ?? String(response.status));
      return payload;
    },
    onSuccess: () => {
      setCapabilityHash("");
      void queryClient.invalidateQueries({ queryKey });
    },
  });

  if (!companyId) return null;
  const points = query.data?.rewind_points ?? [];
  return (
    <section className="rounded-md border border-admin-border bg-card p-4" data-testid="run-rewind-points">
      <div className="flex items-center gap-2">
        <RotateCcw className="size-4 text-sky-400" aria-hidden />
        <h2 className="text-sm font-medium text-foreground">Governed rewind points</h2>
      </div>
      <p className="mt-1 text-xs text-muted-foreground">
        Broker-owned worktree checkpoints bound to an exact workspace generation and digest.
      </p>
      {points.some((point) => point.status === "active") ? (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Input
            type="password"
            value={capabilityHash}
            onChange={(event) => setCapabilityHash(event.target.value)}
            placeholder="Scoped VCS capability hash"
            aria-label="Scoped VCS capability hash"
            className="h-8 min-w-64 flex-1 font-mono text-xs"
            autoComplete="off"
          />
          <span className="text-[11px] text-muted-foreground">Required for restore; never stored by Console.</span>
        </div>
      ) : null}
      {restore.error ? (
        <p className="mt-2 text-xs text-amber-300">Restore refused: {String(restore.error)}</p>
      ) : null}
      {query.isLoading ? (
        <p className="mt-3 text-xs text-muted-foreground">Loading rewind proofs…</p>
      ) : query.error ? (
        <p className="mt-3 text-xs text-amber-300">Rewind ledger unavailable: {String(query.error)}</p>
      ) : points.length === 0 ? (
        <p className="mt-3 text-xs text-muted-foreground">No governed phase-boundary snapshots are recorded for this run.</p>
      ) : (
        <ul className="mt-3 space-y-2">
          {points.map((point) => (
            <li key={point.snapshot_id} className="rounded border border-admin-border/70 bg-black/10 p-3">
              <div className="flex flex-wrap items-center gap-2">
                <ShieldCheck className="size-3.5 text-emerald-400" aria-hidden />
                <span className="font-mono text-[11px] text-foreground">before {point.phase_boundary}</span>
                <Badge variant={point.status === "active" ? "secondary" : "outline"} className="font-mono text-[10px]">
                  {point.status}
                </Badge>
                <Badge variant="outline" className="font-mono text-[10px]">{point.backend}</Badge>
              </div>
              <dl className="mt-2 grid gap-1 text-[11px] text-muted-foreground sm:grid-cols-2">
                <div><dt className="inline">workspace generation </dt><dd className="inline font-mono text-foreground">{point.workspace_generation}</dd></div>
                <div><dt className="inline">repository generation </dt><dd className="inline font-mono text-foreground">{point.repository_generation}</dd></div>
                <div title={point.content_digest}><dt className="inline">digest </dt><dd className="inline font-mono text-foreground">{point.content_digest.slice(0, 16)}…</dd></div>
                <div title={point.vcs_commit_id}><dt className="inline">commit </dt><dd className="inline font-mono text-foreground">{point.vcs_commit_id.slice(0, 16)}…</dd></div>
              </dl>
              {point.status === "active" ? (
                <Button
                  size="sm"
                  variant="outline"
                  className="mt-3 h-8 text-xs"
                  disabled={capabilityHash.length !== 64 || restore.isPending}
                  onClick={() => {
                    if (window.confirm(`Restore the shared workspace to before ${point.phase_boundary}? Active leases or generation drift will refuse this operation.`)) {
                      restore.mutate(point.snapshot_id);
                    }
                  }}
                >
                  <RotateCcw className="mr-1 size-3.5" aria-hidden />
                  Restore before {point.phase_boundary}
                </Button>
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

"use client";

import { useMutation, useQuery } from "@tanstack/react-query";
import { Sparkles } from "lucide-react";
import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { listSnapshots, optimizeGepa } from "@/app/lib/power-features-client";
import type { JsonValue } from "@/app/lib/json-value";

export function GepaOptimizerPanel() {
  const { companyId, apiBase } = useWorkspace();
  const [candidate, setCandidate] = useState('{"prompt": "Summarize the task outcome in one paragraph."}');
  const [objective, setObjective] = useState("Improve answer quality while preserving correctness and concision.");
  const [selectedSnapshotIds, setSelectedSnapshotIds] = useState<string[]>([]);
  const [result, setResult] = useState<unknown>(null);
  const [serviceHint, setServiceHint] = useState<string | null>(null);

  const { data: snapData } = useQuery({
    queryKey: ["power", "snapshots", apiBase, companyId],
    queryFn: () => listSnapshots(apiBase, companyId!, { limit: 20 }),
    enabled: !!companyId,
  });

  const optimizeMut = useMutation({
    mutationFn: async () => {
      let parsed: JsonValue;
      try {
        parsed = JSON.parse(candidate);
      } catch {
        throw new Error("Candidate must be valid JSON");
      }
      return optimizeGepa(apiBase, companyId!, {
        schema: "hsm.optimizer.optimize_request.v1",
        artifact: {
          id: "company-console-seed",
          kind: "prompt_config",
          content: parsed,
          mediaType: "application/json",
          source: "company-console-power-mode",
          provenance: { snapshotIds: selectedSnapshotIds },
        },
        objective: {
          description: objective,
          dimensions: [
            {
              id: "quality",
              description: "Held-out task quality under the requested objective",
              direction: "maximize",
              weight: 1,
            },
          ],
        },
        evaluator: {
          id: "company_os.llm_judge",
          version: "1",
          kind: "llm_judge",
          metrics: [{ objectiveId: "quality", adapter: "snapshot_eval", config: { snapshotIds: selectedSnapshotIds } }],
          config: {},
        },
        constraints: {
          maxIterations: 10,
          populationSize: 5,
          maxCandidates: 50,
          timeoutMs: 60000,
          allowExternalNetwork: true,
          promotionPolicy: "proposal_only",
        },
        metadata: { source: "company-console-power-mode" },
      });
    },
    onSuccess: (res) => {
      if (res.ok === false) {
        setServiceHint(
          res.set
            ? `Set ${res.set} to connect GEPA (${res.local_fallback ?? "offline scripts available"})`
            : (res.error ?? "GEPA unavailable"),
        );
        setResult(null);
      } else {
        setServiceHint(null);
        setResult(res);
      }
    },
  });

  if (!companyId) {
    return <p className="text-[13px] text-[#636366]">Select a company to run GEPA optimization.</p>;
  }

  const snapshots = snapData?.snapshots ?? [];

  return (
    <div className="space-y-4">
      {serviceHint ? (
        <div className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-4 py-3 text-[12px] text-amber-100">
          {serviceHint}
          <p className="mt-1 text-[11px] text-amber-100/70">
            Connect GEPA for eval lift — or use{" "}
            <code className="font-mono">scripts/meta-harness/gepa_task_prompt_optimizer.py</code> offline.
          </p>
        </div>
      ) : null}

      <label className="flex flex-col gap-1 text-[11px] text-[#636366]">
        Objective
        <input
          value={objective}
          onChange={(e) => setObjective(e.target.value)}
          className="rounded-lg border border-[#1e1e1e] bg-black/30 p-3 text-[12px] text-gray-200 outline-none focus-visible:ring-2 focus-visible:ring-indigo-500/30"
        />
      </label>

      <label className="flex flex-col gap-1 text-[11px] text-[#636366]">
        Candidate artifact (JSON)
        <textarea
          value={candidate}
          onChange={(e) => setCandidate(e.target.value)}
          rows={6}
          className="rounded-lg border border-[#1e1e1e] bg-black/30 p-3 font-mono text-[12px] text-gray-200 outline-none focus-visible:ring-2 focus-visible:ring-indigo-500/30"
        />
      </label>

      {snapshots.length > 0 ? (
        <div>
          <p className="mb-2 text-[11px] font-medium text-[#636366]">Held-out snapshots (optional)</p>
          <div className="flex flex-wrap gap-2">
            {snapshots.map((s) => {
              if (!s.id) return null;
              const on = selectedSnapshotIds.includes(s.id);
              return (
                <button
                  key={s.id}
                  type="button"
                  onClick={() =>
                    setSelectedSnapshotIds((prev) =>
                      on ? prev.filter((id) => id !== s.id) : [...prev, s.id!],
                    )
                  }
                  className={`rounded-md border px-2 py-1 font-mono text-[10px] ${
                    on ? "border-indigo-500/50 bg-indigo-500/10 text-indigo-200" : "border-[#1e1e1e] text-gray-500"
                  }`}
                >
                  {s.workflow ?? "snap"} · {s.id.slice(0, 8)}
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      <Button
        type="button"
        size="sm"
        disabled={optimizeMut.isPending}
        onClick={() => optimizeMut.mutate()}
      >
        <Sparkles className="size-3.5 mr-1" aria-hidden />
        {optimizeMut.isPending ? "Optimizing…" : "Run optimizer"}
      </Button>

      {optimizeMut.isError ? (
        <p className="text-[12px] text-red-400">
          {optimizeMut.error instanceof Error ? optimizeMut.error.message : "Optimize failed"}
        </p>
      ) : null}

      {result ? (
        <pre className="max-h-96 overflow-auto rounded-lg border border-[#1e1e1e] bg-[#0e0e0e] p-4 font-mono text-[10px] text-gray-300">
          {JSON.stringify(result, null, 2)}
        </pre>
      ) : null}
    </div>
  );
}

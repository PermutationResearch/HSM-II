"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { GitBranch, Play, RefreshCw } from "lucide-react";
import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { isRecordValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";
import {
  createCompanyTaskFromPlan,
  listMemoryArtifacts,
  type MemoryRow,
} from "@/app/lib/power-features-client";

function parsePlanBody(body?: string): JsonObject | null {
  if (!body?.trim()) return null;
  try {
    const parsed: JsonValue = JSON.parse(body);
    if (!isRecordValue(parsed)) return null;
    if (parsed.artifact_kind === "workflow_plan" || parsed.schema?.toString().includes("dynamic_workflow")) {
      return parsed;
    }
  } catch {
    /* not JSON */
  }
  return null;
}

function buildSamplePlan(goal: string, pattern: string): JsonObject {
  const items = goal
    .split(/[,;\n]/)
    .map((s) => s.trim())
    .filter(Boolean)
    .slice(0, 5);
  const steps = items.length
    ? items.map((item, i) => ({
        id: `step-${i + 1}`,
        action: i === 0 ? "gather_context" : i === items.length - 1 ? "verify" : "execute",
        target: item,
      }))
    : [{ id: "step-1", action: "gather_context", target: goal || "unspecified goal" }];
  return {
    schema: "hsm.company_os.dynamic_workflow.v1",
    artifact_kind: "workflow_plan",
    pattern,
    goal,
    steps,
    metadata: { created_via: "company-console-power-mode" },
  };
}

export function DynamicWorkflowPlansPanel() {
  const { companyId, apiBase } = useWorkspace();
  const qc = useQueryClient();
  const [goal, setGoal] = useState("Verify sacred loops pass; capture snapshot; promote if green");
  const [pattern, setPattern] = useState("sequential_verify");
  const [draftPlan, setDraftPlan] = useState<JsonObject | null>(null);

  const { data, isLoading, refetch } = useQuery({
    queryKey: ["power", "workflow-plans", apiBase, companyId],
    queryFn: async () => {
      const res = await listMemoryArtifacts(apiBase, companyId!, "workflow_plan");
      const fromMemory = res.entries.filter((e) => parsePlanBody(e.body));
      return { plans: fromMemory };
    },
    enabled: !!companyId,
  });

  const runMut = useMutation({
    mutationFn: async (plan: JsonObject) => {
      const title = `Run plan: ${String(plan.pattern ?? "workflow")}`;
      const body = [
        "## Dynamic workflow plan",
        "",
        "```json",
        JSON.stringify(plan, null, 2),
        "```",
        "",
        "Execute each step with tool evidence. End with PASS/FAIL/BLOCKED.",
      ].join("\n");
      return createCompanyTaskFromPlan(apiBase, companyId!, title, body);
    },
  });

  const saveMut = useMutation({
    mutationFn: async (plan: JsonObject) => {
      const res = await fetch(`${apiBase}/api/company/companies/${companyId}/memory`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          title: `Workflow plan: ${String(plan.pattern ?? "plan")}`,
          body: JSON.stringify(plan),
          scope: "shared",
          kind: "general",
          artifact_type: "workflow_plan",
          tags: ["workflow_plan", "power_mode"],
        }),
      });
      if (!res.ok) throw new Error(await res.text());
      return res.json();
    },
    onSuccess: () => qc.invalidateQueries({ queryKey: ["power", "workflow-plans", apiBase, companyId] }),
  });

  if (!companyId) {
    return <p className="text-[13px] text-[#636366]">Select a company to view dynamic workflow plans.</p>;
  }

  const plans = data?.plans ?? [];

  return (
    <div className="space-y-4">
      <section className="rounded-xl border border-[#1e1e1e] bg-[#0e0e0e] p-4">
        <h3 className="mb-3 flex items-center gap-2 text-[13px] font-semibold text-gray-100">
          <GitBranch className="size-4 text-cyan-400" aria-hidden />
          Plan builder
        </h3>
        <div className="grid gap-3 md:grid-cols-2">
          <label className="flex flex-col gap-1 text-[11px] text-[#636366]">
            Goal
            <textarea
              value={goal}
              onChange={(e) => setGoal(e.target.value)}
              rows={3}
              className="rounded-lg border border-[#1e1e1e] bg-black/30 p-2 font-sans text-[12px] text-gray-200 outline-none"
            />
          </label>
          <label className="flex flex-col gap-1 text-[11px] text-[#636366]">
            Pattern
            <select
              value={pattern}
              onChange={(e) => setPattern(e.target.value)}
              className="h-9 rounded-lg border border-[#1e1e1e] bg-black/30 px-2 font-sans text-[12px] text-gray-200 outline-none"
            >
              <option value="sequential_verify">sequential_verify</option>
              <option value="parallel_gather">parallel_gather</option>
              <option value="adversarial_review">adversarial_review</option>
            </select>
          </label>
        </div>
        <div className="mt-3 flex flex-wrap gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() => setDraftPlan(buildSamplePlan(goal, pattern))}
          >
            Preview plan
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={!draftPlan || saveMut.isPending}
            onClick={() => draftPlan && saveMut.mutate(draftPlan)}
          >
            Save to memory
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={!draftPlan || runMut.isPending}
            onClick={() => draftPlan && runMut.mutate(draftPlan)}
          >
            <Play className="size-3 mr-1" aria-hidden />
            Run as task
          </Button>
        </div>
        {runMut.isSuccess && runMut.data?.taskId ? (
          <p className="mt-2 font-mono text-[11px] text-emerald-400">Task created: {runMut.data.taskId}</p>
        ) : null}
        {draftPlan ? (
          <pre className="mt-3 max-h-48 overflow-auto rounded-lg bg-black/40 p-3 font-mono text-[10px] text-gray-400">
            {JSON.stringify(draftPlan, null, 2)}
          </pre>
        ) : null}
      </section>

      <div className="flex items-center justify-between">
        <h3 className="text-[13px] font-semibold text-gray-100">Saved plans ({plans.length})</h3>
        <Button type="button" size="sm" variant="ghost" onClick={() => refetch()}>
          <RefreshCw className="size-3.5" aria-hidden />
        </Button>
      </div>

      {isLoading ? <p className="text-[12px] text-[#636366]">Loading…</p> : null}

      <ul className="space-y-2">
        {plans.length === 0 ? (
          <li className="text-[12px] text-[#636366]">No workflow_plan artifacts in company memory yet.</li>
        ) : (
          plans.map((row: MemoryRow) => {
            const plan = parsePlanBody(row.body);
            if (!plan) return null;
            return (
              <li key={row.id} className="rounded-lg border border-[#1e1e1e] p-3 text-[11px]">
                <p className="font-medium text-gray-200">{row.title ?? "Untitled plan"}</p>
                <p className="mt-1 font-mono text-[10px] text-gray-500">{row.created_at}</p>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="mt-2 h-7 px-2"
                  disabled={runMut.isPending}
                  onClick={() => runMut.mutate(plan)}
                >
                  <Play className="size-3 mr-1" aria-hidden />
                  Run this plan
                </Button>
              </li>
            );
          })
        )}
      </ul>
    </div>
  );
}

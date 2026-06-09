"use client";

import { useMemo, useState } from "react";
import { GitBranch, History, Play, Plus } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyCredentials } from "@/app/lib/hsm-queries";
import { SecretBindingPicker, type SecretBindingValue } from "@/app/components/workspace/SecretBindingPicker";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";

type RoutineRun = { id: string; routine: string; status: string; coalesced: boolean; createdAt: string };

export function RoutineEnginePanel() {
  const { apiBase, companyId } = useWorkspace();
  const { data: credentials = [] } = useCompanyCredentials(apiBase, companyId);
  const [name, setName] = useState("Weekly quality digest");
  const [trigger, setTrigger] = useState("schedule");
  const [action, setAction] = useState("create_task");
  const [coalesceKey, setCoalesceKey] = useState("quality-weekly");
  const [binding, setBinding] = useState<SecretBindingValue>({ scope: "routine", providerKey: "", envVar: "" });
  const [runs, setRuns] = useState<RoutineRun[]>([]);

  const revision = useMemo(
    () => ({
      name,
      trigger,
      action,
      coalesceKey,
      bindingScope: binding.scope,
      bindingEnv: binding.envVar || "unbound",
    }),
    [action, binding.envVar, binding.scope, coalesceKey, name, trigger],
  );
  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : binding.envVar ? "ready" : "degraded",
    label: !companyId ? "Needs company" : binding.envVar ? "Ready" : "Local draft",
    detail: !companyId
      ? "Select a company before testing routines."
      : binding.envVar
        ? "Routine draft has an environment binding and can be tested."
        : "Routine can run locally, but no secret binding is attached yet.",
    primaryAction: { label: "Run routine", href: "#routine-runner", disabledReason: !companyId ? "Select a company first." : undefined },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Trigger and action selected", met: !!trigger && !!action },
      { label: "Coalesce key set", met: !!coalesceKey, detail: "Prevents duplicate queued runs." },
    ],
    evidence: [
      { label: "Current revision", available: true, detail: "Revision JSON updates as fields change." },
      { label: "Run history", available: runs.length > 0, detail: runs.length ? `${runs.length} local run${runs.length === 1 ? "" : "s"}` : "No local runs yet." },
    ],
    recovery: [
      { label: "Open connectors", href: "/workspace/credentials", detail: "Attach routine-scoped secrets before production use." },
      { label: "Check notifications", href: "/workspace/notifications", detail: "Use this if the routine sends messages." },
    ],
  });

  function runRoutine() {
    const coalesced = runs.some((run) => run.routine === name && run.status === "queued" && coalesceKey);
    setRuns((prev) => [
      {
        id: crypto.randomUUID(),
        routine: name,
        status: coalesced ? "coalesced" : "queued",
        coalesced,
        createdAt: new Date().toISOString(),
      },
      ...prev,
    ]);
  }

  return (
    <WorkspacePagePattern
      eyebrow="Routine engine v1"
      title="Routines"
      description="Define portable routines with trigger, action, env binding, coalescing, revision metadata, and visible run history."
      routeState={routeState}
    >
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_360px]">
        <section id="routine-runner" className="space-y-4 rounded-xl border border-admin-border bg-card p-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-2">
              <Label>Routine name</Label>
              <Input value={name} onChange={(e) => setName(e.target.value)} />
            </div>
            <div className="space-y-2">
              <Label>Coalesce key</Label>
              <Input value={coalesceKey} onChange={(e) => setCoalesceKey(e.target.value)} />
            </div>
            <div className="space-y-2">
              <Label>Trigger</Label>
              <Select value={trigger} onValueChange={setTrigger}>
                <SelectTrigger><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="schedule">Schedule</SelectItem>
                  <SelectItem value="poll">Poll</SelectItem>
                  <SelectItem value="webhook">Webhook</SelectItem>
                  <SelectItem value="manual">Manual</SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div className="space-y-2">
              <Label>Action</Label>
              <Select value={action} onValueChange={setAction}>
                <SelectTrigger><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem value="create_task">Create task</SelectItem>
                  <SelectItem value="send_notification">Send notification</SelectItem>
                  <SelectItem value="run_worker">Run worker</SelectItem>
                  <SelectItem value="sync_connector">Sync connector</SelectItem>
                </SelectContent>
              </Select>
            </div>
          </div>

          <SecretBindingPicker credentials={credentials} value={binding} onChange={setBinding} label="Routine env secret" />

          <div className="flex flex-wrap gap-2">
            <Button onClick={runRoutine} className="gap-2">
              <Play className="size-4" aria-hidden />
              Run routine
            </Button>
            <Button variant="outline" className="gap-2">
              <Plus className="size-4" aria-hidden />
              Persist revision
            </Button>
          </div>
        </section>

        <aside className="space-y-4">
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2">
              <GitBranch className="size-4 text-primary" aria-hidden />
              <h2 className="text-sm font-semibold">Current revision</h2>
            </div>
            <pre className="overflow-auto rounded-lg bg-muted p-3 text-xs">{JSON.stringify(revision, null, 2)}</pre>
          </div>
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2">
              <History className="size-4 text-primary" aria-hidden />
              <h2 className="text-sm font-semibold">Run history</h2>
            </div>
            <div className="space-y-2">
              {runs.length === 0 ? <p className="text-sm text-muted-foreground">No routine runs yet.</p> : null}
              {runs.map((run) => (
                <div key={run.id} className="rounded-lg border border-admin-border p-3 text-sm">
                  <div className="flex items-center justify-between gap-2">
                    <span>{run.routine}</span>
                    <Badge variant="outline">{run.status}</Badge>
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">{run.createdAt}</p>
                </div>
              ))}
            </div>
          </div>
        </aside>
      </div>
    </WorkspacePagePattern>
  );
}

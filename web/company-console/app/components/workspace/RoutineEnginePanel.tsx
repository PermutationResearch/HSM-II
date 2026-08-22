"use client";

import { useEffect, useMemo, useState } from "react";
import { GitBranch, History, Plus } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyCredentials } from "@/app/lib/hsm-queries";
import { SecretBindingPicker, type SecretBindingValue } from "@/app/components/workspace/SecretBindingPicker";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { agentLoopRoutineTemplates, findAgentLoopRoutineTemplate, type AgentLoopRoutineTemplate } from "@/app/lib/agent-loop-routines";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import {
  createCompanyRoutineRun,
  listCompanyRoutineRuns,
  listCompanyRoutines,
  persistCompanyRoutine,
} from "@/app/lib/durable-workspace-client";
import type { CompanyRoutine, CompanyRoutineRun, RoutineDraft } from "@/app/lib/durable-workspace-surfaces";

export function RoutineEnginePanel() {
  const { apiBase, companyId } = useWorkspace();
  const { data: credentials = [] } = useCompanyCredentials(apiBase, companyId);
  const firstAgentLoop = agentLoopRoutineTemplates[0];
  const [selectedAgentLoopId, setSelectedAgentLoopId] = useState(firstAgentLoop.id);
  const [name, setName] = useState(firstAgentLoop.title);
  const [trigger, setTrigger] = useState<string>(firstAgentLoop.trigger);
  const [action, setAction] = useState<string>(firstAgentLoop.action);
  const [schedule, setSchedule] = useState(firstAgentLoop.schedule);
  const [coalesceKey, setCoalesceKey] = useState(firstAgentLoop.coalesceKey);
  const [binding, setBinding] = useState<SecretBindingValue>({ scope: "routine", providerKey: "", envVar: "" });
  const [routines, setRoutines] = useState<CompanyRoutine[]>([]);
  const [runs, setRuns] = useState<CompanyRoutineRun[]>([]);
  const [selectedRoutineId, setSelectedRoutineId] = useState<string | null>(null);
  const [readLoading, setReadLoading] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const selectedAgentLoop = findAgentLoopRoutineTemplate(selectedAgentLoopId);

  useEffect(() => {
    let cancelled = false;
    setError(null);
    setRoutines([]);
    setRuns([]);
    setSelectedRoutineId(null);
    setReadLoading(!!companyId);
    if (!companyId) return () => { cancelled = true; };
    void listCompanyRoutines(apiBase, companyId)
      .then(async (records) => {
        if (cancelled) return;
        setRoutines(records);
        const current = records[0];
        if (!current) return;
        setSelectedRoutineId(current.id);
        const history = await listCompanyRoutineRuns(apiBase, companyId, current.id);
        if (!cancelled) setRuns(history);
      })
      .catch((cause) => {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (!cancelled) setReadLoading(false);
      });
    return () => { cancelled = true; };
  }, [apiBase, companyId]);

  const draft = useMemo<RoutineDraft>(() => ({
    name,
    trigger,
    action,
    schedule,
    coalesceKey,
    templateId: selectedAgentLoop?.id ?? "custom",
    outputContract: selectedAgentLoop?.outputContract ?? "custom",
    binding,
  }), [action, binding, coalesceKey, name, schedule, selectedAgentLoop?.id, selectedAgentLoop?.outputContract, trigger]);

  const revision = useMemo(() => ({
    ...draft,
    persistedRoutineId: selectedRoutineId,
  }), [draft, selectedRoutineId]);

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : readLoading ? "degraded" : error ? "blocked" : "ready",
    label: !companyId ? "Needs company" : readLoading ? "Loading durable state" : error ? "API error" : "Durable API",
    detail: !companyId
      ? "Select a company before testing routines."
      : readLoading
        ? "Reading routine definitions and run history from Company OS."
        : error
          ? error
          : "Definitions and run history are stored in Company OS.",
    primaryAction: { label: "Record run request", href: "#routine-runner", disabledReason: !companyId ? "Select a company first." : readLoading ? "Loading durable routines." : undefined },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Trigger and action selected", met: !!trigger && !!action },
      { label: "Schedule set", met: !!schedule, detail: schedule || "No schedule selected." },
      { label: "Coalesce key set", met: !!coalesceKey, detail: "Prevents duplicate active run records." },
    ],
    evidence: [
      { label: "Persisted definitions", available: routines.length > 0, detail: `${routines.length} durable routine${routines.length === 1 ? "" : "s"}` },
      { label: "Run request history", available: runs.length > 0, detail: runs.length ? `${runs.length} durable run request${runs.length === 1 ? "" : "s"}` : "No durable run requests yet." },
    ],
    recovery: [
      { label: "Open connectors", href: "/workspace/credentials", detail: "Attach routine-scoped secrets before production use." },
      { label: "Check notifications", href: "/workspace/notifications", detail: "Use this if the routine sends messages." },
    ],
  });

  async function refreshDurableState(routineId: string) {
    if (!companyId) return;
    setReadLoading(true);
    try {
      const [definitions, history] = await Promise.all([
        listCompanyRoutines(apiBase, companyId),
        listCompanyRoutineRuns(apiBase, companyId, routineId),
      ]);
      setRoutines(definitions);
      setRuns(history);
      setSelectedRoutineId(routineId);
    } finally {
      setReadLoading(false);
    }
  }

  async function persistRevision() {
    if (!companyId) return;
    setPending(true);
    setError(null);
    try {
      const routineId = await persistCompanyRoutine(apiBase, companyId, draft);
      await refreshDurableState(routineId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPending(false);
    }
  }

  async function recordRunRequest() {
    if (!companyId) return;
    setPending(true);
    setError(null);
    try {
      const routineId = await persistCompanyRoutine(apiBase, companyId, draft);
      await createCompanyRoutineRun(apiBase, companyId, routineId, coalesceKey);
      await refreshDurableState(routineId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPending(false);
    }
  }

  function applyAgentLoopTemplate(template: AgentLoopRoutineTemplate) {
    setSelectedAgentLoopId(template.id);
    setName(template.title);
    setTrigger(template.trigger);
    setAction(template.action);
    setSchedule(template.schedule);
    setCoalesceKey(template.coalesceKey);
  }

  return (
    <WorkspacePagePattern
      eyebrow="Routine engine v1"
      title="Routines"
      description="Save portable routine definitions and record durable run requests. This surface does not execute the routine."
      routeState={routeState}
    >
      <div className="grid gap-4 lg:grid-cols-[minmax(0,1fr)_360px]">
        <section id="routine-runner" className="space-y-4 rounded-xl border border-admin-border bg-card p-4">
          <div className="grid gap-3 xl:grid-cols-4">
            {agentLoopRoutineTemplates.map((template) => (
              <button
                key={template.id}
                type="button"
                className={`rounded-lg border p-3 text-left transition ${
                  selectedAgentLoopId === template.id ? "border-primary bg-primary/10" : "border-admin-border bg-black/10 hover:border-primary/60"
                }`}
                onClick={() => applyAgentLoopTemplate(template)}
              >
                <span className="block text-sm font-medium text-foreground">{template.title}</span>
                <span className="mt-1 block font-mono text-[10px] text-muted-foreground">{template.schedule}</span>
                <span className="mt-2 block text-[11px] text-muted-foreground">{template.outputContract}</span>
              </button>
            ))}
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-2"><Label>Routine name</Label><Input value={name} onChange={(e) => setName(e.target.value)} /></div>
            <div className="space-y-2"><Label>Coalesce key</Label><Input value={coalesceKey} onChange={(e) => setCoalesceKey(e.target.value)} /></div>
            <div className="space-y-2"><Label>Schedule</Label><Input value={schedule} onChange={(e) => setSchedule(e.target.value)} /></div>
            <div className="space-y-2">
              <Label>Trigger</Label>
              <Select value={trigger} onValueChange={setTrigger}><SelectTrigger><SelectValue /></SelectTrigger><SelectContent><SelectItem value="schedule">Schedule</SelectItem><SelectItem value="poll">Poll</SelectItem><SelectItem value="webhook">Webhook</SelectItem><SelectItem value="manual">Manual</SelectItem></SelectContent></Select>
            </div>
            <div className="space-y-2">
              <Label>Action</Label>
              <Select value={action} onValueChange={setAction}><SelectTrigger><SelectValue /></SelectTrigger><SelectContent><SelectItem value="create_task">Create task</SelectItem><SelectItem value="send_notification">Send notification</SelectItem><SelectItem value="run_worker">Run worker</SelectItem><SelectItem value="sync_connector">Sync connector</SelectItem></SelectContent></Select>
            </div>
          </div>

          <SecretBindingPicker credentials={credentials} value={binding} onChange={setBinding} label="Routine env secret" />
          {readLoading ? <p role="status" className="text-sm text-muted-foreground">Loading durable routines and run history…</p> : null}
          {error ? <p role="alert" className="text-sm text-red-400">{error}</p> : null}
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => void recordRunRequest()} disabled={pending || readLoading || !companyId} className="gap-2"><History className="size-4" aria-hidden />{pending ? "Saving…" : "Record run request"}</Button>
            <Button variant="outline" onClick={() => void persistRevision()} disabled={pending || readLoading || !companyId} className="gap-2"><Plus className="size-4" aria-hidden />Save definition</Button>
          </div>
        </section>

        <aside className="space-y-4">
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2"><GitBranch className="size-4 text-primary" aria-hidden /><h2 className="text-sm font-semibold">Current revision</h2></div>
            <pre className="overflow-auto rounded-lg bg-muted p-3 text-xs">{JSON.stringify(revision, null, 2)}</pre>
          </div>
          <div className="rounded-xl border border-admin-border bg-card p-4">
            <div className="mb-3 flex items-center gap-2"><History className="size-4 text-primary" aria-hidden /><h2 className="text-sm font-semibold">Run request history</h2></div>
            <div className="space-y-2">
              {runs.length === 0 ? <p className="text-sm text-muted-foreground">No durable run requests yet.</p> : null}
              {runs.map((run) => (
                <div key={run.id} className="rounded-lg border border-admin-border p-3 text-sm">
                  <div className="flex items-center justify-between gap-2"><span>{routines.find((routine) => routine.id === run.routine_id)?.name ?? name}</span><Badge variant="outline">{run.status}</Badge></div>
                  <p className="mt-1 text-xs text-muted-foreground">{run.created_at}</p>
                  <p className="mt-1 font-mono text-[10px] text-muted-foreground">{run.coalescing_key ?? "no coalescing key"}</p>
                </div>
              ))}
            </div>
          </div>
        </aside>
      </div>
    </WorkspacePagePattern>
  );
}

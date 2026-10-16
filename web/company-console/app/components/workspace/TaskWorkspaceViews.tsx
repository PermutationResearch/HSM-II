"use client";

import { useEffect, useRef, useState } from "react";
import Link from "next/link";
import { useSearchParams } from "next/navigation";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { useCompanyTasks } from "@/app/lib/hsm-queries";
import {
  changeWorkspacePresentation, compareTaskArtifacts, loadSavedWorkspaces, projectTaskLedger,
  saveWorkspacePresentation, taskWorkspaceReferences, WORKSPACE_REFERENCE_KINDS,
  type SavedWorkspace, type WorkspacePresentation,
} from "@/app/lib/workspace-presentation";

const VIEW_LABELS = { board: "Board", chart: "Status chart", notebook: "Task notebook", compare: "Artifact references" } as const;
const control = "rounded border border-[color:var(--apple-separator)] px-3 py-2 text-xs disabled:opacity-50";

export function TaskWorkspaceViews() {
  const { apiBase, companyId, setPropertiesSelection } = useWorkspace();
  const requestedTaskId = useSearchParams().get("task") ?? "";
  const { data: tasks = [], isLoading, error: taskError } = useCompanyTasks(apiBase, companyId);
  const [saved, setSaved] = useState<SavedWorkspace[]>([]);
  const [selected, setSelected] = useState<SavedWorkspace | null>(null);
  const [taskId, setTaskId] = useState("");
  const [compareId, setCompareId] = useState("");
  const [extraRefs, setExtraRefs] = useState({ chat: "", approval: "", trace: "" });
  const [view, setView] = useState<WorkspacePresentation["selectedView"]>("board");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const scope = `${apiBase}:${companyId}:${requestedTaskId}`;
  const currentScope = useRef(scope);
  currentScope.current = scope;

  useEffect(() => {
    let active = true;
    setSaved([]); setSelected(null); setTaskId(requestedTaskId); setCompareId(""); setExtraRefs({ chat: "", approval: "", trace: "" });
    setError(null); setBusy(false); setView("board");
    if (companyId) loadSavedWorkspaces(apiBase, companyId)
      .then(rows => {
        if (!active) return;
        setSaved(rows);
        if (requestedTaskId) {
          const match = rows.find(row => row.presentation.refs.some(ref => ref.kind === "task" && ref.ref === requestedTaskId));
          if (match) {
            setSelected(match); setView(match.presentation.selectedView);
            setExtraRefs({ chat: match.presentation.refs.find(ref => ref.kind === "chat")?.ref ?? "", approval: match.presentation.refs.find(ref => ref.kind === "approval")?.ref ?? "", trace: match.presentation.refs.find(ref => ref.kind === "trace")?.ref ?? "" });
          }
        }
      })
      .catch(reason => { if (active) setError(reason instanceof Error ? reason.message : "Workspace views could not load"); });
    return () => { active = false; };
  }, [apiBase, companyId, requestedTaskId]);

  const task = tasks.find(row => row.id === taskId);
  const comparedTask = tasks.find(row => row.id === compareId);
  const groups = projectTaskLedger(tasks);
  const comparison = task && comparedTask ? compareTaskArtifacts(task, comparedTask) : null;

  function open(savedView: SavedWorkspace) {
    setSelected(savedView); setView(savedView.presentation.selectedView);
    setTaskId(savedView.presentation.refs.find(ref => ref.kind === "task")?.ref ?? "");
    setExtraRefs({ chat: savedView.presentation.refs.find(ref => ref.kind === "chat")?.ref ?? "",
      approval: savedView.presentation.refs.find(ref => ref.kind === "approval")?.ref ?? "", trace: savedView.presentation.refs.find(ref => ref.kind === "trace")?.ref ?? "" });
  }

  async function persist(parked: boolean) {
    if (!companyId || busy) return;
    const operationScope = scope;
    setBusy(true); setError(null);
    try {
      // An existing workspace retains references if the task is no longer readable.
      const refs = selected?.presentation.refs.filter(ref => ref.kind !== "chat" && ref.kind !== "approval" && ref.kind !== "trace") ?? [];
      if (task) for (const ref of taskWorkspaceReferences(task)) {
        if (!refs.some(savedRef => savedRef.kind === ref.kind && savedRef.ref === ref.ref)) refs.push(ref);
      }
      for (const kind of ["chat", "approval", "trace"] as const) if (extraRefs[kind].trim()) refs.push({ kind, ref: extraRefs[kind].trim() });
      const next: WorkspacePresentation = selected
        ? changeWorkspacePresentation(selected.presentation, { parked, selectedView: view, refs })
        : { schema: "hsm.workspace.presentation.v1", companyId, revision: 1, title: task?.title ?? "Task workspace", parked, selectedView: view, refs };
      const sessionKey = selected?.sessionKey ?? `workspace-view:${crypto.randomUUID()}`;
      const receipt = await saveWorkspacePresentation(apiBase, companyId, sessionKey, next);
      if (currentScope.current !== operationScope) return;
      setSaved(rows => [receipt, ...rows.filter(row => row.sessionKey !== sessionKey)]);
      setSelected(receipt);
    } catch (reason) {
      if (currentScope.current === operationScope) setError(reason instanceof Error ? reason.message : "Workspace save failed");
    } finally { if (currentScope.current === operationScope) setBusy(false); }
  }

  if (!companyId) return <p className="pc-page-desc">Select a company to open its task workspaces.</p>;
  return <section className="space-y-5" aria-label="Resumable task workspace">
    <header>
      <h2 className="pc-page-title">Task workspaces</h2>
      <p className="pc-page-desc">Keep record references and your view together. Parking preserves the view; execution continues under its existing controls.</p>
    </header>
    {error || taskError ? <p role="alert" className="text-sm text-destructive">{error ?? taskError?.message}</p> : null}
    <div className="flex flex-wrap gap-2">
      <button className={control} type="button" disabled={busy} onClick={() => { setSelected(null); setTaskId(""); setExtraRefs({ chat: "", approval: "", trace: "" }); }}>New view</button>
      <button className={control} type="button" disabled={busy || (!task && !selected)} onClick={() => void persist(false)}>{busy ? "Saving…" : selected?.presentation.parked ? "Restore view" : "Save view"}</button>
      <button className={control} type="button" disabled={busy || (!task && !selected) || selected?.presentation.parked === true} onClick={() => void persist(true)}>Park view</button>
      <span role="status" className="self-center text-xs text-muted-foreground">{selected ? `${selected.presentation.parked ? "Parked" : "Open"} · saved revision ${selected.presentation.revision}` : "Unsaved view"}</span>
    </div>
    <div className="grid gap-5 lg:grid-cols-[230px_minmax(0,1fr)]">
      <aside className="space-y-3" aria-label="Saved views">
        <h3 className="text-sm font-semibold">Saved views</h3>
        {saved.length === 0 ? <p className="text-xs text-muted-foreground">No saved views.</p> : saved.map(row => <button key={row.sessionKey} className={`${control} block w-full text-left`} type="button" disabled={busy} onClick={() => open(row)}>{row.presentation.title}<span className="block text-muted-foreground">{row.presentation.parked ? "Parked" : "Open"} · r{row.presentation.revision}</span></button>)}
      </aside>
      <div className="min-w-0 space-y-4">
        <label className="block text-xs">Task<select className={`${control} mt-1 block w-full`} value={taskId} onChange={event => { setTaskId(event.target.value); setSelected(null); }} disabled={busy}>
          <option value="">Choose a task</option>{taskId && !task ? <option value={taskId}>Saved task is unavailable</option> : null}
          {tasks.map(row => <option key={row.id} value={row.id}>{row.title}</option>)}
        </select></label>
        {task ? <div className="rounded border border-[color:var(--apple-separator)] p-3 text-xs"><button type="button" className="text-primary hover:underline" onClick={() => setPropertiesSelection({ kind: "task", id: task.id, title: task.title })}>Inspect task</button><p className="mt-1">Recorded state: {task.state} · Owner: {task.owner_persona ?? task.checked_out_by ?? "Unassigned"}</p><p>Run: {task.run?.status ?? "No recorded run"}</p></div> : taskId ? <p className="text-xs text-muted-foreground">This task is unavailable in the current ledger. Saved references are preserved.</p> : null}
        <details><summary className="cursor-pointer text-xs">Related chat, approval, and trace references</summary><p className="my-2 text-xs text-muted-foreground">Save existing record IDs here. References do not grant access or resolve approvals.</p>{(["chat", "approval", "trace"] as const).map(kind => <label className="mb-2 block text-xs" key={kind}>{kind}<input className={`${control} ml-2`} value={extraRefs[kind]} onChange={event => setExtraRefs(previous => ({ ...previous, [kind]: event.target.value }))} disabled={busy} /></label>)}</details>
        <div className="flex flex-wrap gap-2" aria-label="Ledger views">{(["board", "chart", "notebook", "compare"] as const).map(key => <button key={key} type="button" aria-pressed={view === key} className={`${control} ${view === key ? "bg-primary/10" : ""}`} onClick={() => setView(key)}>{VIEW_LABELS[key]}</button>)}</div>
        {isLoading ? <p role="status">Loading ledger…</p> : view === "board" ? <div className="grid gap-3 sm:grid-cols-2">{groups.map(group => <section key={group.state} className="rounded border border-[color:var(--apple-separator)] p-3"><h3 className="text-xs font-semibold">{group.state} · {group.count}</h3>{group.tasks.map(row => <button key={row.id} type="button" className="mt-2 block text-left text-xs text-primary" onClick={() => { setTaskId(row.id); setSelected(null); }}>{row.title}</button>)}</section>)}</div>
          : view === "chart" ? <div aria-label="Task counts by recorded state">{groups.map(group => <div key={group.state} className="mb-3 text-xs"><span>{group.state}: {group.count}</span><meter className="ml-3 w-40" min={0} max={Math.max(tasks.length, 1)} value={group.count}>{group.count} of {tasks.length}</meter></div>)}</div>
          : view === "notebook" ? <section><h3 className="text-sm font-semibold">Saved task brief</h3><p className="mt-2 whitespace-pre-wrap text-sm">{task?.specification || "Select a task with a recorded brief."}</p></section>
          : <section className="space-y-3"><p className="text-xs text-muted-foreground">Compare attachment references from two tasks. Shared paths do not establish equal contents or verified results.</p><label className="block text-xs">Compare with<select className={`${control} ml-2`} value={compareId} onChange={event => setCompareId(event.target.value)}><option value="">Choose another task</option>{tasks.filter(row => row.id !== taskId).map(row => <option key={row.id} value={row.id}>{row.title}</option>)}</select></label>{comparison ? Object.entries(comparison).map(([label, paths]) => <div key={label}><h3 className="text-xs font-semibold">{label === "shared" ? "Shared references" : label === "leftOnly" ? "Selected task only" : "Other task only"}</h3><p className="whitespace-pre-wrap break-all text-xs">{paths.join("\n") || "None"}</p></div>) : null}</section>}
        <details open><summary className="text-xs font-semibold">Workspace references</summary><dl className="mt-2 grid gap-2 text-xs">{WORKSPACE_REFERENCE_KINDS.map(kind => <div key={kind}><dt className="font-medium capitalize">{kind}</dt><dd className="break-all text-muted-foreground">{(selected?.presentation.refs ?? (task ? taskWorkspaceReferences(task) : [])).filter(ref => ref.kind === kind).map(ref => ref.ref).join(", ") || "No saved reference"}</dd></div>)}</dl></details>
        <div className="flex flex-wrap gap-3 text-xs"><Link href="/workspace/dialogue" className="text-primary">Chat records</Link><Link href="/workspace/files" className="text-primary">Artifacts</Link><Link href="/workspace/approvals" className="text-primary">Approvals</Link><Link href="/workspace/trace" className="text-primary">Traces</Link></div>
      </div>
    </div>
  </section>;
}

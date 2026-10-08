"use client";

import { useState, type FormEvent } from "react";
import { InstalledApplicationScreen } from "@/app/components/console/InstalledApplicationScreen";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { type JsonObject } from "@/app/lib/json-value";
import { applicationView, screenInput, type ApplicationScreen, type ApplicationView } from "@/app/lib/application-view";

export default function ApplicationsPage() {
  const { companyId } = useWorkspace();
  const [namespace, setNamespace] = useState("applications");
  const [applicationId, setApplicationId] = useState("customer-tracker");
  const [view, setView] = useState<ApplicationView | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState("");
  const [checkpointName, setCheckpointName] = useState("");
  const [branchName, setBranchName] = useState("");
  const [restoreName, setRestoreName] = useState("");
  const [confirmRestore, setConfirmRestore] = useState(false);
  const scope = `${companyId}/${namespace}/${applicationId}`;
  const current = loaded === scope ? view : null;

  async function request(extra: JsonObject = {}) {
    const response = await fetch("/api/applications", { method: "POST", credentials: "include", headers: { "content-type": "application/json" },
      body: JSON.stringify({ companyId, namespace, applicationId, ...extra }) });
    const result = await response.json();
    if (!response.ok) throw new Error(result.error ?? `Application request failed (${response.status})`);
    return result;
  }
  async function refresh() {
    setBusy(true); setError("");
    try { const next = applicationView(await request()); setView(next); setLoaded(scope); if (!next) setNotice("This application has not been installed. Ask Company OS to create it."); }
    catch (cause) { setError(cause instanceof Error ? cause.message : "Application could not be loaded"); }
    finally { setBusy(false); }
  }
  async function submit(event: FormEvent<HTMLFormElement>, screen: ApplicationScreen) {
    event.preventDefault();
    if (!current || !screen.submit_function) return;
    const form = event.currentTarget;
    setBusy(true); setError(""); setNotice("");
    try {
      const values = Object.fromEntries(Array.from(new FormData(form).entries()).map(([key, value]) => [key, String(value)]));
      const input = screenInput(current, screen, values, values.id || crypto.randomUUID());
      await request({ function: screen.submit_function, input, expectedVersion: current.version });
      const next = applicationView(await request()); setView(next); setLoaded(scope); form.reset(); setNotice("Saved. The table shows the retained application records.");
    } catch (cause) { setError(cause instanceof Error ? cause.message : "Save failed"); }
    finally { setBusy(false); }
  }
  async function recover(recovery: JsonObject) {
    if (!current) return;
    setBusy(true); setError(""); setNotice("");
    try {
      await request({ recovery, expectedVersion: current.version });
      const next = applicationView(await request()); setView(next); setLoaded(scope);
      setConfirmRestore(false); setRestoreName("");
      setNotice(recovery.action === "fork" ? `Branch created: ${String(recovery.target_application_id)}. Open it by application name.` : "Recovery operation completed. Application state refreshed.");
    } catch (cause) { setError(cause instanceof Error ? cause.message : "Recovery operation failed"); }
    finally { setBusy(false); }
  }
  return <main className="mx-auto max-w-5xl space-y-6 p-6">
    <h1 className="text-2xl font-semibold">Company applications</h1>
    <p>Create or extend an application in Company OS chat, then use its installed screens here.</p>
    <div className="flex flex-wrap items-end gap-3">
      <label>Namespace<input className="block rounded border p-2" value={namespace} onChange={event => setNamespace(event.target.value)} /></label>
      <label>Application<input className="block rounded border p-2" value={applicationId} onChange={event => setApplicationId(event.target.value)} /></label>
      <button className="rounded border px-4 py-2" disabled={busy || !companyId} onClick={() => void refresh()}>Open / refresh</button>
    </div>
    {error && <p role="alert">{error}</p>}{notice && <p role="status">{notice}</p>}
    {current && <p>Revision {current.revision} · state version {current.version}</p>}
    {current?.screens.map(screen => <InstalledApplicationScreen key={screen.id} view={current} screen={screen} busy={busy} onSubmit={event => void submit(event, screen)} />)}
    {current && <section className="space-y-4 rounded border p-4">
      <h2 className="text-lg font-semibold">History and recovery</h2>
      <ol className="space-y-2">{current.history?.map(revision => <li key={revision.revision}>
        <strong>Revision {revision.revision}{revision.revision === current.revision ? " · active" : ""}</strong>
        {revision.predecessor !== null && <span> · follows {revision.predecessor}</span>}
        <p>Functions: {revision.functions.join(", ") || "none"}. Models: {revision.models.join(", ") || "none"}. Screens: {revision.screens.join(", ") || "none"}.</p>
        <p>{revision.changes.join("; ") || "Definitions unchanged"}</p>
      </li>)}</ol>
      <button className="rounded border px-3 py-2" disabled={busy || current.history?.find(item => item.revision === current.revision)?.predecessor == null}
        onClick={() => void recover({ action: "rollback" })}>Roll back code · preserve data</button>
      <div className="flex flex-wrap items-end gap-3">
        <label>Checkpoint name<input className="block rounded border p-2" maxLength={128} value={checkpointName} onChange={event => setCheckpointName(event.target.value)} /></label>
        <button className="rounded border px-3 py-2" disabled={busy || !checkpointName.trim() || (current.checkpoints?.length ?? 0) >= 4}
          onClick={() => void recover({ action: "checkpoint", name: checkpointName })}>Save code and data checkpoint</button>
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <label>Branch application name<input className="block rounded border p-2" maxLength={256} value={branchName} onChange={event => setBranchName(event.target.value)} /></label>
        <button className="rounded border px-3 py-2" disabled={busy || !branchName.trim() || branchName === applicationId}
          onClick={() => void recover({ action: "fork", target_application_id: branchName })}>Create branch</button>
      </div>
      <p>Branching requires host permission for the destination application.</p>
      <label>Restore checkpoint<select className="ml-2 rounded border p-2" value={restoreName} onChange={event => { setRestoreName(event.target.value); setConfirmRestore(false); }}>
        <option value="">Choose a checkpoint</option>{current.checkpoints?.map(checkpoint => <option key={checkpoint.name} value={checkpoint.name}>{checkpoint.name} · revision {checkpoint.revision}</option>)}
      </select></label>
      <label className="block"><input type="checkbox" checked={confirmRestore} onChange={event => setConfirmRestore(event.target.checked)} /> Replace current code, data and workflows with this checkpoint</label>
      <button className="rounded border px-3 py-2" disabled={busy || !restoreName || !confirmRestore}
        onClick={() => void recover({ action: "restore", name: restoreName, confirmDataRestore: confirmRestore })}>Restore checkpoint</button>
    </section>}
  </main>;
}

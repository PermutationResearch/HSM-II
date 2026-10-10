"use client";

import { useState } from "react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { useWorldRepairEnrollment, useSaveWorldRepairEnrollment, worldRepairEnrollmentBody, type WorldRepairEnrollment as Enrollment } from "@/app/lib/living-world";

function EnrollmentEditor({ apiBase, companyId, initial, onClose }: { apiBase: string; companyId: string; initial: Enrollment | null; onClose: () => void }) {
  const [draft, setDraft] = useState<Enrollment>(initial ?? { workspaceId: "", ledgerPath: "", observe: false, publish: false, unattended: false });
  const save = useSaveWorldRepairEnrollment(apiBase, companyId);
  let invalid = "";
  try { worldRepairEnrollmentBody(draft); } catch (error) { invalid = error instanceof Error ? error.message : "Review the enrollment fields."; }
  return <form className="space-y-3" onSubmit={(event) => { event.preventDefault(); if (!invalid) save.mutate(draft, { onSuccess: onClose }); }}>
    <label className="block space-y-1 text-sm">Workspace ID<Input maxLength={200} value={draft.workspaceId} disabled={save.isPending} onChange={(event) => setDraft({ ...draft, workspaceId: event.target.value })} /></label>
    <label className="block space-y-1 text-sm">Ledger path<Input maxLength={2000} value={draft.ledgerPath} disabled={save.isPending} onChange={(event) => setDraft({ ...draft, ledgerPath: event.target.value })} /></label>
    <label className="block space-y-1 text-sm">Builder agent ID<Input value={draft.builderAgentId ?? ""} disabled={save.isPending} onChange={(event) => setDraft({ ...draft, builderAgentId: event.target.value || undefined })} /></label>
    <p className="text-xs text-muted-foreground">Unattended publication requires the UUID of an active supported builder. Saving this policy reviews that identity; the server validates its eligibility.</p>
    <p className="text-xs text-muted-foreground">Use the exact workspace and ledger configured for the repair worker. Changing either binding or unattended authority requires finishing or dispositioning active repairs first.</p>
    {([
      ["observe", "Observe failures"],
      ["publish", "Publish tracked repair work"],
      ["unattended", "Allow unattended builders under this reviewed policy"],
    ] as const).map(([field, label]) => <label key={field} className="flex items-center gap-2 text-sm"><input type="checkbox" checked={draft[field]} disabled={save.isPending} onChange={(event) => setDraft({ ...draft, [field]: event.target.checked })} />{label}</label>)}
    <p className="text-xs text-muted-foreground">Pausing publication retains the selected unattended grant. Candidate acceptance remains a separate human review.</p>
    {invalid ? <p className="text-xs text-muted-foreground">{invalid}</p> : null}
    {save.error ? <p role="alert" className="text-sm text-destructive">{save.error.message}</p> : null}
    <div className="flex gap-2"><Button type="submit" disabled={!!invalid || save.isPending}>{save.isPending ? "Saving…" : "Save reviewed policy"}</Button><Button type="button" variant="outline" disabled={save.isPending} onClick={onClose}>Cancel</Button></div>
  </form>;
}

export function WorldRepairEnrollment({ apiBase, companyId, canEdit }: { apiBase: string; companyId: string; canEdit: boolean }) {
  const enrollment = useWorldRepairEnrollment(apiBase, companyId);
  const [editing, setEditing] = useState(false);
  return <section aria-label="Repair enrollment" className="space-y-3 rounded-md border p-3">
    <h3 className="text-sm font-medium">Repair policy</h3>
    {enrollment.isLoading ? <p className="text-sm text-muted-foreground">Loading enrollment…</p> : null}
    {enrollment.error ? <p role="alert" className="text-sm text-destructive">Enrollment unavailable: {enrollment.error.message}</p> : null}
    {enrollment.isSuccess && !editing ? <>
      {enrollment.data ? <><p className="text-sm">Observation {enrollment.data.observe ? "enabled" : "paused"} · Publication {enrollment.data.publish ? "enabled" : "paused"} · Unattended builders {enrollment.data.unattended ? "granted" : "not granted"}</p>
        <dl className="break-all text-xs"><dt>Workspace</dt><dd className="font-mono">{enrollment.data.workspaceId}</dd><dt>Ledger</dt><dd className="font-mono">{enrollment.data.ledgerPath}</dd><dt>Builder agent</dt><dd className="font-mono">{enrollment.data.builderAgentId ?? "No reviewed builder"}</dd><dt>Policy receipt</dt><dd className="font-mono">{enrollment.data.decisionReceiptId ?? "Unavailable"}</dd></dl></>
        : <p className="text-sm text-muted-foreground">No reviewed repair policy. Enroll a configured worker to publish repair work.</p>}
      {canEdit ? <Button variant="outline" onClick={() => setEditing(true)}>{enrollment.data ? "Review enrollment" : "Enroll repair worker"}</Button> : null}
    </> : null}
    {editing && canEdit && enrollment.isSuccess ? <EnrollmentEditor apiBase={apiBase} companyId={companyId} initial={enrollment.data} onClose={() => setEditing(false)} /> : null}
  </section>;
}

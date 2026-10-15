"use client";

import { useState } from "react";
import { WorldRepairEnrollment } from "./WorldRepairEnrollment";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import {
  useTriageWorldRepair, useVerifyWorldRepair, useRetryWorldRepair, useTriageWorldRepairIncident, useWorldRepairIncidents, useWorldRepairDetail, useWorldRepairs, worldRepairStageLabel, type WorldRepair, type WorldRepairIncident,
} from "@/app/lib/living-world";

function RepairEvidence({ apiBase, companyId, repair }: { apiBase: string; companyId: string; repair: WorldRepair }) {
  const detail = useWorldRepairDetail(apiBase, companyId, repair.id);
  const occurrences = Array.isArray(detail.data?.occurrences) ? detail.data.occurrences : [];
  const verifications = Array.isArray(detail.data?.verifications) ? detail.data.verifications : [];
  return <div className="space-y-2 text-xs">
    {detail.isLoading ? <p>Loading evidence…</p> : null}
    {detail.error ? <p role="alert" className="text-destructive">{detail.error.message}</p> : null}
    <dl className="grid gap-1 break-all">
      <div><dt className="inline text-muted-foreground">Episode: </dt><dd className="inline font-mono">{repair.id}</dd></div>
      <div><dt className="inline text-muted-foreground">Failed version: </dt><dd className="inline font-mono">{repair.failedVersionId ?? "Not retained"}</dd></div>
      <div><dt className="inline text-muted-foreground">Candidate: </dt><dd className="inline font-mono">{repair.candidateVersionId ?? "Not proposed"}</dd></div>
      <div><dt className="inline text-muted-foreground">Verification: </dt><dd className="inline font-mono">{repair.verificationId ?? "No verification receipt"}</dd></div>
      <div><dt className="inline text-muted-foreground">Verifier run: </dt><dd className="inline font-mono">{repair.verifierRunId ?? "Not admitted"}</dd></div>
    </dl>
    {occurrences.length ? <ul aria-label="Source failures" className="space-y-1">
      {occurrences.flatMap((value, index) => isRecordValue(value) && isStringValue(value.source_event_id)
        ? [<li key={index}>Failure <span className="font-mono">{value.source_event_id}</span> · {isStringValue(value.disposition) ? value.disposition.replace(/_/g, " ") : "Disposition unavailable"}</li>] : [])}
    </ul> : null}
    {verifications.length ? <ul aria-label="Verification reports" className="space-y-1">
      {verifications.flatMap((value, index) => isRecordValue(value)
        ? [<li key={index}>Report <span className="font-mono">{isStringValue(value.id) ? value.id : "Unavailable"}</span> · {value.passed === true ? "Passed" : value.passed === false ? "Failed" : "Result unavailable"}{isStringValue(value.report_sha256) ? ` · digest ${value.report_sha256}` : ""}</li>] : [])}
    </ul> : null}
    <p className="text-muted-foreground">Acceptance alone does not complete a repair. Current verification, completion receipts and confirmed Beads closure are required.</p>
  </div>;
}

function RepairRow({ apiBase, companyId, repair, canTriage }: { apiBase: string; companyId: string; repair: WorldRepair; canTriage: boolean }) {
  const { setPropertiesSelection } = useWorkspace();
  const [expanded, setExpanded] = useState(false);
  const [note, setNote] = useState("");
  const [rebaseDependencies, setRebaseDependencies] = useState(false);
  const triage = useTriageWorldRepair(apiBase, companyId);
  const verify = useVerifyWorldRepair(apiBase, companyId);
  const retry = useRetryWorldRepair(apiBase, companyId);
  const unresolved = !["closed", "cancelled", "intended_rejection", "disposition"].includes(repair.stage);
  return <article className="space-y-3 rounded-md border p-3" aria-label={`Repair ${repair.name}`}>
    <div className="flex flex-wrap items-center justify-between gap-2">
      <h3 className="text-sm font-medium">{repair.name || "World expression"}</h3>
      <Badge variant={repair.stage === "closed" ? "secondary" : "outline"}>{worldRepairStageLabel(repair.stage)}</Badge>
    </div>
    <p className="text-xs text-muted-foreground">{repair.occurrenceCount} recorded failure{repair.occurrenceCount === 1 ? "" : "s"} · generation {repair.generation}{repair.beadId ? ` · Bead ${repair.beadId}` : " · Bead not published"}</p>
    {repair.lastError ? <p role="alert" className="text-sm text-destructive">{repair.lastError}</p> : null}
    <div className="flex flex-wrap gap-2">
      {repair.taskId ? <Button size="sm" variant="outline" onClick={() => setPropertiesSelection({ kind: "task", id: repair.taskId!, title: `Repair ${repair.name}` })}>Open repair task</Button> : null}
      {canTriage && ["accepted", "verification_failed"].includes(repair.stage) ? <Button size="sm" disabled={verify.isPending} onClick={() => verify.mutate({ episodeId: repair.id })}>{verify.isPending ? "Verifying…" : "Verify accepted repair"}</Button> : null}
      <Button size="sm" variant="outline" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>{expanded ? "Hide evidence" : "Inspect evidence"}</Button>
    </div>
    {verify.error ? <p role="alert" className="text-sm text-destructive">{verify.error.message}</p> : null}
    {expanded ? <>
      <RepairEvidence apiBase={apiBase} companyId={companyId} repair={repair} />
      {canTriage && unresolved ? <div className="space-y-2 border-t pt-3">
        <Textarea aria-label={`Review note for ${repair.name}`} value={note} onChange={(event) => setNote(event.target.value)} placeholder="Record your diagnosis or reason before changing the repair." rows={2} />
        <label className="flex items-start gap-2 text-xs"><input type="checkbox" checked={rebaseDependencies} onChange={(event) => setRebaseDependencies(event.target.checked)} className="mt-0.5" /><span>Review the current accepted dependency versions as this retry’s reproduction snapshot. Use this only after checking why dependencies changed.</span></label>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" disabled={!note.trim() || retry.isPending} onClick={() => retry.mutate({ episodeId: repair.id, note, rebaseDependencies })}>Approve another repair attempt</Button>
          {([ ["needs_triage", "Request diagnosis"], ["intended_rejection", "Intended rejection"], ["cancelled", "Cancel repair"] ] as const).map(([disposition, label]) =>
            <Button key={disposition} size="sm" variant="outline" disabled={!note.trim() || triage.isPending} onClick={() => triage.mutate({ episodeId: repair.id, disposition, note })}>{label}</Button>)}
        </div>
        <p className="text-xs text-muted-foreground">These decisions change repair eligibility. They do not accept a definition or authorize agent tools.</p>
        {retry.error ? <p role="alert" className="text-sm text-destructive">{retry.error.message}</p> : null}
        {triage.error ? <p role="alert" className="text-sm text-destructive">{triage.error.message}</p> : null}
        {triage.isSuccess ? <p role="status" className="text-sm">Your review is recorded.</p> : null}
      </div> : null}
    </> : null}
  </article>;
}

function IncidentRow({ apiBase, companyId, incident, canTriage }: { apiBase: string; companyId: string; incident: WorldRepairIncident; canTriage: boolean }) {
  const [note, setNote] = useState("");
  const review = useTriageWorldRepairIncident(apiBase, companyId);
  return <article className="space-y-2 rounded-md border p-3" aria-label={`Incident ${incident.name || "expression"}`}>
    <p className="text-sm font-medium">{incident.name || "World expression"} · {incident.disposition.replace(/_/g, " ")}</p>
    <p className="break-all font-mono text-xs text-muted-foreground">Failure {incident.sourceEventId}</p>
    <p className="text-xs text-muted-foreground">This failure has no repair episode. Diagnose it or record why it should remain an intended rejection; missing reproduction cannot be certified as repaired.</p>
    {canTriage ? <>
      <Textarea aria-label={`Incident review note ${incident.sourceEventId}`} value={note} onChange={(event) => setNote(event.target.value)} placeholder="Your diagnosis and disposition reason" rows={2} />
      <div className="flex flex-wrap gap-2">
        {([ ["needs_triage", "Needs diagnosis"], ["intended_rejection", "Intended rejection"], ["cancelled", "Cancel by review"] ] as const).map(([disposition, label]) =>
          <Button key={disposition} size="sm" variant="outline" disabled={!note.trim() || review.isPending} onClick={() => review.mutate({ sourceEventId: incident.sourceEventId, disposition, note })}>{label}</Button>)}
      </div>
      {review.error ? <p role="alert" className="text-sm text-destructive">{review.error.message}</p> : null}
    </> : null}
  </article>;
}

export function WorldRepairPanel({ apiBase, companyId }: { apiBase: string; companyId: string }) {
  const repairs = useWorldRepairs(apiBase, companyId);
  const incidents = useWorldRepairIncidents(apiBase, companyId);
  const rows = repairs.data?.pages.flatMap((page) => page.repairs) ?? [];
  const unresolved = incidents.data?.pages.flatMap((page) => page.incidents).filter((incident) => !["cancelled", "intended_rejection"].includes(incident.disposition)) ?? [];
  const { companySession } = useWorkspace();
  const canTriage = companySession?.companyId === companyId && ["owner", "admin"].includes(companySession.role ?? "");
  return <Card id="world-repairs">
    <CardHeader><CardTitle>Repair work</CardTitle><CardDescription>Failures become tracked work. Review the candidate below; follow each repair through verification and confirmed completion.</CardDescription></CardHeader>
    <CardContent className="space-y-3">
      <WorldRepairEnrollment apiBase={apiBase} companyId={companyId} canEdit={canTriage} />
      {repairs.error ? <p role="alert" className="text-sm text-destructive">Repair status unavailable: {repairs.error.message}</p> : null}
      {repairs.isLoading ? <p className="text-sm text-muted-foreground">Loading repairs…</p> : null}
      {repairs.isSuccess && rows.length === 0 ? <p className="text-sm text-muted-foreground">No recorded repair episodes.</p> : null}
      {rows.map((repair) => <RepairRow key={repair.id} apiBase={apiBase} companyId={companyId} repair={repair} canTriage={canTriage} />)}
      {repairs.hasNextPage ? <Button variant="outline" disabled={repairs.isFetchingNextPage} onClick={() => void repairs.fetchNextPage()}>Load more repairs</Button> : null}
      {incidents.error ? <p role="alert" className="text-sm text-destructive">Unassigned incident status unavailable: {incidents.error.message}</p> : null}
      {unresolved.length ? <h3 className="text-sm font-medium">Failures needing diagnosis</h3> : null}
      {unresolved.map((incident) => <IncidentRow key={incident.sourceEventId} apiBase={apiBase} companyId={companyId} incident={incident} canTriage={canTriage} />)}
      {incidents.hasNextPage ? <Button variant="outline" disabled={incidents.isFetchingNextPage} onClick={() => void incidents.fetchNextPage()}>Load more incidents</Button> : null}
    </CardContent>
  </Card>;
}

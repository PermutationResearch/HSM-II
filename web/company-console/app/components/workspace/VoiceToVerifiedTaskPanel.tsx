"use client";

import Link from "next/link";
import { useMemo, useState } from "react";
import { Mic, MicOff, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Textarea } from "@/app/components/ui/textarea";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyScopedRunHref } from "@/app/lib/company-scoped-routes";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { asObject } from "@/app/lib/runtime-contract";
import { isStringValue, type JsonValue } from "@/app/lib/json-value";
import { useOperatorDictation } from "@/app/lib/use-operator-dictation";
import {
  VOICE_ACTION_LABELS,
  VOICE_INTENT_ACTIONS,
  VOICE_MUTATION_FIREWALL_COPY,
  buildVoiceEvidenceNote,
  buildVoiceTaskSpecification,
  titleFromVoiceIntent,
  isVoiceIntentAction,
  type VoiceIntentAction,
  type VoiceIntentEvidence,
} from "@/app/lib/voice-to-verified-task";

type SubmitState = "idle" | "listening" | "cleaning" | "ready" | "submitting" | "succeeded" | "failed";

function readError(json: JsonValue, fallback: string): string {
  const error = asObject(json)?.error;
  return isStringValue(error) && error.trim() ? error : fallback;
}

function taskIdFromResponse(json: JsonValue): string | null {
  const id = asObject(asObject(json)?.task)?.id;
  return isStringValue(id) && id.trim() ? id : null;
}

function runIdFromResponse(json: JsonValue): string | null {
  const obj = asObject(json);
  if (!obj) return null;
  for (const key of ["run_id", "runId", "id"]) {
    if (isStringValue(obj[key]) && obj[key].trim()) return obj[key];
  }
  const runId = asObject(obj.run)?.id;
  return isStringValue(runId) && runId.trim() ? runId : null;
}

async function readJson(res: Response): Promise<JsonValue> {
  return res.json().catch(() => ({}));
}

export function VoiceToVerifiedTaskPanel() {
  const { apiBase, companyId, companies, refreshWorkspace } = useWorkspace();
  const companySlug = companies.find((company) => company.id === companyId)?.slug;
  const [rawTranscript, setRawTranscript] = useState("");
  const [cleanedTranscript, setCleanedTranscript] = useState("");
  const [cleanupProvider, setCleanupProvider] = useState("manual");
  const [action, setAction] = useState<VoiceIntentAction>("create_task");
  const [targetTaskId, setTargetTaskId] = useState("");
  const [targetRunId, setTargetRunId] = useState("");
  const [approvalIntent, setApprovalIntent] = useState<"approve" | "reject" | "revise">("approve");
  const [status, setStatus] = useState<SubmitState>("idle");
  const [message, setMessage] = useState("Capture or paste a transcript, then review before sending.");
  const [createdTaskId, setCreatedTaskId] = useState<string | null>(null);
  const [createdRunId, setCreatedRunId] = useState<string | null>(null);

  const dictation = useOperatorDictation({
    companyId: companyId ?? "",
    persona: "operator",
    context: "Voice-to-Verified-Task reviewed intent. Return a concise command for task creation, note capture, or approval-intent recording.",
    disabled: !companyId,
    onTranscript: (text, meta) => {
      setRawTranscript(meta?.rawTranscript ?? text);
      setCleanedTranscript(text);
      setCleanupProvider(meta?.sttProvider ?? (meta?.cleaned ? "operator-dictation cleanup" : "browser"));
      setStatus("ready");
      setMessage("Transcript cleaned. Review before sending.");
    },
    onError: (error) => {
      setStatus("failed");
      setMessage(error);
    },
  });

  const evidence = useMemo<VoiceIntentEvidence>(
    () => ({
      action,
      rawTranscript,
      cleanedTranscript,
      cleanupProvider,
      targetTaskId: targetTaskId.trim() || undefined,
      targetRunId: targetRunId.trim() || undefined,
      approvalIntent: action === "record_approval_intent" ? approvalIntent : undefined,
      createdTaskId: createdTaskId ?? undefined,
      createdRunId: createdRunId ?? undefined,
    }),
    [action, approvalIntent, cleanupProvider, cleanedTranscript, createdRunId, createdTaskId, rawTranscript, targetRunId, targetTaskId],
  );

  const canSubmit = Boolean(companyId) && cleanedTranscript.trim().length > 0 && status !== "submitting";
  const needsTaskTarget = action === "add_note";
  const needsRunTarget = action === "record_approval_intent";
  const disabledReason = !companyId
    ? "Select a company first."
    : !cleanedTranscript.trim()
      ? "Capture or paste a command first."
      : needsTaskTarget && !targetTaskId.trim()
        ? "Enter the task ID to receive the note."
        : needsRunTarget && !targetRunId.trim()
          ? "Enter the run ID to receive the approval-intent record."
          : "";

  async function createTask(startRun: boolean) {
    if (!companyId) throw new Error("Select a company first.");
    const body = {
      title: titleFromVoiceIntent(cleanedTranscript),
      specification: buildVoiceTaskSpecification(evidence),
      priority: 6,
      capability_refs: [
        { kind: "mode", ref: "voice_to_verified_task" },
        { kind: "mode", ref: startRun ? "voice:start_run" : "voice:create_task" },
        { kind: "guardrail", ref: "mutation_firewall" },
      ],
    };
    const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/tasks`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const json = await readJson(res);
    if (!res.ok) throw new Error(readError(json, `Task create failed (${res.status})`));
    const taskId = taskIdFromResponse(json);
    if (!taskId) throw new Error("Task created but response did not include a task id.");
    setCreatedTaskId(taskId);

    const note = buildVoiceEvidenceNote({ ...evidence, createdTaskId: taskId });
    await fetch(companyOsUrl(apiBase, `/api/company/tasks/${taskId}/stigmergic-note`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor: "operator", text: note, meta: { source: "voice_to_verified_task" } }),
    });

    if (!startRun) return { taskId, runId: null };
    const runRes = await fetch(companyOsUrl(apiBase, `/api/company/tasks/${taskId}/execute`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor: "operator",
        prompt: cleanedTranscript,
      }),
    });
    const runJson = await readJson(runRes);
    if (!runRes.ok) throw new Error(readError(runJson, `Run start failed (${runRes.status})`));
    const runId = runIdFromResponse(runJson);
    if (runId) setCreatedRunId(runId);
    return { taskId, runId };
  }

  async function addTaskNote() {
    const taskId = targetTaskId.trim();
    if (!taskId) throw new Error("Task ID is required.");
    const res = await fetch(companyOsUrl(apiBase, `/api/company/tasks/${taskId}/stigmergic-note`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor: "operator",
        text: buildVoiceEvidenceNote(evidence),
        meta: { source: "voice_to_verified_task" },
      }),
    });
    const json = await readJson(res);
    if (!res.ok) throw new Error(readError(json, `Note failed (${res.status})`));
    return taskId;
  }

  async function recordApprovalIntent() {
    if (!companyId) throw new Error("Select a company first.");
    const runId = targetRunId.trim();
    if (!runId) throw new Error("Run ID is required.");
    const res = await fetch(companyOsUrl(apiBase, `/api/company/companies/${companyId}/agent-runs/${runId}/feedback`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        actor: "operator",
        kind: approvalIntent === "approve" ? "praise" : approvalIntent === "reject" ? "blocker" : "comment",
        body: buildVoiceEvidenceNote(evidence),
      }),
    });
    const json = await readJson(res);
    if (!res.ok) throw new Error(readError(json, `Approval-intent record failed (${res.status})`));
  }

  async function submitReviewedIntent() {
    if (disabledReason) {
      setStatus("failed");
      setMessage(disabledReason);
      return;
    }
    setStatus("submitting");
    setMessage("Saving reviewed voice evidence.");
    try {
      if (action === "create_task") {
        const out = await createTask(false);
        setMessage(`Task ${out.taskId.slice(0, 8)} created with voice evidence.`);
      } else if (action === "start_run") {
        const out = await createTask(true);
        setMessage(out.runId ? `Task ${out.taskId.slice(0, 8)} created and run ${out.runId.slice(0, 8)} started.` : `Task ${out.taskId.slice(0, 8)} created and run start acknowledged.`);
      } else if (action === "add_note") {
        const taskId = await addTaskNote();
        setMessage(`Voice evidence note added to task ${taskId.slice(0, 8)}.`);
      } else {
        await recordApprovalIntent();
        setMessage("Approval intent recorded as run feedback. No mutation was applied.");
      }
      setStatus("succeeded");
      await refreshWorkspace();
    } catch (error) {
      setStatus("failed");
      setMessage(error instanceof Error ? error.message : String(error));
    }
  }

  const isBusy = dictation.processing || status === "submitting";
  const currentStatus = dictation.listening ? "listening" : dictation.processing ? "cleaning" : status;

  return (
    <div className="space-y-4" data-testid="voice-to-verified-task">
      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div>
              <CardTitle className="text-base">Review before sending</CardTitle>
              <CardDescription>Voice is input, not authority. Keep the transcript visible, choose one action, then commit.</CardDescription>
            </div>
            <Badge variant="outline" className="gap-1">
              <ShieldCheck className="size-3.5" aria-hidden />
              Mutation firewall
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="space-y-5">
          <div className="rounded-md border border-admin-border bg-background/45 p-3 text-sm text-muted-foreground">
            <p>{VOICE_MUTATION_FIREWALL_COPY}</p>
            <p className="mt-2 font-medium text-foreground">Voice can record approval intent, but it cannot apply mutations.</p>
          </div>

          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              variant={dictation.listening ? "destructive" : "outline"}
              onClick={() => {
                if (dictation.listening) {
                  setStatus("cleaning");
                  dictation.stopListening();
                } else {
                  setMessage("Listening. Stop when the intent is complete.");
                  setStatus("listening");
                  dictation.toggleListening();
                }
              }}
              disabled={!companyId || isBusy}
              aria-label={dictation.listening ? "Stop voice capture" : "Start voice capture"}
            >
              {dictation.listening ? <MicOff className="size-4" aria-hidden /> : <Mic className="size-4" aria-hidden />}
              {dictation.listening ? "Stop" : "Capture"}
            </Button>
            <Button
              type="button"
              variant="ghost"
              onClick={() => {
                setRawTranscript("");
                setCleanedTranscript("");
                setCleanupProvider("manual");
                setCreatedTaskId(null);
                setCreatedRunId(null);
                setStatus("idle");
                setMessage("Capture or paste a transcript, then review before sending.");
              }}
            >
              Reset
            </Button>
          </div>

          <div className="grid gap-4 lg:grid-cols-2">
            <div className="space-y-2">
              <Label htmlFor="voice-raw-transcript">Raw transcript</Label>
              <Textarea
                id="voice-raw-transcript"
                value={rawTranscript}
                onChange={(event) => {
                  setRawTranscript(event.target.value);
                  if (!cleanedTranscript.trim()) setCleanedTranscript(event.target.value);
                  setStatus(event.target.value.trim() ? "ready" : "idle");
                }}
                placeholder="Paste unedited dictation here when mic capture is unavailable."
                className="min-h-40"
              />
            </div>
            <div className="space-y-2">
              <Label htmlFor="voice-cleaned-command">Cleaned command</Label>
              <Textarea
                id="voice-cleaned-command"
                value={cleanedTranscript}
                onChange={(event) => {
                  setCleanedTranscript(event.target.value);
                  setStatus(event.target.value.trim() ? "ready" : "idle");
                }}
                placeholder="The reviewed command that will become task evidence."
                className="min-h-40"
              />
            </div>
          </div>

          <div className="grid gap-4 lg:grid-cols-[240px_1fr]">
            <div className="space-y-2">
              <Label htmlFor="voice-action">Action</Label>
              <select
                id="voice-action"
                value={action}
                onChange={(event) => {
                  if (isVoiceIntentAction(event.target.value)) setAction(event.target.value);
                }}
                className="h-10 w-full rounded-md border border-input bg-background px-3 text-sm text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                {VOICE_INTENT_ACTIONS.map((key) => (
                  <option key={key} value={key}>
                    {VOICE_ACTION_LABELS[key]}
                  </option>
                ))}
              </select>
            </div>
            <div className="grid gap-4 md:grid-cols-2">
              <div className="space-y-2">
                <Label htmlFor="voice-target-task">Task ID {needsTaskTarget ? "(required)" : "(optional)"}</Label>
                <Input
                  id="voice-target-task"
                  value={targetTaskId}
                  onChange={(event) => setTargetTaskId(event.target.value)}
                  placeholder="Task for note capture"
                  aria-required={needsTaskTarget}
                  aria-invalid={Boolean(needsTaskTarget && !targetTaskId.trim())}
                />
              </div>
              <div className="space-y-2">
                <Label htmlFor="voice-target-run">Run ID {needsRunTarget ? "(required)" : "(optional)"}</Label>
                <Input
                  id="voice-target-run"
                  value={targetRunId}
                  onChange={(event) => setTargetRunId(event.target.value)}
                  placeholder="Run for approval intent"
                  aria-required={needsRunTarget}
                  aria-invalid={Boolean(needsRunTarget && !targetRunId.trim())}
                />
              </div>
            </div>
          </div>

          {action === "record_approval_intent" && (
            <fieldset className="space-y-2">
              <legend className="text-sm font-medium">Approval intent</legend>
              <div className="flex flex-wrap gap-2" role="radiogroup" aria-label="Approval intent">
                {(["approve", "reject", "revise"] as const).map((intent) => (
                  <Button
                    key={intent}
                    type="button"
                    variant={approvalIntent === intent ? "default" : "outline"}
                    role="radio"
                    aria-checked={approvalIntent === intent}
                    onClick={() => setApprovalIntent(intent)}
                  >
                    {intent[0].toUpperCase() + intent.slice(1)}
                  </Button>
                ))}
              </div>
            </fieldset>
          )}

          <div className="flex flex-wrap items-center gap-3">
            <Button type="button" onClick={submitReviewedIntent} disabled={!canSubmit || Boolean(disabledReason)}>
              {status === "submitting" ? "Saving..." : VOICE_ACTION_LABELS[action]}
            </Button>
            {disabledReason && <p className="text-xs text-muted-foreground">{disabledReason}</p>}
          </div>
        </CardContent>
      </Card>

      <Card className="pc-panel border-admin-border">
        <CardHeader className="pb-3">
          <CardTitle className="text-base">Evidence trail</CardTitle>
          <CardDescription>What will be persisted with the task, note, run, or approval-intent record.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div role="status" aria-live="polite" aria-busy={isBusy} className="rounded-md border border-admin-border bg-muted/20 p-3 text-sm">
            <span className="font-medium capitalize">{currentStatus.replace("_", " ")}:</span> {message}
          </div>
          <pre className="max-h-72 overflow-auto rounded-md border border-admin-border bg-black/20 p-3 text-xs leading-5 text-muted-foreground">
            {buildVoiceEvidenceNote(evidence)}
          </pre>
          <div className="flex flex-wrap gap-3 text-sm">
            {createdTaskId && (
              <Link className="text-primary underline-offset-4 hover:underline" href="/workspace/issues">
                Created task {createdTaskId.slice(0, 8)}
              </Link>
            )}
            {createdRunId && companySlug && (
              <Link className="text-primary underline-offset-4 hover:underline" href={companyScopedRunHref(companySlug, createdRunId)}>
                Open run {createdRunId.slice(0, 8)}
              </Link>
            )}
          </div>
        </CardContent>
      </Card>
    </div>
  );
}

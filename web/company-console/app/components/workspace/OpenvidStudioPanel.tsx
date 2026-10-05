"use client";

import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  Check,
  Clipboard,
  Code2,
  FileVideo,
  LoaderCircle,
  Mic2,
  MonitorUp,
  ShieldCheck,
  UploadCloud,
  Video,
  X,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyTasks } from "@/app/lib/hsm-queries";
import { isNumberValue } from "@/app/lib/json-value";
import {
  buildOpenvidBrief,
  formatOpenvidBytes,
  GSS_DOCS_URL,
  GSS_PLAYGROUND_URL,
  getOpenvidUploadPlan,
  getOpenvidUploadDir,
  OPENVID_MAX_UPLOAD_BYTES,
  OPENVID_STUDIO_URL,
  validateOpenvidVideo,
} from "@/app/lib/openvid-studio-model";
import { uploadWorkspaceDocument, type WorkspaceUploadResult } from "@/app/lib/workspace-documents";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";

type ImportStatus = {
  kind: "idle" | "ready" | "uploading" | "success" | "error";
  message: string;
  path?: string;
};

type CopyToken = "brief" | "path";

function taskIsClosed(task: HsmTaskRow): boolean {
  const state = task.state.trim().toLowerCase();
  return state === "done" || state === "completed" || state === "cancelled" || state === "canceled";
}

function taskOptionLabel(task: HsmTaskRow): string {
  const number = isNumberValue(task.display_number) && task.display_number > 0
    ? `#${task.display_number} `
    : "";
  return `${number}${task.title || "Untitled task"}`;
}

function taskStateLabel(task: HsmTaskRow | undefined): string {
  if (!task) return "No task selected";
  return task.state.replace(/[_-]+/g, " ").trim() || "unknown state";
}

function statusTone(kind: ImportStatus["kind"]): string {
  if (kind === "success") return "border-emerald-600/25 bg-emerald-600/[0.06] text-emerald-800";
  if (kind === "error") return "border-red-600/25 bg-red-600/[0.06] text-red-800";
  if (kind === "uploading") return "border-primary/25 bg-primary/[0.06] text-foreground";
  return "border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] text-[color:var(--apple-secondary-label)]";
}

export function OpenvidStudioPanel() {
  const { apiBase, companyId } = useWorkspace();
  const { data: tasks = [], isLoading: tasksLoading, error: tasksError } = useCompanyTasks(apiBase, companyId);
  const inputRef = useRef<HTMLInputElement>(null);
  const [selectedTaskId, setSelectedTaskId] = useState("");
  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const [hasOpenedOpenvid, setHasOpenedOpenvid] = useState(false);
  const [studioLoaded, setStudioLoaded] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  const [copied, setCopied] = useState<CopyToken | null>(null);
  const [importStatus, setImportStatus] = useState<ImportStatus>({
    kind: "idle",
    message: "No export selected.",
  });

  const taskCandidates = useMemo(
    () =>
      [...tasks].sort((left, right) => {
        const leftClosed = taskIsClosed(left) ? 1 : 0;
        const rightClosed = taskIsClosed(right) ? 1 : 0;
        if (leftClosed !== rightClosed) return leftClosed - rightClosed;
        return (right.priority ?? 0) - (left.priority ?? 0);
      }),
    [tasks],
  );
  const selectedTask = useMemo(
    () => tasks.find((task) => task.id === selectedTaskId),
    [selectedTaskId, tasks],
  );
  const selectedBrief = selectedTask ? buildOpenvidBrief(selectedTask) : "";

  useEffect(() => {
    if (selectedTaskId && !tasks.some((task) => task.id === selectedTaskId)) {
      setSelectedTaskId("");
      setSelectedFile(null);
      setImportStatus({ kind: "idle", message: "Choose a task before importing a presentation." });
    }
  }, [selectedTaskId, tasks]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(null), 1800);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const chooseTask = useCallback((taskId: string) => {
    setSelectedTaskId(taskId);
    setSelectedFile(null);
    setCopied(null);
    setImportStatus({
      kind: "idle",
      message: taskId ? "Choose the exported video when you are ready." : "Choose a task before importing a presentation.",
    });
  }, []);

  const chooseFile = useCallback(
    (file: File | undefined) => {
      if (!file) return;
      if (!selectedTask) {
        setImportStatus({ kind: "error", message: "Choose a Company OS task before selecting a video." });
        return;
      }
      const validation = validateOpenvidVideo(file);
      if (!validation.ok) {
        setSelectedFile(null);
        setImportStatus({ kind: "error", message: validation.message });
        return;
      }
      setSelectedFile(file);
      setImportStatus({
        kind: "ready",
        message: `${file.name} · ${formatOpenvidBytes(file.size)} ready to import.`,
      });
    },
    [selectedTask],
  );

  const importVideo = useCallback(async () => {
    if (!companyId) {
      setImportStatus({ kind: "error", message: "Select a company before importing a recording." });
      return;
    }
    if (!selectedTask) {
      setImportStatus({ kind: "error", message: "Choose the task this presentation belongs to." });
      return;
    }
    if (!selectedFile) {
      setImportStatus({ kind: "error", message: "Choose an MP4, WebM, or MOV export first." });
      return;
    }
    const validation = validateOpenvidVideo(selectedFile);
    if (!validation.ok) {
      setImportStatus({ kind: "error", message: validation.message });
      return;
    }

    const plan = getOpenvidUploadPlan(selectedTask.id);
    setImportStatus({ kind: "uploading", message: `Importing to ${plan.dir}…` });
    try {
      const result: WorkspaceUploadResult = await uploadWorkspaceDocument(apiBase, companyId, {
        file: selectedFile,
        ...plan,
      });
      const path = result.path?.trim() || `${plan.dir}/${selectedFile.name}`;
      setImportStatus({
        kind: "success",
        path,
        message: `Imported to the task-scoped workspace path.`,
      });
    } catch (error) {
      setImportStatus({
        kind: "error",
        message: error instanceof Error ? error.message : "The Company OS upload could not be completed.",
      });
    }
  }, [apiBase, companyId, selectedFile, selectedTask]);

  const copyToClipboard = useCallback(async (value: string, token: CopyToken) => {
    try {
      if (!navigator.clipboard?.writeText) throw new Error("Clipboard access is unavailable in this browser.");
      await navigator.clipboard.writeText(value);
      setCopied(token);
    } catch (error) {
      setImportStatus({
        kind: "error",
        message: error instanceof Error ? error.message : "Could not copy to the clipboard.",
      });
    }
  }, []);

  const routeState = createWorkspaceRouteState({
    kind: !companyId
      ? "needs_input"
      : tasksLoading || tasksError
        ? "degraded"
        : selectedTask
          ? "ready"
          : "needs_input",
    label: !companyId
      ? "Needs company"
      : tasksLoading
        ? "Loading tasks"
        : tasksError
          ? "Task list unavailable"
          : selectedTask
            ? importStatus.kind === "success"
              ? "Imported"
              : "Ready to record"
            : "Needs task",
    detail: !companyId
      ? "Select a verified company session before opening a presentation workspace."
      : tasksLoading
        ? "Loading the company task ledger so the presentation can be scoped correctly."
        : tasksError
          ? "The task ledger could not be loaded. Check system health and try again."
          : !selectedTask
            ? "Choose the work this presentation belongs to, then open Openvid in a separate browser tab."
            : importStatus.kind === "success"
              ? `The recording is ready in the workspace for ${taskOptionLabel(selectedTask)}.`
              : `${taskOptionLabel(selectedTask)} · ${taskStateLabel(selectedTask)}. Openvid handles capture and editing in its own tab.`,
    primaryAction: {
      label: !companyId ? "Select company" : selectedTask ? "Open Openvid" : "Choose a task",
      href: !companyId ? "/workspace/dashboard" : selectedTask ? "#openvid-editor" : "#openvid-task",
      disabledReason: !companyId
        ? "Select a company in the workspace header first."
        : tasksLoading
          ? "Waiting for the task ledger."
          : tasksError
            ? "The task list is unavailable."
            : undefined,
    },
    requirements: [
      {
        label: "Verified company session",
        met: !!companyId,
        detail: "Imports use the existing Company OS tenant boundary.",
      },
      {
        label: "Presentation task selected",
        met: !!selectedTask,
        detail: selectedTask ? taskOptionLabel(selectedTask) : "Choose one task to scope the workspace path.",
      },
      {
        label: "Capture permission",
        met: true,
        detail: "Openvid asks you in its own tab; Company OS never starts capture silently.",
      },
    ],
    evidence: [
      {
        label: "Task-scoped workspace path",
        available: !!selectedTask,
        detail: selectedTask ? getOpenvidUploadDir(selectedTask.id) : "Available after a task is selected.",
      },
      {
        label: "Video export selected",
        available: importStatus.kind === "ready" || importStatus.kind === "uploading" || importStatus.kind === "success",
        detail: selectedFile ? `${selectedFile.name} · ${formatOpenvidBytes(selectedFile.size)}` : "Import an Openvid export after editing.",
      },
      {
        label: "Governed upload receipt",
        available: importStatus.kind === "success",
        detail: importStatus.kind === "success" ? "The workspace upload endpoint recorded the mutation." : "No Company OS import has completed yet.",
      },
    ],
    recovery: [
      { label: "Check system health", href: "/workspace/runtime", detail: "Use this if the task ledger or upload lane is unavailable." },
      { label: "Open workspace files", href: "/workspace/files", detail: "Inspect imported recordings and copy their paths into task context." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Presentation studio"
      title="Openvid Studio"
      description="Record a presentation, edit the take in Openvid, and bring the finished export back into the company workspace with a task-scoped path."
      routeState={routeState}
    >
      <div className="openvid-studio space-y-6" data-openvid-studio="">
        <div className="openvid-studio__workspace grid overflow-hidden border-y border-[color:var(--apple-separator)] lg:grid-cols-[minmax(0,1fr)_18rem]">
          <section id="openvid-editor" className="openvid-studio__editor p-3 sm:p-4" aria-label="Openvid video editor">
            <div className="flex items-center justify-between gap-3 border-b border-[color:var(--apple-separator)] px-1 pb-3 font-mono text-[9px] uppercase tracking-[0.14em] text-[color:var(--apple-tertiary-label)]">
              <span className="flex items-center gap-2">
                <span className="openvid-studio__signal size-1.5 rounded-full bg-primary" aria-hidden />
                Openvid / video editor
              </span>
              <span>{studioLoaded ? "Studio loaded" : "Loading studio…"}</span>
            </div>

            <div className="openvid-studio__embed mt-3 overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-black" data-testid="openvid-editor-embed">
              <iframe
                title="Openvid video editor"
                src={OPENVID_STUDIO_URL}
                className="h-full min-h-[520px] w-full border-0"
                allow="camera https://openvid.dev; microphone https://openvid.dev; display-capture https://openvid.dev; fullscreen https://openvid.dev"
                allowFullScreen
                referrerPolicy="strict-origin-when-cross-origin"
                onLoad={() => setStudioLoaded(true)}
              />
            </div>

            <div className="flex flex-col gap-3 px-1 pt-3 sm:flex-row sm:items-center sm:justify-between">
              <div className="min-w-0">
                <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Actual Openvid editor</p>
                <p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Record, upload, add camera/audio, edit zooms and layers, then export from the embedded Openvid studio.</p>
              </div>
              <Button asChild size="sm" variant="outline" className="shrink-0" data-testid="openvid-new-tab-button">
                <a
                  href={OPENVID_STUDIO_URL}
                  target="_blank"
                  rel="noopener noreferrer"
                  onClick={() => setHasOpenedOpenvid(true)}
                >
                  <ArrowUpRight className="size-3.5" aria-hidden />
                  {hasOpenedOpenvid ? "Opened in new tab" : "Open in new tab"}
                </a>
              </Button>
            </div>
          </section>

          <aside className="border-t border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] lg:border-l lg:border-t-0" aria-label="Openvid setup">
            <section id="openvid-task" className="border-b border-[color:var(--apple-separator)] p-5">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">01</span>
                <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Set the room</h2>
              </div>
              <p className="mt-2 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Give the recording a home in the task ledger before you open the studio.</p>
              <label htmlFor="openvid-task-select" className="mt-4 block font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Presentation task</label>
              <select
                id="openvid-task-select"
                value={selectedTaskId}
                onChange={(event) => chooseTask(event.target.value)}
                disabled={!companyId || tasksLoading || !!tasksError}
                className="mt-2 h-10 w-full rounded-lg border border-[color:var(--apple-separator)] bg-background px-3 text-sm text-[color:var(--apple-label)] outline-none transition-colors focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20 disabled:cursor-not-allowed disabled:opacity-50"
              >
                <option value="">
                  {tasksLoading ? "Loading tasks…" : tasksError ? "Tasks unavailable" : "Choose a task…"}
                </option>
                {taskCandidates.map((task) => (
                  <option key={task.id} value={task.id}>{taskOptionLabel(task)}</option>
                ))}
              </select>
              {selectedTask ? (
                <p className="mt-2 flex items-center gap-1.5 text-[11px] text-emerald-700"><Check className="size-3.5" aria-hidden /> {taskStateLabel(selectedTask)}</p>
              ) : null}
            </section>

            <section className="border-b border-[color:var(--apple-separator)] p-5" aria-labelledby="openvid-gss-heading">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">02</span>
                <Code2 className="size-3.5 text-[color:var(--apple-tertiary-label)]" aria-hidden />
                <h2 id="openvid-gss-heading" className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Build a scene with GSS</h2>
              </div>
              <p className="mt-2 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Create animated, ray-marched 3D visuals with GPU Style Sheets, then capture the rendered scene through Openvid.</p>
              <div className="mt-4 flex flex-wrap gap-2">
                <Button asChild size="sm" variant="outline" className="h-8 text-[11px]" data-testid="gss-playground-button">
                  <a href={GSS_PLAYGROUND_URL} target="_blank" rel="noopener noreferrer">
                    <ArrowUpRight className="size-3.5" aria-hidden />
                    Open GSS Playground
                  </a>
                </Button>
                <Button asChild size="sm" variant="ghost" className="h-8 px-2 text-[11px]">
                  <a href={GSS_DOCS_URL} target="_blank" rel="noopener noreferrer">Read GSS docs</a>
                </Button>
              </div>
              <p className="mt-3 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">Open the playground in a tab or window. In Openvid, choose that GSS view in the screen-share prompt to record it as your video’s visual layer.</p>
            </section>

            <section className="border-b border-[color:var(--apple-separator)] p-5">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">03</span>
                <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Capture by choice</h2>
              </div>
              <ul className="mt-4 space-y-3">
                <li className="flex items-start gap-2.5"><MonitorUp className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Share a tab, window, or screen from Openvid.</span></li>
                <li className="flex items-start gap-2.5"><Video className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Add your camera only if it helps the audience.</span></li>
                <li className="flex items-start gap-2.5"><Mic2 className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Allow microphone access and edit the take before export.</span></li>
              </ul>
              <p className="mt-4 flex items-start gap-2 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]"><ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-emerald-600" aria-hidden /> Company OS does not start capture or upload your screen automatically.</p>
            </section>

            <section className="p-5">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <span className="font-mono text-[10px] text-primary">04</span>
                  <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Speaker brief</h2>
                </div>
                {selectedTask ? (
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    className="h-7 px-2 text-[11px] text-[color:var(--apple-secondary-label)]"
                    onClick={() => void copyToClipboard(selectedBrief, "brief")}
                    aria-label="Copy speaker brief"
                  >
                    {copied === "brief" ? <Check className="size-3" aria-hidden /> : <Clipboard className="size-3" aria-hidden />}
                    {copied === "brief" ? "Copied" : "Copy"}
                  </Button>
                ) : null}
              </div>
              <p className="mt-2 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Copy the task context into your notes or opening line inside Openvid.</p>
              <pre className="mt-3 max-h-28 overflow-auto whitespace-pre-wrap rounded-lg bg-[color:var(--apple-surface-3)] p-3 font-mono text-[10px] leading-relaxed text-[color:var(--apple-secondary-label)]">{selectedBrief || "Choose a task to generate a short presentation brief."}</pre>
            </section>
          </aside>
        </div>

        <section className="border-y border-[color:var(--apple-separator)]" aria-labelledby="openvid-import-heading">
          <div className="flex flex-col gap-3 border-b border-[color:var(--apple-separator)] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
            <div>
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">After the take</p>
              <h2 id="openvid-import-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Bring the finished video back</h2>
              <p className="mt-1 max-w-2xl text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Export from Openvid, then import one edited video into a governed, task-scoped workspace path.</p>
            </div>
            <span className="shrink-0 font-mono text-[10px] uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">MP4 / WebM / MOV · max {formatOpenvidBytes(OPENVID_MAX_UPLOAD_BYTES)}</span>
          </div>

          <div className="grid lg:grid-cols-[minmax(0,1fr)_18rem]">
            <div
              className={`m-4 flex min-h-44 flex-col items-center justify-center rounded-xl border border-dashed px-5 py-7 text-center transition-colors sm:m-5 ${dragOver ? "border-primary bg-primary/[0.05]" : "border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)]"} ${!selectedTask ? "opacity-60" : ""}`}
              data-testid="openvid-upload-dropzone"
              onDragOver={(event) => {
                event.preventDefault();
                setDragOver(true);
              }}
              onDragLeave={() => setDragOver(false)}
              onDrop={(event) => {
                event.preventDefault();
                setDragOver(false);
                chooseFile(event.dataTransfer.files[0]);
              }}
            >
              <input
                ref={inputRef}
                type="file"
                className="sr-only"
                accept="video/mp4,video/webm,video/quicktime,.mp4,.webm,.mov"
                onChange={(event) => {
                  chooseFile(event.target.files?.[0]);
                  event.target.value = "";
                }}
              />
              <span className="flex size-10 items-center justify-center rounded-full bg-[color:var(--apple-fill-primary)] text-primary"><UploadCloud className="size-5" strokeWidth={1.6} aria-hidden /></span>
              <p className="mt-3 text-sm font-medium text-[color:var(--apple-label)]">{selectedTask ? "Drop your edited export here" : "Choose a task to unlock import"}</p>
              <p className="mt-1 max-w-sm text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Your local export stays on this device until you explicitly choose to send it to the Company OS workspace.</p>
              <Button type="button" variant="outline" size="sm" className="mt-4" disabled={!selectedTask || importStatus.kind === "uploading"} onClick={() => inputRef.current?.click()}>
                <FileVideo className="size-3.5" aria-hidden /> Choose video export
              </Button>
            </div>

            <div className="border-t border-[color:var(--apple-separator)] p-4 sm:p-5 lg:border-l lg:border-t-0">
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Import target</p>
              <code className="mt-2 block break-all text-[11px] leading-relaxed text-[color:var(--apple-secondary-label)]">{selectedTask ? getOpenvidUploadDir(selectedTask.id) : "presentations/openvid/<task-id>"}</code>
              <div className="mt-4 border-t border-[color:var(--apple-separator)] pt-4">
                <p className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">The upload is recorded by the existing workspace mutation lane. Video is stored as a file, not sent to text-memory indexing.</p>
                <Button type="button" size="sm" className="mt-4 w-full" disabled={!selectedTask || !selectedFile || importStatus.kind === "uploading"} onClick={() => void importVideo()}>
                  {importStatus.kind === "uploading" ? <LoaderCircle className="size-3.5 animate-spin" aria-hidden /> : <UploadCloud className="size-3.5" aria-hidden />}
                  {importStatus.kind === "uploading" ? "Importing…" : "Import to Company OS"}
                </Button>
              </div>
            </div>
          </div>

          {selectedFile || importStatus.kind !== "idle" ? (
            <div className={`mx-4 mb-4 flex flex-col gap-3 rounded-lg border px-3 py-3 text-xs sm:mx-5 sm:flex-row sm:items-start sm:justify-between ${statusTone(importStatus.kind)}`} role={importStatus.kind === "error" ? "alert" : "status"}>
              <div className="flex min-w-0 items-start gap-2">
                {importStatus.kind === "success" ? <Check className="mt-0.5 size-3.5 shrink-0" aria-hidden /> : importStatus.kind === "error" ? <X className="mt-0.5 size-3.5 shrink-0" aria-hidden /> : <FileVideo className="mt-0.5 size-3.5 shrink-0" aria-hidden />}
                <div className="min-w-0">
                  <p>{importStatus.message}</p>
                  {selectedFile && importStatus.kind !== "error" ? <p className="mt-1 truncate font-mono text-[10px] opacity-75">{selectedFile.name}</p> : null}
                  {importStatus.path ? (
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <code className="max-w-full break-all font-mono text-[10px]">{importStatus.path}</code>
                      <Button type="button" variant="ghost" size="xs" className="h-6 px-1.5 text-[10px]" onClick={() => void copyToClipboard(importStatus.path ?? "", "path")}>
                        {copied === "path" ? <Check className="size-3" aria-hidden /> : <Clipboard className="size-3" aria-hidden />}
                        {copied === "path" ? "Copied" : "Copy path"}
                      </Button>
                    </div>
                  ) : null}
                </div>
              </div>
              {importStatus.kind === "success" ? <Button asChild type="button" variant="outline" size="sm" className="shrink-0"><Link href="/workspace/files">Open workspace files</Link></Button> : null}
            </div>
          ) : null}
        </section>

        <section className="border-y border-[color:var(--apple-separator)]" aria-labelledby="openvid-handoff-heading">
          <div className="border-b border-[color:var(--apple-separator)] px-4 py-4 sm:px-5">
            <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">Handoff</p>
            <h2 id="openvid-handoff-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">One recording, three deliberate moves</h2>
          </div>
          <ol className="grid divide-y divide-[color:var(--apple-separator)] sm:grid-cols-3 sm:divide-x sm:divide-y-0">
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">01 / CONTEXT</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Choose the work</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">The selected task gives the presentation a stable workspace destination.</p></li>
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">02 / CREATE</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Record and edit in Openvid</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Capture a GSS scene if you want animated 3D visuals, add camera or narration, then export your final take.</p></li>
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">03 / EVIDENCE</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Import the finished file</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Company OS stores the export through its governed upload seam and shows the resulting path for task context.</p></li>
          </ol>
          <p className="border-t border-[color:var(--apple-separator)] px-4 py-3 font-mono text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)] sm:px-5">Boundary note: GSS runs in its public playground and must be chosen manually in Openvid’s screen-share prompt. This MVP imports only a user-selected export; it does not silently capture, auto-upload to Openvid, or call the separate paid OpenVid generator API.</p>
        </section>
      </div>
    </WorkspacePagePattern>
  );
}

"use client";

import Link from "next/link";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  Check,
  CirclePlay,
  Clipboard,
  FileVideo,
  LoaderCircle,
  Layers3,
  Mic2,
  MonitorUp,
  Sparkles,
  ShieldCheck,
  Trash2,
  UploadCloud,
  Video,
  X,
} from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { GssScenePanel } from "@/app/components/workspace/GssScenePanel";
import { EffectcraftStudio } from "@/app/components/workspace/EffectcraftStudio";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import type { HsmTaskRow } from "@/app/lib/hsm-api-types";
import { useCompanyTasks } from "@/app/lib/hsm-queries";
import { isNumberValue } from "@/app/lib/json-value";
import {
  buildOpenvidBrief,
  formatOpenvidDuration,
  formatOpenvidBytes,
  getOpenvidUploadPlan,
  getOpenvidUploadDir,
  GSS_DOCS_URL,
  GSS_PLAYGROUND_URL,
  OPENVID_MAX_UPLOAD_BYTES,
  OPENVID_STUDIO_URL,
  TAKEFRAME_STUDIO_URL,
  SHADERS_DESIGN_EDITOR_URL,
  SHADERS_REACT_GUIDE_URL,
  type OpenvidVisualSource,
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
type VideoMetadata = { duration: number; width: number; height: number };

const AUDIENCE_OPTIONS = ["Company leadership", "Internal team", "Customers", "Partners", "Technical audience"];
const DELIVERY_OPTIONS = ["Clear and direct", "Warm and conversational", "Confident and persuasive"];
const DURATION_OPTIONS = [
  { value: 30, label: "30 seconds" },
  { value: 60, label: "1 minute" },
  { value: 90, label: "90 seconds" },
  { value: 180, label: "3 minutes" },
] as const;

const VISUAL_SOURCES: Array<{ id: OpenvidVisualSource; label: string; icon: typeof Sparkles }> = [
  { id: "shader-effects", label: "Shader Effects", icon: Sparkles },
  { id: "gss", label: "GSS 3D", icon: Layers3 },
  { id: "slides", label: "Slides / screen", icon: MonitorUp },
];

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
  const [videoPreviewUrl, setVideoPreviewUrl] = useState<string | null>(null);
  const [videoMetadata, setVideoMetadata] = useState<VideoMetadata | null>(null);
  const [videoPreviewFailed, setVideoPreviewFailed] = useState(false);
  const [audience, setAudience] = useState(AUDIENCE_OPTIONS[0]);
  const [delivery, setDelivery] = useState(DELIVERY_OPTIONS[0]);
  const [durationSeconds, setDurationSeconds] = useState<30 | 60 | 90 | 180>(60);
  const [visualSource, setVisualSource] = useState<OpenvidVisualSource>("shader-effects");
  const [recorder, setRecorder] = useState<"takeframe" | "openvid">("takeframe");
  const recorderName = recorder === "takeframe" ? "Takeframe" : "Openvid";
  const recorderUrl = recorder === "takeframe" ? TAKEFRAME_STUDIO_URL : OPENVID_STUDIO_URL;
  const recorderOrigin = new URL(recorderUrl).origin;
  const [studioRequested, setStudioRequested] = useState(false);
  const [effectcraftRequested, setEffectcraftRequested] = useState(false);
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
  const selectedBrief = selectedTask
    ? buildOpenvidBrief(selectedTask, { audience, durationSeconds, delivery, visualSource })
    : "";
  const visualSourceContent = {
    "shader-effects": {
      description: "Build layered WebGPU effects—gradients, glass, noise, light, and transitions—in a visual editor. Keep the editor open as a separate tab, then choose it in the recording room’s screen-share picker.",
      captureNote: "This is a live visual source, not a recorder plug-in. React or JavaScript exports need a host page; you can record the design editor tab directly without setting up a code project.",
      primaryHref: SHADERS_DESIGN_EDITOR_URL,
      primaryLabel: "Open Shader Effects",
      secondaryHref: SHADERS_REACT_GUIDE_URL,
      secondaryLabel: "React / JS export guide",
      support: "WebGPU is required for the live effects. Design and code export are free; HD export from their platform is a Pro feature.",
    },
    gss: {
      description: "Build a ray-marched 3D scene with GPU Style Sheets. Open the playground separately, then choose that browser tab when the recorder asks what to capture.",
      captureNote: "GSS renders in its own playground tab. The recorder’s share picker captures the tab you choose; this workspace does not inject the scene or start capture for you.",
      primaryHref: GSS_PLAYGROUND_URL,
      primaryLabel: "Open GSS playground",
      secondaryHref: GSS_DOCS_URL,
      secondaryLabel: "Read GSS docs",
      support: "Choose GSS for a spatial 3D scene; choose Shader Effects for layered motion and material treatments.",
    },
    slides: {
      description: "Record a deck, browser view, or product walkthrough as the visual layer. Keep one window focused and close unrelated tabs before sharing.",
      captureNote: "The recorder asks you to choose a tab, window, or screen. Company OS never begins capture automatically.",
      primaryHref: "#openvid-editor",
      primaryLabel: "Go to recording room",
      secondaryHref: null,
      secondaryLabel: null,
      support: "A steady screen and a clear narration usually read better than adding motion for its own sake.",
    },
  }[visualSource];

  useEffect(() => {
    if (!selectedFile) {
      setVideoPreviewUrl(null);
      setVideoMetadata(null);
      setVideoPreviewFailed(false);
      return;
    }
    const url = URL.createObjectURL(selectedFile);
    setVideoPreviewUrl(url);
    setVideoMetadata(null);
    setVideoPreviewFailed(false);
    return () => URL.revokeObjectURL(url);
  }, [selectedFile]);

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

  const clearSelectedFile = useCallback(() => {
    setSelectedFile(null);
    setImportStatus({ kind: "idle", message: "No export selected." });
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
            ? "Choose a task to prepare its timed brief, recording room, and import destination."
            : importStatus.kind === "success"
              ? `The recording is ready in the workspace for ${taskOptionLabel(selectedTask)}.`
              : `${taskOptionLabel(selectedTask)} · ${taskStateLabel(selectedTask)}. Shape the story and visual layer here, then capture with ${recorderName}.`,
    primaryAction: {
      label: !companyId ? "Select company" : selectedTask ? "Go to recording room" : "Choose a task",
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
        detail: `${recorderName} asks for capture permission; Company OS never starts capture silently.`,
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
        detail: selectedFile ? `${selectedFile.name} · ${formatOpenvidBytes(selectedFile.size)}` : "Import a video export after editing.",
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
      eyebrow="Production workspace"
      title="Video Studio"
      description="Shape the story, choose a visual language, record with Takeframe, and file the finished video under its task."
      routeState={routeState}
    >
      <div className="openvid-studio space-y-6" data-openvid-studio="">
        <div className="openvid-studio__workspace grid overflow-hidden border-y border-[color:var(--apple-separator)] lg:grid-cols-[minmax(0,1fr)_20rem]">
          <section id="openvid-editor" className="openvid-studio__editor p-3 sm:p-4" aria-label={`${recorderName} video editor`}>
            <div className="flex items-center justify-between gap-3 border-b border-[color:var(--apple-separator)] px-1 pb-3 font-mono text-[9px] uppercase tracking-[0.14em] text-[color:var(--apple-tertiary-label)]">
              <span className="flex items-center gap-2">
                <span className="openvid-studio__signal size-1.5 rounded-full bg-primary" aria-hidden />
                Recording room / {recorderName}
              </span>
              <span>{studioLoaded ? "Editor frame loaded" : studioRequested ? "Opening editor…" : selectedTask ? "Ready when you are" : "Task required"}</span>
            </div>

            <div className="mt-3 flex flex-wrap items-center gap-3">
              <label htmlFor="video-studio-recorder" className="text-xs text-[color:var(--apple-secondary-label)]">Recording room</label>
              <select
                id="video-studio-recorder"
                value={recorder}
                disabled={studioRequested}
                onChange={(event) => {
                  setRecorder(event.target.value === "openvid" ? "openvid" : "takeframe");
                  setStudioLoaded(false);
                  setHasOpenedOpenvid(false);
                }}
                className="rounded-lg border border-[color:var(--apple-separator)] bg-background px-3 py-2 text-sm disabled:opacity-50"
              >
                <option value="takeframe">Takeframe · local</option>
                <option value="openvid">Openvid · online fallback</option>
              </select>
              {studioRequested ? <Button size="sm" variant="ghost" onClick={() => {
                if (!window.confirm("Close the recording room? Save or export your recording first; unsaved editor work may be lost.")) return;
                setStudioRequested(false);
                setStudioLoaded(false);
              }}>Close recording room</Button> : null}
            </div>
            <p className="mt-2 text-xs text-[color:var(--apple-secondary-label)]">
              Takeframe runs on this computer at localhost:3210. If the room is unavailable, open it in a new tab or choose the online fallback.
              Export a take, add effects below, then file the finished video under the same task.
            </p>

            <div className="openvid-studio__embed mt-3 overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-black" data-testid="openvid-editor-embed">
              {studioRequested ? (
                <iframe
                  title={`${recorderName} video editor`}
                  src={recorderUrl}
                  className="h-full min-h-[520px] w-full border-0"
                  allow={`camera ${recorderOrigin}; microphone ${recorderOrigin}; display-capture ${recorderOrigin}; fullscreen ${recorderOrigin}`}
                  allowFullScreen
                  referrerPolicy="strict-origin-when-cross-origin"
                  onLoad={() => setStudioLoaded(true)}
                />
              ) : (
                <div
                  className="relative flex min-h-[520px] flex-col justify-between overflow-hidden px-6 py-6 text-[#e7ece8] sm:px-9 sm:py-8"
                  role="group"
                  aria-label="Recording room preview"
                  style={{
                    backgroundColor: "#101718",
                    backgroundImage: "radial-gradient(ellipse at 76% 32%, rgba(91,155,246,.17), transparent 35%), linear-gradient(rgba(193,209,197,.045) 1px, transparent 1px), linear-gradient(90deg, rgba(193,209,197,.045) 1px, transparent 1px)",
                    backgroundSize: "auto, 34px 34px, 34px 34px",
                  }}
                >
                  <div className="flex items-start justify-between gap-4 font-mono text-[9px] uppercase tracking-[0.16em] text-[#a5b1ac]">
                    <span>Take 01 · 16:9</span>
                    <span className="flex items-center gap-2"><span className="size-1.5 rounded-full bg-[#78bd96]" aria-hidden /> Local setup</span>
                  </div>
                  <div className="relative z-10 max-w-xl py-12">
                    <p className="font-mono text-[10px] uppercase tracking-[0.18em] text-[#9fbcad]">A clear story starts here</p>
                    <h2 className="mt-4 max-w-lg font-sans text-3xl font-medium leading-[1.06] tracking-[-0.045em] text-[#f0f2ee] sm:text-4xl">One idea, well framed.</h2>
                    <p className="mt-4 max-w-md text-sm leading-relaxed text-[#b3bfba]">Choose the task and visual source first. {recorderName} stays unloaded until you ask to open the recording room.</p>
                    <Button type="button" className="mt-6" disabled={!companyId || !selectedTask || tasksLoading || !!tasksError} onClick={() => setStudioRequested(true)}>
                      <CirclePlay className="size-4" aria-hidden />
                      Open recording room
                    </Button>
                    {!selectedTask ? <p className="mt-3 text-[11px] text-[#9ca9a3]">Choose a presentation task to unlock the room.</p> : null}
                  </div>
                  <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/10 pt-4 font-mono text-[9px] uppercase tracking-[0.12em] text-[#9ca9a3]">
                    <span>Capture and microphone access stay in {recorderName}</span>
                    <span>Share only when you choose</span>
                  </div>
                </div>
              )}
            </div>

            <div className="flex flex-col gap-3 px-1 pt-3 sm:flex-row sm:items-center sm:justify-between">
              <div className="min-w-0">
                <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Powered by {recorderName}</p>
                <p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Record or upload a take, add camera and audio, edit zooms and layers, then export the finished video.</p>
              </div>
              <Button asChild size="sm" variant="outline" className="shrink-0" data-testid="openvid-new-tab-button">
                <a
                  href={recorderUrl}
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

          <aside className="border-t border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)] lg:border-l lg:border-t-0" aria-label="Video Studio setup">
            <section id="openvid-task" className="border-b border-[color:var(--apple-separator)] p-5">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">01</span>
                <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Choose the task</h2>
              </div>
              <p className="mt-2 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Tie the story brief, recording, and finished file to one piece of work.</p>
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

            <section className="border-b border-[color:var(--apple-separator)] p-5" aria-labelledby="openvid-visuals-heading">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">02</span>
                <Sparkles className="size-3.5 text-[color:var(--apple-tertiary-label)]" aria-hidden />
                <h2 id="openvid-visuals-heading" className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Choose a visual source</h2>
              </div>
              <div className="mt-4 grid grid-cols-3 gap-1 rounded-lg border border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] p-1" role="group" aria-label="Visual source">
                {VISUAL_SOURCES.map(({ id, label, icon: Icon }) => (
                  <button
                    key={id}
                    type="button"
                    aria-pressed={visualSource === id}
                    onClick={() => setVisualSource(id)}
                    className={`flex min-h-9 items-center justify-center gap-1 rounded-md px-1.5 text-[10px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/30 ${visualSource === id ? "bg-background text-[color:var(--apple-label)] shadow-sm" : "text-[color:var(--apple-tertiary-label)] hover:text-[color:var(--apple-label)]"}`}
                  >
                    <Icon className="size-3" aria-hidden />
                    <span>{label}</span>
                  </button>
                ))}
              </div>
              <p className="mt-3 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">{visualSourceContent.description}</p>
              <div className="mt-4 flex flex-wrap items-center gap-2">
                <Button asChild size="sm" variant="outline" className="h-8 text-[11px]" data-testid={visualSource === "gss" ? "gss-playground-button" : visualSource === "shader-effects" ? "shader-effects-button" : "slides-recording-button"}>
                  <a
                    href={visualSourceContent.primaryHref}
                    target={visualSource === "slides" ? undefined : "_blank"}
                    rel={visualSource === "slides" ? undefined : "noopener noreferrer"}
                  >
                    {visualSource === "slides" ? <MonitorUp className="size-3.5" aria-hidden /> : <ArrowUpRight className="size-3.5" aria-hidden />}
                    {visualSourceContent.primaryLabel}
                  </a>
                </Button>
                {visualSourceContent.secondaryHref && visualSourceContent.secondaryLabel ? (
                  <Button asChild size="sm" variant="ghost" className="h-8 px-2 text-[11px]">
                    <a href={visualSourceContent.secondaryHref} target="_blank" rel="noopener noreferrer">{visualSourceContent.secondaryLabel}</a>
                  </Button>
                ) : null}
              </div>
              <p className="mt-3 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">{visualSourceContent.captureNote}</p>
              <p className="mt-2 font-mono text-[9px] leading-relaxed text-[color:var(--apple-tertiary-label)]">{visualSourceContent.support}</p>
            </section>

            <section className="border-b border-[color:var(--apple-separator)] p-5" aria-labelledby="effectcraft-heading">
              <div className="flex items-center gap-2">
                <Sparkles className="size-3.5 text-[color:var(--apple-tertiary-label)]" aria-hidden />
                <h2 id="effectcraft-heading" className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Finish with EffectCraft</h2>
              </div>
              <p className="mt-3 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Add animated titles, composite layers, and apply effects to your exported take. Use EffectCraft alongside Shader Effects, GSS, or a screen recording.</p>
              <div className="mt-4 flex flex-wrap items-center gap-2">
                <Button size="sm" variant="outline" className="h-8 text-[11px]" data-testid="effectcraft-button" onClick={() => { setEffectcraftRequested(true); document.getElementById("effectcraft-editor")?.scrollIntoView({ block: "start" }); }}>
                  <Sparkles className="size-3.5" aria-hidden />{effectcraftRequested ? "Go to EffectCraft" : "Open embedded editor"}
                </Button>
                <Button asChild size="sm" variant="ghost" className="h-8 px-2 text-[11px]">
                  <a href="https://github.com/storytold/effectcraft#readme" target="_blank" rel="noopener noreferrer">Setup / export guide</a>
                </Button>
              </div>
              <p className="mt-3 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">Export your take from {recorderName}, import it into EffectCraft, then render an MP4, WebM, or MOV. Review and import the finished file below. Apply effects in the embedded editor below. Projects stay in this browser; save a .ecproj file to keep a portable copy.</p>
            </section>

            <section className="border-b border-[color:var(--apple-separator)] p-5">
              <div className="flex items-center gap-2">
                <span className="font-mono text-[10px] text-primary">03</span>
                <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Capture by choice</h2>
              </div>
              <ul className="mt-4 space-y-3">
                <li className="flex items-start gap-2.5"><MonitorUp className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Choose the {visualSource === "shader-effects" ? "Shader Effects" : visualSource === "gss" ? "GSS" : "slides or product"} tab in the recording room’s share picker and keep the scene visible for the take.</span></li>
                <li className="flex items-start gap-2.5"><Video className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Add your camera only if it helps the audience.</span></li>
                <li className="flex items-start gap-2.5"><Mic2 className="mt-0.5 size-3.5 shrink-0 text-[color:var(--apple-tertiary-label)]" aria-hidden /><span className="text-xs text-[color:var(--apple-secondary-label)]">Allow microphone access and edit the take before export.</span></li>
              </ul>
              <p className="mt-4 flex items-start gap-2 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]"><ShieldCheck className="mt-0.5 size-3.5 shrink-0 text-emerald-600" aria-hidden /> Company OS does not start capture or upload your screen automatically.</p>
            </section>

            <section className="p-5">
              <div className="flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <span className="font-mono text-[10px] text-primary">04</span>
                  <h2 className="font-sans text-sm font-semibold tracking-[-0.02em] text-[color:var(--apple-label)]">Production brief</h2>
                </div>
                {selectedTask ? (
                  <Button
                    type="button"
                    variant="ghost"
                    size="xs"
                    className="h-7 px-2 text-[11px] text-[color:var(--apple-secondary-label)]"
                    onClick={() => void copyToClipboard(selectedBrief, "brief")}
                    aria-label="Copy production brief"
                  >
                    {copied === "brief" ? <Check className="size-3" aria-hidden /> : <Clipboard className="size-3" aria-hidden />}
                    {copied === "brief" ? "Copied" : "Copy"}
                  </Button>
                ) : null}
              </div>
              <p className="mt-2 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Set the audience and runtime, then copy a timed story outline into {recorderName}.</p>
              <div className="mt-3 grid grid-cols-2 gap-x-3 gap-y-2.5">
                <label className="col-span-2 block font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]" htmlFor="openvid-audience">Audience</label>
                <select
                  id="openvid-audience"
                  value={audience}
                  onChange={(event) => setAudience(event.target.value)}
                  className="col-span-2 h-9 rounded-lg border border-[color:var(--apple-separator)] bg-background px-2.5 text-xs text-[color:var(--apple-label)] outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20"
                >
                  {AUDIENCE_OPTIONS.map((option) => <option key={option} value={option}>{option}</option>)}
                </select>
                <label className="block font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]" htmlFor="openvid-duration">Length</label>
                <label className="block font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]" htmlFor="openvid-delivery">Delivery</label>
                <select
                  id="openvid-duration"
                  value={durationSeconds}
                  onChange={(event) => setDurationSeconds(DURATION_OPTIONS.find((option) => String(option.value) === event.target.value)?.value ?? 60)}
                  className="h-9 min-w-0 rounded-lg border border-[color:var(--apple-separator)] bg-background px-2 text-xs text-[color:var(--apple-label)] outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20"
                >
                  {DURATION_OPTIONS.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
                </select>
                <select
                  id="openvid-delivery"
                  value={delivery}
                  onChange={(event) => setDelivery(event.target.value)}
                  className="h-9 min-w-0 rounded-lg border border-[color:var(--apple-separator)] bg-background px-2 text-xs text-[color:var(--apple-label)] outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20"
                >
                  {DELIVERY_OPTIONS.map((option) => <option key={option} value={option}>{option}</option>)}
                </select>
              </div>
              <pre className="mt-3 max-h-44 overflow-auto whitespace-pre-wrap rounded-lg bg-[color:var(--apple-surface-3)] p-3 font-mono text-[10px] leading-relaxed text-[color:var(--apple-secondary-label)]">{selectedBrief || "Choose a task to generate a timed presentation outline."}</pre>
            </section>
          </aside>
        </div>

        <GssScenePanel canRecord={!!selectedTask} onRecordingReady={chooseFile} />
        <EffectcraftStudio requested={effectcraftRequested} onRequest={() => setEffectcraftRequested(true)} companyId={companyId || ""} brief={selectedBrief || ""} />

        <section className="border-y border-[color:var(--apple-separator)]" aria-labelledby="openvid-import-heading">
          <div className="flex flex-col gap-3 border-b border-[color:var(--apple-separator)] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
            <div>
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-primary">After the take</p>
              <h2 id="openvid-import-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Review and file your export</h2>
              <p className="mt-1 max-w-2xl text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Preview the local file, confirm the destination, then send one finished video into the task workspace.</p>
            </div>
            <span className="shrink-0 font-mono text-[10px] uppercase tracking-[0.08em] text-[color:var(--apple-tertiary-label)]">MP4 / WebM / MOV · max {formatOpenvidBytes(OPENVID_MAX_UPLOAD_BYTES)}</span>
          </div>

          <div className="grid lg:grid-cols-[minmax(0,1fr)_18rem]">
            <div
              className={`m-4 flex min-h-44 flex-col justify-center rounded-xl border border-dashed px-5 py-6 text-center transition-colors sm:m-5 ${dragOver ? "border-primary bg-primary/[0.05]" : "border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-2)]"} ${!selectedTask ? "opacity-60" : ""}`}
              data-testid="openvid-upload-dropzone"
              role="group"
              aria-label="Video export selection"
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
              {selectedFile && videoPreviewUrl ? (
                <div className="w-full text-left">
                  <div className="overflow-hidden rounded-lg border border-[color:var(--apple-separator)] bg-[#101718]">
                    {videoPreviewFailed ? (
                      <div className="flex aspect-video flex-col items-center justify-center px-4 text-center text-[#c1cbc6]">
                        <FileVideo className="size-6 text-[#91a49a]" aria-hidden />
                        <p className="mt-3 text-xs font-medium">Preview unavailable in this browser</p>
                        <p className="mt-1 max-w-sm text-[10px] leading-relaxed text-[#99a7a0]">The export can still be imported. Some MOV codecs cannot play in every browser.</p>
                      </div>
                    ) : (
                      <video
                        key={videoPreviewUrl}
                        className="aspect-video w-full bg-[#101718] object-contain"
                        src={videoPreviewUrl}
                        controls
                        playsInline
                        preload="metadata"
                        aria-label={`Preview of ${selectedFile.name}`}
                        onLoadedMetadata={(event) => {
                          const video = event.currentTarget;
                          setVideoMetadata({ duration: video.duration, width: video.videoWidth, height: video.videoHeight });
                        }}
                        onError={() => setVideoPreviewFailed(true)}
                      />
                    )}
                  </div>
                  <div className="mt-3 flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0">
                      <p className="truncate text-xs font-medium text-[color:var(--apple-label)]">{selectedFile.name}</p>
                      <p className="mt-1 font-mono text-[10px] text-[color:var(--apple-tertiary-label)]">
                        {videoMetadata ? `${formatOpenvidDuration(videoMetadata.duration)} · ${videoMetadata.width} × ${videoMetadata.height} · ` : "Previewing local file · "}
                        {formatOpenvidBytes(selectedFile.size)}
                      </p>
                    </div>
                    <Button type="button" variant="ghost" size="xs" className="h-7 shrink-0 px-2 text-[10px]" disabled={importStatus.kind === "uploading"} onClick={clearSelectedFile}>
                      <Trash2 className="size-3" aria-hidden /> Remove
                    </Button>
                  </div>
                </div>
              ) : (
                <>
                  <span className="mx-auto flex size-10 items-center justify-center rounded-full bg-[color:var(--apple-fill-primary)] text-primary"><UploadCloud className="size-5" strokeWidth={1.6} aria-hidden /></span>
                  <p className="mt-3 text-sm font-medium text-[color:var(--apple-label)]">{selectedTask ? "Drop your edited export here" : "Choose a task to unlock import"}</p>
                  <p className="mt-1 max-w-sm self-center text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Your local export stays on this device until you explicitly choose to send it to the Company OS workspace.</p>
                </>
              )}
              <Button type="button" variant="outline" size="sm" className={selectedFile ? "mt-3 self-start" : "mt-4 self-center"} disabled={!selectedTask || importStatus.kind === "uploading"} onClick={() => inputRef.current?.click()}>
                <FileVideo className="size-3.5" aria-hidden /> {selectedFile ? "Choose a different video" : "Choose video export"}
              </Button>
            </div>

            <div className="border-t border-[color:var(--apple-separator)] p-4 sm:p-5 lg:border-l lg:border-t-0">
              <p className="font-mono text-[10px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]">Import target</p>
              <code className="mt-2 block break-all text-[11px] leading-relaxed text-[color:var(--apple-secondary-label)]">{selectedTask ? getOpenvidUploadDir(selectedTask.id) : "presentations/openvid/<task-id>"}</code>
              <div className="mt-4 border-t border-[color:var(--apple-separator)] pt-4">
                <p className="text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Importing saves the video to a governed, task-scoped workspace path. It is not sent to text-memory indexing, and it stays local until you import it.</p>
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
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">02 / CREATE</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Record and edit in Openvid</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Write a GSS scene and record it as a clip, or capture a screen in Openvid, add camera or narration, then export your final take.</p></li>
            <li className="p-4 sm:p-5"><span className="font-mono text-[10px] text-primary">03 / EVIDENCE</span><p className="mt-2 text-sm font-medium text-[color:var(--apple-label)]">Import the finished file</p><p className="mt-1 text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">Company OS stores the export through its governed upload seam and shows the resulting path for task context.</p></li>
          </ol>
          <p className="border-t border-[color:var(--apple-separator)] px-4 py-3 font-mono text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)] sm:px-5">Boundary note: GSS scenes are compiled and recorded locally in this browser and are never uploaded until you import them. This MVP imports only a user-selected export; it does not silently capture, auto-upload to Openvid, or call the separate paid OpenVid generator API.</p>
        </section>
      </div>
    </WorkspacePagePattern>
  );
}

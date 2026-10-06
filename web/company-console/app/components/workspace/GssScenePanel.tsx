"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, Circle, Code2, Download, FileCode2, LoaderCircle, Square, X } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import {
  buildGssSceneSpec,
  formatGssDiagnostic,
  GSS_DEFAULT_SETTINGS,
  GSS_DEFAULT_SOURCE,
  GSS_MAX_DURATION_SECONDS,
  GSS_MAX_FPS,
  GSS_MIN_DURATION_SECONDS,
  GSS_MIN_FPS,
  GSS_SIZE_PRESETS,
  gssExportFileName,
  gssRecordingBitrate,
  pickGssRecorderMimeType,
  validateGssSettings,
  validateGssSource,
  type GssDiagnostic,
  type GssSceneSettings,
} from "@/app/lib/gss-scene-model";
import { GSS_DOCS_URL, GSS_PLAYGROUND_URL } from "@/app/lib/openvid-studio-model";

type GssModule = typeof import("gss-lang");
type EmbeddedScene = ReturnType<GssModule["mount"]>;

type RecordingState =
  | { kind: "idle" }
  | { kind: "recording"; elapsedSeconds: number }
  | { kind: "error"; message: string }
  | { kind: "done"; fileName: string; width: number; height: number };

type GssScenePanelProps = {
  /** Called with the finished recording; the studio validates it and stages it for the governed import. */
  onRecordingReady: (file: File) => void;
  /** Recording needs a destination task, because the take is staged for the task-scoped import. */
  canRecord: boolean;
};

function downloadText(fileName: string, text: string, mime: string) {
  const url = URL.createObjectURL(new Blob([text], { type: mime }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = fileName;
  anchor.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function GssScenePanel({ onRecordingReady, canRecord }: GssScenePanelProps) {
  const [source, setSource] = useState(GSS_DEFAULT_SOURCE);
  const [settings, setSettings] = useState<GssSceneSettings>(GSS_DEFAULT_SETTINGS);
  const [gss, setGss] = useState<GssModule | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [recording, setRecording] = useState<RecordingState>({ kind: "idle" });
  const [reducedMotion, setReducedMotion] = useState(false);

  const canvasRef = useRef<HTMLCanvasElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const sceneRef = useRef<EmbeddedScene | null>(null);
  const cancelRecordingRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    let cancelled = false;
    import("gss-lang").then(
      (module) => {
        if (!cancelled) setGss(module);
      },
      (error: unknown) => {
        if (!cancelled) setLoadError(error instanceof Error ? error.message : "The GSS compiler could not be loaded.");
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const query = window.matchMedia("(prefers-reduced-motion: reduce)");
    setReducedMotion(query.matches);
    const listener = (event: MediaQueryListEvent) => setReducedMotion(event.matches);
    query.addEventListener("change", listener);
    return () => query.removeEventListener("change", listener);
  }, []);

  const validation = useMemo(
    () => (gss ? validateGssSource(source, gss.compile) : null),
    [gss, source],
  );
  const settingsCheck = useMemo(() => validateGssSettings(settings), [settings]);
  const diagnostics: GssDiagnostic[] = validation && !validation.ok ? validation.diagnostics : [];
  const sourceIsValid = validation?.ok === true;

  // Mount once the compiler is loaded; destroy on unmount.
  useEffect(() => {
    return () => {
      sceneRef.current?.destroy();
      sceneRef.current = null;
    };
  }, []);

  // Keep the preview in step with the last source that compiled.
  useEffect(() => {
    if (!gss || !sourceIsValid || !canvasRef.current) return;
    try {
      if (sceneRef.current) {
        sceneRef.current.update(source);
      } else {
        sceneRef.current = gss.mount(canvasRef.current, source);
      }
      setRuntimeError(null);
    } catch (error) {
      setRuntimeError(error instanceof Error ? error.message : "The scene could not be drawn in this browser.");
    }
  }, [gss, source, sourceIsValid]);

  const stopRecording = useCallback(() => {
    cancelRecordingRef.current?.();
  }, []);

  useEffect(() => () => cancelRecordingRef.current?.(), []);

  const startRecording = useCallback(() => {
    const canvas = canvasRef.current;
    if (!canvas || !sourceIsValid || !settingsCheck.ok) return;
    if (typeof MediaRecorder === "undefined" || typeof canvas.captureStream !== "function") {
      setRecording({ kind: "error", message: "This browser cannot record a canvas. Use a current Chrome, Edge, Firefox, or Safari." });
      return;
    }
    const mimeType = pickGssRecorderMimeType((mime) => MediaRecorder.isTypeSupported(mime));
    if (!mimeType) {
      setRecording({ kind: "error", message: "This browser cannot record WebM or MP4 video from a canvas." });
      return;
    }

    const stream = canvas.captureStream(settings.fps);
    const recorder = new MediaRecorder(stream, {
      mimeType,
      videoBitsPerSecond: gssRecordingBitrate(settings.durationSeconds),
    });
    const chunks: Blob[] = [];
    let cancelled = false;
    const startedAt = performance.now();
    const ticker = window.setInterval(() => {
      setRecording({ kind: "recording", elapsedSeconds: Math.min(settings.durationSeconds, (performance.now() - startedAt) / 1000) });
    }, 250);
    const stopTimer = window.setTimeout(() => {
      if (recorder.state !== "inactive") recorder.stop();
    }, settings.durationSeconds * 1000);

    const finish = () => {
      window.clearInterval(ticker);
      window.clearTimeout(stopTimer);
      stream.getTracks().forEach((track) => track.stop());
      cancelRecordingRef.current = null;
    };

    recorder.ondataavailable = (event) => {
      if (event.data.size > 0) chunks.push(event.data);
    };
    recorder.onerror = () => {
      cancelled = true;
      finish();
      setRecording({ kind: "error", message: "The browser stopped the recording unexpectedly." });
    };
    recorder.onstop = () => {
      finish();
      if (cancelled) {
        setRecording({ kind: "idle" });
        return;
      }
      if (chunks.length === 0) {
        setRecording({ kind: "error", message: "No frames were captured. Keep this tab visible while recording." });
        return;
      }
      const fileName = gssExportFileName("gss-scene", mimeType, new Date());
      const file = new File(chunks, fileName, { type: mimeType.split(";")[0] });
      setRecording({ kind: "done", fileName, width: canvas.width, height: canvas.height });
      onRecordingReady(file);
    };

    cancelRecordingRef.current = () => {
      cancelled = true;
      if (recorder.state !== "inactive") {
        recorder.stop();
      } else {
        finish();
      }
    };
    setRecording({ kind: "recording", elapsedSeconds: 0 });
    recorder.start(250);
  }, [onRecordingReady, settings.durationSeconds, settings.fps, settingsCheck.ok, sourceIsValid]);

  const loadFile = useCallback(async (file: File | undefined) => {
    if (!file) return;
    if (!/\.(gss|css|txt)$/i.test(file.name)) {
      setRecording({ kind: "error", message: "Choose a .gss file." });
      return;
    }
    setSource(await file.text());
    setRecording({ kind: "idle" });
  }, []);

  const setNumber = (key: keyof GssSceneSettings) => (value: string) => {
    setSettings((current) => ({ ...current, [key]: value === "" ? Number.NaN : Number(value) }));
  };

  const isRecording = recording.kind === "recording";
  const fieldClass =
    "mt-1 h-9 w-full rounded-lg border border-[color:var(--apple-separator)] bg-background px-2 text-xs text-[color:var(--apple-label)] outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20 disabled:opacity-50";
  const labelClass = "block font-mono text-[9px] uppercase tracking-[0.1em] text-[color:var(--apple-tertiary-label)]";

  return (
    <section className="border-y border-[color:var(--apple-separator)]" aria-labelledby="openvid-gss-heading" data-testid="gss-scene-panel">
      <div className="flex flex-col gap-3 border-b border-[color:var(--apple-separator)] px-4 py-4 sm:flex-row sm:items-end sm:justify-between sm:px-5">
        <div>
          <p className="flex items-center gap-2 font-mono text-[10px] uppercase tracking-[0.1em] text-primary">
            <Code2 className="size-3.5" aria-hidden /> GSS scene
          </p>
          <h2 id="openvid-gss-heading" className="mt-1 font-sans text-lg font-semibold tracking-[-0.035em] text-[color:var(--apple-label)]">Write a 3D scene and record it as a clip</h2>
          <p className="mt-1 max-w-2xl text-xs leading-relaxed text-[color:var(--apple-secondary-label)]">
            GPU Style Sheets compile CSS-like scene code to a ray-marched shader in this browser. Edit, watch the preview, then record it to import as the take&rsquo;s visual layer or download the timeline for a Remotion render.
          </p>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button asChild size="sm" variant="ghost" className="h-8 px-2 text-[11px]" data-testid="gss-playground-button">
            <a href={GSS_PLAYGROUND_URL} target="_blank" rel="noopener noreferrer"><ArrowUpRight className="size-3.5" aria-hidden /> Playground</a>
          </Button>
          <Button asChild size="sm" variant="ghost" className="h-8 px-2 text-[11px]">
            <a href={GSS_DOCS_URL} target="_blank" rel="noopener noreferrer">GSS docs</a>
          </Button>
        </div>
      </div>

      <div className="grid lg:grid-cols-2">
        <div className="min-w-0 p-4 sm:p-5">
          <div className="flex items-center justify-between gap-2">
            <label htmlFor="gss-source" className={labelClass}>Scene source (.gss)</label>
            <div className="flex gap-1">
              <input ref={fileInputRef} type="file" accept=".gss,text/css,text/plain" className="sr-only" onChange={(event) => { void loadFile(event.target.files?.[0]); event.target.value = ""; }} />
              <Button type="button" variant="ghost" size="xs" className="h-6 px-1.5 text-[10px]" onClick={() => fileInputRef.current?.click()}>
                <FileCode2 className="size-3" aria-hidden /> Open .gss
              </Button>
              <Button type="button" variant="ghost" size="xs" className="h-6 px-1.5 text-[10px]" onClick={() => setSource(GSS_DEFAULT_SOURCE)}>Reset sample</Button>
            </div>
          </div>
          <textarea
            id="gss-source"
            value={source}
            onChange={(event) => setSource(event.target.value)}
            spellCheck={false}
            aria-invalid={diagnostics.length > 0}
            aria-describedby="gss-diagnostics"
            disabled={isRecording}
            className="mt-2 h-72 w-full resize-y rounded-lg border border-[color:var(--apple-separator)] bg-[color:var(--apple-surface-3)] p-3 font-mono text-[11px] leading-relaxed text-[color:var(--apple-label)] outline-none focus-visible:border-primary focus-visible:ring-2 focus-visible:ring-primary/20 disabled:opacity-60"
            data-testid="gss-source-input"
          />
          <div id="gss-diagnostics" className="mt-2 text-xs" data-testid="gss-diagnostics">
            {loadError ? (
              <p role="alert" className="flex items-start gap-2 rounded-lg border border-red-600/25 bg-red-600/[0.06] px-3 py-2 text-red-800"><X className="mt-0.5 size-3.5 shrink-0" aria-hidden />{loadError}</p>
            ) : !gss ? (
              <p role="status" className="flex items-center gap-2 text-[color:var(--apple-secondary-label)]"><LoaderCircle className="size-3.5 animate-spin" aria-hidden /> Loading the GSS compiler…</p>
            ) : diagnostics.length > 0 ? (
              <ul role="alert" className="space-y-1 rounded-lg border border-red-600/25 bg-red-600/[0.06] px-3 py-2 text-red-800">
                {diagnostics.map((diagnostic, index) => (
                  <li key={`${index}-${diagnostic.message}`} className="font-mono text-[11px]">{formatGssDiagnostic(diagnostic)}</li>
                ))}
              </ul>
            ) : validation?.ok ? (
              <p role="status" className="text-emerald-700">Scene compiles · {validation.objects} object{validation.objects === 1 ? "" : "s"} · {Math.max(1, Math.round(validation.bytes / 1024))} KB</p>
            ) : null}
          </div>
        </div>

        <div className="min-w-0 border-t border-[color:var(--apple-separator)] p-4 sm:p-5 lg:border-l lg:border-t-0">
          <p className={labelClass}>Live preview</p>
          <div className="mt-2 flex justify-center overflow-hidden rounded-xl border border-[color:var(--apple-separator)] bg-black">
            <canvas
              ref={canvasRef}
              aria-label="GSS scene preview"
              data-testid="gss-preview-canvas"
              className="block max-h-[22rem] w-full"
              style={{ aspectRatio: `${settingsCheck.ok ? settings.width : 16} / ${settingsCheck.ok ? settings.height : 9}` }}
            />
          </div>
          {runtimeError ? (
            <p role="alert" className="mt-2 rounded-lg border border-red-600/25 bg-red-600/[0.06] px-3 py-2 text-xs text-red-800">{runtimeError}</p>
          ) : null}
          {reducedMotion ? (
            <p className="mt-2 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">Your system asks for reduced motion, so GSS holds the first frame still. Recordings will be a still image unless you turn that setting off.</p>
          ) : null}

          <div className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4">
            <div className="col-span-2">
              <label htmlFor="gss-size" className={labelClass}>Size (timeline)</label>
              <select
                id="gss-size"
                className={fieldClass}
                value={GSS_SIZE_PRESETS.find((preset) => preset.width === settings.width && preset.height === settings.height)?.id ?? "720p"}
                disabled={isRecording}
                onChange={(event) => {
                  const preset = GSS_SIZE_PRESETS.find((entry) => entry.id === event.target.value);
                  if (preset) setSettings((current) => ({ ...current, width: preset.width, height: preset.height }));
                }}
              >
                {GSS_SIZE_PRESETS.map((preset) => <option key={preset.id} value={preset.id}>{preset.label}</option>)}
              </select>
            </div>
            <div>
              <label htmlFor="gss-fps" className={labelClass}>FPS</label>
              <input id="gss-fps" type="number" inputMode="numeric" min={GSS_MIN_FPS} max={GSS_MAX_FPS} step={1} className={fieldClass} value={Number.isNaN(settings.fps) ? "" : settings.fps} disabled={isRecording} onChange={(event) => setNumber("fps")(event.target.value)} />
            </div>
            <div>
              <label htmlFor="gss-duration" className={labelClass}>Seconds</label>
              <input id="gss-duration" type="number" inputMode="decimal" min={GSS_MIN_DURATION_SECONDS} max={GSS_MAX_DURATION_SECONDS} step={0.5} className={fieldClass} value={Number.isNaN(settings.durationSeconds) ? "" : settings.durationSeconds} disabled={isRecording} onChange={(event) => setNumber("durationSeconds")(event.target.value)} />
            </div>
          </div>
          {!settingsCheck.ok ? <p role="alert" className="mt-2 text-xs text-red-800">{settingsCheck.message}</p> : null}

          <div className="mt-4 flex flex-wrap gap-2">
            {isRecording ? (
              <Button type="button" size="sm" variant="outline" onClick={stopRecording} data-testid="gss-stop-recording">
                <Square className="size-3.5" aria-hidden /> Cancel recording
              </Button>
            ) : (
              <Button type="button" size="sm" disabled={!canRecord || !sourceIsValid || !settingsCheck.ok || !!runtimeError} onClick={startRecording} data-testid="gss-record-button">
                <Circle className="size-3.5 fill-current" aria-hidden /> Record clip
              </Button>
            )}
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={!sourceIsValid || !settingsCheck.ok || isRecording}
              onClick={() => downloadText("gss-scene.jrender", `${JSON.stringify(buildGssSceneSpec(source, settings), null, 2)}\n`, "application/json")}
              data-testid="gss-download-timeline"
            >
              <Download className="size-3.5" aria-hidden /> Remotion timeline
            </Button>
            <Button type="button" size="sm" variant="ghost" disabled={!source.trim() || isRecording} onClick={() => downloadText("gss-scene.gss", source, "text/plain")}>
              <Download className="size-3.5" aria-hidden /> .gss
            </Button>
          </div>

          <div aria-live="polite" className="mt-3 text-xs text-[color:var(--apple-secondary-label)]" data-testid="gss-recording-status">
            {recording.kind === "recording" ? <p>Recording {recording.elapsedSeconds.toFixed(1)} / {settings.durationSeconds}s. Keep this tab visible.</p> : null}
            {recording.kind === "done" ? <p className="text-emerald-700">Recorded {recording.fileName} ({recording.width} × {recording.height} px). It is staged in &ldquo;Bring the finished video back&rdquo; below; import it from there.</p> : null}
            {recording.kind === "error" ? <p role="alert" className="text-red-800">{recording.message}</p> : null}
            {recording.kind === "idle" && !canRecord ? <p>Choose a Company OS task above to enable recording; the clip is staged for that task&rsquo;s import path.</p> : null}
          </div>
          <p className="mt-3 border-t border-[color:var(--apple-separator)] pt-3 text-[10px] leading-relaxed text-[color:var(--apple-tertiary-label)]">
            The clip is recorded at the preview canvas resolution in your browser and stays local until you import it. The Remotion timeline is the same scene at the chosen size and frame rate for the tern-video-block renderer (<code>node remotion/render.mjs gss-scene.jrender out.mp4</code>).
          </p>
        </div>
      </div>
    </section>
  );
}

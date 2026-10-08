import { isRecordValue, isStringValue, isNumberValue } from "@/app/lib/json-value";
import { OPENVID_MAX_UPLOAD_BYTES } from "@/app/lib/openvid-studio-model";

/**
 * Pure model for authoring a GSS (GPU Style Sheets, https://www.gss-lang.dev)
 * scene inside Openvid Studio: source validation, render settings, the
 * json-render timeline spec, and recording helpers. It imports no browser or
 * gss-lang code; the compiler is injected so tests can use the real one.
 */

export const GSS_SOURCE_LIMIT_BYTES = 256 * 1024;
export const GSS_MIN_DIMENSION = 16;
export const GSS_MAX_WIDTH = 3840;
export const GSS_MAX_HEIGHT = 2160;
export const GSS_MIN_FPS = 1;
export const GSS_MAX_FPS = 60;
export const GSS_MIN_DURATION_SECONDS = 1;
export const GSS_MAX_DURATION_SECONDS = 60;
export const GSS_MAX_RECORDING_BITRATE = 8_000_000;
/** Fraction of the workspace upload cap a recording may target, leaving headroom for container overhead. */
const GSS_UPLOAD_BUDGET_FRACTION = 0.8;

export const GSS_DEFAULT_SOURCE = `@scene {
  sphere #ball;
}

#ball {
  translate: 0 1 0;
  color: #ff5a36;
  material: glass(1.5, frosted 0.3);
  animation: float 2s ease-in-out alternate;
}

@keyframes float {
  from { translate: 0 1 0; }
  to { translate: 0 1.5 0; }
}
`;

export type GssSceneSettings = {
  width: number;
  height: number;
  fps: number;
  durationSeconds: number;
};

export const GSS_DEFAULT_SETTINGS: GssSceneSettings = {
  width: 1280,
  height: 720,
  fps: 30,
  durationSeconds: 10,
};

export const GSS_SIZE_PRESETS = [
  { id: "720p", label: "1280 × 720", width: 1280, height: 720 },
  { id: "1080p", label: "1920 × 1080", width: 1920, height: 1080 },
  { id: "vertical", label: "1080 × 1920 (vertical)", width: 1080, height: 1920 },
  { id: "square", label: "1080 × 1080 (square)", width: 1080, height: 1080 },
] as const;

export type GssDiagnostic = {
  message: string;
  /** 1-based line, when the compiler reported a source offset. */
  line?: number;
  column?: number;
};

export type GssCompiledSummary = { objects: number };

/** The slice of `compile()` from gss-lang this model relies on. */
export type GssCompiler = (source: string) => GssCompiledSummary;

export type GssValidation =
  | { ok: true; objects: number; bytes: number }
  | { ok: false; diagnostics: GssDiagnostic[] };

export function gssSourceBytes(source: string): number {
  return new TextEncoder().encode(source).length;
}

/** Converts a 0-based character offset into a 1-based line and column. */
export function offsetToLineColumn(source: string, offset: number) {
  const bounded = Math.max(0, Math.min(Math.trunc(offset), source.length));
  let line = 1;
  let lineStart = 0;
  for (let index = 0; index < bounded; index += 1) {
    if (source.charCodeAt(index) === 10) {
      line += 1;
      lineStart = index + 1;
    }
  }
  return { line, column: bounded - lineStart + 1 };
}

type ErrorLike = { message?: unknown; start?: unknown; end?: unknown; errors?: unknown };

function isErrorLike<T>(value: T): value is T & ErrorLike {
  return isRecordValue(value);
}

function diagnosticFrom(source: string, caught: ErrorLike): GssDiagnostic {
  const message = isStringValue(caught.message) && caught.message.trim()
    ? caught.message.trim()
    : "The GSS compiler rejected this scene.";
  if (isNumberValue(caught.start) && Number.isFinite(caught.start)) {
    return { message, ...offsetToLineColumn(source, caught.start) };
  }
  return { message };
}

/**
 * gss-lang's compiler throws a `GssError` (one problem, optional span) or a
 * `GssErrors` (a list in `.errors`). Neither class is exported, so this reads
 * them structurally.
 */
export function gssDiagnosticsFromError<T>(source: string, caught: T): GssDiagnostic[] {
  if (!isErrorLike(caught)) {
    return [{ message: isStringValue(caught) && caught.trim() ? caught.trim() : "The GSS compiler rejected this scene." }];
  }
  if (Array.isArray(caught.errors) && caught.errors.length > 0) {
    return caught.errors.filter(isErrorLike).map((entry) => diagnosticFrom(source, entry));
  }
  return [diagnosticFrom(source, caught)];
}

export function validateGssSource(source: string, compile: GssCompiler): GssValidation {
  if (!source.trim()) {
    return { ok: false, diagnostics: [{ message: "Write or paste a GSS scene first." }] };
  }
  const bytes = gssSourceBytes(source);
  if (bytes > GSS_SOURCE_LIMIT_BYTES) {
    return {
      ok: false,
      diagnostics: [{ message: `GSS source is ${Math.ceil(bytes / 1024)} KiB; the limit is ${GSS_SOURCE_LIMIT_BYTES / 1024} KiB.` }],
    };
  }
  let compiled: GssCompiledSummary;
  try {
    compiled = compile(source);
  } catch (caught) {
    return { ok: false, diagnostics: gssDiagnosticsFromError(source, caught) };
  }
  if (compiled.objects < 1) {
    return {
      ok: false,
      diagnostics: [{ message: "The scene declares no objects. Add a shape inside @scene, for example: @scene { sphere #ball; }" }],
    };
  }
  return { ok: true, objects: compiled.objects, bytes };
}

export function formatGssDiagnostic(diagnostic: GssDiagnostic): string {
  return diagnostic.line === undefined
    ? diagnostic.message
    : `Line ${diagnostic.line}, column ${diagnostic.column ?? 1}: ${diagnostic.message}`;
}

export type GssSettingsValidation =
  | { ok: true; settings: GssSceneSettings }
  | { ok: false; message: string };

export function validateGssSettings(settings: GssSceneSettings): GssSettingsValidation {
  const { width, height, fps, durationSeconds } = settings;
  if (
    !Number.isInteger(width) || !Number.isInteger(height) ||
    width < GSS_MIN_DIMENSION || height < GSS_MIN_DIMENSION ||
    width > GSS_MAX_WIDTH || height > GSS_MAX_HEIGHT
  ) {
    return {
      ok: false,
      message: `Width and height must be whole numbers from ${GSS_MIN_DIMENSION} up to ${GSS_MAX_WIDTH} × ${GSS_MAX_HEIGHT}.`,
    };
  }
  if (!Number.isFinite(fps) || fps < GSS_MIN_FPS || fps > GSS_MAX_FPS) {
    return { ok: false, message: `Frame rate must be between ${GSS_MIN_FPS} and ${GSS_MAX_FPS} fps.` };
  }
  if (!Number.isFinite(durationSeconds) || durationSeconds < GSS_MIN_DURATION_SECONDS || durationSeconds > GSS_MAX_DURATION_SECONDS) {
    return {
      ok: false,
      message: `Duration must be between ${GSS_MIN_DURATION_SECONDS} and ${GSS_MAX_DURATION_SECONDS} seconds.`,
    };
  }
  return { ok: true, settings };
}

export function gssDurationInFrames(settings: Pick<GssSceneSettings, "fps" | "durationSeconds">): number {
  return Math.max(1, Math.round(settings.fps * settings.durationSeconds));
}

export function gssSceneId(name: string): string {
  const id = name.trim().replace(/[^\w-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 64);
  return id || "gss-scene";
}

/**
 * json-render Remotion timeline holding one `GssScene` clip. This is the same
 * shape the sibling tern-video-block renderer consumes (`render.mjs` accepts it
 * as a `.jrender` file), so a scene authored here can be rendered to MP4 at the
 * exact size and frame rate outside the browser.
 */
export type GssSceneSpec = {
  composition: { id: string; fps: number; width: number; height: number; durationInFrames: number };
  tracks: Array<{ id: string; name: string; type: "video"; enabled: true }>;
  clips: Array<{
    id: string;
    trackId: string;
    component: "GssScene";
    props: { source: string };
    from: number;
    durationInFrames: number;
  }>;
  audio: { tracks: [] };
};

export function buildGssSceneSpec(source: string, settings: GssSceneSettings, name = "gss-scene"): GssSceneSpec {
  const frames = gssDurationInFrames(settings);
  return {
    composition: {
      id: gssSceneId(name),
      fps: settings.fps,
      width: settings.width,
      height: settings.height,
      durationInFrames: frames,
    },
    tracks: [{ id: "main", name: "Main", type: "video", enabled: true }],
    clips: [{
      id: "gss-scene",
      trackId: "main",
      component: "GssScene",
      props: { source },
      from: 0,
      durationInFrames: frames,
    }],
    audio: { tracks: [] },
  };
}

const RECORDER_MIME_CANDIDATES = [
  "video/webm;codecs=vp9",
  "video/webm;codecs=vp8",
  "video/webm",
  "video/mp4",
] as const;

/** First container the browser's MediaRecorder supports and the workspace import accepts. */
export function pickGssRecorderMimeType(isTypeSupported: (mime: string) => boolean): string | null {
  for (const candidate of RECORDER_MIME_CANDIDATES) {
    if (isTypeSupported(candidate)) return candidate;
  }
  return null;
}

export function gssRecordingExtension(mimeType: string): ".webm" | ".mp4" {
  return mimeType.toLowerCase().startsWith("video/mp4") ? ".mp4" : ".webm";
}

/** Bits per second that keep a recording of this length under the workspace upload cap. */
export function gssRecordingBitrate(durationSeconds: number): number {
  const seconds = Math.max(GSS_MIN_DURATION_SECONDS, durationSeconds);
  const budget = Math.floor((OPENVID_MAX_UPLOAD_BYTES * 8 * GSS_UPLOAD_BUDGET_FRACTION) / seconds);
  return Math.max(250_000, Math.min(GSS_MAX_RECORDING_BITRATE, budget));
}

export function gssExportFileName(name: string, mimeType: string, now: Date): string {
  const stamp = now.toISOString().replace(/[-:]/g, "").replace(/\.\d+Z$/, "Z");
  return `${gssSceneId(name)}-${stamp}${gssRecordingExtension(mimeType)}`;
}

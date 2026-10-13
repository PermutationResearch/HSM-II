import { isNumberValue } from "@/app/lib/json-value";

export const TAKEFRAME_STUDIO_URL = "http://localhost:3210/en/editor?mode=video";
export const OPENVID_STUDIO_URL = "https://openvid.dev/en/editor?mode=video";
export const GSS_PLAYGROUND_URL = "https://www.gss-lang.dev/playground";
export const GSS_DOCS_URL = "https://www.gss-lang.dev/docs";
export const SHADERS_DESIGN_EDITOR_URL = "https://shaders.com/design-editor";
export const SHADERS_REACT_GUIDE_URL = "https://shaders.com/react";

export const OPENVID_MAX_UPLOAD_BYTES = 12 * 1024 * 1024;

const OPENVID_VIDEO_EXTENSIONS = new Set([".mp4", ".webm", ".mov"]);

export type OpenvidFileLike = {
  name: string;
  size: number;
  type?: string | null;
};

export type OpenvidVideoValidation =
  | { ok: true }
  | { ok: false; message: string };

export type OpenvidTaskLike = {
  id: string;
  title?: string | null;
  specification?: string | null;
  display_number?: number | null;
};

export type OpenvidVisualSource = "shader-effects" | "gss" | "slides";

export type OpenvidBriefOptions = {
  audience: string;
  durationSeconds: 30 | 60 | 90 | 180;
  delivery: string;
  visualSource: OpenvidVisualSource;
};

const RUN_OF_SHOW = {
  30: [
    "0:00–0:05  Lead with the outcome.",
    "0:05–0:22  Explain one decision and one supporting fact from the task.",
    "0:22–0:30  Close with a single next step.",
  ],
  60: [
    "0:00–0:06  Lead with the outcome.",
    "0:06–0:18  Give the audience only the context they need.",
    "0:18–0:48  Show one decision and its strongest supporting evidence.",
    "0:48–1:00  Recap and ask for one next step.",
  ],
  90: [
    "0:00–0:08  Open on the outcome.",
    "0:08–0:25  Set up the problem or decision.",
    "0:25–1:10  Walk through the strongest evidence and implication.",
    "1:10–1:30  Summarize and name the next step.",
  ],
  180: [
    "0:00–0:15  State the outcome and why it matters now.",
    "0:15–0:45  Give the audience the essential context.",
    "0:45–2:20  Develop the decision with evidence and one concrete example.",
    "2:20–3:00  Recap, surface any open question, and name the next step.",
  ],
} satisfies Record<OpenvidBriefOptions["durationSeconds"], string[]>;

function visualSourceLabel(source: OpenvidVisualSource): string {
  if (source === "shader-effects") return "Shader Effects by Shader Effects, Inc.";
  if (source === "gss") return "GPU Style Sheets (GSS)";
  return "Slides or a shared screen";
}

export function formatOpenvidDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "Duration unavailable";
  const totalSeconds = Math.round(seconds);
  const minutes = Math.floor(totalSeconds / 60);
  const remainingSeconds = totalSeconds % 60;
  return `${minutes}:${String(remainingSeconds).padStart(2, "0")}`;
}

function openvidFileExtension(name: string): string {
  const normalized = name.trim().toLowerCase();
  const dot = normalized.lastIndexOf(".");
  return dot >= 0 ? normalized.slice(dot) : "";
}

function safeTaskSegment(taskId: string): string {
  return taskId
    .trim()
    .replace(/[^a-zA-Z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 96);
}

export function getOpenvidUploadDir(taskId: string): string {
  const segment = safeTaskSegment(taskId);
  return segment ? `presentations/openvid/${segment}` : "presentations/openvid";
}

export type OpenvidUploadPlan = {
  dir: string;
  autoIndex: false;
};

export function getOpenvidUploadPlan(taskId: string) {
  const plan = {
    dir: getOpenvidUploadDir(taskId),
    // Video exports are stored as governed workspace artifacts; they are not
    // sent through the text-memory ingestion path.
    autoIndex: false,
  } satisfies OpenvidUploadPlan;
  return plan;
}

export function validateOpenvidVideo(file: OpenvidFileLike): OpenvidVideoValidation {
  const name = file.name.trim();
  if (!name) return { ok: false, message: "Choose a video export first." };
  if (!Number.isFinite(file.size) || file.size <= 0) {
    return { ok: false, message: "The selected video is empty." };
  }
  if (file.size > OPENVID_MAX_UPLOAD_BYTES) {
    return {
      ok: false,
      message: "This video is larger than the 12 MiB workspace upload limit. Compress the export and try again.",
    };
  }

  const extension = openvidFileExtension(name);
  if (!OPENVID_VIDEO_EXTENSIONS.has(extension)) {
    return { ok: false, message: "Use an MP4, WebM, or MOV video export." };
  }

  const mime = file.type?.trim().toLowerCase() ?? "";
  // Browsers can report an empty type or application/octet-stream for a local
  // file. The extension is still checked, so those two values are safe fallbacks.
  if (mime && mime !== "application/octet-stream" && !mime.startsWith("video/")) {
    return { ok: false, message: "The selected file is not identified as a video." };
  }

  return { ok: true };
}

export function formatOpenvidBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "size unavailable";
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(bytes >= 10 * 1024 * 1024 ? 0 : 1)} MiB`;
}

export function buildOpenvidBrief(task: OpenvidTaskLike, options?: OpenvidBriefOptions): string {
  const number = isNumberValue(task.display_number) && task.display_number > 0
    ? `#${task.display_number}`
    : "selected task";
  const title = task.title?.trim() || "Untitled task";
  const specification = task.specification?.trim();
  const brief = [
    "Company OS presentation brief",
    `Task ${number}: ${title}`,
    specification ? `Objective / context: ${specification}` : "Objective / context: Add the task objective while presenting.",
  ];

  if (!options) return brief.join("\n");

  return [
    ...brief,
    `Audience: ${options.audience} · Runtime: ${formatOpenvidDuration(options.durationSeconds)} · Delivery: ${options.delivery}`,
    "",
    "Run of show",
    ...RUN_OF_SHOW[options.durationSeconds],
    "",
    `Visual treatment: ${visualSourceLabel(options.visualSource)}. Keep titles clear of the busiest motion and capture the visual source as its own browser tab when possible.`,
    "Evidence rule: Use only claims and figures present in the task context; leave unknowns as questions.",
  ].join("\n");
}

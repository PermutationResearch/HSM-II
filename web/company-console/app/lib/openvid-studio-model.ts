import { isNumberValue } from "@/app/lib/json-value";

export const OPENVID_STUDIO_URL = "https://openvid.dev/en/editor?mode=video";
export const GSS_PLAYGROUND_URL = "https://www.gss-lang.dev/playground";
export const GSS_DOCS_URL = "https://www.gss-lang.dev/docs";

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
    return { ok: false, message: "Use an MP4, WebM, or MOV export from Openvid." };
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

export function buildOpenvidBrief(task: OpenvidTaskLike): string {
  const number = isNumberValue(task.display_number) && task.display_number > 0
    ? `#${task.display_number}`
    : "selected task";
  const title = task.title?.trim() || "Untitled task";
  const specification = task.specification?.trim();
  return [
    "Company OS presentation brief",
    `Task ${number}: ${title}`,
    specification ? `Objective / context: ${specification}` : "Objective / context: Add the task objective while presenting.",
  ].join("\n");
}

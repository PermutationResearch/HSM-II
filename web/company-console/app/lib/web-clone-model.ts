import { isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonValue } from "@/app/lib/json-value";

export const WEB_CLONE_SKILL_SLUG = "web-clone";
export const WEB_CLONE_WORKSPACE_ROOT = "website-clones";
export const WEB_CLONE_MAX_URL_LENGTH = 2048;
export const WEB_CLONE_MAX_REQUIREMENTS_LENGTH = 6000;

export type WebCloneValidation =
  | { ok: true; value: string }
  | { ok: false; message: string };

export type WebCloneTaskPayload = {
  title: string;
  specification: string;
  workspace_attachment_paths: string[];
  capability_refs: Array<{ kind: "skill" | "mode"; ref: string }>;
  source: "website-studio";
  source_ref: string;
  intent: string;
  tags: string[];
  priority: number;
};

export type WebCloneExecutionRequest = {
  skill_slug: typeof WEB_CLONE_SKILL_SLUG;
  prompt: string;
};

const SENSITIVE_QUERY_PARAMETER = /(?:token|secret|password|passwd|api[_-]?key|access[_-]?token|signature|auth)/i;

function slugify(value: string): string {
  return value
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
}

export function validateWebCloneSourceUrl(raw: string): WebCloneValidation {
  const input = raw.trim();
  if (!input) return { ok: false, message: "Add the source website URL first." };
  if (input.length > WEB_CLONE_MAX_URL_LENGTH) {
    return { ok: false, message: `The source URL must be ${WEB_CLONE_MAX_URL_LENGTH} characters or shorter.` };
  }

  let url: URL;
  try {
    url = new URL(input);
  } catch {
    return { ok: false, message: "Use a complete http:// or https:// website URL." };
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    return { ok: false, message: "Only http:// and https:// source websites are supported." };
  }
  if (!url.hostname || url.username || url.password) {
    return { ok: false, message: "Source URLs must not contain embedded credentials." };
  }
  for (const key of url.searchParams.keys()) {
    if (SENSITIVE_QUERY_PARAMETER.test(key)) {
      return { ok: false, message: "Remove signed or credential-like query parameters before saving this source URL." };
    }
  }

  // Fragments are browser-local state and do not identify the source document
  // that recon should inspect. Dropping them also makes task retries stable.
  url.hash = "";
  return { ok: true, value: url.toString() };
}

export function deriveWebCloneSlug(sourceUrl: string): string {
  try {
    const url = new URL(sourceUrl);
    const path = url.pathname.replace(/^\/+|\/+$/g, "").replace(/\//g, "-");
    return slugify([url.hostname.replace(/^www\./i, ""), path].filter(Boolean).join("-")) || "company-site";
  } catch {
    return "company-site";
  }
}

export function normalizeWebCloneSlug(raw: string, sourceUrl = ""): string {
  return slugify(raw) || deriveWebCloneSlug(sourceUrl) || "company-site";
}

export function getWebCloneWorkspacePath(siteSlug: string): string {
  const safeSlug = normalizeWebCloneSlug(siteSlug);
  return `${WEB_CLONE_WORKSPACE_ROOT}/${safeSlug}-clone`;
}

export function buildWebCloneTaskTitle(siteSlug: string): string {
  return `Build website: ${normalizeWebCloneSlug(siteSlug)}`;
}

export function buildWebCloneSpecification(input: {
  sourceUrl: string;
  siteSlug: string;
  requirements?: string;
}): string {
  const workspacePath = getWebCloneWorkspacePath(input.siteSlug);
  const requirements = input.requirements?.trim() || "Create a polished local company website based on the source structure, content hierarchy, and verified interactions.";
  return [
    "Company website build request",
    "",
    `Source URL: ${input.sourceUrl.trim()}`,
    `Project slug: ${normalizeWebCloneSlug(input.siteSlug)}`,
    `Task workspace: ${workspacePath}`,
    "",
    "Target requirements:",
    requirements,
    "",
    "Delivery contract:",
    "- Use the linked web-clone skill and begin with source/repository and license reconnaissance before copying code or assets.",
    "- Keep NOTES.md, source/license findings, recon captures, route maps, interaction probes, and implementation artifacts inside the task workspace.",
    "- Prefer a local runnable build; verify it in a real browser and report exact commands, evidence labels, and honest visual/route/interaction gaps.",
    "- Remove trackers, pixels, credentials, and source-site analytics; preserve required MIT/Apache/BSD or other attribution when rights permit reuse.",
    "- Do not publish, deploy, contact the source site beyond required read-only recon, or create customer-visible external effects without an explicit human gate.",
  ].join("\n");
}

export function buildWebCloneTaskPayload(input: {
  sourceUrl: string;
  siteSlug: string;
  requirements?: string;
}): WebCloneTaskPayload {
  const siteSlug = normalizeWebCloneSlug(input.siteSlug, input.sourceUrl);
  const workspacePath = getWebCloneWorkspacePath(siteSlug);
  return {
    title: buildWebCloneTaskTitle(siteSlug),
    specification: buildWebCloneSpecification({ ...input, siteSlug }),
    workspace_attachment_paths: [workspacePath],
    capability_refs: [
      { kind: "skill", ref: WEB_CLONE_SKILL_SLUG },
      { kind: "mode", ref: "website:source-first" },
    ],
    source: "website-studio",
    source_ref: input.sourceUrl.trim(),
    intent: "Build a local company website with source-first evidence and human-gated publication.",
    tags: ["website", "web-clone", "source-first"],
    priority: 8,
  };
}

export function buildWebCloneExecutionRequest(siteSlug: string): WebCloneExecutionRequest {
  return {
    skill_slug: WEB_CLONE_SKILL_SLUG,
    prompt: `Execute the source-first web-clone workflow for ${normalizeWebCloneSlug(siteSlug)}. Work only in the task-scoped workspace and stop before publication or other external effects.`,
  };
}

export function createdWebCloneTaskId(value: JsonValue): string | null {
  if (!isRecordValue(value)) return null;
  const task = isRecordValue(value.task) ? value.task : value;
  return isStringValue(task.id) && task.id.trim() ? task.id.trim() : null;
}

import { readJsonCapped, UPSTREAM } from "@/app/lib/agent-chat-server";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import {
  fetchNotebookSourcesForQuery,
  formatNotebookSourcesPromptBlock,
  type NotebookSource,
} from "@/app/lib/notebook-sources";
import type { NdjsonLineWriter } from "@/app/lib/agent-chat-stream-runtime";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

const REFERENCE_ATLAS_DEFAULT_URL = "http://127.0.0.1:7474";
const REFERENCE_ATLAS_PROMPT_LIMIT = 6_000;
const REFERENCE_ATLAS_RESULT_LIMIT = 8;

export type BestEffortFailure = Error | string;

export function logBestEffortFailure(context: string, error: BestEffortFailure): void {
  const detail = error instanceof Error ? error.message : error;
  console.warn(`[agent-chat-stream] ${context}: ${detail}`);
}

export async function fetchJsonOrNull(url: string, context: string): Promise<JsonValue | null> {
  try {
    const res = await fetch(url);
    return await readJsonCapped(res);
  } catch (error) {
    logBestEffortFailure(context, error instanceof Error ? error : String(error));
    return null;
  }
}

export async function emitNotebookContextForTurn(
  write: NdjsonLineWriter,
  companyId: string | undefined,
  query: string,
): Promise<{ sources: NotebookSource[]; block: string }> {
  if (!companyId || !query.trim()) return { sources: [], block: "" };
  try {
    const retrieval = await fetchNotebookSourcesForQuery(
      UPSTREAM,
      companyId,
      query,
      8,
      companyOsServerFetch,
    );
    const sources = retrieval.sources;
    if (sources.length === 0) return { sources: [], block: "" };
    const block = formatNotebookSourcesPromptBlock(sources);
    await write({ type: "notebook_sources", query: query.slice(0, 500), sources });
    return { sources, block };
  } catch (error) {
    logBestEffortFailure(
      "notebook source retrieval",
      error instanceof Error ? error : String(error),
    );
    return { sources: [], block: "" };
  }
}

export type ReferenceAtlasContextItem = {
  title: string;
  kind?: string;
  path?: string;
  excerpt?: string;
  score?: number;
  relation?: string;
};

export type ReferenceAtlasContextResult = {
  items: ReferenceAtlasContextItem[];
  block: string;
};

function referenceAtlasEnabled(): boolean {
  return process.env.HSM_REFERENCE_ATLAS_ENABLED === "1" || !!referenceAtlasBaseUrl();
}

function referenceAtlasBaseUrl(): string | null {
  const raw = (process.env.HSM_REFERENCE_ATLAS_URL ?? process.env.REFERENCE_ATLAS_URL ?? "").trim();
  if (!raw) return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    if (!["127.0.0.1", "localhost", "::1"].includes(url.hostname)) {
      if (process.env.HSM_REFERENCE_ATLAS_ALLOW_REMOTE !== "1") return null;
    }
    return raw.replace(/\/+$/, "");
  } catch {
    return null;
  }
}

function referenceAtlasUrl(path: string, query: string, companyId?: string): string {
  const base = referenceAtlasBaseUrl() ?? REFERENCE_ATLAS_DEFAULT_URL;
  const url = new URL(`${base}${path}`);
  url.searchParams.set("q", query);
  url.searchParams.set("query", query);
  url.searchParams.set("limit", String(REFERENCE_ATLAS_RESULT_LIMIT));
  if (companyId) url.searchParams.set("company_id", companyId);
  return url.toString();
}

function pickString(obj: JsonObject, keys: string[]): string | undefined {
  for (const key of keys) {
    const val = obj[key];
    if (isStringValue(val) && val.trim()) return val.trim();
  }
  return undefined;
}

function pickNumber(obj: JsonObject, keys: string[]): number | undefined {
  for (const key of keys) {
    const val = obj[key];
    if (isNumberValue(val) && Number.isFinite(val)) return val;
  }
  return undefined;
}

function compactText(text: string, max = 520): string {
  const clean = text.replace(/\s+/g, " ").trim();
  if (clean.length <= max) return clean;
  return `${clean.slice(0, max - 3)}...`;
}

function normalizeReferenceAtlasItem(
  raw: JsonValue,
  index: number,
): ReferenceAtlasContextItem | null {
  if (!isRecordValue(raw)) {
    if (isStringValue(raw) && raw.trim()) {
      return { title: `Reference ${index + 1}`, excerpt: compactText(raw) };
    }
    return null;
  }
  const obj = raw;
  const path = pickString(obj, ["path", "file", "file_path", "uri", "source_uri"]);
  const title =
    pickString(obj, ["title", "name", "label", "symbol", "id"]) ?? path ?? `Reference ${index + 1}`;
  const excerpt = pickString(obj, [
    "excerpt",
    "summary",
    "text",
    "content",
    "description",
    "snippet",
  ]);
  return {
    title: compactText(title, 160),
    kind: pickString(obj, ["kind", "type", "node_type", "category"]),
    path,
    excerpt: excerpt ? compactText(excerpt) : undefined,
    score: pickNumber(obj, ["score", "rank", "weight", "similarity"]),
    relation: pickString(obj, ["relation", "edge", "edge_type", "relationship"]),
  };
}

function collectReferenceAtlasItems(payload: JsonValue | null): ReferenceAtlasContextItem[] {
  const arrays: JsonValue[][] = [];
  if (Array.isArray(payload)) arrays.push(payload);
  if (isRecordValue(payload)) {
    const obj = payload;
    for (const key of [
      "items",
      "results",
      "matches",
      "files",
      "nodes",
      "edges",
      "references",
      "context",
    ]) {
      const val = obj[key];
      if (Array.isArray(val)) arrays.push(val);
      if (isStringValue(val) && val.trim()) arrays.push([val]);
    }
  }
  const seen = new Set<string>();
  const out: ReferenceAtlasContextItem[] = [];
  for (const arr of arrays) {
    for (const raw of arr) {
      const item = normalizeReferenceAtlasItem(raw, out.length);
      if (!item) continue;
      const key = `${item.path ?? ""}:${item.title}:${item.excerpt ?? ""}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(item);
      if (out.length >= REFERENCE_ATLAS_RESULT_LIMIT) return out;
    }
  }
  return out;
}

export function formatReferenceAtlasPromptBlock(items: ReferenceAtlasContextItem[]): string {
  if (items.length === 0) return "";
  const lines = [
    "## ReferenceAtlas file and graph context",
    "Use these file/context/graph references as grounding hints. Prefer cited repo facts over guesses.",
  ];
  for (const item of items) {
    const meta = [item.kind, item.path, item.relation ? `relation: ${item.relation}` : ""]
      .filter(Boolean)
      .join(" | ");
    lines.push(`- ${item.title}${meta ? ` (${meta})` : ""}`);
    if (item.excerpt) lines.push(`  ${item.excerpt}`);
  }
  return lines.join("\n").slice(0, REFERENCE_ATLAS_PROMPT_LIMIT);
}

export async function emitReferenceAtlasContextForTurn(
  write: NdjsonLineWriter,
  companyId: string | undefined,
  query: string,
): Promise<ReferenceAtlasContextResult> {
  if (!query.trim() || !referenceAtlasEnabled()) return { items: [], block: "" };
  const endpoints = ["/api/context", "/context", "/search", "/api/search"];
  for (const endpoint of endpoints) {
    try {
      const payload = await fetchJsonOrNull(
        referenceAtlasUrl(endpoint, query, companyId),
        `ReferenceAtlas ${endpoint}`,
      );
      const items = collectReferenceAtlasItems(payload);
      if (items.length === 0) continue;
      const block = formatReferenceAtlasPromptBlock(items);
      await write({
        type: "reference_atlas_context",
        query: query.slice(0, 500),
        item_count: items.length,
        items,
      });
      return { items, block };
    } catch (error) {
      logBestEffortFailure(
        `ReferenceAtlas ${endpoint}`,
        error instanceof Error ? error : String(error),
      );
    }
  }
  return { items: [], block: "" };
}

export async function postStigmergicNoteWithRetry(params: {
  taskId: string;
  actor: string;
  text: string;
}): Promise<JsonObject | null> {
  const res = await fetch(
    `${UPSTREAM}/api/company/tasks/${encodeURIComponent(params.taskId)}/stigmergic-note`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ actor: params.actor, text: params.text }),
    },
  );
  return await readJsonCapped<JsonObject>(res).catch(() => null);
}

/**
 * NotebookLM-style document sources for operator chat (company-scoped notebook).
 */

import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  isBooleanValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";
import type { HsmMemoryArtifact } from "@/app/lib/hsm-api-types";

export type NotebookSource = {
  /** Stable id for footnote linking (memory or artifact id). */
  id: string;
  /** Footnote index 1..N for this turn. */
  index: number;
  title: string;
  excerpt: string;
  artifactId?: string | null;
  memoryId?: string | null;
  sourceUri?: string | null;
  mediaType?: string | null;
  chunkLabel?: string | null;
  matchedVia?: string[];
};

export type NotebookRetrievalResponse = {
  query: string;
  sources: NotebookSource[];
};

function pickExcerpt(text: string, max = 280): string {
  const t = text.replace(/\s+/g, " ").trim();
  if (t.length <= max) return t;
  return `${t.slice(0, max - 1)}…`;
}

function apiErr(j: JsonObject, fallback: string): string {
  const e = j.error;
  return isStringValue(e) && e.trim() ? e : fallback;
}

async function readJson(r: Response): Promise<JsonObject> {
  try {
    const j: JsonValue = await r.json();
    return isRecordValue(j) ? j : {};
  } catch {
    return {};
  }
}

const EXTRACTION_STATUSES: ReadonlySet<string> = new Set([
  "queued",
  "extracting",
  "chunked",
  "summarized",
  "indexed",
  "retry_waiting",
  "failed",
  "dead_letter",
]);

function isExtractionStatus(
  value: JsonValue | undefined,
): value is HsmMemoryArtifact["extraction_status"] {
  return isStringValue(value) && EXTRACTION_STATUSES.has(value);
}

function optionalString(value: JsonValue | undefined): string | null {
  return isStringValue(value) ? value : null;
}

function parseArtifact(value: JsonValue): HsmMemoryArtifact | null {
  if (!isRecordValue(value)) return null;
  if (
    !isStringValue(value.id) ||
    !isStringValue(value.company_id) ||
    !isStringValue(value.media_type) ||
    !isStringValue(value.source_type) ||
    !isExtractionStatus(value.extraction_status) ||
    !isNumberValue(value.retry_count) ||
    !isBooleanValue(value.contains_pii) ||
    !isStringValue(value.created_at) ||
    !isStringValue(value.updated_at)
  ) {
    return null;
  }
  const metadata = isRecordValue(value.metadata) ? value.metadata : undefined;
  return {
    id: value.id,
    company_id: value.company_id,
    memory_id: optionalString(value.memory_id),
    media_type: value.media_type,
    source_type: value.source_type,
    source_uri: optionalString(value.source_uri),
    storage_uri: optionalString(value.storage_uri),
    title: optionalString(value.title),
    checksum: optionalString(value.checksum),
    size_bytes: isNumberValue(value.size_bytes) ? value.size_bytes : null,
    extraction_status: value.extraction_status,
    extraction_provider: optionalString(value.extraction_provider),
    retry_count: value.retry_count,
    last_error: optionalString(value.last_error),
    document_date: optionalString(value.document_date),
    event_date: optionalString(value.event_date),
    valid_from: optionalString(value.valid_from),
    valid_to: optionalString(value.valid_to),
    entity_type: optionalString(value.entity_type),
    entity_id: optionalString(value.entity_id),
    contains_pii: value.contains_pii,
    redacted_text: optionalString(value.redacted_text),
    extracted_text: optionalString(value.extracted_text),
    metadata,
    created_at: value.created_at,
    updated_at: value.updated_at,
  };
}

/** All ingested artifacts in the company notebook (newest first). */
export async function fetchNotebookArtifactCatalog(
  apiBase: string,
  companyId: string,
): Promise<HsmMemoryArtifact[]> {
  const r = await fetch(
    companyOsUrl(apiBase, `/api/company/companies/${companyId}/memory/artifacts?limit=80`),
  );
  const j = await readJson(r);
  if (!r.ok) throw new Error(apiErr(j, `artifacts ${r.status}`));
  const rows = Array.isArray(j.artifacts)
    ? j.artifacts
        .map(parseArtifact)
        .filter((artifact): artifact is HsmMemoryArtifact => artifact !== null)
    : [];
  return rows.sort((a, b) => b.created_at.localeCompare(a.created_at));
}

/** Hybrid retrieval for the latest operator message (chunk-level). */
export async function fetchNotebookSourcesAt(
  apiBase: string,
  companyId: string,
  query: string,
  limit = 8,
): Promise<NotebookRetrievalResponse> {
  return fetchNotebookSourcesForQuery(apiBase, companyId, query, limit);
}

export async function fetchNotebookSourcesForQuery(
  apiBase: string,
  companyId: string,
  query: string,
  limit = 8,
  fetchImpl: (url: string) => Promise<Response> = fetch,
): Promise<NotebookRetrievalResponse> {
  const q = query.trim();
  if (!q) return { query: q, sources: [] };
  const qs = new URLSearchParams({ q, limit: String(limit) });
  const r = await fetchImpl(
    companyOsUrl(
      apiBase,
      `/api/company/companies/${companyId}/memory/retrieval-debug?${qs.toString()}`,
    ),
  );
  const j = await readJson(r);
  if (!r.ok) throw new Error(apiErr(j, `retrieval ${r.status}`));
  const matches = Array.isArray(j.matches) ? j.matches : [];
  const sources: NotebookSource[] = [];
  let idx = 0;
  for (const m of matches) {
    if (!isRecordValue(m)) continue;
    const row = m;
    const id = isStringValue(row.id) ? row.id : `match-${idx}`;
    const chunks = Array.isArray(row.supporting_chunks) ? row.supporting_chunks : [];
    const first = isRecordValue(chunks[0]) ? chunks[0] : null;
    const text = isStringValue(first?.text) ? first.text : "";
    const label = isStringValue(first?.source_label)
      ? first.source_label
      : isStringValue(first?.modality)
        ? first.modality
        : null;
    const matchedVia = Array.isArray(row.matched_via)
      ? row.matched_via.filter(isStringValue)
      : undefined;
    if (!text.trim()) continue;
    idx += 1;
    sources.push({
      id,
      index: idx,
      title: label ?? `Source ${idx}`,
      excerpt: pickExcerpt(text),
      memoryId: id,
      chunkLabel: label,
      matchedVia,
    });
    if (sources.length >= limit) break;
  }
  return { query: q, sources };
}

/** Build a prompt block listing numbered sources for footnote citations. */
export function formatNotebookSourcesPromptBlock(sources: NotebookSource[]): string {
  if (sources.length === 0) return "";
  const lines = [
    "## Notebook document sources (cite with Markdown footnotes [^1], [^2], …)",
    "Use ONLY these sources for factual claims about uploaded documents. Each footnote number maps to one source below.",
    "",
  ];
  for (const s of sources) {
    lines.push(`[^${s.index}]: **${s.title}** — ${s.excerpt}`);
  }
  lines.push(
    "",
    "End factual answers with a short **Sources** footnote section when you cite document content.",
  );
  return lines.join("\n");
}

export function indexedArtifacts(artifacts: HsmMemoryArtifact[]): HsmMemoryArtifact[] {
  return artifacts.filter((a) => a.extraction_status === "indexed" && a.memory_id);
}

export function artifactStatusLabel(status: HsmMemoryArtifact["extraction_status"]): string {
  return status.replace(/_/g, " ");
}

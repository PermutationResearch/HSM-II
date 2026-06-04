/**
 * NotebookLM-style document sources for operator chat (company-scoped notebook).
 */

import { companyOsUrl } from "@/app/lib/company-api-url";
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

function artifactTitle(a: HsmMemoryArtifact): string {
  return (a.title || a.source_uri || a.storage_uri || a.id).trim();
}

function apiErr(j: Record<string, unknown>, fallback: string): string {
  const e = j.error;
  return typeof e === "string" && e.trim() ? e : fallback;
}

async function readJson(r: Response): Promise<Record<string, unknown>> {
  try {
    const j = await r.json();
    return j && typeof j === "object" && !Array.isArray(j) ? (j as Record<string, unknown>) : {};
  } catch {
    return {};
  }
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
  const rows = Array.isArray(j.artifacts) ? (j.artifacts as HsmMemoryArtifact[]) : [];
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
): Promise<NotebookRetrievalResponse> {
  const q = query.trim();
  if (!q) return { query: q, sources: [] };
  const qs = new URLSearchParams({ q, limit: String(limit) });
  const r = await fetch(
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
    if (!m || typeof m !== "object") continue;
    const row = m as Record<string, unknown>;
    const id = typeof row.id === "string" ? row.id : `match-${idx}`;
    const chunks = Array.isArray(row.supporting_chunks) ? row.supporting_chunks : [];
    const first = chunks[0] as Record<string, unknown> | undefined;
    const text = typeof first?.text === "string" ? first.text : "";
    const label =
      typeof first?.source_label === "string"
        ? first.source_label
        : typeof first?.modality === "string"
          ? first.modality
          : null;
    const matchedVia = Array.isArray(row.matched_via)
      ? row.matched_via.filter((x): x is string => typeof x === "string")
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

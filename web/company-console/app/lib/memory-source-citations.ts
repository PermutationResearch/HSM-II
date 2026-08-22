/** Parsed document / memory sources for NotebookLM-style citation chips in agent chat. */

import {
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "./json-value";

export type MemorySourceCitation = {
  id: string;
  title: string;
  excerpt: string;
  matchedVia?: string[];
  chunkLabel?: string;
};

function asRecord(v: JsonValue): JsonObject | null {
  return isRecordValue(v) ? v : null;
}

function pickExcerpt(body: string, summary?: string | null): string {
  const raw = (summary?.trim() || body.trim()).replace(/\s+/g, " ");
  if (raw.length <= 220) return raw;
  return `${raw.slice(0, 217)}…`;
}

function entryToCitation(row: JsonObject): MemorySourceCitation | null {
  const id = isStringValue(row.id) ? row.id : null;
  const title = isStringValue(row.title) ? row.title.trim() : "";
  const body = isStringValue(row.body) ? row.body : "";
  if (!id || (!title && !body)) return null;
  return {
    id,
    title: title || "Untitled source",
    excerpt: pickExcerpt(
      body,
      isStringValue(row.summary_l1)
        ? row.summary_l1
        : isStringValue(row.summary_l0)
          ? row.summary_l0
          : null,
    ),
  };
}

function parseEntriesBlock(block: JsonValue): MemorySourceCitation[] {
  const o = asRecord(block);
  if (!o) return [];
  const entries = Array.isArray(o.entries) ? o.entries : [];
  const out: MemorySourceCitation[] = [];
  for (const row of entries) {
    const c = entryToCitation(asRecord(row) ?? {});
    if (c) out.push(c);
  }
  return out;
}

function parseRetrievalMatches(block: JsonValue): MemorySourceCitation[] {
  const o = asRecord(block);
  if (!o) return [];
  const matches = Array.isArray(o.matches) ? o.matches : [];
  const out: MemorySourceCitation[] = [];
  for (const m of matches) {
    const row = asRecord(m);
    if (!row) continue;
    const id = isStringValue(row.id) ? row.id : `match-${out.length}`;
    const chunks = Array.isArray(row.supporting_chunks) ? row.supporting_chunks : [];
    const first = asRecord(chunks[0]);
    const text = isStringValue(first?.text) ? first.text : "";
    const label =
      isStringValue(first?.source_label)
        ? first.source_label
        : isStringValue(first?.modality)
          ? first.modality
          : undefined;
    const matchedVia = Array.isArray(row.matched_via)
      ? row.matched_via.filter(isStringValue)
      : undefined;
    out.push({
      id,
      title: label ?? `Memory ${id.slice(0, 8)}`,
      excerpt: pickExcerpt(text, null),
      matchedVia,
      chunkLabel: label,
    });
  }
  return out;
}

/** Parse `company_memory_search` tool output (message JSON). */
export function parseMemorySearchCitations(message: string | undefined | null): MemorySourceCitation[] {
  const raw = (message ?? "").trim();
  if (!raw) return [];
  let parsed: JsonValue;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  const root = asRecord(parsed);
  if (!root) return [];

  const fromEntries = parseEntriesBlock(root);
  if (fromEntries.length > 0) return fromEntries.slice(0, 8);

  const shared = parseEntriesBlock(root.shared);
  const mine = parseEntriesBlock(root.mine);
  if (shared.length + mine.length > 0) {
    return [...shared, ...mine].slice(0, 8);
  }

  return parseRetrievalMatches(root).slice(0, 8);
}

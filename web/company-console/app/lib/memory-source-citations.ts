/** Parsed document / memory sources for NotebookLM-style citation chips in agent chat. */

export type MemorySourceCitation = {
  id: string;
  title: string;
  excerpt: string;
  matchedVia?: string[];
  chunkLabel?: string;
};

function asRecord(v: unknown): Record<string, unknown> | null {
  return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
}

function pickExcerpt(body: string, summary?: string | null): string {
  const raw = (summary?.trim() || body.trim()).replace(/\s+/g, " ");
  if (raw.length <= 220) return raw;
  return `${raw.slice(0, 217)}…`;
}

function entryToCitation(row: Record<string, unknown>): MemorySourceCitation | null {
  const id = typeof row.id === "string" ? row.id : null;
  const title = typeof row.title === "string" ? row.title.trim() : "";
  const body = typeof row.body === "string" ? row.body : "";
  if (!id || (!title && !body)) return null;
  return {
    id,
    title: title || "Untitled source",
    excerpt: pickExcerpt(body, typeof row.summary_l1 === "string" ? row.summary_l1 : row.summary_l0 as string),
  };
}

function parseEntriesBlock(block: unknown): MemorySourceCitation[] {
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

function parseRetrievalMatches(block: unknown): MemorySourceCitation[] {
  const o = asRecord(block);
  if (!o) return [];
  const matches = Array.isArray(o.matches) ? o.matches : [];
  const out: MemorySourceCitation[] = [];
  for (const m of matches) {
    const row = asRecord(m);
    if (!row) continue;
    const id =
      typeof row.id === "string" ? row.id : `match-${out.length}-${Date.now()}`;
    const chunks = Array.isArray(row.supporting_chunks) ? row.supporting_chunks : [];
    const first = asRecord(chunks[0]);
    const text = typeof first?.text === "string" ? first.text : "";
    const label =
      typeof first?.source_label === "string"
        ? first.source_label
        : typeof first?.modality === "string"
          ? first.modality
          : undefined;
    const matchedVia = Array.isArray(row.matched_via)
      ? row.matched_via.filter((x): x is string => typeof x === "string")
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
  let parsed: unknown;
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

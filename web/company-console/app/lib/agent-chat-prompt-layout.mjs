/**
 * System prompt sections whose text changes between turns of one
 * conversation: the clock, evidence retrieved for the latest message, a
 * dispatched skill's task notes, and recent memory. Every other section is
 * fixed for a persona and company.
 */
export const PER_TURN_PROMPT_SECTIONS = Object.freeze(["date", "quality_evidence", "skill", "memory"]);

/**
 * Joins prompt sections with the per-turn ones last, each group in insertion
 * order. Provider prompt caches match on exact leading bytes, so a section
 * that changes every turn must follow the sections that do not.
 * @param {{ section: string, text: string }[]} parts
 * @returns {string}
 */
export function renderStableFirst(parts) {
  const perTurn = (part) => PER_TURN_PROMPT_SECTIONS.includes(part.section);
  return [...parts.filter((part) => !perTurn(part)), ...parts.filter(perTurn)]
    .map((part) => part.text)
    .join("\n");
}

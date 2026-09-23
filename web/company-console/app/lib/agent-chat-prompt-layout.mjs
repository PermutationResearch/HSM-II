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
  const { stable, perTurn } = splitStableAndPerTurn(parts);
  return [stable, perTurn].filter(Boolean).join("\n");
}

/**
 * @param {{ section: string, text: string }[]} parts
 * @returns {{ stable: string, perTurn: string }}
 */
export function splitStableAndPerTurn(parts) {
  const isPerTurn = (part) => PER_TURN_PROMPT_SECTIONS.includes(part.section);
  const join = (selected) => selected.map((part) => part.text).join("\n");
  return {
    stable: join(parts.filter((part) => !isPerTurn(part))),
    perTurn: join(parts.filter(isPerTurn)),
  };
}

/**
 * `HSM_AGENT_CHAT_CACHE_LAYOUT=1` keeps the system prompt and earlier
 * history byte-identical across turns: per-turn context rides on the latest
 * operator message and the compacted-history summary opens the history.
 * @param {Record<string, string | undefined>} [env]
 */
export function cacheLayoutEnabled(env = process.env) {
  return env.HSM_AGENT_CHAT_CACHE_LAYOUT === "1";
}

/**
 * Builds `[system, summary?, ...history]` with the turn context prepended to
 * the latest message. Only that message differs from the previous turn's
 * request, so everything before it is a reusable cache prefix and a
 * breakpoint on the message before the last lands on stable history.
 * @param {{
 *   system: string,
 *   summary?: string | null,
 *   history: { role: "user" | "assistant", content: string }[],
 *   turnContext?: string,
 * }} input
 * @returns {{ role: "system" | "user" | "assistant", content: string }[]}
 */
export function layoutTurnMessages({ system, summary, history, turnContext }) {
  const earlier = history.slice(0, -1);
  const latest = history.at(-1);
  const messages = [{ role: "system", content: system }];
  if (summary) messages.push({ role: "user", content: summary });
  messages.push(...earlier);
  if (latest) {
    const context = turnContext?.trim();
    messages.push(
      context
        ? { role: latest.role, content: `${context}\n\n## Latest message\n${latest.content}` }
        : latest,
    );
  }
  return messages;
}

/**
 * Number of oldest notes to fold into the compacted summary, rounded down to
 * a whole `block` so the fold boundary, and with it the summary and verbatim
 * window, only moves every `block` notes instead of on every turn.
 * @param {number} total notes in the thread
 * @param {number} keepRecent minimum notes kept verbatim
 * @param {number} block fold granularity
 */
export function alignedFoldCount(total, keepRecent, block) {
  const foldable = Math.max(0, total - keepRecent);
  return Math.floor(foldable / block) * block;
}

// Answer cleanup at the chat boundary (2026-11-13). Playbooks keep a "State" block current as the model works and
// render it on "show state" or "save state"; the funding answer printed it unasked at the end (venues read, intervals,
// freshness), which is working memory, not an answer. Unless the person asked for it, the block is removed: a fenced
// ```state block, or a "State" heading line and the lines under it up to the next heading.
const ASKED = /\b(show|save)\s+state\b|\bresume\s+from:/i;
const HEADING = /^\s*(#{1,6}\s*)?(\*\*)?State(\*\*)?:?\s*$/i, NEXT = /^\s*(#{1,6}\s|\*\*[^*]+\*\*:?\s*$)/;

export function stripStateBlock(text, question = '') {
  if (typeof text !== 'string' || ASKED.test(String(question))) return text;
  const lines = text.replace(/\n*```state\n[\s\S]*?```\n*/g, '\n\n').split('\n'), start = lines.findIndex(l => HEADING.test(l));
  if (start < 0) return lines.join('\n').replace(/\n{3,}/g, '\n\n').trimEnd();
  let end = start + 1;
  while (end < lines.length && !NEXT.test(lines[end])) end++;
  return [...lines.slice(0, start), ...lines.slice(end)].join('\n').replace(/\n{3,}/g, '\n\n').trimEnd();
}

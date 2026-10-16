// Turns a Memory.snapshot() into an `openui` program for the MemoryTree
// component, so Console or Zeron can draw the summary tree from service data
// rather than from text a model copied. Pure: no I/O, no model call.

export const MAX_TREE_LINES = 800;
const SUMMARY_BYTES = 100;

const str = value => JSON.stringify(String(value));

function cut(text, limit) {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length <= limit) return text;
  let end = limit;
  while (end > 0 && (bytes[end] & 0xc0) === 0x80) end -= 1;
  return `${new TextDecoder().decode(bytes.slice(0, end))}…`;
}

function lineSource(line) {
  const fields = [`first: ${line.first}`, `last: ${line.last}`, `level: ${line.l}`, `state: ${str(line.state)}`];
  if (Number.isInteger(line.bytes)) fields.push(`bytes: ${line.bytes}`);
  if (line.summary) fields.push(`summary: ${str(cut(line.summary, SUMMARY_BYTES))}`);
  return `{${fields.join(", ")}}`;
}

/** Returns the `openui` source, or null when there is nothing to draw yet. */
export function memoryTreeOpenUI(snapshot, { title = "Chat memory" } = {}) {
  const lines = snapshot?.view?.lines ?? [];
  if (!lines.length) return null;
  if (lines.length > MAX_TREE_LINES) {
    throw new Error(`The memory view has ${lines.length} lines; the visual draws at most ${MAX_TREE_LINES}.`);
  }
  const pending = lines.filter(line => line.state !== "built").length;
  const caption = `${snapshot.messages} messages in ${lines.length} view lines; ${pending} not summarized yet. Source: this conversation's memory store.`;
  return `root = Stack([MemoryTree(${str(title)}, ${snapshot.messages}, ${snapshot.view.bytes}, ${snapshot.view.limit}, [${lines.map(lineSource).join(", ")}], ${str(caption)})])`;
}

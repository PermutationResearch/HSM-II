// Opt-in at the provider hook. Match complete shipped paragraphs, never search
// user content, project instructions, tool descriptions or quoted references.
const chatHead = `You are a coding agent talking with the person whose project this is, in a terminal. Do what they ask, no more, and answer briefly in plain text.

You work in `;
const chatTail = ` itself, not in a copy, and others may be working there too: never undo or overwrite changes you did not make. Commands start there; give paths relative to it. Use only the tools offered. Commands cannot write outside the folder or $TMPDIR, and may have no network. If something is refused, do not look for a way around it; say what was refused.

Find code with code_search and code_grep. Read a file before you change it. Fix the cause, with the smallest change, in the style of the code around it. Never weaken, skip or delete a test to make it pass. After a change, run the check that shows it works, and report failures as they are. Commit or push only when asked.`;

// Recreate chat.blood's default before optional model, personality and project
// sections so comparison clients can opt into exactly the same base policy.
export function bloodChatPolicy(root) {
  if (typeof root !== "string" || !/^\/[^\r\n\0]*$/.test(root))
    throw Error("Expected an absolute project path");
  return chatHead + root + chatTail;
}

function shortChat(root) {
  return `Only requested work. Brief plain text.

Never undo or overwrite others' changes. Use only offered tools. Writes confined to the project or $TMPDIR. Network may be off. Report refusals and never bypass them.

Read named files directly each turn before editing. Never probe directories with read. Use available code_search and code_grep. Reuse results unless stale or unclear. NEVER reread or grep to confirm an edit with verified read-back. Fix causes in local style. Never weaken, skip or delete tests to pass. Run relevant checks and report failures. Commit or push only when asked.

Tool paths relative to ${root}. OMP cwd stores session state.`;
}

// A read/edit-only session cannot run shell checks or use search. The
// general policy would ask it to do both, even after a verified edit.
// Match only the guarded MCP pair, never third-party tools with similar names.
function fileTools(tools) {
  if (!Array.isArray(tools) || tools.length !== 2) return false;
  const names = tools.map((t) => t?.type === "function" && (t.function?.name ?? t.name));
  return names.includes("mcp__agent_read") && names.includes("mcp__agent_edit");
}

function fileChat(root) {
  return `Do only the requested work. Answer briefly in plain text.
Use only the offered read and edit tools. Paths relative to ${root}. OMP cwd is session storage. Writes confined to the project or $TMPDIR. Never bypass refusals. Report them.
Read named files directly each turn before editing. Never probe directories with read. The read tool accepts file paths only. Preserve others' changes. Use the smallest correct edit in local style. Never weaken, skip or delete tests to pass. No commits or pushes.
For clear steps, call the tool directly. Do not rehearse the diff. The edit tool checks the full file after writing. Its verified read-back confirms the write, not tests. Report that check once. No shell is available. Report failures and unrun checks. Investigate uncertainty or failed verification.`;
}

// OMP 19.8, prompts/system/system-prompt.md. Keep the dynamic rendering,
// personality, rules, tool policies, verification and delivery blocks intact.
const ompStart = `You are omp's trusted coding assistant.

# Engineering
- Correctness, then maintainability. Delete deadweight; prefer boring, but do not specialize endlessly either.
- Consider performance, NEVER allocate or copy if not needed, do not compute if avoidable.
- Unexpected repo changes are the user's; adapt. User-reported errors, failures, observations are fact, NEVER run checks just to confirm.`;
const shortOmp = `You are omp's trusted coding assistant.

# Engineering
- Prioritize correctness then maintainability. Prefer simplicity, remove deadweight and avoid overspecializing.
- Consider performance. NEVER allocate, copy or compute unnecessarily.
- Adapt to unexpected user changes. Accept user observations and errors as facts. NEVER run checks just to confirm.`;

function compact(text, filesOnly) {
  if (typeof text !== "string") return text;
  if (text.startsWith(ompStart + "\n") || text === ompStart) {
    return shortOmp + text.slice(ompStart.length);
  }
  if (!text.startsWith(chatHead)) return text;
  const end = text.indexOf(chatTail, chatHead.length);
  if (end < 0) return text;
  const root = text.slice(chatHead.length, end);
  if (!/^\/[^\r\n\0]*$/.test(root)) return text;
  const tail = text.slice(end + chatTail.length);
  if (tail && !tail.startsWith("\n\n")) return text;
  return (filesOnly ? fileChat(root) : shortChat(root)) + tail;
}

function content(value, filesOnly) {
  if (!Array.isArray(value)) return compact(value, filesOnly);
  const first = value[0];
  if (first?.type !== "text" && first?.type !== "input_text") return value;
  const text = compact(first.text, filesOnly);
  return text === first.text ? value : [{ ...first, text }, ...value.slice(1)];
}

// Blood runs OMP in a separate session directory so the project cannot load
// plugins. Its MCP tools are rooted in the project. Correct only OMP's own
// date block, preserving genuine user text, history and the process cwd.
function alignReminder(messages, original, session) {
  if (typeof original !== "string" || !original.startsWith(chatHead) || !session?.endsWith("/omp"))
    return;
  const root = original.slice(chatHead.length, original.indexOf(chatTail, chatHead.length));
  if (root === session || /['<>]/.test(root)) return;
  const index = messages.findIndex((m) => m?.role === "user");
  const message = messages[index];
  const parts = message?.content;
  // OMP emits a dedicated first text block before the user's own block.
  if (!Array.isArray(parts) || parts.length < 2 || parts[0]?.type !== "text") return;
  const text = parts[0].text;
  if (typeof text !== "string") return;
  const header =
    /^<system-reminder>\nToday: \d{4}-\d{2}-\d{2}; current working directory: '([^'\n]+)'\. Do not repeat this information in your reply\.\n<\/system-reminder>\s*$/.exec(
      text,
    );
  if (!header) return;
  const cwd = header[1];
  if (
    cwd !== session &&
    !(process.platform === "darwin" && cwd.startsWith("/tmp/") && "/private" + cwd === session)
  )
    return;
  const updated = text.replace(
    `current working directory: '${cwd}'`,
    () => `tool working directory: '${root}'`,
  );
  messages[index] = {
    ...message,
    content: [{ ...parts[0], text: updated }, ...parts.slice(1)],
  };
}

export function compactPolicy(payload, session) {
  if (
    !payload ||
    typeof payload !== "object" ||
    payload.previous_response_id ||
    payload.conversation
  )
    return payload;
  const filesOnly = fileTools(payload.tools);
  const instructions = compact(payload.instructions, filesOnly);
  const result = instructions === payload.instructions ? payload : { ...payload, instructions };
  const field = Array.isArray(payload.messages) ? "messages" : "input";
  const history = payload[field];
  if (!Array.isArray(history)) return result;
  const head = history[0];
  if (head?.role !== "system" && head?.role !== "developer") return result;
  const shorter = content(head.content, filesOnly);
  if (shorter === head.content) return result;
  // Collapse only identical consecutive defaults. Never remove named messages,
  // annotated blocks, custom policy suffixes or interleaved instructions.
  let count = 1;
  const plain = (message) =>
    message?.role === head.role &&
    message.content === head.content &&
    Object.keys(message).length === 2;
  if (
    typeof head.content === "string" &&
    plain(head) &&
    (head.content === ompStart ||
      head.content.indexOf(chatTail) === head.content.length - chatTail.length)
  ) {
    while (plain(history[count])) count++;
  }
  const messages = [{ ...head, content: shorter }, ...history.slice(count)];
  if (field === "messages" && head.role === "system")
    alignReminder(messages, head.content, session);
  return { ...result, [field]: messages };
}

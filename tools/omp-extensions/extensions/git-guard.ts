import type { ExtensionAPI, ToolCallEvent, ToolCallEventResult } from "@earendil-works/pi-coding-agent";

/**
 * Blocks git commands that destroy an unrecoverable working tree.
 *
 * This repository is ONE checkout shared by several concurrent agent sessions.
 * On 2026-08-19 a session ran `git checkout -- <path>` to undo a single 9-line
 * edit of its own; the command restored the whole file from HEAD and destroyed
 * roughly twenty insertions of another session's uncommitted work. It was not
 * recoverable — the webpack cache held no raw TypeScript and the compiled
 * bundle was minified.
 *
 * Claude Code and Codex already refuse these through
 * `.codex/hooks/trauma_guard.py` (wired as a PreToolUse hook, rule
 * `trauma-git-worktree-destroy-2026-08-19` in `.cass/traumas.jsonl`). The omp
 * harness does not read those hooks, so the harness that caused the incident
 * was the only one still unguarded. This closes that gap using the same rule.
 *
 * Deliberately NOT blocked: `git stash` (recoverable via the stash),
 * `git checkout -b`, and every read-only inspection command.
 */

/** Unrecoverable working-tree destruction. Mirrors the trauma_guard.py pattern. */
const DESTRUCTIVE = /\bgit\s+(?:checkout\s+(?:--(\s|$)|\.)|restore\b|reset\s+--hard\b|clean\s+-[A-Za-z]*f)/i;

const GUIDANCE = [
  "BLOCKED: this destroys the shared working tree, not just your own edits.",
  "",
  "This repo is one checkout shared by concurrent sessions. On 2026-08-19",
  "`git checkout -- web/company-console/app/lib/agent-chat-runtime.ts` was run to",
  "undo one 9-line edit and instead restored the file from HEAD, destroying ~20",
  "insertions of another session's uncommitted work. Not recoverable.",
  "",
  "To undo YOUR OWN change: apply the inverse edit with the edit tool.",
  "To learn whether you are the sole author FIRST: git diff --stat -- <path>",
  "If a file-level revert is genuinely unavoidable, snapshot so it stays recoverable:",
  "  git diff -- <path> > /tmp/revert-snapshot.patch   # restore with: git apply",
].join("\n");

/**
 * `command` is the only field that carries a shell string, but a bash tool
 * input shape is not guaranteed across versions — read it defensively rather
 * than asserting a type, so a shape change degrades to "allow" instead of
 * throwing inside the tool-call path.
 */
function commandOf(event: ToolCallEvent): string | null {
  if (event.toolName !== "bash") return null;
  const input = event.input as { command?: unknown } | null | undefined;
  const command = input?.command;
  return typeof command === "string" && command.trim() ? command : null;
}

export default function gitGuardExtension(pi: ExtensionAPI) {
  pi.on("tool_call", (event: ToolCallEvent): ToolCallEventResult | undefined => {
    const command = commandOf(event);
    if (!command || !DESTRUCTIVE.test(command)) return undefined;
    return { block: true, reason: GUIDANCE };
  });
}

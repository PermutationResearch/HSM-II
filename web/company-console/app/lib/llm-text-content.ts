import { asObject } from "@/app/lib/runtime-contract";
import { isStringValue } from "@/app/lib/json-value";
import { operatorFacingAgentChatFailure } from "@/app/lib/agent-chat-stream-policy.mjs";

/**
 * Normalize assistant `message.content` from OpenAI-compatible responses
 * (plain string or multimodal / provider-specific part arrays).
 */
export function normalizeChatCompletionMessageContent<T>(content: T): string {
  if (isStringValue(content)) return content;
  if (!Array.isArray(content)) return "";
  let out = "";
  for (const part of content) {
    const p = asObject(part);
    if (!p) continue;
    if (isStringValue(p.text)) out += p.text;
    else if (isStringValue(p.output_text)) out += p.output_text;
  }
  return out;
}

/**
 * Incremental text from `choices[0].delta` in OpenRouter / OpenAI-compatible SSE chunks.
 */
export function openRouterStreamDeltaToText<T>(delta: T): string {
  const d = asObject(delta);
  if (!d) return "";
  let s = normalizeChatCompletionMessageContent(d.content);
  for (const key of ["reasoning", "reasoning_content", "thinking"] as const) {
    const v = d[key];
    if (isStringValue(v) && v.length > 0) s += v;
  }
  return s;
}

/**
 * Best-effort extraction of assistant text from non-stream chat completion payloads.
 * Handles OpenRouter/OpenAI-compatible and Ollama-like response shapes.
 */
export function extractReplyFromChatCompletionPayload<T>(payload: T): string {
  const root = asObject(payload);
  if (!root) return "";

  const fromMsgObj = <T,>(msg: T): string => {
    const m = asObject(msg);
    if (!m) return "";
    let out = "";
    out += normalizeChatCompletionMessageContent(m.content);
    if (isStringValue(m.output_text)) out += m.output_text;
    // Some providers place final text in reasoning-like fields on free/local models.
    if (!out.trim()) {
      for (const key of ["reasoning", "reasoning_content", "thinking"] as const) {
        const v = m[key];
        if (isStringValue(v) && v.length > 0) out += v;
      }
    }
    return out;
  };

  const choices = Array.isArray(root.choices) ? root.choices : [];
  for (const choice of choices) {
    const c = asObject(choice);
    if (!c) continue;
    const msgText = fromMsgObj(c.message);
    if (msgText.trim()) return msgText;
    if (isStringValue(c.text) && c.text.trim()) return c.text;
  }

  const topMsgText = fromMsgObj(root.message);
  if (topMsgText.trim()) return topMsgText;
  if (isStringValue(root.response) && root.response.trim()) return root.response;
  return "";
}

/**
 * Cleanup pass for live transcript display.
 * Strips common planning/meta preambles and normalizes spacing/newlines.
 */
export function formatLiveAgentTranscriptText(text: string): string {
  let out = operatorFacingAgentChatFailure((text ?? "").replace(/\r\n?/g, "\n").trim());
  if (!out) return out;

  // Remove leaked "planning" lead-ins sometimes emitted before the real answer.
  out = out.replace(
    /^(?:(?:we|i)\s+need\s+to\s+(?:respond|answer|address|ask|say|explain|provide)\b[^.!?\n]{0,220}[.!?]\s*)+/i,
    "",
  );
  out = out.replace(/^(?:(?:thinking|analysis|plan)\s*:\s*[^\n]*\n)+/i, "");

  // Fix jammed sentence boundaries that can happen across stream chunks.
  out = out.replace(/([)\].!?])([A-Z])/g, "$1 $2");

  // Keep paragraph structure readable without huge vertical gaps.
  out = out.replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();
  return out;
}

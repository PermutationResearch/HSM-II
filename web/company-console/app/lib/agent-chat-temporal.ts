/**
 * Production operator-chat path: optional two-pass temporal reasoning (timeline extract → grounded answer),
 * inspired by LongMemEval-style CoT — lives in Company Console, not eval binaries.
 *
 * Enable with `HSM_AGENT_CHAT_TEMPORAL_TWO_PASS=1`. Optional verifier: `HSM_AGENT_CHAT_TEMPORAL_VERIFY=1`.
 */

import type { AgentChatBackend, StigNote } from "@/app/lib/agent-chat-server";
import {
  buildChatCompletionRequest,
  extractChatCompletionText,
  isOpenAiCompatibleBackend,
} from "@/app/lib/agent-chat-provider.mjs";
import { extractReplyFromChatCompletionPayload } from "@/app/lib/llm-text-content";
import { asObject } from "@/app/lib/runtime-contract";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import type { JsonObject } from "@/app/lib/json-value";

const fetch = companyOsServerFetch;

async function readTextCapped(res: Response, maxChars = 8_000): Promise<string> {
  if (!res.body) return "";
  const reader = res.body.getReader();
  const decoder = new TextDecoder();
  let out = "";
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    out += decoder.decode(value, { stream: true });
    if (out.length > maxChars) {
      await reader.cancel().catch(() => undefined);
      return out.slice(0, maxChars);
    }
  }
  out += decoder.decode();
  return out.slice(0, maxChars);
}

export function temporalTwoPassEnabled(): boolean {
  return process.env.HSM_AGENT_CHAT_TEMPORAL_TWO_PASS === "1";
}

export function temporalVerifyEnabled(): boolean {
  return process.env.HSM_AGENT_CHAT_TEMPORAL_VERIFY === "1";
}

/** Heuristic: ordering / calendar questions that benefit from an explicit timeline pass. */
export function looksLikeTemporalQuestion(text: string): boolean {
  const lower = text.toLowerCase();
  const hints = [
    "when ",
    "what date",
    "what day",
    "which month",
    "what year",
    "before ",
    "after ",
    "first time",
    "last time",
    "how long ago",
    "which year",
    "what month",
    "timeline",
    "chronolog",
    "order of events",
    "earlier",
    "later",
    "most recent",
    "earliest",
    "sequence",
  ];
  if (hints.some((h) => lower.includes(h))) return true;
  const months = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    " jan ",
    " feb ",
    " mar ",
    " apr ",
    " jun ",
    " jul ",
    " aug ",
    " sep ",
    " oct ",
    " nov ",
    " dec ",
  ];
  if (months.some((m) => lower.includes(m.trim()))) return true;
  if (/\b(monday|tuesday|wednesday|thursday|friday|saturday|sunday)\b/.test(lower)) return true;
  return /\b(19|20)\d{2}\b/.test(text);
}

export function buildTimelineCorpus(notes: StigNote[], compactionSummary: string | null): string {
  const lines: string[] = [];
  if (compactionSummary?.trim()) {
    lines.push("## Earlier thread (compacted)\n" + compactionSummary.trim());
  }
  for (const n of notes.filter((x) => x.text?.trim())) {
    const role = n.actor === "operator" ? "OPERATOR" : n.actor.toUpperCase();
    const ts = n.at ? n.at.slice(0, 19).replace("T", " ") : "unknown-time";
    lines.push(`[${ts}] ${role}: ${n.text.replace(/\n+/g, " ").trim()}`);
  }
  return lines.join("\n");
}

async function chatCompletionNonStream(params: {
  backend: AgentChatBackend;
  messages: Array<{ role: "system" | "user" | "assistant"; content: string }>;
  maxTokens: number;
  temperature: number;
  onResponse?: (payload: JsonObject) => void;
  signal?: AbortSignal;
}): Promise<string> {
  const { backend, messages, maxTokens, temperature, onResponse, signal } = params;
  const req = buildChatCompletionRequest({ backend, messages, maxTokens, temperature, stream: false });
  const res = await fetch(req.url, {
    method: "POST",
    headers: req.headers,
    body: req.body,
    signal,
  });
  if (!res.ok) {
    const errText = (await readTextCapped(res)) || res.statusText;
    throw new Error(`LLM ${res.status}: ${errText}`);
  }
  const dataRaw = await res.json().catch(() => ({}));
  const dataObj = asObject(dataRaw);
  if (dataObj) onResponse?.(dataObj);
  const text = isOpenAiCompatibleBackend(backend)
    ? extractChatCompletionText(dataObj)
    : extractReplyFromChatCompletionPayload(dataObj);
  return text ?? "";
}

/** Pass 1: structured dated event list from thread material. */
export async function extractTimelineFromCorpus(
  backend: AgentChatBackend,
  corpus: string,
  onResponse?: (payload: JsonObject) => void,
  signal?: AbortSignal,
): Promise<string> {
  const system =
    "You extract chronological factual events from an operator/agent thread. Output plain text only: one event per line, oldest first. " +
    "Each line format: [time_or_session_hint] brief_event — cite whether the fact came from OPERATOR or AGENT. " +
    "Use explicit dates/times from the thread when present; otherwise use session order (earlier lines in the transcript first). " +
    "Do not answer the operator's question — only list events.";
  const user = `Thread material:\n\n${corpus.slice(0, 14_000)}`;
  return (
    (
      await chatCompletionNonStream({
        backend,
        messages: [
          { role: "system", content: system },
          { role: "user", content: user },
        ],
        maxTokens: 1024,
        temperature: 0.1,
        onResponse,
        signal,
      })
    ).trim() || ""
  );
}

/** Appended to the task system prompt for pass-2 only (streaming answer). */
export const TEMPORAL_PASS2_SYSTEM_SUFFIX =
  "\n\n## Temporal answering mode\nYou are given an extracted timeline plus the operator question. " +
  "Ground your answer ONLY in that timeline and the quoted thread material in the user message. " +
  "If the timeline does not support a definitive answer, say you cannot determine from the thread.";

export function buildTemporalPassTwoUserMessage(timeline: string, operatorQuestion: string): string {
  return (
    `Extracted timeline (use as primary evidence):\n---\n${timeline.slice(0, 8000)}\n---\n\n` +
    `Operator question:\n${operatorQuestion.trim()}`
  );
}

export async function verifyTemporalGrounding(params: {
  backend: AgentChatBackend;
  question: string;
  reply: string;
  evidence: string;
  onResponse?: (payload: JsonObject) => void;
  signal?: AbortSignal;
}): Promise<boolean> {
  const { backend, question, reply, evidence, onResponse, signal } = params;
  const prompt =
    `You are a strict verifier.\nQuestion: ${question}\nCandidate reply:\n${reply}\n\nEvidence (thread excerpt):\n${evidence.slice(0, 8000)}\n\n` +
    `Respond with exactly one token: SUPPORTED or UNSUPPORTED.\n` +
    `SUPPORTED only if the reply is directly supported by explicit evidence. No other text.`;
  const out = await chatCompletionNonStream({
    backend,
    messages: [{ role: "user", content: prompt }],
    maxTokens: 16,
    temperature: 0,
    onResponse,
    signal,
  });
  return out.toUpperCase().trim().replace(/^[^A-Z]+/, "").startsWith("SUPPORTED");
}

/** Minimum corpus size (chars) before running the extra timeline pass. */
export function temporalCorpusBigEnough(corpus: string): boolean {
  const min = Math.max(
    120,
    Number.parseInt(process.env.HSM_AGENT_CHAT_TEMPORAL_MIN_CORPUS_CHARS ?? "280", 10) || 280,
  );
  return corpus.trim().length >= min;
}

/**
 * Non-streaming API route: same two-pass + optional verify as the NDJSON stream path, without token streaming.
 * Returns `null` to mean “use the default single completion”.
 */
export async function tryTemporalTwoPassReplyNonStreaming(params: {
  backend: AgentChatBackend;
  enrichedSystem: string;
  corpus: string;
  lastOperatorText: string;
  maxTokens: number;
  temperature: number;
  onResponse?: (payload: JsonObject) => void;
}): Promise<string | null> {
  const { backend, enrichedSystem, corpus, lastOperatorText, maxTokens, temperature, onResponse } = params;
  const timeline = await extractTimelineFromCorpus(backend, corpus, onResponse);
  if (!timeline.trim()) {
    return null;
  }
  const pass2System = `${enrichedSystem}${TEMPORAL_PASS2_SYSTEM_SUFFIX}`;
  const pass2User = buildTemporalPassTwoUserMessage(timeline, lastOperatorText);
  let reply = await chatCompletionNonStream({
    backend,
    messages: [
      { role: "system", content: pass2System },
      { role: "user", content: pass2User },
    ],
    maxTokens,
    temperature,
    onResponse,
  });
  reply = reply.trim();
  if (!reply) {
    return null;
  }
  if (temporalVerifyEnabled()) {
    const supported = await verifyTemporalGrounding({
      backend,
      question: lastOperatorText,
      reply,
      evidence: corpus,
      onResponse,
    }).catch(() => true);
    if (!supported) {
      reply =
        "The thread doesn’t contain enough clear, dated evidence to answer that confidently.";
    }
  }
  return reply;
}

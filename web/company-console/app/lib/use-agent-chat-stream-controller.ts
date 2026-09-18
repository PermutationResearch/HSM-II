"use client";

import { useCallback } from "react";

import {
  createAgentChatClientStreamState,
  reduceAgentChatNdjsonChunk,
  type AgentChatClientStreamEffect,
  type AgentChatReplyState,
} from "@/app/lib/agent-chat-client-stream";

export type AgentChatClientStreamResult = {
  reply: AgentChatReplyState;
  hadStreamedText: boolean;
  /** True when `signal` fired before the server closed the stream; `reply` is then partial. */
  aborted: boolean;
};

export type AgentChatClientEffectConsumer = (effect: AgentChatClientStreamEffect) => void;

/**
 * Drain one AgentChat NDJSON body into effects. An aborted `signal` cancels the reader and
 * returns the partial state instead of throwing, so the caller can settle the transcript.
 */
export async function readAgentChatStream(
  body: ReadableStream<Uint8Array>,
  consumeEffect: AgentChatClientEffectConsumer,
  signal?: AbortSignal,
): Promise<AgentChatClientStreamResult> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let state = createAgentChatClientStreamState();
  const cancelReader = () => {
    void reader.cancel().catch(() => {});
  };
  if (signal?.aborted) cancelReader();
  else signal?.addEventListener("abort", cancelReader, { once: true });
  try {
    for (;;) {
      let chunk: ReadableStreamReadResult<Uint8Array>;
      try {
        chunk = await reader.read();
      } catch (error) {
        // A fetch aborted mid-body rejects the pending read; that is the stop path, not a failure.
        if (signal?.aborted) break;
        throw error;
      }
      if (chunk.done) break;
      const reduced = reduceAgentChatNdjsonChunk(state, decoder.decode(chunk.value, { stream: true }));
      state = reduced.state;
      for (const effect of reduced.effects) consumeEffect(effect);
      if (signal?.aborted) break;
    }
  } finally {
    signal?.removeEventListener("abort", cancelReader);
  }
  return {
    reply: state.reply,
    hadStreamedText: state.hadStreamedText,
    aborted: signal?.aborted === true,
  };
}

/** Owns browser stream-reader and NDJSON decoder lifecycle for one AgentChat turn. */
export function useAgentChatStreamController() {
  return useCallback(readAgentChatStream, []);
}

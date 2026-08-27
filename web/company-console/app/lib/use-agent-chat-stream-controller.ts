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
};

export type AgentChatClientEffectConsumer = (effect: AgentChatClientStreamEffect) => void;

/** Owns browser stream-reader and NDJSON decoder lifecycle for one AgentChat turn. */
export function useAgentChatStreamController() {
  return useCallback(async (
    body: ReadableStream<Uint8Array>,
    consumeEffect: AgentChatClientEffectConsumer,
  ): Promise<AgentChatClientStreamResult> => {
    const reader = body.getReader();
    const decoder = new TextDecoder();
    let state = createAgentChatClientStreamState();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      const reduced = reduceAgentChatNdjsonChunk(state, decoder.decode(value, { stream: true }));
      state = reduced.state;
      for (const effect of reduced.effects) consumeEffect(effect);
    }
    return { reply: state.reply, hadStreamedText: state.hadStreamedText };
  }, []);
}

import {
  buildSystemPrompt,
  compactNotesForLlm,
  isThinHarnessModel,
  persistConversationMessage,
  recallRelevantArchivedNotes,
  saveCompactionToMemory,
  type AgentChatBackend,
  UPSTREAM,
} from "@/app/lib/agent-chat-server";
import { createStructuredLogger } from "@/app/lib/structured-logger";

const log = createStructuredLogger("agent-chat-stream-conversation");
import { renderAgentChatCapabilityContract } from "@/app/lib/agent-chat-prompt-policy.mjs";
import {
  buildTemporalPassTwoUserMessage,
  buildTimelineCorpus,
  extractTimelineFromCorpus,
  looksLikeTemporalQuestion,
  temporalCorpusBigEnough,
  temporalTwoPassEnabled,
  temporalVerifyEnabled,
  TEMPORAL_PASS2_SYSTEM_SUFFIX,
  verifyTemporalGrounding,
} from "@/app/lib/agent-chat-temporal";
import {
  emitNotebookContextForTurn,
  emitReferenceAtlasContextForTurn,
  fetchJsonOrNull,
  logBestEffortFailure,
  postStigmergicNoteWithRetry,
} from "@/app/lib/agent-chat-stream-context";
import { streamAgentChat } from "@/app/lib/agent-chat-stream-llm";
import { repairOperatorMetaReply } from "@/app/lib/agent-chat-stream-router";
import type { NdjsonLineWriter } from "@/app/lib/agent-chat-stream-runtime";
import type { AgentChatNote } from "@/app/lib/agent-chat-stream-types";

export async function handleConversationalTurn(params: {
  write: NdjsonLineWriter;
  companyId?: string;
  taskId: string;
  persona: string;
  detectedSkill: string | null;
  notes: AgentChatNote[];
  lastOperatorText: string;
  agentRegistryId?: string;
  chatBackend: AgentChatBackend | null;
  promptPolicyOptions: { workMode?: string; operatorText?: string; precomputedRouting?: Array<{ agent: { id: string; name: string; title: string | null; role: string | null; skills: string[]; domainStrengths: string[]; briefingPreview: string; driKeys: string[] }; score: number; matchedKeywords: string[] }> };
}): Promise<void> {
  const {
    write,
    companyId,
    taskId,
    persona,
    detectedSkill,
    notes,
    lastOperatorText,
    agentRegistryId,
    chatBackend,
  } = params;
  if (!chatBackend) {
    await write({
      type: "error",
      message: "Company OS runtime chat is unavailable; retry after the authenticated API is healthy.",
    });
    return;
  }

  await write({ type: "phase", phase: `${chatBackend.label}_llm`, chat_backend: chatBackend.label });
  const thin = isThinHarnessModel(chatBackend.model);
  if (thin) {
    await write({ type: "phase", phase: "thin_harness", model: chatBackend.model });
  }
  const system = await Promise.race([
    buildSystemPrompt(persona, companyId, detectedSkill, taskId, "operator_chat", thin, undefined, {
      task: lastOperatorText,
      harness: chatBackend.hostModelBinding?.provider ?? chatBackend.provider,
    }),
    new Promise<string>((resolve) =>
      setTimeout(
        () =>
          resolve(
            `You are ${persona}, a Company OS agent. Be concise and in-character.\n\n${renderAgentChatCapabilityContract()}`,
          ),
        7000,
      ),
    ),
  ]);
  let enrichedSystem = system;
  if (companyId) {
    const [taskCtxData, threadData] = await Promise.all([
      fetchJsonOrNull(`${UPSTREAM}/api/company/tasks/${taskId}/llm-context`, "task llm-context fetch"),
      agentRegistryId
        ? fetchJsonOrNull(
            `${UPSTREAM}/api/company/companies/${companyId}/agents/${agentRegistryId}/operator-thread`,
            "operator thread fetch",
          )
        : Promise.resolve(null),
    ]);
    // SAFETY: these two objects come from their endpoint-owned JSON response contracts; only optional text fields are read.
    const addon = (taskCtxData as { combined_system_addon?: string } | null)?.combined_system_addon ?? "";
    // SAFETY: the operator-thread endpoint returns an object with an optional compact_digest string.
    const compactDigest = (threadData as { compact_digest?: string } | null)?.compact_digest ?? "";
    // Thin mode: dramatically tighten enrichment caps so the model has headroom
    const addonCap   = thin ? 600  : 2800;
    const digestCap  = thin ? 400  : 1800;
    const compact = [
      compactDigest ? `## Operator Thread Digest\n${compactDigest.slice(0, digestCap)}` : "",
      addon ? `## Task LLM Context (Compacted)\n${addon.slice(0, addonCap)}` : "",
    ]
      .filter(Boolean)
      .join("\n\n");
    if (compact) {
      enrichedSystem = `${system}\n\n${compact}`;
    }
  }
  if (chatBackend.provider === "ollama") {
    enrichedSystem = `${enrichedSystem}\n\n## Local model (Ollama)\nYou are a Company OS operator agent with tool-backed worker execution. Never claim you cannot write code, run commands, or manage the company.`;
  } else if (chatBackend.provider === "sglang") {
    const mode = process.env.HSM_NEMOTRON_DECODING_MODE ?? "linear_spec_lora";
    enrichedSystem = `${enrichedSystem}\n\n## Nemotron SGLang\nOpenAI-compatible local SGLang backend. Decoding policy: ${mode}.`;
  }

  const { block: notebookContextBlock } = await emitNotebookContextForTurn(
    write,
    companyId,
    lastOperatorText,
  );
  const { block: referenceAtlasContextBlock } = await emitReferenceAtlasContextForTurn(
    write,
    companyId,
    lastOperatorText,
  );
  if (notebookContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${notebookContextBlock}`;
  }
  if (referenceAtlasContextBlock) {
    enrichedSystem = `${enrichedSystem}\n\n${referenceAtlasContextBlock}`;
  }

  // Compact the note history if it has grown large — keeps LLM cost/latency
  // bounded and avoids context-window overflows on long operator threads.
  const compaction = compactNotesForLlm(notes);
  if (compaction.compacted) {
    await write({
      type: "phase",
      phase: "context_compaction",
      notes_compacted: compaction.compactedCount,
      // Verbatim turns sent to the LLM (matches `compactNotesForLlm` slice, not raw `notes.length`).
      notes_kept: compaction.messageHistory.length,
    });
    // Fold the prose summary into the system prompt so the model has the full
    // thread narrative without it counting against the message-turn budget.
    // Thin mode: cap to 600 chars so a small free model isn't overwhelmed.
    const summaryToInject = thin
      ? (compaction.compactionSummary ?? "").slice(0, 600)
      : (compaction.compactionSummary ?? "");
    enrichedSystem = `${enrichedSystem}\n\n${summaryToInject}`;

    // LCM recall: inject full text of archived notes that match the operator's
    // latest message (by explicit index references or keyword overlap).
    if (!thin && compaction.archivedNotes.length > 0) {
      const recalled = recallRelevantArchivedNotes(lastOperatorText, compaction.archivedNotes);
      if (recalled) {
        enrichedSystem = `${enrichedSystem}\n\n${recalled}`;
        await write({
          type: "phase",
          phase: "lcm_recall",
          notes_recalled: (recalled.match(/^\[#\d+/gm) ?? []).length,
        });
      }
    }

    // Persist to supermemory so the history is searchable later.
    if (companyId && compaction.compactionSummary) {
      saveCompactionToMemory(companyId, taskId, persona, compaction.compactionSummary).catch((error) => {
        const detail = error instanceof Error ? error.message : String(error);
        log.warn("compaction_memory_save_failed", { detail });
      });
    }
  }

  const messages = compaction.messageHistory;

  if (messages.length === 0 || messages[messages.length - 1].role !== "user") {
    await write({ type: "error", message: "No operator message to respond to" });
    return;
  }

  let temporalTwoPassUsed = false;
  let reply: string;
  try {
    const corpus = buildTimelineCorpus(notes, compaction.compactionSummary);
    const tryTemporal =
      temporalTwoPassEnabled() &&
      !thin &&
      !detectedSkill &&
      looksLikeTemporalQuestion(lastOperatorText) &&
      temporalCorpusBigEnough(corpus);

    if (tryTemporal) {
      await write({
        type: "phase",
        phase: "temporal_two_pass",
        step: "timeline_extract",
        corpus_chars: corpus.length,
      });
      let timeline = "";
      try {
        timeline = await extractTimelineFromCorpus(chatBackend, corpus);
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e);
        await write({
          type: "phase",
          phase: "temporal_two_pass",
          step: "timeline_extract_failed",
          message: msg,
        });
      }
      if (timeline.trim().length > 0) {
        await write({ type: "phase", phase: "temporal_two_pass", step: "answer_stream" });
        const pass2System = `${enrichedSystem}${TEMPORAL_PASS2_SYSTEM_SUFFIX}`;
        const pass2User = buildTemporalPassTwoUserMessage(timeline, lastOperatorText);
        reply = await streamAgentChat({
          backend: chatBackend,
          messages: [
            { role: "system", content: pass2System },
            { role: "user", content: pass2User },
          ],
          maxTokens: detectedSkill ? 1024 : 768,
          temperature: detectedSkill ? 0.35 : 0.55,
          write,
        });
        if (temporalVerifyEnabled()) {
          const supported = await verifyTemporalGrounding({
            backend: chatBackend,
            question: lastOperatorText,
            reply,
            evidence: corpus,
          }).catch((error) => {
            logBestEffortFailure("temporal grounding verification fallback", error instanceof Error ? error : String(error));
            return true;
          });
          if (!supported) {
            reply =
              "The thread doesn’t contain enough clear, dated evidence to answer that confidently.";
          }
        }
        temporalTwoPassUsed = true;
      } else {
        reply = await streamAgentChat({
          backend: chatBackend,
          messages: [{ role: "system", content: enrichedSystem }, ...messages],
          maxTokens: detectedSkill ? 1024 : 768,
          temperature: detectedSkill ? 0.4 : 0.7,
          write,
        });
      }
    } else {
      reply = await streamAgentChat({
        backend: chatBackend,
        messages: [{ role: "system", content: enrichedSystem }, ...messages],
        maxTokens: detectedSkill ? 1024 : 768,
        temperature: detectedSkill ? 0.4 : 0.7,
        write,
      });
    }
  } catch (e) {
    const msg = e instanceof Error ? e.message : String(e);
    await write({ type: "error", message: msg });
    return;
  }

  reply = repairOperatorMetaReply(lastOperatorText, reply.trim());
  if (!reply) {
    await write({ type: "error", message: "Empty response from LLM" });
    return;
  }

  const noteObj = await postStigmergicNoteWithRetry({ taskId, actor: persona, text: reply });

  // Persist conversation transcript for mid-conversation context reconstruction
  if (companyId) {
    persistConversationMessage({
      companyId,
      persona,
      taskId,
      role: "operator",
      content: lastOperatorText,
    }).catch(() => {});
    persistConversationMessage({
      companyId,
      persona,
      taskId,
      role: "assistant",
      content: reply,
      metadata: { execution_mode: temporalTwoPassUsed ? "temporal_two_pass" : "conversational_llm" },
    }).catch(() => {});
  }

  await write({
    type: "done",
    ok: true,
    outcome: "final_answer",
    reply,
    at: new Date().toISOString(),
    skill: detectedSkill ?? undefined,
    context_notes: noteObj?.context_notes,
    // Meta-harness / evaluate_turn.py treat `finalized` as complete operator turn.
    // Conversational path previously omitted this flag → false finalize_rate despite a valid reply.
    finalized: true,
    execution_mode: temporalTwoPassUsed ? "conversational_llm_temporal_two_pass" : "conversational_llm",
    temporal_two_pass: temporalTwoPassUsed,
  });
}

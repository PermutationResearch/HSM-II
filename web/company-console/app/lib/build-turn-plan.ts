import { readAgentChatBackend } from "@/app/lib/agent-chat-server";
import {
  looksLikeActionableWorkTurn,
  looksLikeCapabilityQuestion,
  looksLikeCodingToolIntent,
  looksLikeExecutionIntent,
  looksLikeOperatorCollaborativePlanning,
  looksLikeOperatorMetaQuestion,
  looksPurelyConversationalChitChat,
  looksLikeQuickToolIntent,
  looksLikeRepoInfoQuestion,
  looksLikeTechnicalQuestion,
} from "@/app/lib/agent-chat-server";
import { resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import { canonicalRunPreferred } from "@/app/lib/canonical-worker-dispatch";
import {
  planOperatorTurn,
  type TurnPlanV1,
  type TurnSignals,
} from "@/app/lib/turn-plan";
import {
  artifactSchemaForMode,
  cheapGraderForMode,
  contextBudgetForMode,
  repeatedSuccessPromotionGate,
  resolveWorkMode,
} from "@/app/lib/work-mode-policy.mjs";

export function buildTurnSignals(text: string): TurnSignals {
  const quickTool = looksLikeQuickToolIntent(text);
  const execution = looksLikeExecutionIntent(text) || looksLikeCodingToolIntent(text);
  const actionable = looksLikeActionableWorkTurn(text);
  const repoOrTech =
    looksLikeRepoInfoQuestion(text) ||
    looksLikeTechnicalQuestion(text) ||
    looksLikeOperatorMetaQuestion(text) ||
    looksLikeOperatorCollaborativePlanning(text);
  const chitchat = looksPurelyConversationalChitChat(text);
  const capabilityOnly =
    looksLikeCapabilityQuestion(text) && !repoOrTech && !execution && !actionable;
  return {
    chitchat,
    capabilityOnly,
    execution,
    quickTool,
    actionable,
    repoOrTech,
    coding: looksLikeCodingToolIntent(text),
  };
}

export function buildOperatorTurnPlan(params: {
  lastOperatorText: string;
  hasChatBackend: boolean;
  forceWorkerDispatch?: boolean;
  skillSlug?: string;
  runId?: string | null;
  intelSources?: string[];
}): TurnPlanV1 {
  const backend = readAgentChatBackend();
  const skillSlug = params.skillSlug ?? "repo-intel";
  const text = params.lastOperatorText;
  const signals = buildTurnSignals(text);
  const workMode = resolveWorkMode(text, signals, skillSlug);
  const onWorker = signals.execution || signals.actionable || signals.repoOrTech || !signals.chitchat;
  const workerBackend =
    onWorker || params.forceWorkerDispatch
      ? resolveConsoleWorkerBackend(skillSlug, text)
      : null;

  return planOperatorTurn({
    signals,
    hasChatBackend: params.hasChatBackend,
    forceWorkerDispatch: params.forceWorkerDispatch,
    provider: backend?.provider ?? "none",
    model: backend?.model ?? "unknown",
    workerBackend,
    workMode,
    contextBudget: contextBudgetForMode(workMode),
    artifactSchema: artifactSchemaForMode(workMode),
    cheapGrader: cheapGraderForMode(workMode),
    promotionGate: repeatedSuccessPromotionGate({
      mode: workMode,
      successCount: 0,
      cheapGradePass: false,
    }),
    runId: params.runId,
    intelSources: params.intelSources,
    harnessCanonicalPreferred: canonicalRunPreferred(),
  });
}

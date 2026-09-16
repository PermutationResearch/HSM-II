import {
  looksLikeActionableWorkTurn,
  looksLikeCapabilityQuestion,
  looksLikeCodingToolIntent,
  looksLikeExecutionIntent,
  looksLikeOperatorCollaborativePlanning,
  looksLikeOperatorMetaQuestion,
  looksLikePureAnswerRequest,
  looksPurelyConversationalChitChat,
  looksLikeQuickToolIntent,
  looksLikeRepoInfoQuestion,
  looksLikeTechnicalQuestion,
} from "@/app/lib/agent-chat-server";
import { resolveConsoleWorkerBackend } from "@/app/lib/agent-chat-integrations";
import { canonicalRunPreferred } from "@/app/lib/canonical-worker-dispatch";
import { isReceiptOnlyNoToolReport } from "@/app/lib/receipt-only-routing.mjs";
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
import { looksLikeCompanyEmailOperationalIntent } from "@/app/lib/company-email-turn-policy.mjs";

export function buildTurnSignals(text: string): TurnSignals {
  const receiptOnlyNoTool = isReceiptOnlyNoToolReport(text);
  const pureAnswer = receiptOnlyNoTool || looksLikePureAnswerRequest(text);
  const quickTool = !receiptOnlyNoTool && looksLikeQuickToolIntent(text);
  const execution = !pureAnswer && (looksLikeExecutionIntent(text) || looksLikeCodingToolIntent(text));
  const actionable =
    !pureAnswer &&
    (looksLikeActionableWorkTurn(text) || looksLikeCompanyEmailOperationalIntent(text));
  const repoOrTech =
    !pureAnswer &&
    (looksLikeRepoInfoQuestion(text) ||
      looksLikeTechnicalQuestion(text) ||
      looksLikeOperatorMetaQuestion(text) ||
      looksLikeOperatorCollaborativePlanning(text));
  const chitchat = pureAnswer || looksPurelyConversationalChitChat(text);
  const capabilityOnly =
    looksLikeCapabilityQuestion(text) && !repoOrTech && !execution && !actionable;
  return {
    chitchat,
    capabilityOnly,
    execution,
    quickTool,
    actionable,
    repoOrTech,
    coding: !pureAnswer && looksLikeCodingToolIntent(text),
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
    provider: "company_os",
    model: "runtime_session",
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

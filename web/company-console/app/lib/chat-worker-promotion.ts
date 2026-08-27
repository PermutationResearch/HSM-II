import {
  looksLikeActionableWorkTurn,
  looksLikeCodingToolIntent,
  looksLikeExecutionIntent,
  looksLikeRepoInfoQuestion,
  looksLikeTechnicalQuestion,
} from "@/app/lib/agent-chat-server";
import type { TurnLane, TurnPlanV1 } from "@/app/lib/turn-plan";
import { isReceiptOnlyNoToolReport } from "@/app/lib/receipt-only-routing.mjs";

/** One-way promotion: chat → worker within the same turn (never demote). */
export function shouldPromoteChatToWorker(plan: TurnPlanV1, operatorText: string): TurnLane | null {
  if (plan.lane !== "chat") return null;
  if (process.env.HSM_DISABLE_CHAT_WORKER_PROMOTION === "1") return null;
  const t = operatorText.trim();
  if (!t) return null;
  if (isReceiptOnlyNoToolReport(t)) return null;
  if (looksLikeExecutionIntent(t) || looksLikeCodingToolIntent(t)) return "worker_full";
  if (
    looksLikeRepoInfoQuestion(t) ||
    looksLikeTechnicalQuestion(t) ||
    looksLikeActionableWorkTurn(t)
  ) {
    return "worker_lite";
  }
  return null;
}

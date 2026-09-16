/**
 * Canonical worker entry. Company execution goes directly to Rust
 * `execute-worker`, whose supported backends enter `RuntimeSession`.
 *
 * The extracted HTTP harness remains protocol/eval tooling; routing Company
 * turns through it would add a second inferred completion lifecycle around the
 * authoritative runtime turn.
 */
import type { ExtractedHarnessTurnResult } from "@/app/lib/agent-chat-company-harness";
import type { TurnPlanV1 } from "@/app/lib/turn-plan";
import { withFallback } from "@/app/lib/turn-plan";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import type { JsonValue } from "@/app/lib/json-value";

type RunTurnPlanMeta = { [key: string]: JsonValue | undefined };

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/$/, "");

export type CanonicalWorkerStart = {
  plan: TurnPlanV1;
  harness?: ExtractedHarnessTurnResult;
  /** true when /run accepted and finished (success or harness-reported failure). */
  harnessCompleted: boolean;
  /** Internal fallback: execute-worker POST succeeded. */
  directExecuteStarted: boolean;
  error?: string;
  errorCode?: "executor_unavailable" | "harness_failed" | "execute_failed";
};

export async function executorReachable(signal?: AbortSignal): Promise<boolean> {
  try {
    const res = await companyOsServerFetch(`${UPSTREAM}/api/company/health`, {
      signal: AbortSignal.any([AbortSignal.timeout(2500), ...(signal ? [signal] : [])]),
    });
    return res.ok;
  } catch {
    return false;
  }
}

export function canonicalRunPreferred(): boolean {
  return false;
}

/**
 * Preserve the existing dispatch result shape while selecting the one runtime
 * path. The caller performs the direct `execute-worker` request.
 */
export async function runCanonicalWorker(params: {
  plan: TurnPlanV1;
  taskId: string;
  companyId: string;
  prompt: string;
  skillSlug: string;
  runId?: string | null;
  workerLane?: "worker_lite" | "worker_full";
  maxWaitMs: number;
  signal?: AbortSignal;
}): Promise<CanonicalWorkerStart> {
  let plan = params.plan;
  const backend = plan.worker_backend ?? "rlm_repl";

  if (plan.lane === "chat" || !backend) {
    return { plan, harnessCompleted: false, directExecuteStarted: false };
  }

  const execOk = await executorReachable(params.signal);
  if (!execOk && backend === "rlm_repl") {
    return {
      plan,
      harnessCompleted: false,
      directExecuteStarted: false,
      error:
        "Company OS runtime unavailable. Start the canonical stack with scripts/company-os-up.sh.",
      errorCode: "executor_unavailable",
    };
  }

  plan = withFallback(plan, "canonical_run_disabled");
  return { plan, harnessCompleted: false, directExecuteStarted: false };
}

export async function patchRunTurnPlan(
  companyId: string,
  runId: string,
  plan: TurnPlanV1,
  extraMeta?: RunTurnPlanMeta,
): Promise<void> {
  await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`,
    {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        meta: {
          turn_plan: plan,
          ...extraMeta,
        },
      }),
    },
  ).catch(() => undefined);
}

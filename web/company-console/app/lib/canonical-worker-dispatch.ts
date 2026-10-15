/**
 * Canonical worker entry. Company execution goes directly to Rust
 * `execute-worker`, whose supported backends enter `RuntimeSession`.
 *
 * The extracted HTTP harness's `company` driver is retired: routing Company
 * turns through it added a second inferred completion lifecycle around the
 * authoritative runtime turn.
 */
import type { TurnPlanV1 } from "@/app/lib/turn-plan";
import { withFallback } from "@/app/lib/turn-plan";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { parseExecutionRegistry, type ExecutionBackendRow } from "@/app/lib/execution-controller-client";
import type { JsonValue } from "@/app/lib/json-value";

type RunTurnPlanMeta = { [key: string]: JsonValue | undefined };

const UPSTREAM = (process.env.HSM_CONSOLE_URL ?? "http://127.0.0.1:3847").replace(/\/$/, "");

export type CanonicalWorkerStart = {
  plan: TurnPlanV1;
  error?: string;
  errorCode?: "executor_unavailable";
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

/** The runtime's backend registry, or `[]` when it cannot be read. */
export async function fetchExecutionRegistry(signal?: AbortSignal): Promise<ExecutionBackendRow[]> {
  try {
    const res = await companyOsServerFetch(`${UPSTREAM}/api/company/execution/registry`, {
      signal: AbortSignal.any([AbortSignal.timeout(2500), ...(signal ? [signal] : [])]),
    });
    if (!res.ok) return [];
    return parseExecutionRegistry(await res.json());
  } catch {
    return [];
  }
}

/**
 * Select the one runtime path. The caller performs the direct `execute-worker`
 * request.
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
    return { plan };
  }

  const execOk = await executorReachable(params.signal);
  if (!execOk && backend === "rlm_repl") {
    return {
      plan,
      error:
        "Company OS runtime unavailable. Start the canonical stack with scripts/company-os-up.sh.",
      errorCode: "executor_unavailable",
    };
  }

  plan = withFallback(plan, "canonical_run_disabled");
  return { plan };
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

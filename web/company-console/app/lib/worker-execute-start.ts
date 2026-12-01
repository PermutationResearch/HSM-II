/**
 * Starting a Company OS worker for a chat turn's run.
 *
 * The Console creates the agent run before it asks Company OS to execute the
 * task, and `execute-worker` never learns that run's id. So when the start is
 * refused, only the Console can close the run. Left `running`, it makes every
 * later admission for the task refuse with `running_execution`.
 */

import { persistAgentRunFinalization, type CompanyOsWriteResult } from "@/app/lib/agent-run-finalization";

type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

const SUMMARY_DETAIL_CHARS = 500;

export type WorkerExecuteStart =
  | { ok: true; response: Response }
  | {
      ok: false;
      error: string;
      httpStatus: number;
      /** Whether the run was closed; a failed close is reported, not assumed. */
      runSettled: CompanyOsWriteResult;
    };

async function readDetail(response: Response): Promise<string> {
  try {
    return (await response.text()).slice(0, 8_000);
  } catch {
    return "";
  }
}

/** POST execute-worker; on refusal, settle the turn's run as `error` with the reason. */
export async function startWorkerExecute(params: {
  upstream: string;
  companyId: string;
  taskId: string;
  runId: string;
  payload: unknown;
  signal?: AbortSignal;
  fetchImpl?: FetchLike;
}): Promise<WorkerExecuteStart> {
  const fetchImpl = params.fetchImpl ?? fetch;
  const response = await fetchImpl(
    `${params.upstream}/api/company/tasks/${encodeURIComponent(params.taskId)}/execute-worker`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(params.payload),
      signal: params.signal,
    },
  );
  if (response.ok) return { ok: true, response };

  const detail = (await readDetail(response)) || response.statusText;
  const httpStatus = response.status || 502;
  const runSettled = await persistAgentRunFinalization({
    upstream: params.upstream,
    companyId: params.companyId,
    runId: params.runId,
    fetchImpl,
    body: {
      status: "error",
      // Only a run still running is closed; one another writer finished stays as it is.
      expected_status: "running",
      summary: `Worker execute start failed (HTTP ${httpStatus}): ${detail.slice(0, SUMMARY_DETAIL_CHARS)}`,
      finished_at: true,
      meta: { worker_start_failed: true, worker_start_http_status: httpStatus },
    },
  });
  return {
    ok: false,
    error: `worker execute start failed: ${detail}`,
    httpStatus,
    runSettled,
  };
}

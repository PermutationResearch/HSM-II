/**
 * Recording a finished chat turn in Company OS.
 *
 * The run row (and the task note mirrored from it) is where a chat outcome
 * lives once the turn ends; the agent keeps no copy of its own. A write that
 * fails therefore loses the outcome, so it is retried once and the caller is
 * told whether it landed instead of assuming it did.
 */

type FetchLike = (input: string, init?: RequestInit) => Promise<Response>;

const FINALIZE_ATTEMPTS = 2;

export type CompanyOsWriteResult = { ok: true } | { ok: false; detail: string };

async function writeOnce(
  fetchImpl: FetchLike,
  url: string,
  init: RequestInit,
): Promise<CompanyOsWriteResult> {
  try {
    const res = await fetchImpl(url, init);
    if (res.ok) return { ok: true };
    return { ok: false, detail: `HTTP ${res.status}` };
  } catch (error) {
    return { ok: false, detail: error instanceof Error ? error.message : String(error) };
  }
}

/** PATCH the final status and summary onto an agent run; retried once. */
export async function persistAgentRunFinalization(params: {
  upstream: string;
  companyId: string;
  runId: string;
  body: unknown;
  fetchImpl?: FetchLike;
}): Promise<CompanyOsWriteResult> {
  const fetchImpl = params.fetchImpl ?? fetch;
  const url = `${params.upstream}/api/company/companies/${encodeURIComponent(params.companyId)}/agent-runs/${encodeURIComponent(params.runId)}`;
  const init: RequestInit = {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(params.body),
  };
  let last: CompanyOsWriteResult = { ok: false, detail: "not attempted" };
  for (let attempt = 0; attempt < FINALIZE_ATTEMPTS; attempt += 1) {
    last = await writeOnce(fetchImpl, url, init);
    if (last.ok) return last;
  }
  return last;
}

/** POST a stigmergic note onto a task; a non-2xx answer is a failure, not a success. */
export async function postTaskNote(params: {
  upstream: string;
  taskId: string;
  text: string;
  actor: string;
  fetchImpl?: FetchLike;
}): Promise<CompanyOsWriteResult> {
  const fetchImpl = params.fetchImpl ?? fetch;
  return writeOnce(
    fetchImpl,
    `${params.upstream}/api/company/tasks/${encodeURIComponent(params.taskId)}/stigmergic-note`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ text: params.text, actor: params.actor }),
    },
  );
}

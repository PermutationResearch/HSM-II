import { NextRequest, NextResponse } from "next/server";
import { parseRunLoopState } from "@/app/lib/runtime-contract";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";

import {
  dispatchSkillToWorker,
  patchRunLoopState,
  resolveAgentForPersona,
  UPSTREAM,
  upsertThreadSessionState,
  workerLoopStateForStatus,
} from "@/app/lib/agent-chat-server";

type Body = {
  companyId?: string;
  runId?: string;
  taskId?: string;
  persona?: string;
};

async function fetchExpectOk(input: RequestInfo | URL, init: RequestInit, context: string): Promise<void> {
  const res = await fetch(input, init);
  if (!res.ok) {
    throw new Error(`${context} failed with ${res.status}`);
  }
}

function warningMessage(context: string, error: unknown): string {
  const detail = error instanceof Error ? error.message : String(error);
  return `${context}: ${detail}`;
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json") as NextResponse;
  }
  const body = (await req.json().catch(() => null)) as Body | null;
  const companyId = body?.companyId?.trim();
  const runId = body?.runId?.trim();
  const taskId = body?.taskId?.trim();
  const persona = body?.persona?.trim();
  if (!companyId || !runId || !taskId || !persona) {
    return NextResponse.json({ error: "companyId, runId, taskId, persona required" }, { status: 400 });
  }

  const runRes = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`);
  if (!runRes.ok) {
    return NextResponse.json({ error: `run ${runId} not found` }, { status: 404 });
  }
  const runJson = (await runRes.json()) as { run?: { meta?: Record<string, unknown>; summary?: string | null } };
  const meta = runJson.run?.meta ?? {};
  const fromLoopState = parseRunLoopState(meta.loop_state) ?? "paused_approval";
  const checkpoint = (meta.pending_approval_checkpoint ?? null) as
    | { tool_name?: string; call_id?: string; message?: string; approval_key?: string; execution_id?: string }
    | null;
  const warnings: string[] = [];

  if (checkpoint?.approval_key) {
    await fetchExpectOk(`${UPSTREAM}/api/approvals/decide`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        key: checkpoint.approval_key,
        outcome: "allow",
        actor: "operator_resume",
      }),
    }, "approval resume");
  }
  if (checkpoint?.execution_id) {
    await fetchExpectOk(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tools/executions/${encodeURIComponent(checkpoint.execution_id)}/resume`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ actor: "operator_resume" }),
      },
      "tool execution resume",
    );
  }

  const { allKnownSlugs } = await resolveAgentForPersona(companyId, persona);
  const skillRaw = String(meta.skill ?? "operator-chat");
  const skill =
    allKnownSlugs.includes(skillRaw) || skillRaw === "operator-chat" ? skillRaw : "operator-chat";

  const replayInstruction = checkpoint
    ? `Resume blocked tool action ${checkpoint.tool_name ?? "tool"} (${checkpoint.call_id ?? "n/a"}) and continue.`
    : "Resume paused run and continue.";
  await fetch(`${UPSTREAM}/api/company/tasks/${encodeURIComponent(taskId)}/stigmergic-note`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ actor: "operator", text: replayInstruction }),
  }).catch((error) => {
    const warning = warningMessage("resume note write failed", error);
    console.warn(`[agent-runs/resume] ${warning}`);
    warnings.push(warning);
  });

  const result = await dispatchSkillToWorker({
    companyId,
    taskId,
    persona,
    skillSlug: skill,
    externalSystem: "worker-dispatch-resume",
    persistAgentNote: true,
    waitForTelemetryMs: 120_000,
    requireWorkerEvidence: true,
    runSummary: `Resumed run ${runId}: ${replayInstruction}`,
    extraMeta: {
      resumed_from_run_id: runId,
      resume_checkpoint: checkpoint ?? null,
      loop_state: "running",
      execution_mode: "pending",
    },
  });
  if (!result.ok) {
    return NextResponse.json({ error: result.error, run_id: result.runId ?? undefined }, { status: result.httpStatus });
  }

  await patchRunLoopState({
    companyId,
    runId,
    currentMeta: meta,
    from: fromLoopState === "paused_auth" ? "paused_auth" : "paused_approval",
    to: "resumed",
    extraMeta: { resumed_into_run_id: result.runId, pending_approval_checkpoint: null },
  }).catch((error) => {
    const warning = warningMessage("run loop state patch failed", error);
    console.warn(`[agent-runs/resume] ${warning}`);
    warnings.push(warning);
    return false;
  });

  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      status: "cancelled",
      summary: `Paused run resumed as ${result.runId}.`,
      finished_at: true,
      meta: {
        ...meta,
        loop_state: "resumed",
        resumed_into_run_id: result.runId,
        pending_approval_checkpoint: null,
      },
    }),
  }).catch((error) => {
    const warning = warningMessage("resume source run patch failed", error);
    console.warn(`[agent-runs/resume] ${warning}`);
    warnings.push(warning);
  });

  await upsertThreadSessionState({
    companyId,
    persona,
    taskId,
    runId: result.runId ?? undefined,
    state: {
      mode: "resume",
      resumed_from: runId,
      loop_state: workerLoopStateForStatus(result.status),
    },
  });

  return NextResponse.json({
    ok: true,
    resumed_from_run_id: runId,
    run_id: result.runId,
    status: result.status,
    execution_mode: result.executionMode,
    execution_verified: result.executionVerified,
    finalized: result.finalized,
    warnings,
  });
}

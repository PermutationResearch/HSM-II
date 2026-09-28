import { NextRequest, NextResponse } from "next/server";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";

import {
  dispatchSkillToWorker,
  resolveAgentForPersona,
  UPSTREAM,
  upsertThreadSessionState,
  workerLoopStateForStatus,
} from "@/app/lib/agent-chat-server";

const fetch = companyOsServerFetch;

type ResumeCheckpoint = {
  tool_name?: string;
  call_id?: string;
  message?: string;
  approval_key?: string;
  execution_id?: string;
};

function parseResumeCheckpoint(value: JsonValue | undefined): ResumeCheckpoint | null {
  const object = isRecordValue(value) ? value : null;
  if (!object) return null;
  return {
    tool_name: isStringValue(object.tool_name) ? object.tool_name : undefined,
    call_id: isStringValue(object.call_id) ? object.call_id : undefined,
    message: isStringValue(object.message) ? object.message : undefined,
    approval_key: isStringValue(object.approval_key) ? object.approval_key : undefined,
    execution_id: isStringValue(object.execution_id) ? object.execution_id : undefined,
  };
}

async function fetchExpectOk(input: RequestInfo | URL, init: RequestInit, context: string): Promise<void> {
  const res = await fetch(input, init);
  if (!res.ok) {
    throw new Error(`${context} failed with ${res.status}`);
  }
}

function warningMessage(context: string, error: Error | string): string {
  const detail = error instanceof Error ? error.message : error;
  return `${context}: ${detail}`;
}

export async function POST(req: NextRequest) {
  if (!verifyOperatorToken(req)) {
    return unauthorizedResponse("json");
  }
  const rawBody = await req.json().catch(() => null);
  const body = isRecordValue(rawBody) ? rawBody : {};
  const companyId = isStringValue(body.companyId) ? body.companyId.trim() : "";
  const runId = isStringValue(body.runId) ? body.runId.trim() : "";
  const taskId = isStringValue(body.taskId) ? body.taskId.trim() : "";
  const persona = isStringValue(body.persona) ? body.persona.trim() : "";
  if (!companyId || !runId || !taskId || !persona) {
    return NextResponse.json({ error: "companyId, runId, taskId, persona required" }, { status: 400 });
  }

  const runRes = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`);
  if (!runRes.ok) {
    return NextResponse.json({ error: `run ${runId} not found` }, { status: 404 });
  }
  const rawRun = await runRes.json().catch(() => null);
  const runJson = isRecordValue(rawRun) ? rawRun : {};
  const run = isRecordValue(runJson.run) ? runJson.run : {};
  const sourceTaskId = isStringValue(run.task_id) ? run.task_id.trim() : "";
  if (sourceTaskId !== taskId) {
    return NextResponse.json(
      {
        error: "resume_task_binding_mismatch",
        run_id: runId,
        requested_task_id: taskId,
        source_task_id: sourceTaskId || null,
      },
      { status: 409 },
    );
  }
  const meta = isRecordValue(run.meta) ? run.meta : {};
  const checkpoint = parseResumeCheckpoint(meta.pending_approval_checkpoint);
  const warnings: string[] = [];

  const resumeClaim = await fetch(
    `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/resume`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        task_id: taskId,
        claim_id: `resume:${runId}`,
        phase: "claim",
      }),
    },
  );
  if (!resumeClaim.ok) {
    const detail = await resumeClaim.text().catch(() => "");
    return NextResponse.json(
      { error: detail || `resume claim failed with ${resumeClaim.status}` },
      { status: resumeClaim.status >= 400 && resumeClaim.status < 500 ? resumeClaim.status : 502 },
    );
  }
  const claimPayload = await resumeClaim.json().catch(() => null);
  const claimJson = isRecordValue(claimPayload) ? claimPayload : null;
  if (claimJson) {
    const claimState = isStringValue(claimJson.state) ? claimJson.state : "";
    const claimedReplacement = isStringValue(claimJson.replacement_run_id)
      ? claimJson.replacement_run_id
      : "";
    if (claimState === "completed" && claimedReplacement) {
      return NextResponse.json({
        ok: true,
        resumed_from_run_id: runId,
        run_id: claimedReplacement,
        status: "reused",
        execution_mode: "pending",
        execution_verified: false,
        finalized: true,
        warnings: [],
      });
    }
    if (claimState === "dispatching") {
      return NextResponse.json(
        { error: "resume already claimed; reconcile the in-flight replacement before retrying" },
        { status: 409 },
      );
    }
  }

  try {
    if (checkpoint?.approval_key) {
      // Tool-call approvals live in the Company approval ledger; the governed
      // decision route derives the deciding human from the admitted principal.
      const decision = await fetch(
        `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tool-call-approvals/decision`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ approval_key: checkpoint.approval_key, decision: "approve" }),
        },
      );
      if (decision.status === 404 || decision.status === 409) {
        // Already decided or lapsed: the resumed call re-requests if needed.
        warnings.push(`tool-call approval was not pending (${decision.status})`);
      } else if (!decision.ok) {
        throw new Error(`tool-call approval failed with ${decision.status}`);
      }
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
    const skillRaw = isStringValue(meta.skill) ? meta.skill : "operator-chat";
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
      const warning = warningMessage("resume note write failed", error instanceof Error ? error : String(error));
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
      throw new Error(result.error);
    }

    const finalize = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/resume`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          task_id: taskId,
          claim_id: `resume:${runId}`,
          phase: "complete",
          replacement_run_id: result.runId,
        }),
      },
    );
    if (!finalize.ok) {
      throw new Error(`resume finalize failed with ${finalize.status}; replacement=${result.runId ?? "unknown"}`);
    }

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
    }).catch((error) => {
      const warning = warningMessage(
        "resume thread session sync failed after finalize",
        error instanceof Error ? error : String(error),
      );
      console.warn(`[agent-runs/resume] ${warning}`);
      warnings.push(warning);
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
  } catch (error) {
    const reconcile = await fetch(
      `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/resume`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          task_id: taskId,
          claim_id: `resume:${runId}`,
          phase: "reconcile",
          reason: error instanceof Error ? error.message : String(error),
        }),
      },
    );
    const detail = error instanceof Error ? error.message : String(error);
    return NextResponse.json(
      {
        error: detail,
        reconcile_required: !reconcile.ok,
        reconcile_status: reconcile.status,
      },
      { status: 502 },
    );
  }
}

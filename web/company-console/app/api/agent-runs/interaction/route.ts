import { NextRequest, NextResponse } from "next/server";

import { parseRunLoopState } from "@/app/lib/runtime-contract";
import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { UPSTREAM } from "@/app/lib/agent-chat-server";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { asArray, asObject } from "@/app/lib/runtime-contract";
import { isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

const fetch = companyOsServerFetch;

type InteractionKind = "approval" | "elicitation";
type InteractionAction = "approve" | "reject" | "respond";
type InteractionPayload = JsonObject & {
  kind: InteractionKind;
  resume_token: string;
};

type InteractionRequest = {
  companyId: string;
  runId: string;
  interaction: InteractionPayload;
  action: InteractionAction;
  responseText: string;
};

function parseInteractionRequest(value: JsonValue | null): InteractionRequest | null {
  const body = asObject(value);
  const companyId = isStringValue(body?.companyId) ? body.companyId.trim() : "";
  const runId = isStringValue(body?.runId) ? body.runId.trim() : "";
  const interaction = asObject(body?.interaction);
  const action = isStringValue(body?.action) ? body.action : "";
  if (!companyId || !runId || !interaction) return null;
  if (action !== "approve" && action !== "reject" && action !== "respond") return null;
  const kind = interaction.kind;
  const resumeToken = interaction.resume_token;
  if (!isStringValue(kind) || (kind !== "approval" && kind !== "elicitation")) return null;
  if (!isStringValue(resumeToken) || !resumeToken.trim()) return null;
  const normalizedKind: InteractionKind = kind === "approval" ? "approval" : "elicitation";
  const normalizedAction: InteractionAction =
    action === "approve" ? "approve" : action === "reject" ? "reject" : "respond";
  return {
    companyId,
    runId,
    interaction: { ...interaction, kind: normalizedKind, resume_token: resumeToken },
    action: normalizedAction,
    responseText: isStringValue(body?.responseText) ? body.responseText : "",
  };
}

function toPending(meta: JsonObject): JsonObject[] {
  return asArray(meta.pending_interactions).flatMap((value) => {
    const pending = asObject(value);
    return pending ? [pending] : [];
  });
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
  const body = parseInteractionRequest(await req.json().catch(() => null));
  const companyId = body?.companyId;
  const runId = body?.runId;
  const interaction = body?.interaction;
  const action = body?.action;
  const responseText = body?.responseText ?? "";

  if (!companyId || !runId || !interaction || !action) {
    return NextResponse.json(
      { error: "companyId, runId, interaction, action required" },
      { status: 400 },
    );
  }

  const kind = interaction.kind;
  const resumeToken = interaction.resume_token;
  if (!kind || !resumeToken) {
    return NextResponse.json(
      { error: "interaction.kind and interaction.resume_token required" },
      { status: 400 },
    );
  }

  const runRes = await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`);
  if (!runRes.ok) {
    return NextResponse.json({ error: `run ${runId} not found` }, { status: 404 });
  }
  const runJson = asObject(await runRes.json().catch(() => null));
  const run = asObject(runJson?.run);
  const meta = asObject(run?.meta) ?? {};
  const pending = toPending(meta);

  try {
    if (kind === "approval") {
      const pendingApproval = asObject(meta.pending_approval_checkpoint);
      const approvalKey = isStringValue(pendingApproval?.approval_key)
        ? pendingApproval.approval_key
        : resumeToken;
      if (approvalKey) {
        // hsm_console decides approvals on the company-scoped tool-call
        // approval route; the legacy /api/approvals/decide exists only on
        // hsm-api and personal_agent, so this button 404'd against Company OS.
        await fetchExpectOk(
          `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/tool-call-approvals/decision`,
          {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              approval_key: approvalKey,
              decision: action === "reject" ? "reject" : "approve",
            }),
          },
          "approval decision",
        );
      }
    } else if (kind === "elicitation") {
      const elicitationAction = action === "reject" ? "decline" : "accept";
      await fetchExpectOk(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/interactions/${encodeURIComponent(resumeToken)}/respond`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
        },
        body: JSON.stringify({
          action: elicitationAction,
          response_text: action === "respond" || responseText.trim() ? responseText.trim() : null,
        }),
      }, "elicitation response");
    }
  } catch (e) {
    return NextResponse.json(
      { error: e instanceof Error ? e.message : String(e) },
      { status: 502 },
    );
  }

  const nextPending = pending.filter((p) => String(p.resume_token ?? "") !== resumeToken);
  const loopState = parseRunLoopState(meta.loop_state) ?? "running";
  const nextLoop =
    nextPending.length > 0
      ? loopState
      : loopState === "waiting_approval" ||
          loopState === "waiting_elicitation" ||
          loopState === "checkpointed"
        ? "resuming"
        : loopState;

  const warnings: string[] = [];
  await fetch(`${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}`, {
    method: "PATCH",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      summary:
        action === "reject"
          ? `Interaction rejected for ${interaction.tool_name ?? "tool"}`
          : `Interaction resolved for ${interaction.tool_name ?? "tool"}`,
      meta: {
        ...meta,
        loop_state: nextLoop,
        needs_human: nextPending.length > 0,
        pending_interactions: nextPending,
        pending_approval_checkpoint: kind === "approval" ? null : meta.pending_approval_checkpoint ?? null,
        pending_elicitation_checkpoint:
          kind === "elicitation" ? null : meta.pending_elicitation_checkpoint ?? null,
      },
    }),
  }).catch((error) => {
    const warning = warningMessage(
      "agent-run metadata sync failed after interaction",
      error instanceof Error ? error : String(error),
    );
    console.warn(`[agent-runs/interaction] ${warning}`);
    warnings.push(warning);
  });

  return NextResponse.json({
    ok: true,
    action,
    kind,
    run_id: runId,
    loop_state: nextLoop,
    pending_interactions: nextPending,
    warnings,
  });
}

import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { UPSTREAM } from "@/app/lib/agent-chat-server";
import { companyOsServerFetch } from "@/app/lib/company-os-server-auth";
import { asObject } from "@/app/lib/runtime-contract";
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

  if (kind === "approval" && action === "respond") {
    return NextResponse.json({ code: "run_interaction_invalid", error: "approval requires approve or reject" }, { status: 400 });
  }
  const path = kind === "approval"
    ? `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/approval-decision`
    : `${UPSTREAM}/api/company/companies/${encodeURIComponent(companyId)}/agent-runs/${encodeURIComponent(runId)}/interactions/${encodeURIComponent(resumeToken)}/respond`;
  const payload = kind === "approval"
    ? { resume_token: resumeToken, action }
    : {
        action: action === "reject" ? "decline" : "accept",
        response_text: action === "respond" || responseText.trim() ? responseText.trim() : null,
      };
  try {
    const response = await fetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const result = asObject(await response.json().catch(() => null));
    return NextResponse.json(result ?? { code: "run_interaction_invalid_response", error: "host returned no decision receipt" }, {
      status: result ? response.status : 502,
    });
  } catch {
    return NextResponse.json({ code: "run_interaction_host_unavailable", error: "Company host did not answer" }, { status: 502 });
  }
}

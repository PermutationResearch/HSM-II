"use client";

import { useEffect, useState } from "react";
import { Check, KeyRound, ShieldCheck } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  authenticationStartBody,
  createPasskey,
  getPasskey,
  registrationFinishBody,
  type WebAuthnJson,
} from "@/app/lib/webauthn-client";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

type Props = {
  apiBase: string;
  companyId: string;
};

type ApiBody = WebAuthnJson & { error?: string };

async function requestJson(url: string, init: RequestInit): Promise<ApiBody> {
  const response = await fetch(url, {
    ...init,
    credentials: "include",
    headers: { "content-type": "application/json", ...init.headers },
  });
  const raw = await response.json().catch(() => ({}));
  const body: ApiBody = isRecordValue(raw) ? raw : {};
  if (!response.ok) throw new Error(isStringValue(body.error) ? body.error : `WebAuthn request failed (${response.status})`);
  return body;
}

export function WebAuthnHumanApprovalPanel({ apiBase, companyId }: Props) {
  const [principal, setPrincipal] = useState("");
  const [actionKind, setActionKind] = useState("tool_execution");
  const [riskScore, setRiskScore] = useState("0.75");
  const [osDecision, setOsDecision] = useState("pause");
  const [humanOverride, setHumanOverride] = useState("confirmed");
  const [contextText, setContextText] = useState(
    '{"resource":"deployment:production","scope":"release","value_band":"high","policy_version":"approval-policy-v1"}',
  );
  const [busy, setBusy] = useState<"enroll" | "approve" | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setPrincipal("");
    setMessage(null);
    setError(null);
    void fetch("/api/governance-session", { credentials: "include" })
      .then(async (response) => {
        const raw = await response.json().catch(() => null);
        return isRecordValue(raw) ? raw : {};
      })
      .then((body) => {
        if (body.active === true && isStringValue(body.company_id) && body.company_id === companyId && isStringValue(body.principal)) {
          setPrincipal(body.principal);
        }
      })
      .catch(() => undefined);
  }, [companyId]);

  const run = async (kind: "enroll" | "approve") => {
    setBusy(kind);
    setMessage(null);
    setError(null);
    try {
      if (!principal.trim()) throw new Error("An active principal is required");
      if (kind === "enroll") {
        const started = await requestJson(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/work-packages/signing-keys/webauthn/registration/start`),
          { method: "POST", body: JSON.stringify({ principal: principal.trim(), displayName: principal.trim() }) },
        );
        const publicKey = isRecordValue(started.public_key) ? started.public_key : null;
        if (!publicKey) throw new Error("WebAuthn registration challenge is missing");
        const response = await createPasskey(publicKey);
        const finished = await requestJson(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/work-packages/signing-keys/webauthn/registration/finish`),
          { method: "POST", body: JSON.stringify(registrationFinishBody(String(started.ceremony_id), response)) },
        );
        setMessage(`Passkey enrolled: ${String(finished.key_id ?? "credential recorded")}`);
      } else {
        const parsedRiskScore = Number(riskScore);
        if (!Number.isFinite(parsedRiskScore) || parsedRiskScore < 0 || parsedRiskScore > 1) {
          throw new Error("Risk score must be a number from 0 to 1");
        }
        let context: unknown;
        try {
          context = JSON.parse(contextText);
        } catch {
          throw new Error("Approval context must be valid JSON");
        }
        const started = await requestJson(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/hitl/webauthn/authentication/start`),
          {
            method: "POST",
            headers: { "x-hsm-company-id": companyId },
            body: JSON.stringify(authenticationStartBody({
              actionKind,
              riskScore: parsedRiskScore,
              osDecision,
              humanOverride,
              context,
            })),
          },
        );
        const publicKey = isRecordValue(started.public_key) ? started.public_key : null;
        if (!publicKey) throw new Error("WebAuthn authentication challenge is missing");
        const response = await getPasskey(publicKey);
        await requestJson(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/hitl/record-override`),
          {
            method: "POST",
            body: JSON.stringify({
              company_id: companyId,
              user_ref: principal.trim(),
              action_kind: actionKind,
              risk_score: parsedRiskScore,
              os_decision: osDecision,
              human_override: humanOverride,
              context,
              webauthn_ceremony_id: started.ceremony_id,
              webauthn_response: response,
            }),
          },
        );
        setMessage("WebAuthn approval recorded");
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  return (
    <Card className="pc-panel border-admin-border">
      <CardHeader className="pb-2">
        <CardTitle className="flex items-center gap-2 text-base"><KeyRound className="size-4" /> Human signing</CardTitle>
        <CardDescription>Passkey enrollment and approval</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="grid gap-2 sm:grid-cols-[1fr_auto] sm:items-end">
          <div className="space-y-1.5">
            <Label htmlFor="webauthn-principal">Principal</Label>
            <Input id="webauthn-principal" value={principal} onChange={(event) => setPrincipal(event.target.value)} placeholder="owner" />
          </div>
          <Button type="button" variant="outline" disabled={busy !== null} onClick={() => void run("enroll")}>
            <KeyRound className="size-4" />
            {busy === "enroll" ? "Enrolling..." : "Enroll passkey"}
          </Button>
        </div>

        <div className="grid gap-2 border-t border-admin-border pt-4 sm:grid-cols-5">
          <label className="space-y-1.5 text-xs text-muted-foreground">
            <span>Action</span>
            <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground" value={actionKind} onChange={(event) => setActionKind(event.target.value)}>
              <option value="tool_execution">Tool execution</option>
              <option value="external_api_call">External API</option>
              <option value="data_delete">Data delete</option>
              <option value="workflow_transition">Workflow transition</option>
            </select>
          </label>
          <label className="space-y-1.5 text-xs text-muted-foreground">
            <span>Risk score</span>
            <Input
              inputMode="decimal"
              value={riskScore}
              onChange={(event) => setRiskScore(event.target.value)}
              aria-label="Risk score"
            />
          </label>
          <label className="space-y-1.5 text-xs text-muted-foreground">
            <span>OS decision</span>
            <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground" value={osDecision} onChange={(event) => setOsDecision(event.target.value)}>
              <option value="pause">Pause</option>
              <option value="proceed">Proceed</option>
            </select>
          </label>
          <label className="space-y-1.5 text-xs text-muted-foreground">
            <span>Human decision</span>
            <select className="h-9 w-full rounded-md border border-admin-border bg-background px-2 text-sm text-foreground" value={humanOverride} onChange={(event) => setHumanOverride(event.target.value)}>
              <option value="confirmed">Confirmed</option>
              <option value="blocked">Blocked</option>
              <option value="modified">Modified</option>
            </select>
          </label>
          <div className="space-y-1.5">
            <Label htmlFor="webauthn-context">Context JSON</Label>
            <Input id="webauthn-context" value={contextText} onChange={(event) => setContextText(event.target.value)} />
          </div>
        </div>
        <Button type="button" disabled={busy !== null} onClick={() => void run("approve")}>
          <ShieldCheck className="size-4" />
          {busy === "approve" ? "Waiting for passkey..." : "Record with passkey"}
        </Button>
        {message ? <p className="flex items-center gap-1.5 text-xs text-emerald-400"><Check className="size-3.5" />{message}</p> : null}
        {error ? <Badge variant="destructive" className="whitespace-normal text-left">{error}</Badge> : null}
      </CardContent>
    </Card>
  );
}

"use client";

import { Suspense, useEffect, useState } from "react";
import { useParams, useSearchParams } from "next/navigation";
import { Loader2, ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import {
  authorizeRequestFromSearch,
  isInviteCode,
  normalizeCompanyIdParam,
  redirectWithError,
  type AuthorizeRequest,
} from "@/app/lib/customer-agent-oauth";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

function scopeLabel(scope: string): string {
  return scope === "customer:requests.read" ? "See the status of your requests (read-only)" : scope;
}

type Preview = { companyName: string; clientName: string; scopes: string[] };
type Invite = { hasInvite: boolean; customerName?: string };
type PostResult = { ok: boolean; body: JsonObject };
type PostBody = Readonly<Record<string, JsonValue | undefined>>;

const UNREACHABLE: PostResult = { ok: false, body: {} };

async function postJson(url: string, body: PostBody): Promise<PostResult> {
  const response = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  const parsed: JsonValue = await response.json().catch(() => null);
  return { ok: response.ok, body: isRecordValue(parsed) ? parsed : {} };
}

function ConsentCard({ children }: { children: React.ReactNode }) {
  return (
    <main className="mx-auto flex min-h-screen max-w-md items-center px-4 py-12">
      <section className="w-full space-y-5 rounded-xl border border-admin-border bg-card p-6">{children}</section>
    </main>
  );
}

function AuthorizeContent() {
  const params = useParams<{ companyId: string }>();
  const search = useSearchParams();
  const companyId = normalizeCompanyIdParam(params.companyId);
  const [request, setRequest] = useState<AuthorizeRequest | null>(null);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [invite, setInvite] = useState<Invite | null>(null);
  const [pastedCode, setPastedCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!companyId) {
      setError("This authorization link does not name a valid company.");
      return;
    }
    const parsed = authorizeRequestFromSearch(new URLSearchParams(search.toString()));
    if (!parsed.ok) {
      setError(parsed.error);
      return;
    }
    let cancelled = false;
    (async () => {
      const checked = await postJson(`/api/oauth/${companyId}/preview`, {
        clientId: parsed.value.clientId,
        redirectUri: parsed.value.redirectUri,
        scope: parsed.value.scope,
      });
      if (cancelled) return;
      if (!checked.ok) {
        const description = checked.body.error_description;
        setError(isStringValue(description) ? description : "This agent is not registered with the company.");
        return;
      }
      setRequest(parsed.value);
      setPreview({
        companyName: isStringValue(checked.body.companyName) ? checked.body.companyName : "this company",
        clientName: isStringValue(checked.body.clientName) ? checked.body.clientName : "An agent",
        scopes: Array.isArray(checked.body.scopes) ? checked.body.scopes.filter(isStringValue) : [],
      });
      const inviteResponse = await fetch(`/api/oauth/${companyId}/invite`, { cache: "no-store" });
      const inviteBody: JsonValue = await inviteResponse.json().catch(() => null);
      if (cancelled) return;
      setInvite({
        hasInvite: isRecordValue(inviteBody) && inviteBody.hasInvite === true,
        customerName:
          isRecordValue(inviteBody) && isStringValue(inviteBody.customerName) ? inviteBody.customerName : undefined,
      });
    })().catch(() => {
      if (!cancelled) setError("Company OS is not reachable right now. Try again in a moment.");
    });
    return () => {
      cancelled = true;
    };
  }, [companyId, search]);

  async function allow() {
    if (!companyId || !request) return;
    setBusy(true);
    setError(null);
    const pasted = pastedCode.trim().replace(/^.*#code=/, "");
    const result = await postJson(`/api/oauth/${companyId}/authorize`, {
      ...request,
      inviteCode: isInviteCode(pasted) ? pasted : undefined,
    }).catch(() => UNREACHABLE);
    if (result.ok && isStringValue(result.body.redirectTo)) {
      window.location.assign(result.body.redirectTo);
      return;
    }
    setBusy(false);
    setError(
      result.body.error === "invite_required" || result.body.code === "invite_invalid_or_expired"
        ? "Your invitation is missing, used, or expired. Ask the company for a new invitation link."
        : "The company could not record your approval. Try again.",
    );
  }

  function deny() {
    if (!request) return;
    window.location.assign(redirectWithError(request.redirectUri, "access_denied", request.state));
  }

  if (error && !preview) {
    return (
      <ConsentCard>
        <h1 className="text-lg font-semibold">This connection can’t continue</h1>
        <p role="alert" className="text-sm text-muted-foreground">{error}</p>
      </ConsentCard>
    );
  }
  if (!preview || !invite) {
    return (
      <ConsentCard>
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" /> Checking this request…
        </p>
      </ConsentCard>
    );
  }
  return (
    <ConsentCard>
      <div className="flex items-center gap-2">
        <ShieldCheck className="size-5 text-primary" />
        <h1 className="text-lg font-semibold">Connect {preview.clientName} to {preview.companyName}</h1>
      </div>
      <p className="text-sm text-muted-foreground">
        {invite.customerName ? `${invite.customerName}, your` : "Your"} personal agent{" "}
        <strong>{preview.clientName}</strong> is asking to:
      </p>
      <ul className="list-disc space-y-1 pl-5 text-sm">
        {preview.scopes.map((scope) => (
          <li key={scope}>{scopeLabel(scope)}</li>
        ))}
      </ul>
      <p className="text-xs text-muted-foreground">
        It never sees your password. Access lasts up to 90 days, and you or {preview.companyName} can end it at any time.
      </p>
      {!invite.hasInvite ? (
        <div className="space-y-2">
          <Label htmlFor="invite-code">Invitation code or link from {preview.companyName}</Label>
          <Input
            id="invite-code"
            value={pastedCode}
            onChange={(event) => setPastedCode(event.target.value)}
            placeholder="Paste the invitation link you received"
            autoComplete="off"
          />
        </div>
      ) : null}
      {error ? <p role="alert" className="text-sm text-red-400">{error}</p> : null}
      <div className="flex gap-3">
        <Button onClick={allow} disabled={busy} className="gap-2">
          {busy ? <Loader2 className="size-4 animate-spin" /> : null}
          Allow
        </Button>
        <Button variant="outline" onClick={deny} disabled={busy}>
          Deny
        </Button>
      </div>
    </ConsentCard>
  );
}

export default function CustomerAgentAuthorizePage() {
  return (
    <Suspense fallback={null}>
      <AuthorizeContent />
    </Suspense>
  );
}

"use client";

import { Suspense, useEffect, useMemo, useState } from "react";
import { useSearchParams } from "next/navigation";
import { AlertTriangle, Loader2, ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Checkbox } from "@/app/components/ui/checkbox";
import { Label } from "@/app/components/ui/label";
import {
  AGENT_APP_SCOPE_LABELS,
  authorizationRedirect,
  isLoopbackRedirect,
  parseAuthorizeRequest,
  type AgentAppScope,
} from "@/app/lib/agent-app-oauth";
import { companyRows, signInHref, type CliCompanyRow } from "@/app/lib/cli-authorization-model";
import { issuerOrigin } from "@/app/lib/customer-agent-oauth";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

type Preview = { clientName: string; clientHost: string; redirectHost: string; loopback: boolean };

async function readObject(response: Response): Promise<JsonObject> {
  const parsed: JsonValue = await response.json().catch(() => null);
  return isRecordValue(parsed) ? parsed : {};
}

async function postJson(url: string, body: JsonObject): Promise<{ ok: boolean; status: number; body: JsonObject }> {
  const response = await fetch(url, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  return { ok: response.ok, status: response.status, body: await readObject(response) };
}

function hostOf(url: string): string {
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

const REFUSALS = {
  not_owner_admin: "Only a company owner or administrator can connect an outside agent.",
  device_not_authorized: "This device is not authorized for that company yet.",
  membership_inactive: "Your membership in that company is not active.",
  invalid_client: "The agent's registration document could not be used.",
  invalid_redirect_uri: "The agent asked to return somewhere it did not register.",
  invalid_scope: "Choose one or more permissions.",
  device_sign_in_required: "Sign in on this device to approve.",
  device_proof_invalid: "This device needs to sign in again.",
  idempotency_key_conflict: "This approval was already used. Start the sign-in again from the agent.",
};

function ConsentCard({ children }: { children: React.ReactNode }) {
  return (
    <main className="mx-auto flex min-h-screen max-w-md items-center px-4 py-12">
      <section className="w-full space-y-5 rounded-xl border border-admin-border bg-card p-6">{children}</section>
    </main>
  );
}

function AuthorizeContent() {
  const search = useSearchParams();
  const parsed = useMemo(() => parseAuthorizeRequest(new URLSearchParams(search.toString())), [search]);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [companies, setCompanies] = useState<CliCompanyRow[] | null>(null);
  const [companyId, setCompanyId] = useState("");
  const [chosen, setChosen] = useState<Set<AgentAppScope>>(new Set());
  const [signInNeeded, setSignInNeeded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [idempotencyKey] = useState(() => crypto.randomUUID());
  const issuer = issuerOrigin("window" in globalThis ? window.location.origin : "");

  const clientId = parsed.ok ? parsed.request.clientId : search.get("client_id") ?? "";
  const redirectUri = parsed.ok ? parsed.request.redirectUri : search.get("redirect_uri") ?? "";
  const state = search.get("state") ?? undefined;

  useEffect(() => {
    let cancelled = false;
    (async () => {
      if (!parsed.ok && !parsed.redirectable) {
        setError(parsed.description);
        return;
      }
      // The redirect is only trusted once the host has matched it against the
      // client's own metadata document.
      const checked = await postJson("/api/agent-oauth/preview", { client_id: clientId, redirect_uri: redirectUri }).catch(
        () => null,
      );
      if (cancelled) return;
      if (!checked?.ok) {
        setError(
          isStringValue(checked?.body.error_description)
            ? checked.body.error_description
            : "This agent's registration could not be verified.",
        );
        return;
      }
      if (!parsed.ok) {
        window.location.assign(
          authorizationRedirect(redirectUri, issuer, { error: parsed.error, error_description: parsed.description, state }),
        );
        return;
      }
      setPreview({
        clientName: isStringValue(checked.body.client_name) ? checked.body.client_name : hostOf(clientId),
        clientHost: hostOf(clientId),
        redirectHost: isStringValue(checked.body.redirect_host) ? checked.body.redirect_host : hostOf(redirectUri),
        loopback: isLoopbackRedirect(redirectUri),
      });
      setChosen(new Set(parsed.request.requestedScopes));
      const session = await fetch("/api/human-session").catch(() => null);
      if (cancelled) return;
      if (session?.status === 401) {
        setSignInNeeded(true);
        return;
      }
      const memberships = await fetch("/api/human-access/memberships").catch(() => null);
      if (cancelled) return;
      if (memberships?.status === 401) {
        setSignInNeeded(true);
        return;
      }
      if (!memberships?.ok) {
        setError("Company OS is not reachable right now.");
        return;
      }
      const rows = companyRows(await readObject(memberships));
      setCompanies(rows);
      setCompanyId(rows.find((row) => row.status === "eligible")?.id ?? "");
    })();
    return () => {
      cancelled = true;
    };
  }, [parsed, clientId, redirectUri, issuer, state]);

  if (!parsed.ok || error) {
    return (
      <ConsentCard>
        <h1 className="text-lg font-semibold">This sign-in request can't be used</h1>
        <p className="text-sm text-muted-foreground">{error ?? (parsed.ok ? "" : parsed.description)}</p>
      </ConsentCard>
    );
  }
  if (signInNeeded) {
    const here = `${window.location.pathname}${window.location.search}`;
    return (
      <ConsentCard>
        <h1 className="text-lg font-semibold">Sign in to continue</h1>
        <p className="text-sm text-muted-foreground">Sign in on this device to decide whether this agent can use Company OS.</p>
        <a className="inline-block rounded-lg bg-primary px-4 py-3 font-medium text-primary-foreground" href={signInHref(here)}>
          Sign in on this device
        </a>
      </ConsentCard>
    );
  }
  if (!preview || companies === null) {
    return (
      <ConsentCard>
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="h-4 w-4 animate-spin" aria-hidden /> Checking this agent…
        </p>
      </ConsentCard>
    );
  }

  const request = parsed.request;
  const eligible = companies.filter((row) => row.status === "eligible");

  const deny = () =>
    window.location.assign(
      authorizationRedirect(request.redirectUri, issuer, {
        error: "access_denied",
        error_description: "The user declined",
        state: request.state,
      }),
    );

  const approve = async () => {
    setBusy(true);
    setError(null);
    const approval: JsonObject = {
      company_id: companyId,
      idempotency_key: idempotencyKey,
      client_id: request.clientId,
      redirect_uri: request.redirectUri,
      resource: request.resource,
      scopes: [...chosen],
      code_challenge: request.codeChallenge,
    };
    if (request.state) approval.state = request.state;
    const result = await postJson("/api/agent-oauth/approve", approval).catch(() => null);
    if (result?.ok && isStringValue(result.body.redirect_to)) {
      window.location.assign(result.body.redirect_to);
      return;
    }
    setBusy(false);
    const code = isStringValue(result?.body.code) ? result.body.code : "";
    if (code === "device_sign_in_required" || code === "device_proof_invalid") setSignInNeeded(true);
    setError(Object.entries(REFUSALS).find(([key]) => key === code)?.[1] ?? "Company OS could not approve this agent. Nothing was granted.");
  };

  return (
    <ConsentCard>
      <div className="flex items-center gap-2">
        <ShieldCheck className="h-5 w-5 text-primary" aria-hidden />
        <h1 className="text-lg font-semibold">Allow {preview.clientName} to use Company OS?</h1>
      </div>
      <dl className="space-y-1 text-sm">
        <div className="flex justify-between gap-4">
          <dt className="text-muted-foreground">Agent</dt>
          <dd className="font-medium">{preview.clientHost}</dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-muted-foreground">Returns to</dt>
          <dd className="font-medium">{preview.redirectHost}</dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-muted-foreground">Used at</dt>
          <dd className="font-medium">{hostOf(request.resource)}</dd>
        </div>
      </dl>
      {preview.loopback && (
        <p className="flex gap-2 rounded-lg border border-admin-border p-3 text-sm" role="note">
          <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden />
          This agent returns to a program on this computer ({preview.redirectHost}). Only continue if you just started it.
        </p>
      )}
      {eligible.length === 0 ? (
        <p className="text-sm text-muted-foreground">
          Only a company owner or administrator can connect an outside agent, and none of your companies qualify on this
          device.
        </p>
      ) : (
        <>
          <div className="space-y-2">
            <Label htmlFor="agent-app-company">Company</Label>
            <select
              id="agent-app-company"
              className="w-full rounded-lg border border-admin-border bg-background px-3 py-2 text-sm"
              value={companyId}
              onChange={(event) => setCompanyId(event.target.value)}
            >
              {eligible.map((row) => (
                <option key={row.id} value={row.id}>
                  {row.displayName}
                </option>
              ))}
            </select>
          </div>
          <fieldset className="space-y-2">
            <legend className="text-sm font-medium">It will be able to</legend>
            {request.requestedScopes.map((scope) => (
              <div key={scope} className="flex items-start gap-2">
                <Checkbox
                  id={`scope-${scope}`}
                  checked={chosen.has(scope)}
                  onCheckedChange={(checked) =>
                    setChosen((current) => {
                      const next = new Set(current);
                      if (checked === true) next.add(scope);
                      else next.delete(scope);
                      return next;
                    })
                  }
                />
                <Label htmlFor={`scope-${scope}`} className="text-sm font-normal">
                  {AGENT_APP_SCOPE_LABELS[scope]}
                </Label>
              </div>
            ))}
          </fieldset>
        </>
      )}
      <p className="text-xs text-muted-foreground">
        It acts as a separate session you approve, ends if your access ends, and can be cut off by signing it out.
      </p>
      {error && (
        <p className="text-sm text-destructive" role="alert">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="outline" onClick={deny} disabled={busy}>
          Deny
        </Button>
        <Button onClick={approve} disabled={busy || !companyId || chosen.size === 0 || eligible.length === 0}>
          {busy ? <Loader2 className="h-4 w-4 animate-spin" aria-hidden /> : null}
          Allow
        </Button>
      </div>
    </ConsentCard>
  );
}

export default function AgentOAuthAuthorizePage() {
  return (
    <Suspense fallback={null}>
      <AuthorizeContent />
    </Suspense>
  );
}

"use client";

import { useEffect, useState } from "react";
import { KeyRound, LockKeyhole, ShieldCheck, UserRoundCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { OutboxWorkerEnrollmentCard } from "@/app/components/workspace/OutboxWorkerEnrollmentCard";
import {
  GovernancePolicySaveControl,
  GovernanceTokenActions,
  nextAdminTokenAfterRotation,
  tokenIsUsable,
} from "@/app/components/workspace/governance-admin-controls";
import {
  useDelegations,
  useDelegationExpiryAlerts,
  useDelegationExpiryWarningWindows,
  useGovernanceMutations,
  useGovernancePolicy,
  usePrincipalTokens,
} from "@/app/lib/governance-admin";

const SCOPES = [
  "work_packages:daemon",
  "work_packages:workflow",
  "work_packages:halo",
  "work_packages:context_canvas",
  "company_os:tasks",
  "company_os:memory",
  "company_os:trace_promotion",
  "company_os:connectors",
  "company_os:tools",
  "company_os:openapi",
  "company_os:scenario",
  "company_os:policy",
  "company_os:workspace_files",
  "*",
];

function dateLabel(value?: string | null) {
  if (!value) return "No expiry";
  const date = new Date(value);
  return Number.isNaN(date.valueOf()) ? value : date.toLocaleString();
}

function Status({ value }: { value: string }) {
  const active = value === "active";
  return (
    <span className={active ? "text-emerald-400" : "text-[color:var(--apple-tertiary-label)]"}>
      <span className="mr-1" aria-hidden>{active ? "●" : "○"}</span>{value}
    </span>
  );
}

function ErrorLine({ error }: { error: unknown }) {
  return error ? <p role="alert" className="text-xs text-red-400">{error instanceof Error ? error.message : String(error)}</p> : null;
}

export function GovernanceAdminPanel() {
  const { apiBase, companyId } = useWorkspace();
  const policy = useGovernancePolicy(apiBase, companyId);
  const tokens = usePrincipalTokens(apiBase, companyId);
  const delegations = useDelegations(apiBase, companyId);
  const expiryAlerts = useDelegationExpiryAlerts(apiBase, companyId);
  const warningWindows = useDelegationExpiryWarningWindows(apiBase, companyId);
  const [adminPrincipal, setAdminPrincipal] = useState("");
  const [adminToken, setAdminToken] = useState("");
  const actions = useGovernanceMutations(apiBase, companyId, { principal: adminPrincipal.trim() });
  const [enforceDelegation, setEnforceDelegation] = useState(false);
  const [requireToken, setRequireToken] = useState(false);
  const [policyDirty, setPolicyDirty] = useState(false);
  const [principalSessionActive, setPrincipalSessionActive] = useState(false);
  const [principalSessionError, setPrincipalSessionError] = useState<string | null>(null);
  const [principal, setPrincipal] = useState("");
  const [tokenHours, setTokenHours] = useState("720");
  const [grantor, setGrantor] = useState("");
  const [grantee, setGrantee] = useState("");
  const [scope, setScope] = useState(SCOPES[0]);
  const [delegationHours, setDelegationHours] = useState("168");
  const [warningHours, setWarningHours] = useState("24");
  const [revealedToken, setRevealedToken] = useState<{ token: string; principal: string } | null>(null);

  useEffect(() => {
    if (!policy.data || policyDirty) return;
    setEnforceDelegation(policy.data.enforce_delegation);
    setRequireToken(policy.data.require_principal_token);
  }, [policy.data, policyDirty]);

  useEffect(() => {
    setAdminPrincipal("");
    setAdminToken("");
    setRevealedToken(null);
    setPolicyDirty(false);
    setPrincipalSessionActive(false);
    setPrincipalSessionError(null);
    if (companyId) {
      void fetch("/api/governance-session")
        .then((response) => response.json())
        .then((body: { active?: boolean; company_id?: string; principal?: string }) => {
          const active = body.active === true && body.company_id === companyId;
          setPrincipalSessionActive(active);
          if (active && body.principal) setAdminPrincipal(body.principal);
        })
        .catch(() => setPrincipalSessionActive(false));
    }
    actions.issueToken.reset();
    actions.rotateToken.reset();
  }, [companyId]); // Mutation reset methods are stable; company identity is the intentional boundary.

  if (!companyId) {
    return <div className="mx-auto max-w-5xl py-16 text-sm text-muted-foreground">Select a company to administer governance.</div>;
  }

  const reveal = (result: { token: string; principal: string }) => setRevealedToken(result);
  const dismissSecret = () => {
    setRevealedToken(null);
    actions.issueToken.reset();
    actions.rotateToken.reset();
  };
  const parseHours = (value: string) => Math.max(1, Number.parseInt(value, 10) || 1);
  const activeTokenCount = tokens.usableAdminTokenCount;
  const authorityRequired = !adminPrincipal.trim();
  const tokenRequired = activeTokenCount > 0 && !principalSessionActive;
  const authorityBlocked = authorityRequired || tokenRequired;
  const authorityReason = authorityRequired
    ? "Administrative authority required: enter an active owner or admin principal."
    : tokenRequired
      ? "Principal token required because a usable owner/admin credential already exists."
      : null;
  const bootstrapMismatch = activeTokenCount === 0 && principal.trim() !== adminPrincipal.trim();
  const policyOptions: ReadonlyArray<readonly [
    string,
    string,
    boolean,
    (value: boolean) => void,
    string | undefined,
  ]> = [
    ["Enforce scoped delegation", "Reject work-package actions without a matching active grant.", enforceDelegation, setEnforceDelegation, policy.data?.delegation_source],
    ["Require principal tokens", "Reject shared-bearer actions that do not identify an authenticated principal.", requireToken, setRequireToken, policy.data?.principal_token_source],
  ];
  const installPrincipalSessionToken = async (principalToken: string) => {
    setPrincipalSessionError(null);
    const response = await fetch("/api/governance-session", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ principalToken, companyId }),
    });
    if (!response.ok) {
      // SAFETY: the governance-session route returns the documented optional string error on a rejected session activation.
      const body = await response.json().catch(() => ({})) as { error?: string };
      setPrincipalSessionError(body.error ?? "Could not activate principal session");
      return;
    }
    setPrincipalSessionActive(true);
  };
  const installPrincipalSession = () => installPrincipalSessionToken(adminToken.trim());
  const clearPrincipalSession = async () => {
    await fetch("/api/governance-session", { method: "DELETE" });
    setPrincipalSessionActive(false);
  };

  return (
    <div className="mx-auto max-w-6xl space-y-10 pb-16">
      <header className="max-w-3xl space-y-3 border-b border-[color:var(--apple-separator)] pb-7">
        <p className="font-mono text-[10px] uppercase tracking-[0.2em] text-[color:var(--apple-tertiary-label)]">Authority control</p>
        <h1 className="text-3xl font-semibold tracking-tight text-foreground">Governance</h1>
        <p className="text-sm leading-6 text-muted-foreground">Set the authority boundary, mint principal credentials, and review every active delegation from one company-scoped ledger.</p>
      </header>

      <OutboxWorkerEnrollmentCard companyId={companyId} />

      {revealedToken ? (
        <section aria-labelledby="one-time-token" className="border border-amber-500/40 bg-amber-500/[0.06] p-5">
          <div className="flex flex-wrap items-start justify-between gap-4">
            <div className="min-w-0 flex-1">
              <h2 id="one-time-token" className="font-medium text-amber-200">One-time token</h2>
              <p className="mt-1 text-xs text-amber-100/70">Copy the credential for {revealedToken.principal}. It cannot be recovered after dismissal.</p>
              <code className="mt-4 block select-all overflow-x-auto border border-amber-500/20 bg-black/30 p-3 font-mono text-xs text-amber-100">{revealedToken.token}</code>
            </div>
            <div className="flex gap-2"><Button type="button" variant="outline" onClick={async () => { await navigator.clipboard.writeText(revealedToken.token); dismissSecret(); }}>Copy & dismiss</Button><Button type="button" variant="ghost" onClick={dismissSecret}>Dismiss secret</Button></div>
          </div>
        </section>
      ) : null}

      <section aria-labelledby="admin-auth" className="grid gap-6 border-b border-[color:var(--apple-separator)] pb-10 lg:grid-cols-[15rem_1fr]">
        <div><ShieldCheck className="mb-3 size-5 text-primary" aria-hidden /><h2 id="admin-auth" className="font-semibold">Administrative authority</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Held in memory only. Lifecycle actions permit self-service or owner/admin administration across principals.</p></div>
        <div className="grid gap-3 sm:grid-cols-2">
          <div><Label htmlFor="admin-principal">Admin principal</Label><Input id="admin-principal" value={adminPrincipal} onChange={(e) => setAdminPrincipal(e.target.value)} placeholder="active owner or admin" autoComplete="off" /></div>
          <div><Label htmlFor="admin-token">Principal token</Label><Input id="admin-token" type="password" value={adminToken} onChange={(e) => setAdminToken(e.target.value)} placeholder="Required after first-token bootstrap" autoComplete="off" /></div>
          <div className="flex flex-wrap items-center gap-2 sm:col-span-2"><Button type="button" variant="outline" disabled={!adminToken.trim() || principalSessionActive} onClick={() => void installPrincipalSession()}>Activate principal session</Button><Button type="button" variant="ghost" disabled={!principalSessionActive} onClick={() => void clearPrincipalSession()}>Clear principal session</Button><span className="text-xs text-muted-foreground">{principalSessionActive ? "Active for governed Company OS routes for one hour." : "Not active."}</span></div>
          {principalSessionError ? <p role="alert" className="text-xs text-red-400 sm:col-span-2">{principalSessionError}</p> : null}
        </div>
      </section>
      <section aria-labelledby="delegation-expiry-alerts-heading" className="grid gap-6 lg:grid-cols-[15rem_1fr]">
        <div><LockKeyhole className="mb-3 size-5 text-primary" aria-hidden /><h2 id="delegation-expiry-alerts-heading" className="font-semibold">Expiry warnings</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Append-only warnings emitted by the supervised delegation sweep.</p></div>
        <div className="border border-[color:var(--apple-separator)] px-4">
          {expiryAlerts.isLoading ? <p className="py-5 text-sm text-muted-foreground">Loading expiry warnings…</p> : null}
          {!expiryAlerts.isLoading && !(expiryAlerts.data?.length) ? <p className="py-5 text-sm text-muted-foreground">No approaching delegation expiries.</p> : null}
          {(expiryAlerts.data ?? []).map((alert) => <div key={alert.id} className="grid gap-1 border-b border-[color:var(--apple-separator)] py-4 last:border-b-0"><div className="flex flex-wrap items-center gap-2 text-sm"><span className="font-medium">{alert.grantor} → {alert.grantee}</span><span className={alert.actionable ? "text-amber-300" : "text-muted-foreground"}>{alert.actionable ? "expires soon" : "historical / no longer actionable"}</span></div><p className="font-mono text-[10px] text-muted-foreground">{alert.action_scope} · {alert.remaining_seconds}s remaining at {dateLabel(alert.as_of)} · expires {dateLabel(alert.expires_at)}</p></div>)}
          {expiryAlerts.hasNextPage ? <Button type="button" variant="outline" className="my-4" disabled={expiryAlerts.isFetchingNextPage} onClick={() => void expiryAlerts.fetchNextPage()}>{expiryAlerts.isFetchingNextPage ? "Loading…" : "Load more warnings"}</Button> : null}
        </div>
      </section>
      <section aria-labelledby="delegation-expiry-warning-windows-heading" className="grid gap-6 lg:grid-cols-[15rem_1fr]">
        <div><LockKeyhole className="mb-3 size-5 text-primary" aria-hidden /><h2 id="delegation-expiry-warning-windows-heading" className="font-semibold">Warning windows</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Owner/admin-controlled thresholds used by the supervised expiry sweep. The default is 24 hours.</p></div>
        <div className="space-y-4">
          <form className="grid gap-3 sm:grid-cols-[10rem_auto]" onSubmit={(event) => { event.preventDefault(); actions.updateDelegationExpiryWarningWindow.mutate({ thresholdSeconds: Math.max(1, Number.parseInt(warningHours, 10) || 24) * 3600, enabled: true }); }}>
            <div><Label htmlFor="warning-hours">Hours before expiry</Label><Input id="warning-hours" type="number" min="1" max="720" value={warningHours} onChange={(e) => setWarningHours(e.target.value)} /></div>
            <Button className="self-end" type="submit" disabled={actions.updateDelegationExpiryWarningWindow.isPending || authorityBlocked}>Add warning window</Button>
          </form>
          <ErrorLine error={warningWindows.error ?? actions.updateDelegationExpiryWarningWindow.error} />
          <div className="flex flex-wrap gap-2 text-xs text-muted-foreground">{(warningWindows.data?.windows ?? []).map((window) => <span key={window.threshold_seconds} className="inline-flex items-center gap-2 border border-[color:var(--apple-separator)] px-2 py-1">{Math.round(window.threshold_seconds / 3600)}h {window.threshold_seconds === 86400 ? <span className="text-emerald-300">default</span> : <button type="button" className="text-amber-300" disabled={actions.updateDelegationExpiryWarningWindow.isPending || authorityBlocked} onClick={() => actions.updateDelegationExpiryWarningWindow.mutate({ thresholdSeconds: window.threshold_seconds, enabled: false })}>Remove</button>}</span>)}</div>
        </div>
      </section>

      <section aria-labelledby="policy-heading" className="grid gap-6 border-b border-[color:var(--apple-separator)] pb-10 lg:grid-cols-[15rem_1fr]">
        <div><LockKeyhole className="mb-3 size-5 text-primary" aria-hidden /><h2 id="policy-heading" className="font-semibold">Enforcement policy</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Changes are governed actions and apply to this company.</p></div>
        <div className="space-y-5">
          {policyOptions.map(([label, detail, checked, setter, source]) => (
            <label key={String(label)} className="flex cursor-pointer items-start justify-between gap-5 border-b border-[color:var(--apple-sidebar-border)] pb-4 last:border-0">
              <span><span className="block text-sm font-medium">{String(label)}</span><span className="mt-1 block text-xs leading-5 text-muted-foreground">{String(detail)}</span><span className="mt-1 block font-mono text-[10px] text-muted-foreground">Effective source: {String(source ?? "default")}</span></span>
              <input type="checkbox" className="mt-1 size-4 accent-primary" checked={checked} onChange={(event) => { setPolicyDirty(true); setter(event.target.checked); }} />
            </label>
          ))}
          {policy.isLoading ? <p className="text-xs text-muted-foreground">Loading policy…</p> : null}
          <div className="flex items-center gap-3"><GovernancePolicySaveControl ButtonComponent={Button} pending={actions.updatePolicy.isPending} authorityBlocked={authorityBlocked} loading={policy.isLoading} fetching={policy.isFetching} error={policy.isError} dirty={policyDirty} onSave={() => actions.updatePolicy.mutate({ enforce_delegation: enforceDelegation, require_principal_token: requireToken }, { onSuccess: () => setPolicyDirty(false) })} /></div>
          {authorityReason ? <p className="text-xs text-amber-300">{authorityReason}</p> : null}
          <ErrorLine error={policy.error ?? actions.updatePolicy.error} />
        </div>
      </section>

      <section aria-labelledby="tokens-heading" className="grid gap-6 border-b border-[color:var(--apple-separator)] pb-10 lg:grid-cols-[15rem_1fr]">
        <div><KeyRound className="mb-3 size-5 text-primary" aria-hidden /><h2 id="tokens-heading" className="font-semibold">Principal tokens</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Credentials are shown once. Only metadata remains in the ledger.</p></div>
        <div className="space-y-6">
          <form className="grid gap-3 sm:grid-cols-[1fr_8rem_auto]" onSubmit={(event) => { event.preventDefault(); actions.issueToken.mutate({ principal: principal.trim(), expiresInHours: parseHours(tokenHours) }, { onSuccess: (result) => { reveal({ token: result.token, principal: result.principal }); setPrincipal(""); } }); }}>
            <div><Label htmlFor="principal">Principal</Label><Input id="principal" required value={principal} onChange={(e) => setPrincipal(e.target.value)} placeholder="agent-or-binding-id" /></div>
            <div><Label htmlFor="token-hours">Hours</Label><Input id="token-hours" type="number" min="1" value={tokenHours} onChange={(e) => setTokenHours(e.target.value)} /></div>
            <Button className="self-end" type="submit" disabled={actions.issueToken.isPending || authorityBlocked || bootstrapMismatch}>Issue principal token</Button>
          </form>
          <ErrorLine error={tokens.error ?? actions.issueToken.error ?? actions.rotateToken.error ?? actions.revokeToken.error} />
          {tokens.isLoading ? <p className="text-xs text-muted-foreground">Loading principal tokens…</p> : null}
          {bootstrapMismatch && principal.trim() ? <p className="text-xs text-amber-300">First-token bootstrap must issue to the same active owner/admin principal.</p> : null}
          <div className="divide-y divide-[color:var(--apple-sidebar-border)] border-y border-[color:var(--apple-separator)]">
            {(tokens.data ?? []).map((token) => {
              const usable = tokenIsUsable(token);
              return <div key={token.id} className="grid gap-3 py-4 sm:grid-cols-[1fr_auto] sm:items-center"><div className="min-w-0"><div className="flex flex-wrap items-center gap-3 text-sm font-medium"><span className="truncate">{token.principal}</span><Status value={usable ? token.status : token.status === "active" ? "expired" : token.status} /></div><p className="mt-1 font-mono text-[10px] text-muted-foreground">{token.id} · expires {dateLabel(token.expires_at)} · last used {dateLabel(token.last_used_at)}</p></div><GovernanceTokenActions ButtonComponent={Button} token={token} authorityBlocked={authorityBlocked} onRotate={() => actions.rotateToken.mutate(token.id, { onSuccess: async (result) => { reveal({ token: result.token, principal: result.principal }); if (result.rotated_authenticated_token) { setAdminToken(nextAdminTokenAfterRotation(adminToken, result)); await installPrincipalSessionToken(result.token); } } })} onRevoke={() => actions.revokeToken.mutate(token.id)} /></div>;
            })}
            {!tokens.isLoading && !(tokens.data?.length) ? <p className="py-6 text-sm text-muted-foreground">No credentials issued. Start with the runtime principal that will perform governed work.</p> : null}
          </div>
          {tokens.hasNextPage ? <Button type="button" variant="outline" disabled={tokens.isFetchingNextPage} onClick={() => void tokens.fetchNextPage()}>{tokens.isFetchingNextPage ? "Loading…" : "Load more tokens"}</Button> : null}
        </div>
      </section>

      <section aria-labelledby="delegations-heading" className="grid gap-6 lg:grid-cols-[15rem_1fr]">
        <div><UserRoundCheck className="mb-3 size-5 text-primary" aria-hidden /><h2 id="delegations-heading" className="font-semibold">Delegations</h2><p className="mt-2 text-xs leading-5 text-muted-foreground">Grant one explicit action scope, with a finite lifecycle.</p></div>
        <div className="space-y-6">
          <form className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5" onSubmit={(event) => { event.preventDefault(); actions.grantDelegation.mutate({ grantor: grantor.trim(), grantee: grantee.trim(), actionScope: scope, expiresInHours: parseHours(delegationHours) }, { onSuccess: () => setGrantee("") }); }}>
            <div><Label htmlFor="grantor">Grantor</Label><Input id="grantor" required value={grantor} onChange={(e) => setGrantor(e.target.value)} /></div>
            <div><Label htmlFor="grantee">Grantee</Label><Input id="grantee" required value={grantee} onChange={(e) => setGrantee(e.target.value)} /></div>
            <div><Label htmlFor="scope">Action scope</Label><select id="scope" value={scope} onChange={(e) => setScope(e.target.value)} className="flex h-10 w-full rounded-md border border-input bg-background px-3 text-sm">{SCOPES.map((value) => <option key={value}>{value}</option>)}</select></div>
            <div><Label htmlFor="delegation-hours">Hours</Label><Input id="delegation-hours" type="number" min="1" value={delegationHours} onChange={(e) => setDelegationHours(e.target.value)} /></div>
                <Button className="self-end" type="submit" disabled={actions.grantDelegation.isPending || authorityBlocked}>Grant delegation</Button>
          </form>
          <ErrorLine error={delegations.error ?? actions.grantDelegation.error ?? actions.revokeDelegation.error} />
              {delegations.isLoading ? <p className="text-xs text-muted-foreground">Loading delegations…</p> : null}
              <div className="divide-y divide-[color:var(--apple-sidebar-border)] border-y border-[color:var(--apple-separator)]">
                {(delegations.data ?? []).map((delegation) => <div key={delegation.id} className="grid gap-3 py-4 sm:grid-cols-[1fr_auto] sm:items-center"><div><div className="flex flex-wrap items-center gap-2 text-sm"><span className="font-medium">{delegation.grantor}</span><span className="text-muted-foreground">→</span><span className="font-medium">{delegation.grantee}</span><Status value={delegation.effective ? delegation.status : "expired/ineffective"} /></div><p className="mt-1 font-mono text-[10px] text-muted-foreground">{delegation.action_scope} · expires {dateLabel(delegation.expires_at)}</p></div><Button variant="ghost" size="sm" disabled={delegation.status !== "active" || !delegation.effective || authorityBlocked} onClick={() => actions.revokeDelegation.mutate(delegation.id)}>Revoke</Button></div>)}
            {!delegations.isLoading && !(delegations.data?.length) ? <p className="py-6 text-sm text-muted-foreground"><ShieldCheck className="mr-2 inline size-4" aria-hidden />No active delegations. Enforcement will deny non-bootstrap work when enabled.</p> : null}
          </div>
          {delegations.hasNextPage ? <Button type="button" variant="outline" disabled={delegations.isFetchingNextPage} onClick={() => void delegations.fetchNextPage()}>{delegations.isFetchingNextPage ? "Loading…" : "Load more delegations"}</Button> : null}
        </div>
      </section>
    </div>
  );
}

"use client";

import { useCallback, useEffect, useState } from "react";
import { Bot, Clipboard, Link2, ShieldOff } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { inviteLink, issuerOrigin, resourceUrl } from "@/app/lib/customer-agent-oauth";
import { isRecordValue, isStringValue, type JsonObject, type JsonValue } from "@/app/lib/json-value";

type Client = { id: string; clientId: string; displayName: string; redirectUris: string[]; status: string };
type Consent = {
  id: string;
  customerName: string;
  clientName: string;
  status: string;
  expiresAt: string;
};
type Customer = { id: string; name: string };
type IssuedInvite = { link: string; customerName: string; expiresAt: string };

function records(value: JsonValue, key: string): JsonObject[] {
  if (!isRecordValue(value)) return [];
  const list = value[key];
  return Array.isArray(list) ? list.filter(isRecordValue) : [];
}

function text(value: JsonValue | undefined): string {
  return isStringValue(value) ? value : "";
}

type CallBody = Readonly<Record<string, JsonValue | undefined>>;

async function call(url: string, body?: CallBody): Promise<JsonValue> {
  const response = await fetch(
    url,
    body === undefined
      ? { cache: "no-store" }
      : {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
          cache: "no-store",
        },
  );
  const parsed: JsonValue = await response.json().catch(() => null);
  if (!response.ok) {
    const message = isRecordValue(parsed) ? text(parsed.error) : "";
    throw new Error(message || `Request failed (${response.status})`);
  }
  return parsed;
}

/**
 * Owner/admin controls for customers' personal agents: register an agent app,
 * send a customer a one-time consent invitation, and end any connection.
 */
export function CustomerAgentAccessPanel() {
  const { companyId, companySession } = useWorkspace();
  const canAdminister = Boolean(companyId && ["owner", "admin"].includes((companySession?.role ?? "").toLowerCase()));
  const base = companyId ? `/api/company/companies/${companyId}/customer-agent/admin` : "";
  const [clients, setClients] = useState<Client[]>([]);
  const [consents, setConsents] = useState<Consent[]>([]);
  const [customers, setCustomers] = useState<Customer[]>([]);
  const [clientName, setClientName] = useState("");
  const [redirectUris, setRedirectUris] = useState("");
  const [customerId, setCustomerId] = useState("");
  const [issued, setIssued] = useState<IssuedInvite | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [origin, setOrigin] = useState("");

  useEffect(() => {
    setOrigin(issuerOrigin(window.location.origin));
  }, []);

  const load = useCallback(async () => {
    if (!canAdminister || !companyId) return;
    try {
      const [clientBody, consentBody, customerBody] = await Promise.all([
        call(`${base}/clients`),
        call(`${base}/consents`),
        call(`/api/company/companies/${companyId}/customers?limit=200`),
      ]);
      setClients(records(clientBody, "clients").map((row) => ({
        id: text(row.id),
        clientId: text(row.clientId),
        displayName: text(row.displayName),
        redirectUris: Array.isArray(row.redirectUris) ? row.redirectUris.filter(isStringValue) : [],
        status: text(row.status),
      })));
      setConsents(records(consentBody, "consents").map((row) => ({
        id: text(row.id),
        customerName: text(row.customerName),
        clientName: text(row.clientName),
        status: text(row.status),
        expiresAt: text(row.expiresAt),
      })));
      setCustomers(records(customerBody, "customers")
        .filter((row) => ["active", "prospect"].includes(text(row.status) || "active"))
        .map((row) => ({ id: text(row.id), name: text(row.name) })));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [base, canAdminister, companyId]);

  useEffect(() => {
    void load();
  }, [load]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await action();
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  }

  const registerClient = () => run(async () => {
    await call(`${base}/clients`, {
      displayName: clientName.trim(),
      redirectUris: redirectUris.split(/\s+/).filter(Boolean),
    });
    setClientName("");
    setRedirectUris("");
  });

  const issueInvite = () => run(async () => {
    if (!companyId) return;
    const body = await call(`${base}/invites`, { customerId });
    if (!isRecordValue(body)) return;
    setIssued({
      link: inviteLink(origin, companyId, text(body.code)),
      customerName: text(body.customerName),
      expiresAt: text(body.expiresAt),
    });
  });

  if (!companyId) return null;
  return (
    <div className="space-y-6">
      <div className="space-y-2 border-b border-admin-border pb-4">
        <p className="pc-page-eyebrow">Customers</p>
        <h2 className="pc-page-title">Customer personal agents</h2>
        <p className="pc-page-desc">
          Let a customer’s own AI agent read the status of that customer’s requests, with the customer’s consent.
          Agents use OAuth with PKCE; access is read-only, lasts up to 90 days, and can be ended here at any time.
        </p>
      </div>
      {!canAdminister ? (
        <p className="text-sm text-muted-foreground">Only an owner or administrator can manage customer agent access.</p>
      ) : (
        <div className="grid gap-4 lg:grid-cols-2">
          <section className="space-y-3 rounded-xl border border-admin-border bg-card p-4">
            <div className="flex items-center gap-2"><Bot className="size-4 text-primary" /><h3 className="text-sm font-semibold">Agent apps</h3></div>
            <div className="space-y-2"><Label htmlFor="agent-name">Name</Label><Input id="agent-name" value={clientName} onChange={(e) => setClientName(e.target.value)} placeholder="e.g. Pocket Assistant" /></div>
            <div className="space-y-2"><Label htmlFor="agent-redirects">Redirect URIs (space separated)</Label><Input id="agent-redirects" value={redirectUris} onChange={(e) => setRedirectUris(e.target.value)} placeholder="https://agent.example/callback" /></div>
            <Button onClick={registerClient} disabled={busy || !clientName.trim() || !redirectUris.trim()}>Register agent app</Button>
            <ul className="space-y-2">
              {clients.map((client) => (
                <li key={client.id} className="flex items-start justify-between gap-3 rounded-lg border border-admin-border p-3 text-sm">
                  <div className="min-w-0">
                    <p className="font-medium">{client.displayName} <Badge variant="outline">{client.status}</Badge></p>
                    <p className="break-all font-mono text-xs text-muted-foreground">{client.clientId}</p>
                  </div>
                  {client.status === "active" ? (
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => run(async () => { await call(`${base}/clients/${client.id}/revoke`, {}); })}>Revoke</Button>
                  ) : null}
                </li>
              ))}
            </ul>
            <p className="text-xs text-muted-foreground">
              Agents discover this company at <code className="break-all">{origin ? resourceUrl(origin, companyId) : ""}</code>
            </p>
          </section>
          <section className="space-y-3 rounded-xl border border-admin-border bg-card p-4">
            <div className="flex items-center gap-2"><Link2 className="size-4 text-primary" /><h3 className="text-sm font-semibold">Invite a customer</h3></div>
            <div className="space-y-2">
              <Label htmlFor="invite-customer">Customer</Label>
              <select id="invite-customer" className="w-full rounded-md border border-admin-border bg-background p-2 text-sm" value={customerId} onChange={(e) => setCustomerId(e.target.value)}>
                <option value="">Choose a customer…</option>
                {customers.map((customer) => <option key={customer.id} value={customer.id}>{customer.name}</option>)}
              </select>
            </div>
            <Button onClick={issueInvite} disabled={busy || !customerId}>Create invitation link</Button>
            {issued ? (
              <div className="space-y-2 rounded-lg bg-muted p-3 text-xs">
                <p>Send this link to {issued.customerName}. It is shown once, works once, and expires {new Date(issued.expiresAt).toLocaleString()}.</p>
                <code className="block break-all">{issued.link}</code>
                <Button size="sm" variant="outline" className="gap-2" onClick={() => void navigator.clipboard.writeText(issued.link)}><Clipboard className="size-3" />Copy link</Button>
              </div>
            ) : null}
            <div className="flex items-center gap-2 pt-2"><ShieldOff className="size-4 text-primary" /><h3 className="text-sm font-semibold">Connections</h3></div>
            {consents.length === 0 ? <p className="text-sm text-muted-foreground">No customer has connected an agent yet.</p> : null}
            <ul className="space-y-2">
              {consents.map((consent) => (
                <li key={consent.id} className="flex items-center justify-between gap-3 rounded-lg border border-admin-border p-3 text-sm">
                  <div>
                    <p className="font-medium">{consent.customerName} → {consent.clientName}</p>
                    <p className="text-xs text-muted-foreground">{consent.status} · until {new Date(consent.expiresAt).toLocaleDateString()}</p>
                  </div>
                  {consent.status === "active" ? (
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => run(async () => { await call(`${base}/consents/${consent.id}/revoke`, {}); })}>End access</Button>
                  ) : null}
                </li>
              ))}
            </ul>
          </section>
        </div>
      )}
      {error ? <p role="alert" className="text-sm text-red-400">{error}</p> : null}
    </div>
  );
}

"use client";

import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, Loader2, PlugZap, Search, Shield, UserMinus, UserPlus } from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/app/components/ui/card";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { Textarea } from "@/app/components/ui/textarea";
import {
  useApplyRoleTemplateMutation,
  useConnectorAccounts,
  useConnectorAccountAgentGrants,
  useConnectorCatalog,
  useConnectorSessionTemplates,
  useConnectorSessions,
  useCreateTriggerSubscriptionMutation,
  useDeliverTriggerSubscriptionMutation,
  useDiscoverConnectorsMutation,
  usePutConnectorAccountMutation,
  useGrantConnectorAccountAgentMutation,
  useRevokeConnectorAccountAgentMutation,
  usePutSessionTemplateMutation,
  useTriggerDeliveryLog,
  useTriggerSubscriptions,
} from "@/app/lib/hsm-queries";
import type { HsmConnectorAccount } from "@/app/lib/hsm-api-types";
import { isRecordValue, type JsonObject } from "@/app/lib/json-value";
import { ConnectorBrandMark } from "@/app/components/workspace/ConnectorBrandMark";

type Props = {
  apiBase: string;
  companyId: string;
  focusConnector?: string;
};

export function CompanyConnectorIntegrationsPanel({ apiBase, companyId, focusConnector }: Props) {
  const { data: catalog, isLoading: catLoading } = useConnectorCatalog(apiBase, companyId);
  const { data: accounts = [], isLoading: accLoading } = useConnectorAccounts(apiBase, companyId);
  const [grantAccountId, setGrantAccountId] = useState<string | null>(null);
  const [grantAgentId, setGrantAgentId] = useState("");
  const agentGrants = useConnectorAccountAgentGrants(apiBase, companyId, grantAccountId);
  const { data: sessions = [], isLoading: sessLoading } = useConnectorSessions(apiBase, companyId);
  const { data: templates = [], isLoading: tmplLoading } = useConnectorSessionTemplates(apiBase, companyId);
  const { data: triggers = [], isLoading: trgLoading } = useTriggerSubscriptions(apiBase, companyId);
  const { data: deliveries = [], isLoading: delLoading } = useTriggerDeliveryLog(apiBase, companyId);

  const discoverMut = useDiscoverConnectorsMutation(apiBase, companyId);
  const putAccountMut = usePutConnectorAccountMutation(apiBase, companyId);
  const grantAgentMut = useGrantConnectorAccountAgentMutation(apiBase, companyId);
  const revokeAgentMut = useRevokeConnectorAccountAgentMutation(apiBase, companyId);
  const putTemplateMut = usePutSessionTemplateMutation(apiBase, companyId);
  const applyRoleMut = useApplyRoleTemplateMutation(apiBase, companyId);
  const createTriggerMut = useCreateTriggerSubscriptionMutation(apiBase, companyId);
  const deliverTriggerMut = useDeliverTriggerSubscriptionMutation(apiBase, companyId);

  const [discoverQ, setDiscoverQ] = useState("");
  const [discoverHits, setDiscoverHits] = useState<JsonObject[] | null>(null);

  const [tplRole, setTplRole] = useState("operator");
  const [tplLabel, setTplLabel] = useState("Default operator");
  const [tplToolkits, setTplToolkits] = useState("slack,github,notion,baselayer");

  const [applySession, setApplySession] = useState("default");
  const [applyRole, setApplyRole] = useState("operator");

  const [trConn, setTrConn] = useState("baselayer_browser");
  const [trProv, setTrProv] = useState("baselayer");
  const [trEvent, setTrEvent] = useState("tick");
  const [trKind, setTrKind] = useState<"poll" | "schedule" | "webhook" | "manual">("poll");
  const [trInterval, setTrInterval] = useState("120");
  const [trWebhookSecret, setTrWebhookSecret] = useState("");
  const [trTitle, setTrTitle] = useState("Scheduled connector check");

  const [acctProvider, setAcctProvider] = useState(focusConnector?.trim().toLowerCase() || "baselayer");
  const [acctRef, setAcctRef] = useState("local");
  const [acctAuthJson, setAcctAuthJson] = useState(
    '{\n  "api_base": "http://127.0.0.1:3000/v1",\n  "api_key": "",\n  "runtime_profile": "baselayer-firecracker-headless-shell"\n}',
  );
  const [acctRefresh, setAcctRefresh] = useState("");
  const [acctVisibility, setAcctVisibility] = useState<"member" | "company_shared">("member");

  const focusedTemplate = useMemo(() => {
    const target = focusConnector?.trim().toLowerCase();
    if (!target) return undefined;
    return (catalog?.templates ?? []).find(
      (template) => template.key.toLowerCase() === target || template.provider_key.toLowerCase() === target,
    );
  }, [catalog?.templates, focusConnector]);

  useEffect(() => {
    if (!focusedTemplate) return;
    setAcctProvider(focusedTemplate.provider_key);
    setTrConn(focusedTemplate.key);
    setTrProv(focusedTemplate.provider_key);
    document.getElementById("company-connector-account-setup")?.scrollIntoView({
      behavior: "smooth",
      block: "center",
    });
  }, [focusedTemplate]);

  const mcpUrl = catalog?.summary?.mcp_gateway_url;

  const needsReconsent = useMemo(
    () => accounts.filter((a) => a.token_refresh_status === "needs_reconsent"),
    [accounts],
  );

  async function runDiscover() {
    const query = discoverQ.trim();
    const j = await discoverMut.mutateAsync(query ? { query, limit: 12 } : { limit: 12 });
    setDiscoverHits(Array.isArray(j.results) ? j.results.filter(isRecordValue) : []);
  }

  async function saveTemplate() {
    const toolkits = tplToolkits
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    await putTemplateMut.mutateAsync({
      roleKey: tplRole.trim(),
      body: {
        label: tplLabel.trim(),
        linked_accounts: [],
        preferred_connectors: [],
        allowed_toolkits: toolkits,
        context_meta: {},
      },
    });
  }

  async function applyTemplate() {
    await applyRoleMut.mutateAsync({
      session_key: applySession.trim(),
      role_key: applyRole.trim(),
    });
  }

  async function createTrigger() {
    const filter_spec: JsonObject = {};
    if (trKind === "poll" || trKind === "schedule") {
      const n = parseInt(trInterval, 10);
      filter_spec.interval_sec = Number.isFinite(n) && n >= 30 ? n : 120;
    }
    if (trKind === "webhook") {
      const secret = trWebhookSecret.trim();
      if (!secret) throw new Error("webhook_secret is required for webhook triggers");
      filter_spec.webhook_secret = secret;
    }
    await createTriggerMut.mutateAsync({
      connector_key: trConn.trim(),
      provider_key: trProv.trim(),
      event_type: trEvent.trim(),
      trigger_kind: trKind,
      filter_spec,
      action_type: "create_task",
      action_payload: {
        title: trTitle.trim(),
        specification: `Created by Company OS trigger subscription (${trKind}).`,
        priority: 0,
      },
    });
  }

  function webhookIngressUrl(subscriptionId: string) {
    const base = apiBase.replace(/\/$/, "");
    return `${base}/api/company/webhooks/triggers/${subscriptionId}`;
  }

  async function upsertAccount() {
    let auth_state: JsonObject = {};
    try {
      const parsed = JSON.parse(acctAuthJson || "{}");
      if (!isRecordValue(parsed)) throw new Error("auth_state must be a JSON object");
      auth_state = parsed;
    } catch {
      throw new Error("auth_state must be valid JSON");
    }
    const body: JsonObject = {
      provider: acctProvider.trim().toLowerCase(),
      account_ref: acctRef.trim(),
      auth_state,
      status: "active",
      visibility: acctVisibility,
    };
    if (acctRefresh.trim()) body.refresh_token = acctRefresh.trim();
    await putAccountMut.mutateAsync(body);
  }

  return (
    <div className="space-y-8">
      {focusedTemplate ? (
        <div className="flex items-center justify-between gap-3 rounded-xl border border-primary/30 bg-primary/5 px-4 py-3 text-sm">
          <div>
            <p className="font-medium">Connection setup · {focusedTemplate.label}</p>
            <p className="mt-1 text-xs text-muted-foreground">
              Provider fields are preselected. Credentials stay inside the governed Company OS service.
            </p>
          </div>
          <Badge variant="outline">{focusedTemplate.provider_key}</Badge>
        </div>
      ) : null}
      {needsReconsent.length > 0 ? (
        <div className="flex items-start gap-3 rounded-xl border border-amber-500/40 bg-amber-500/10 p-4 text-sm">
          <AlertTriangle className="mt-0.5 h-5 w-5 shrink-0 text-amber-600" />
          <div>
            <p className="font-medium text-amber-950 dark:text-amber-100">OAuth re-consent required</p>
            <p className="mt-1 text-muted-foreground">
              {needsReconsent.length} linked account(s) need refresh. Complete OAuth (PKCE) on the
              console host, then PUT updated tokens here or via API.
            </p>
            <ul className="mt-2 list-inside list-disc text-muted-foreground">
              {needsReconsent.map((a: HsmConnectorAccount) => (
                <li key={a.id}>
                  {a.provider} / {a.account_ref}
                </li>
              ))}
            </ul>
            <p className="mt-2 text-xs text-muted-foreground">
              PKCE: <code className="rounded bg-muted px-1">POST /api/mcp/oauth/pkce/start</code> →
              callback → <code className="rounded bg-muted px-1">POST /api/mcp/oauth/pkce/exchange</code> →
              PUT <code className="rounded bg-muted px-1">/connector-accounts</code> with{" "}
              <code className="rounded bg-muted px-1">refresh_token</code> or vault/env-backed
              credential metadata. Responses redact token-shaped <code className="rounded bg-muted px-1">auth_state</code>.
            </p>
          </div>
        </div>
      ) : null}

      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2 text-base">
            <PlugZap className="h-4 w-4" />
            Connector catalog
          </CardTitle>
          <CardDescription>
            Built-in templates and live tool-catalog counts. Sessions: {catalog?.summary.active_sessions ?? "—"} ·
            Triggers: {catalog?.summary.active_triggers ?? "—"}
            {mcpUrl ? (
              <>
                {" "}
                · MCP gateway:{" "}
                <a className="text-primary underline" href={mcpUrl} target="_blank" rel="noreferrer">
                  {mcpUrl}
                </a>
              </>
            ) : null}
          </CardDescription>
        </CardHeader>
        <CardContent>
          {catLoading ? (
            <Loader2 className="h-6 w-6 animate-spin text-muted-foreground" />
          ) : (
            <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
              {(catalog?.templates ?? []).map((t) => (
                <div
                  key={t.key}
                  className="rounded-xl border border-admin-border bg-card/40 p-3 text-sm shadow-sm"
                >
                  <div className="flex items-center gap-3">
                    <ConnectorBrandMark brandKey={t.provider_key} label={t.label} size="sm" />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center justify-between gap-2">
                        <span className="truncate font-medium">{t.label}</span>
                        <Badge variant="secondary">{t.auth_mode}</Badge>
                      </div>
                      <p className="mt-1 text-xs text-muted-foreground">{t.category}</p>
                    </div>
                  </div>
                  <div className="mt-2 flex items-center gap-2">
                    <Badge variant="outline">{t.support_class ?? "preview"}</Badge>
                    <span className="text-xs text-muted-foreground">
                      {t.support_reason ?? "Provider lifecycle verification is pending."}
                    </span>
                  </div>
                  {t.provider_key === "baselayer" ? (
                    <p className="mt-2 rounded border border-admin-border bg-muted/30 px-2 py-1 text-[11px] text-muted-foreground">
                      Agent tool: <code>baselayer_browser_session</code>
                    </p>
                  ) : null}
                  <dl className="mt-2 grid grid-cols-3 gap-1 text-xs">
                    <dt className="text-muted-foreground">Cfg</dt>
                    <dd className="col-span-2">{t.configured_connectors ?? 0}</dd>
                    <dt className="text-muted-foreground">Acct</dt>
                    <dd className="col-span-2">{t.linked_accounts ?? 0}</dd>
                    <dt className="text-muted-foreground">Tools</dt>
                    <dd className="col-span-2">{t.catalog_tools ?? 0}</dd>
                  </dl>
                </div>
              ))}
            </div>
          )}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle className="text-base">Discovery</CardTitle>
          <CardDescription>Rank connectors using templates + live tool catalog matches.</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="flex flex-wrap gap-2">
            <Input
              placeholder="Intent e.g. slack billing github"
              value={discoverQ}
              onChange={(e) => setDiscoverQ(e.target.value)}
              className="max-w-md"
            />
            <Button type="button" variant="secondary" disabled={discoverMut.isPending} onClick={() => void runDiscover()}>
              {discoverMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : <Search className="h-4 w-4" />}
              <span className="ml-2">Discover</span>
            </Button>
          </div>
          {discoverMut.error ? (
            <p className="text-sm text-destructive">{discoverMut.error.message}</p>
          ) : null}
          {discoverHits && discoverHits.length > 0 ? (
            <ul className="space-y-2 text-sm">
              {discoverHits.map((row, i) => (
                <li key={i} className="rounded-lg border border-admin-border px-3 py-2">
                  <span className="font-medium">{String(row.label ?? row.key)}</span>{" "}
                  <span className="text-muted-foreground">({String(row.provider_key)})</span> · score{" "}
                  {String(row.score ?? "")}
                  {row.catalog_query_matches != null ? (
                    <span className="text-muted-foreground">
                      {" "}
                      · tools match {String(row.catalog_query_matches)}
                    </span>
                  ) : null}
                </li>
              ))}
            </ul>
          ) : null}
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle className="text-base">Linked accounts</CardTitle>
          <CardDescription>OAuth health and manual token updates (server-side vault).</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          {accLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
          <div className="overflow-x-auto rounded-lg border">
            <table className="w-full text-left text-sm">
              <thead className="bg-muted/50">
                <tr>
                  <th className="p-2">Provider</th>
                  <th className="p-2">Account</th>
                  <th className="p-2">Token</th>
                  <th className="p-2">Status</th>
                  <th className="p-2">Access</th>
                </tr>
              </thead>
              <tbody>
                {accounts.map((a) => (
                  <tr key={a.id} className="border-t">
                    <td className="p-2 font-mono text-xs">{a.provider}</td>
                    <td className="p-2">{a.account_ref}</td>
                    <td className="p-2 text-xs text-muted-foreground">
                      {a.access_token_hint ?? "—"}{" "}
                      {a.token_refresh_status ? (
                        <Badge
                          variant={a.token_refresh_status === "needs_reconsent" ? "destructive" : "outline"}
                          className="ml-1"
                        >
                          {a.token_refresh_status}
                        </Badge>
                      ) : null}
                    </td>
                    <td className="p-2">
                      <Badge variant="secondary">{a.status}</Badge>
                    </td>
                    <td className="p-2">
                      <div className="flex flex-wrap items-center gap-2">
                        <Badge variant={a.ownership_scope === "member_owned" ? "outline" : "secondary"}>
                          {a.ownership_scope === "member_owned" ? "Member-owned" : "Company-shared"}
                        </Badge>
                        {a.can_manage_agent_grants ? (
                          <Button
                            type="button"
                            size="sm"
                            variant="outline"
                            onClick={() => {
                              setGrantAccountId((current) => (current === a.id ? null : a.id));
                              setGrantAgentId("");
                            }}
                          >
                            <Shield className="mr-1.5 h-3.5 w-3.5" />
                            {grantAccountId === a.id ? "Close access" : "Manage agents"}
                          </Button>
                        ) : a.ownership_scope === "member_owned" ? (
                          <span className="text-xs text-muted-foreground">Granted to this agent</span>
                        ) : null}
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>

          {grantAccountId ? (() => {
            const account = accounts.find((candidate) => candidate.id === grantAccountId);
            if (!account) return null;
            const activeAgentIds = new Set(
              (agentGrants.data?.grants ?? [])
                .filter((grant) => grant.status === "active")
                .map((grant) => grant.agent_id),
            );
            return (
              <div className="space-y-3 rounded-xl border border-primary/25 bg-primary/5 p-4">
                <div>
                  <p className="flex items-center gap-2 text-sm font-medium">
                    <Shield className="h-4 w-4" />
                    Agent access · {account.account_label ?? account.provider}
                  </p>
                  <p className="mt-1 text-xs text-muted-foreground">
                    Only the selected agent can use this member-owned account. Revocation blocks its next connector dispatch.
                  </p>
                </div>
                {agentGrants.isLoading ? (
                  <Loader2 className="h-5 w-5 animate-spin text-muted-foreground" />
                ) : agentGrants.error ? (
                  <p className="text-sm text-destructive">
                    {agentGrants.error instanceof Error ? agentGrants.error.message : "Could not load grants"}
                  </p>
                ) : (
                  <>
                    <div className="flex flex-wrap gap-2">
                      <select
                        aria-label="Agent to grant connector access"
                        value={grantAgentId}
                        onChange={(event) => setGrantAgentId(event.target.value)}
                        className="h-9 min-w-56 rounded-md border border-admin-border bg-background px-3 text-sm"
                      >
                        <option value="">Choose an agent</option>
                        {(agentGrants.data?.agents ?? [])
                          .filter((agent) => !activeAgentIds.has(agent.id))
                          .map((agent) => (
                            <option key={agent.id} value={agent.id}>
                              {agent.name} · {agent.role}
                            </option>
                          ))}
                      </select>
                      <Button
                        type="button"
                        size="sm"
                        disabled={!grantAgentId || grantAgentMut.isPending}
                        onClick={() =>
                          grantAgentMut.mutate(
                            { accountId: account.id, agentId: grantAgentId },
                            { onSuccess: () => setGrantAgentId("") },
                          )
                        }
                      >
                        {grantAgentMut.isPending ? <Loader2 className="mr-1.5 h-4 w-4 animate-spin" /> : <UserPlus className="mr-1.5 h-4 w-4" />}
                        Grant access
                      </Button>
                    </div>
                    {agentGrants.data?.agents.length === 0 ? (
                      <p className="text-sm text-muted-foreground">No active model-backed agents are available.</p>
                    ) : null}
                    {grantAgentMut.error ? (
                      <p className="text-sm text-destructive">{grantAgentMut.error.message}</p>
                    ) : null}
                    {(agentGrants.data?.grants ?? []).some((grant) => grant.status === "active") ? (
                      <ul className="space-y-2">
                        {(agentGrants.data?.grants ?? [])
                          .filter((grant) => grant.status === "active")
                          .map((grant) => (
                            <li
                              key={grant.id}
                              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-admin-border bg-card/50 px-3 py-2 text-sm"
                            >
                              <span>
                                {grant.agent_name}{" "}
                                <span className="text-xs text-muted-foreground">· {grant.agent_role}</span>
                              </span>
                              <Button
                                type="button"
                                size="sm"
                                variant="outline"
                                disabled={revokeAgentMut.isPending}
                                onClick={() =>
                                  revokeAgentMut.mutate({ accountId: account.id, grantId: grant.id })
                                }
                              >
                                {revokeAgentMut.isPending ? (
                                  <Loader2 className="mr-1.5 h-4 w-4 animate-spin" />
                                ) : (
                                  <UserMinus className="mr-1.5 h-4 w-4" />
                                )}
                                Revoke
                              </Button>
                            </li>
                          ))}
                      </ul>
                    ) : (
                      <p className="text-sm text-muted-foreground">No agents currently have access to this account.</p>
                    )}
                    {revokeAgentMut.error ? (
                      <p className="text-sm text-destructive">{revokeAgentMut.error.message}</p>
                    ) : null}
                  </>
                )}
              </div>
            );
          })() : null}

          <div id="company-connector-account-setup" className="space-y-2 rounded-xl border border-dashed p-4">
            <p className="text-sm font-medium">Link / update account (PUT)</p>
            <div className="grid gap-3 sm:grid-cols-2">
              <div>
                <Label htmlFor="ca-prov">Provider</Label>
                <Input id="ca-prov" value={acctProvider} onChange={(e) => setAcctProvider(e.target.value)} />
              </div>
              <div>
                <Label htmlFor="ca-ref">Account ref</Label>
                <Input id="ca-ref" value={acctRef} onChange={(e) => setAcctRef(e.target.value)} />
              </div>
              <div>
                <Label htmlFor="ca-visibility">Account access</Label>
                <select
                  id="ca-visibility"
                  value={acctVisibility}
                  onChange={(event) => setAcctVisibility(event.target.value === "company_shared" ? "company_shared" : "member")}
                  className="h-9 w-full rounded-md border border-admin-border bg-background px-3 text-sm"
                >
                  <option value="member">Member-owned · grant agents individually</option>
                  <option value="company_shared">Shared with the company</option>
                </select>
                <p className="mt-1 text-xs text-muted-foreground">
                  Company sharing requires owner or admin authority. Member-owned accounts stay private until you grant an agent access.
                </p>
              </div>
            </div>
            <div>
              <Label htmlFor="ca-rt">Refresh token (optional)</Label>
              <Input id="ca-rt" value={acctRefresh} onChange={(e) => setAcctRefresh(e.target.value)} />
            </div>
            <div>
              <Label htmlFor="ca-auth">auth_state JSON</Label>
              <Textarea id="ca-auth" rows={5} value={acctAuthJson} onChange={(e) => setAcctAuthJson(e.target.value)} />
            </div>
            <Button
              type="button"
              disabled={putAccountMut.isPending || !acctProvider || !acctRef}
              onClick={() => void upsertAccount()}
            >
              {putAccountMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : "Save account"}
            </Button>
            {putAccountMut.error ? (
              <p className="text-sm text-destructive">{putAccountMut.error.message}</p>
            ) : null}
          </div>
        </CardContent>
      </Card>

      <div className="grid gap-6 lg:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle className="text-base">Session templates (role)</CardTitle>
            <CardDescription>Defaults for allowed toolkits; apply to a session key.</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            {tmplLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
            <ul className="text-sm">
              {templates.map((t) => (
                <li key={t.role_key} className="border-b py-1">
                  <span className="font-mono">{t.role_key}</span> — {t.label ?? "—"} · toolkits:{" "}
                  {JSON.stringify(t.allowed_toolkits)}
                </li>
              ))}
            </ul>
            <div className="grid gap-2">
              <Label>Role key</Label>
              <Input value={tplRole} onChange={(e) => setTplRole(e.target.value)} />
              <Label>Label</Label>
              <Input value={tplLabel} onChange={(e) => setTplLabel(e.target.value)} />
              <Label>Allowed toolkits (comma)</Label>
              <Input value={tplToolkits} onChange={(e) => setTplToolkits(e.target.value)} />
              <Button type="button" variant="secondary" disabled={putTemplateMut.isPending} onClick={() => void saveTemplate()}>
                {putTemplateMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : "Save template"}
              </Button>
            </div>
            <div className="grid gap-2 border-t pt-3">
              <Label>Session key</Label>
              <Input value={applySession} onChange={(e) => setApplySession(e.target.value)} />
              <Label>Role key</Label>
              <Input value={applyRole} onChange={(e) => setApplyRole(e.target.value)} />
              <Button type="button" disabled={applyRoleMut.isPending} onClick={() => void applyTemplate()}>
                {applyRoleMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : "Apply template to session"}
              </Button>
            </div>
          </CardContent>
        </Card>

        <Card>
          <CardHeader>
            <CardTitle className="text-base">Sessions</CardTitle>
            <CardDescription>Active connector session contexts.</CardDescription>
          </CardHeader>
          <CardContent>
            {sessLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
            <ul className="space-y-2 text-sm">
              {sessions.map((s) => (
                <li key={s.id} className="rounded-lg border px-3 py-2">
                  <span className="font-mono font-medium">{s.session_key}</span>{" "}
                  <Badge variant="outline">{s.status}</Badge>
                  <p className="text-xs text-muted-foreground">toolkits: {JSON.stringify(s.allowed_toolkits)}</p>
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      </div>

      <Card>
        <CardHeader>
          <CardTitle className="text-base">Triggers & delivery log</CardTitle>
          <CardDescription>
            Poll/schedule (~15s automation tick), webhook ingress (secret header), and manual deliver.
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4">
            <div>
              <Label>trigger_kind</Label>
              <select
                className="flex h-9 w-full rounded-md border border-input bg-transparent px-3 py-1 text-sm shadow-sm"
                value={trKind}
                onChange={(e) => {
                  const next = e.target.value;
                  if (next === "poll" || next === "schedule" || next === "webhook" || next === "manual") {
                    setTrKind(next);
                  }
                }}
              >
                <option value="poll">poll</option>
                <option value="schedule">schedule</option>
                <option value="webhook">webhook</option>
                <option value="manual">manual</option>
              </select>
            </div>
            <div>
              <Label>connector_key</Label>
              <Input value={trConn} onChange={(e) => setTrConn(e.target.value)} />
            </div>
            <div>
              <Label>provider_key</Label>
              <Input value={trProv} onChange={(e) => setTrProv(e.target.value)} />
            </div>
            <div>
              <Label>event_type</Label>
              <Input value={trEvent} onChange={(e) => setTrEvent(e.target.value)} />
            </div>
            <div>
              <Label>task title</Label>
              <Input value={trTitle} onChange={(e) => setTrTitle(e.target.value)} />
            </div>
            {trKind === "poll" || trKind === "schedule" ? (
              <div>
                <Label>interval_sec</Label>
                <Input value={trInterval} onChange={(e) => setTrInterval(e.target.value)} />
              </div>
            ) : null}
            {trKind === "webhook" ? (
              <div className="sm:col-span-2">
                <Label>webhook_secret</Label>
                <Input
                  type="password"
                  value={trWebhookSecret}
                  onChange={(e) => setTrWebhookSecret(e.target.value)}
                  placeholder="X-Company-OS-Trigger-Secret"
                />
              </div>
            ) : null}
          </div>
          <Button type="button" disabled={createTriggerMut.isPending} onClick={() => void createTrigger()}>
            {createTriggerMut.isPending ? <Loader2 className="h-4 w-4 animate-spin" /> : "Add trigger"}
          </Button>
          {createTriggerMut.error ? (
            <p className="text-sm text-destructive">{createTriggerMut.error.message}</p>
          ) : null}

          <div>
            <p className="mb-2 text-sm font-medium">Subscriptions</p>
            {trgLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
            <ul className="max-h-56 space-y-2 overflow-y-auto text-xs">
              {triggers.map((t) => (
                <li key={t.id} className="rounded border border-admin-border px-2 py-1.5 font-mono">
                  <div className="flex flex-wrap items-center gap-2">
                    <span>
                      {t.trigger_kind} {t.connector_key}/{t.provider_key} · {t.status}
                      {t.last_delivered_at ? ` · last ${t.last_delivered_at}` : ""}
                      {t.last_error ? (
                        <span className="text-destructive"> · {t.last_error}</span>
                      ) : null}
                    </span>
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="h-7 text-xs"
                      disabled={deliverTriggerMut.isPending}
                      onClick={() => void deliverTriggerMut.mutateAsync({ subscriptionId: t.id })}
                    >
                      Deliver now
                    </Button>
                  </div>
                  {t.trigger_kind === "webhook" ? (
                    <p className="mt-1 break-all text-[10px] text-muted-foreground">
                      POST {webhookIngressUrl(t.id)}
                    </p>
                  ) : null}
                </li>
              ))}
            </ul>
          </div>

          <div>
            <p className="mb-2 text-sm font-medium">Delivery log</p>
            {delLoading ? <Loader2 className="h-6 w-6 animate-spin" /> : null}
            <ul className="max-h-48 space-y-1 overflow-y-auto text-xs">
              {deliveries.map((d) => (
                <li key={d.id} className="font-mono">
                  {d.created_at} · {d.outcome} · sub {d.subscription_id.slice(0, 8)}…
                </li>
              ))}
            </ul>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}

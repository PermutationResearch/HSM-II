"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, Plus, Search } from "lucide-react";

import { CrmAccountSheet, CrmNewAccountDialog, CrmTrendBars, crmHealthVariant, formatCrmDate } from "@/app/components/workspace/crm/CrmPanels";
import { CrmSuggestionsPanel } from "@/app/components/workspace/crm/CrmSuggestions";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/app/components/ui/select";
import { Skeleton } from "@/app/components/ui/skeleton";
import { WorkspacePagePattern } from "@/app/components/workspace/WorkspacePagePattern";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import {
  CRM_HEALTH_LABELS,
  CRM_HEALTH_LEVELS,
  CRM_STATUSES,
  EMPTY_CRM_FILTERS,
  buildCrmAcceptWrite,
  buildCrmAccounts,
  buildCrmCaptureAccountPayload,
  buildCrmDismissWrite,
  CRM_CUSTOMER_LOOKUP_LIMIT,
  CRM_DEAL_MAX_PAGES,
  CRM_DEAL_PAGE_SIZE,
  countCrmStatuses,
  crmAccountsToCsv,
  crmCaptureLookupQueries,
  crmDealLoadNotice,
  crmSegments,
  crmSuggestions,
  crmUnverifiedCaptureCount,
  filterCrmAccounts,
  formatCrmMoney,
  loadAllCrmDeals,
  resolveCrmCaptureAccount,
  parseCrmCustomers,
  parseCrmDeals,
  parseCrmEntityActivity,
  parseCrmRequestActivity,
  type CrmActivity,
  type CrmDealEdits,
  type CrmDealLoad,
  type CrmRecordWrite,
  type CrmSuggestion,
  type CrmFilters,
  type CrmHealthLevel,
  type CrmNewAccountPayload,
} from "@/app/lib/crm-model";
import { createWorkspaceRouteState } from "@/app/lib/workspace-page-contract";
import { isJsonValue, isRecordValue, isStringValue, type JsonValue } from "@/app/lib/json-value";

const CUSTOMER_LIMIT = 500;
const ACTIVITY_ENTITY_KINDS = ["orders", "invoices", "tickets"] as const;
const NEW_ACCOUNT_HASH = "#new-account";

class CrmRequestError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

async function getJson(url: string, init?: RequestInit): Promise<JsonValue> {
  const res = await fetch(url, init);
  const raw: unknown = await res.json().catch(() => null);
  const body: JsonValue = isJsonValue(raw) ? raw : null;
  if (!res.ok) {
    const error = isRecordValue(body) && isStringValue(body.error) ? body.error : res.statusText || `HTTP ${res.status}`;
    throw new CrmRequestError(error, res.status);
  }
  return body;
}

type ActivityLoad = { activity: CrmActivity[]; loaded: string[]; failed: string[] };

function isHealthLevel(value: string): value is CrmHealthLevel {
  return CRM_HEALTH_LEVELS.some((level) => level === value);
}

export default function WorkspaceCrmPage() {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const searchRef = useRef<HTMLInputElement>(null);
  const [filters, setFilters] = useState<CrmFilters>(EMPTY_CRM_FILTERS);
  const [serverQuery, setServerQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [newOpen, setNewOpen] = useState(false);
  const base = `/api/company/companies/${companyId}`;

  // Search narrows the server query (debounced) so matches beyond the first page are found.
  useEffect(() => {
    const handle = window.setTimeout(() => setServerQuery(filters.query.trim()), 300);
    return () => window.clearTimeout(handle);
  }, [filters.query]);

  // "/" focuses search; the primary action links to #new-account.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const target = event.target;
      const typing = target instanceof HTMLElement && (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));
      if (event.key === "/" && !typing && !event.metaKey && !event.ctrlKey) {
        event.preventDefault();
        searchRef.current?.focus();
      }
    };
    const onHash = () => {
      if (window.location.hash === NEW_ACCOUNT_HASH) setNewOpen(true);
    };
    onHash();
    window.addEventListener("keydown", onKey);
    window.addEventListener("hashchange", onHash);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("hashchange", onHash);
    };
  }, []);

  const customersQuery = useQuery({
    queryKey: ["hsm", "crm-customers", apiBase, companyId, serverQuery],
    enabled: !!companyId,
    queryFn: async () => {
      const params = new URLSearchParams({ limit: String(CUSTOMER_LIMIT) });
      if (serverQuery) params.set("q", serverQuery);
      return parseCrmCustomers(await getJson(companyOsUrl(apiBase, `${base}/customers?${params}`)));
    },
    retry: (count, error) => !(error instanceof CrmRequestError && error.status === 404) && count < 2,
  });

  const dealsQuery = useQuery({
    queryKey: ["hsm", "crm-deals", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async (): Promise<CrmDealLoad> =>
      loadAllCrmDeals(
        async (after) => {
          const params = new URLSearchParams({ kind: "deal", limit: String(CRM_DEAL_PAGE_SIZE) });
          if (after) params.set("after_id", after);
          return getJson(companyOsUrl(apiBase, `${base}/external-records?${params}`));
        },
        CRM_DEAL_MAX_PAGES,
      ),
    refetchInterval: 60_000,
  });

  const activityQuery = useQuery({
    queryKey: ["hsm", "crm-activity", apiBase, companyId],
    enabled: !!companyId,
    queryFn: async (): Promise<ActivityLoad> => {
      const sources = [
        ...ACTIVITY_ENTITY_KINDS.map((kind) => ({
          label: kind,
          load: async () => parseCrmEntityActivity(await getJson(companyOsUrl(apiBase, `${base}/intelligence/business-data/entities/${kind}`))),
        })),
        {
          label: "requests",
          load: async () => parseCrmRequestActivity(await getJson(companyOsUrl(apiBase, `${base}/customer-requests?limit=500`))),
        },
      ];
      const settled = await Promise.allSettled(sources.map((source) => source.load()));
      const result: ActivityLoad = { activity: [], loaded: [], failed: [] };
      settled.forEach((outcome, index) => {
        if (outcome.status === "fulfilled") {
          result.activity.push(...outcome.value);
          result.loaded.push(sources[index].label);
        } else {
          result.failed.push(sources[index].label);
        }
      });
      return result;
    },
    refetchInterval: 60_000,
  });

  const accounts = useMemo(
    () => buildCrmAccounts(customersQuery.data ?? [], dealsQuery.data?.deals ?? [], activityQuery.data?.activity ?? [], Date.now()),
    [customersQuery.data, dealsQuery.data, activityQuery.data],
  );
  // The server already applied the text search; re-applying it client-side keeps the table consistent while typing.
  const visible = useMemo(() => filterCrmAccounts(accounts, filters), [accounts, filters]);
  const statusCounts = useMemo(() => countCrmStatuses(accounts), [accounts]);
  const segments = useMemo(() => crmSegments(accounts), [accounts]);
  const selected = accounts.find((account) => account.customer.id === selectedId) ?? null;
  // Review decisions live among the deals, so a truncated load must not present prospects as new.
  const reviewComplete = !!dealsQuery.data && !dealsQuery.data.truncated;
  const suggestions = useMemo(
    () => (dealsQuery.data ? crmSuggestions(dealsQuery.data.deals, Date.now(), { reviewComplete }) : []),
    [dealsQuery.data, reviewComplete],
  );
  const reviewNotice = useMemo(
    () => (dealsQuery.data ? crmDealLoadNotice(dealsQuery.data, crmUnverifiedCaptureCount(dealsQuery.data.deals, reviewComplete)) : null),
    [dealsQuery.data, reviewComplete],
  );

  const customersMissing = customersQuery.error instanceof CrmRequestError && customersQuery.error.status === 404;
  const atLimit = (customersQuery.data?.length ?? 0) >= CUSTOMER_LIMIT;
  const atRisk = accounts.filter((account) => account.health.level === "at_risk").length;

  const exportCsv = () => {
    const blob = new Blob([crmAccountsToCsv(visible)], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `crm-accounts-${new Date().toISOString().slice(0, 10)}.csv`;
    link.click();
    URL.revokeObjectURL(url);
  };

  const createAccount = async (payload: CrmNewAccountPayload) => {
    const body = await getJson(companyOsUrl(apiBase, `${base}/customers`), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const created = parseCrmCustomers({ customers: [isRecordValue(body) ? (body.customer ?? null) : null] })[0];
    await queryClient.invalidateQueries({ queryKey: ["hsm", "crm-customers", apiBase, companyId] });
    if (created) setSelectedId(created.id);
  };

  const refreshCrm = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["hsm", "crm-customers", apiBase, companyId] }),
      queryClient.invalidateQueries({ queryKey: ["hsm", "crm-deals", apiBase, companyId] }),
    ]);
  };

  const putDealRecord = (write: CrmRecordWrite) =>
    getJson(companyOsUrl(apiBase, `${base}/external-records/deal/${encodeURIComponent(write.externalRef)}`), {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(write.body),
    });

  // Accepting links the deal to an existing account (same email or name) or
  // creates a prospect account first, so the deal joins the account by name.
  const acceptSuggestion = async (suggestion: CrmSuggestion, edits: CrmDealEdits) => {
    // Targeted searches instead of a capped list: a saturated search could hide the
    // existing account, so "none" is only trusted when every search came back short.
    const found = await Promise.all(
      crmCaptureLookupQueries(suggestion.capture, edits.title).map(async (q) => {
        const params = new URLSearchParams({ limit: String(CRM_CUSTOMER_LOOKUP_LIMIT), q });
        return parseCrmCustomers(await getJson(companyOsUrl(apiBase, `${base}/customers?${params}`)));
      }),
    );
    const lookup = resolveCrmCaptureAccount(suggestion.capture, found, CRM_CUSTOMER_LOOKUP_LIMIT, edits.title);
    if (lookup.status === "unverified") throw new Error(lookup.message);
    let account = lookup.status === "found" ? lookup.account : null;
    if (!account) {
      const validation = buildCrmCaptureAccountPayload(suggestion.capture, edits.title);
      if (!validation.ok) throw new Error(validation.message);
      const created = await getJson(companyOsUrl(apiBase, `${base}/customers`), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(validation.payload),
      });
      account = parseCrmCustomers({ customers: [isRecordValue(created) ? (created.customer ?? null) : null] })[0] ?? null;
      if (!account) throw new Error("The account was not returned after creation.");
    }
    await putDealRecord(buildCrmAcceptWrite(suggestion, edits, account.name));
    await refreshCrm();
  };

  const dismissSuggestion = async (suggestion: CrmSuggestion) => {
    await putDealRecord(buildCrmDismissWrite(suggestion));
    await refreshCrm();
  };

  const setNewAccountOpen = (open: boolean) => {
    setNewOpen(open);
    if (!open && window.location.hash === NEW_ACCOUNT_HASH) {
      window.history.replaceState(null, "", window.location.pathname + window.location.search);
    }
  };

  const routeState = createWorkspaceRouteState({
    kind: !companyId ? "needs_input" : customersMissing ? "blocked" : customersQuery.error || dealsQuery.error || activityQuery.data?.failed.length ? "degraded" : "ready",
    label: !companyId ? "Needs company" : customersMissing ? "Unavailable" : customersQuery.error ? "Error" : dealsQuery.error || activityQuery.data?.failed.length ? "Partial" : "Ready",
    detail: !companyId
      ? "Select a company to open its CRM."
      : customersMissing
        ? "This Company OS build does not include the customer routes (email-control-plane family)."
        : customersQuery.error
          ? `Accounts could not load: ${customersQuery.error.message}`
          : `${accounts.length} account${accounts.length === 1 ? "" : "s"}${atRisk ? `, ${atRisk} at risk` : ""}${suggestions.length ? `, ${suggestions.length} suggested from email` : ""}.`,
    primaryAction: {
      label: "New account",
      href: `/workspace/crm${NEW_ACCOUNT_HASH}`,
      disabledReason: !companyId ? "Select a company first." : customersMissing ? "Customer routes are not in this build." : undefined,
    },
    requirements: [
      { label: "Company selected", met: !!companyId },
      { label: "Customer routes available", met: !!companyId && !customersMissing && !customersQuery.error },
      { label: "Governed writes", met: true, detail: "New accounts go through POST /customers with authority checks and a receipt." },
    ],
    evidence: [
      { label: "Accounts", available: accounts.length > 0, detail: atLimit ? `First ${CUSTOMER_LIMIT} by last update; search to narrow.` : `${accounts.length} loaded from company customers.` },
      {
        label: "Deals",
        available: !!dealsQuery.data,
        detail: dealsQuery.error
          ? `Not loaded: ${dealsQuery.error.message}`
          : `${dealsQuery.data?.deals.length ?? 0} deal records${dealsQuery.data?.truncated ? " (incomplete: paging stopped early, so capture review is paused)" : ""}, matched by counterparty name.`,
      },
      {
        label: "Email capture",
        available: (dealsQuery.data?.deals ?? []).some((deal) => deal.sourceSystem === "email-capture"),
        detail: `${suggestions.length} suggestion${suggestions.length === 1 ? "" : "s"} waiting for review. Captures come from the crm-email-capture worker.`,
      },
      {
        label: "Activity",
        available: !!activityQuery.data?.loaded.length,
        detail: activityQuery.data
          ? `Loaded ${activityQuery.data.loaded.join(", ") || "nothing"}${activityQuery.data.failed.length ? `; unavailable: ${activityQuery.data.failed.join(", ")}` : ""}. Orders, invoices, and tickets are the latest 100 of each.`
          : "Loading orders, invoices, tickets, and requests.",
      },
    ],
    recovery: [
      { label: "Connect a CRM source", href: "/workspace/business-data", detail: "Sync customers, orders, invoices, and tickets from an external system." },
      { label: "Open connectors", href: "/workspace/credentials", detail: "Credentials for CRM, finance, and support systems." },
    ],
  });

  return (
    <WorkspacePagePattern
      eyebrow="Customers"
      title="CRM"
      description="Accounts, pipeline, and activity from the records Company OS already holds: customers, deals, orders, invoices, tickets, and requests."
      routeState={routeState}
    >
      <div className="space-y-3" data-testid="crm-workspace">
        <CrmSuggestionsPanel suggestions={suggestions} notice={reviewNotice} onAccept={acceptSuggestion} onDismiss={dismissSuggestion} />

        <div className="flex flex-wrap items-center gap-2">
          <div className="relative min-w-[220px] flex-1">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              ref={searchRef}
              value={filters.query}
              onChange={(event) => setFilters((current) => ({ ...current, query: event.target.value }))}
              placeholder="Search name, organization, email…  ( / )"
              aria-label="Search accounts"
              className="pl-8"
              data-testid="crm-search"
            />
          </div>
          <Select value={filters.segment} onValueChange={(segment) => setFilters((current) => ({ ...current, segment }))}>
            <SelectTrigger className="w-[150px]" aria-label="Filter by segment">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">All segments</SelectItem>
              {segments.map((segment) => (
                <SelectItem key={segment} value={segment}>
                  {segment}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Select
            value={filters.health}
            onValueChange={(health) => setFilters((current) => ({ ...current, health: isHealthLevel(health) ? health : "all" }))}
          >
            <SelectTrigger className="w-[150px]" aria-label="Filter by health">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">Any health</SelectItem>
              {CRM_HEALTH_LEVELS.map((level) => (
                <SelectItem key={level} value={level}>
                  {CRM_HEALTH_LABELS[level]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Button variant="outline" size="sm" onClick={exportCsv} disabled={visible.length === 0} data-testid="crm-export">
            <Download className="size-4" />
            Export CSV
          </Button>
          <Button size="sm" onClick={() => setNewOpen(true)} disabled={!companyId || customersMissing} data-testid="crm-new-account">
            <Plus className="size-4" />
            New account
          </Button>
        </div>

        <div role="tablist" aria-label="Filter by status" className="flex flex-wrap gap-1.5">
          {(["all", ...CRM_STATUSES] as const).map((status) => (
            <Button
              key={status}
              role="tab"
              aria-selected={filters.status === status}
              variant={filters.status === status ? "secondary" : "ghost"}
              size="sm"
              className="h-7 gap-1.5 px-2.5 text-xs capitalize"
              onClick={() => setFilters((current) => ({ ...current, status }))}
            >
              {status}
              <span className="font-mono text-[10px] text-muted-foreground">{statusCounts[status]}</span>
            </Button>
          ))}
        </div>

        <div className="overflow-x-auto rounded-md border border-admin-border">
          <table className="w-full min-w-[760px] text-sm" data-testid="crm-accounts-table">
            <thead className="bg-muted/40 text-left font-mono text-[10px] uppercase tracking-[0.08em] text-muted-foreground">
              <tr>
                <th scope="col" className="px-3 py-2 font-normal">Account</th>
                <th scope="col" className="px-3 py-2 font-normal">Status</th>
                <th scope="col" className="px-3 py-2 font-normal">Segment</th>
                <th scope="col" className="px-3 py-2 text-right font-normal">Open deals</th>
                <th scope="col" className="px-3 py-2 text-right font-normal">Pipeline</th>
                <th scope="col" className="px-3 py-2 font-normal">Activity</th>
                <th scope="col" className="px-3 py-2 font-normal">Last activity</th>
                <th scope="col" className="px-3 py-2 font-normal">Health</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-admin-border">
              {customersQuery.isLoading
                ? Array.from({ length: 5 }, (_, index) => (
                    <tr key={index}>
                      <td colSpan={8} className="px-3 py-2">
                        <Skeleton className="h-6 w-full" />
                      </td>
                    </tr>
                  ))
                : visible.map((account) => (
                    <tr
                      key={account.customer.id}
                      className="cursor-pointer hover:bg-muted/40 focus-visible:bg-muted/40 focus-visible:outline-none"
                      tabIndex={0}
                      onClick={() => setSelectedId(account.customer.id)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter" || event.key === " ") {
                          event.preventDefault();
                          setSelectedId(account.customer.id);
                        }
                      }}
                      aria-label={`Open ${account.customer.name}`}
                    >
                      <td className="px-3 py-2">
                        <p className="font-medium">{account.customer.name}</p>
                        <p className="text-xs text-muted-foreground">{account.customer.organization ?? account.customer.email ?? "—"}</p>
                      </td>
                      <td className="px-3 py-2">
                        <Badge variant="outline" className="font-mono text-[10px]">{account.customer.status}</Badge>
                      </td>
                      <td className="px-3 py-2 text-muted-foreground">{account.customer.segment ?? "—"}</td>
                      <td className="px-3 py-2 text-right tabular-nums">
                        {account.pipeline.open}
                        {account.pipeline.overdue ? <span className="ml-1 text-xs text-destructive">({account.pipeline.overdue} late)</span> : null}
                      </td>
                      <td className="px-3 py-2 text-right tabular-nums">{formatCrmMoney(account.pipeline.openValueCents)}</td>
                      <td className="px-3 py-2">
                        <CrmTrendBars trend={account.trend} compact />
                      </td>
                      <td className="px-3 py-2 text-muted-foreground">{formatCrmDate(account.lastActivityAt)}</td>
                      <td className="px-3 py-2">
                        <Badge variant={crmHealthVariant(account.health.level)} className="font-mono text-[10px]" title={account.health.reasons.join("; ")}>
                          {CRM_HEALTH_LABELS[account.health.level]}
                        </Badge>
                      </td>
                    </tr>
                  ))}
            </tbody>
          </table>
          {!customersQuery.isLoading && visible.length === 0 ? (
            <p className="p-6 text-center text-sm text-muted-foreground" data-testid="crm-empty">
              {customersMissing
                ? "Customer routes are not part of this Company OS build."
                : accounts.length === 0
                  ? filters.query
                    ? "No accounts match this search."
                    : "No accounts yet. Create one, or connect a CRM source under Business Data."
                  : "No accounts match these filters."}
            </p>
          ) : null}
        </div>
        <p className="text-xs text-muted-foreground">
          Showing {visible.length} of {accounts.length}
          {atLimit ? ` (first ${CUSTOMER_LIMIT} by last update; search to narrow)` : ""}. Health is rule-based: past-due deals or churned status
          mark an account at risk; open deals or activity in the last 30 days mark it engaged.
        </p>
      </div>

      <CrmAccountSheet
        account={selected}
        onOpenChange={(open) => {
          if (!open) setSelectedId(null);
        }}
      />
      <CrmNewAccountDialog open={newOpen} onOpenChange={setNewAccountOpen} accounts={accounts} onCreate={createAccount} />
    </WorkspacePagePattern>
  );
}

"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Search } from "lucide-react";

import { CrmAccountSheet, CrmNewAccountDialog } from "@/app/components/workspace/crm/CrmPanels";
import { CrmSuggestionsPanel } from "@/app/components/workspace/crm/CrmSuggestions";
import { CrmAccountsTable, CrmDealsTable } from "@/app/components/workspace/crm/CrmTable";
import { CrmCommandMenu, CrmToolbar } from "@/app/components/workspace/crm/CrmToolbar";
import { Button } from "@/app/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/app/components/ui/popover";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { companyOsUrl } from "@/app/lib/company-api-url";
import {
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
  crmDealRows,
  crmOwners,
  crmPipelineTotals,
  crmSegments,
  crmCaptureLookupQueries,
  crmDealLoadNotice,
  crmSuggestions,
  crmUnverifiedCaptureCount,
  filterCrmAccounts,
  formatCrmMoney,
  isOpenCrmDeal,
  loadAllCrmDeals,
  resolveCrmCaptureAccount,
  parseCrmCustomers,
  parseCrmDeals,
  parseCrmEntityActivity,
  parseCrmRequestActivity,
  sortCrmAccounts,
  type CrmActivity,
  type CrmDealLoad,
  type CrmDealEdits,
  type CrmRecordWrite,
  type CrmSuggestion,
  type CrmFilters,
  type CrmNewAccountPayload,
} from "@/app/lib/crm-model";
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
type CrmTab = "accounts" | "deals";

export default function WorkspaceCrmPage() {
  const { apiBase, companyId } = useWorkspace();
  const queryClient = useQueryClient();
  const searchRef = useRef<HTMLInputElement>(null);
  const [filters, setFilters] = useState<CrmFilters>(EMPTY_CRM_FILTERS);
  const [serverQuery, setServerQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [newOpen, setNewOpen] = useState(false);
  const [selection, setSelection] = useState<ReadonlySet<string>>(new Set());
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
  const visible = useMemo(() => sortCrmAccounts(filterCrmAccounts(accounts, filters), filters.sort), [accounts, filters]);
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

  // Export the selected rows when there is a selection, otherwise every row in view.
  const exportCsv = () => {
    const chosen = visible.filter((account) => selection.has(account.customer.id));
    const blob = new Blob([crmAccountsToCsv(chosen.length ? chosen : visible)], { type: "text/csv;charset=utf-8" });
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

  const [tab, setTab] = useState<CrmTab>("accounts");
  const [paletteOpen, setPaletteOpen] = useState(false);

  const owners = useMemo(() => crmOwners(accounts), [accounts]);
  const dealRows = useMemo(() => crmDealRows(dealsQuery.data?.deals ?? [], accounts), [dealsQuery.data, accounts]);
  const totals = useMemo(() => crmPipelineTotals(visible), [visible]);
  const selectedInView = visible.filter((account) => selection.has(account.customer.id));
  const openDealCount = dealRows.filter((row) => isOpenCrmDeal(row.deal)).length;

  const toggleOne = (id: string) =>
    setSelection((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  const toggleAll = () =>
    setSelection((current) =>
      visible.length > 0 && visible.every((account) => current.has(account.customer.id)) ? new Set() : new Set(visible.map((account) => account.customer.id)),
    );

  const status = !companyId
    ? { label: "Needs company", tone: "bg-muted-foreground" }
    : customersMissing
      ? { label: "Unavailable", tone: "bg-destructive" }
      : customersQuery.error
        ? { label: "Error", tone: "bg-destructive" }
        : dealsQuery.error || activityQuery.data?.failed.length
          ? { label: "Partial", tone: "bg-amber-500" }
          : { label: "Live", tone: "bg-emerald-500" };
  const newDisabledReason = !companyId ? "Select a company first." : customersMissing ? "Customer routes are not in this build." : undefined;
  const emptyAccounts = !companyId
    ? "Select a company to open its CRM."
    : customersMissing
      ? "Customer routes are not part of this Company OS build."
      : customersQuery.error
        ? `Accounts could not load: ${customersQuery.error.message}`
        : accounts.length === 0
          ? filters.query
            ? "No accounts match this search."
            : "No accounts yet. Create one, accept a suggested deal above, or connect a CRM source under Business Data."
          : "No accounts match these filters.";

  const sources = [
    { label: "Accounts", ok: !customersQuery.error && !!customersQuery.data, detail: atLimit ? `First ${CUSTOMER_LIMIT} by last update; search to narrow.` : `${accounts.length} from company customers.` },
    {
      label: "Deals",
      ok: !!dealsQuery.data,
      detail: dealsQuery.error
        ? `Not loaded: ${dealsQuery.error.message}`
        : `${dealsQuery.data?.deals.length ?? 0} deal records${dealsQuery.data?.truncated ? " (incomplete: paging stopped early, so capture review is paused)" : ""}, matched by counterparty name.`,
    },
    { label: "Email capture", ok: suggestions.length > 0, detail: `${suggestions.length} suggestion${suggestions.length === 1 ? "" : "s"} waiting for review, from the crm-email-capture worker.` },
    {
      label: "Activity",
      ok: !!activityQuery.data?.loaded.length,
      detail: activityQuery.data
        ? `Loaded ${activityQuery.data.loaded.join(", ") || "nothing"}${activityQuery.data.failed.length ? `; unavailable: ${activityQuery.data.failed.join(", ")}` : ""}. Latest 100 orders, invoices, and tickets.`
        : "Loading orders, invoices, tickets, and requests.",
    },
  ];

  return (
    <section aria-labelledby="crm-title" className="flex min-h-0 flex-col" data-testid="crm-workspace">
      <header className="border-b border-admin-border">
        <div className="flex items-center justify-between gap-3 px-4 py-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <h1 id="crm-title" className="text-base font-semibold">
              CRM
            </h1>
            <Popover>
              <PopoverTrigger asChild>
                <button
                  type="button"
                  className="inline-flex h-6 items-center gap-1.5 rounded-full border border-admin-border bg-muted/50 px-2.5 text-[11px] font-medium"
                  aria-label={`Data status: ${status.label}. Show sources.`}
                >
                  <span className={`size-1.5 rounded-full ${status.tone}`} />
                  {status.label}
                </button>
              </PopoverTrigger>
              <PopoverContent align="start" className="w-[340px] p-3 text-xs">
                <p className="mb-2 text-[13px] font-medium">Where these numbers come from</p>
                <ul className="space-y-2">
                  {sources.map((source) => (
                    <li key={source.label} className="flex gap-2">
                      <span className={`mt-1 size-1.5 shrink-0 rounded-full ${source.ok ? "bg-emerald-500" : "bg-muted-foreground/40"}`} />
                      <span>
                        <span className="font-medium">{source.label}.</span> <span className="text-muted-foreground">{source.detail}</span>
                      </span>
                    </li>
                  ))}
                </ul>
                <p className="mt-3 border-t border-admin-border pt-2 text-muted-foreground">
                  Health is rule-based: past-due deals or churned status mark an account at risk; open deals or activity in the last 30 days mark it
                  engaged. Connect sources under{" "}
                  <Link href="/workspace/business-data" className="underline underline-offset-2">
                    Business Data
                  </Link>
                  .
                </p>
              </PopoverContent>
            </Popover>
          </div>
          <Button variant="outline" size="sm" className="h-8 gap-2 text-xs text-muted-foreground" onClick={() => setPaletteOpen(true)} aria-label="Search the CRM">
            <Search className="size-3.5" />
            <span className="hidden sm:inline">Search accounts &amp; deals</span>
          </Button>
        </div>
        <div role="tablist" aria-label="CRM views" className="flex gap-4 px-4">
          {(
            [
              ["accounts", "Accounts", accounts.length],
              ["deals", "Deals", openDealCount],
            ] as const
          ).map(([value, label, count]) => (
            <button
              key={value}
              type="button"
              role="tab"
              aria-selected={tab === value}
              onClick={() => setTab(value)}
              className={`-mb-px border-b-2 pb-2 text-[13px] ${tab === value ? "border-foreground font-medium text-foreground" : "border-transparent text-muted-foreground hover:text-foreground"}`}
            >
              {label}
              <span className="ml-1.5 font-mono text-[10px] text-muted-foreground">{count}</span>
            </button>
          ))}
        </div>
      </header>

      {suggestions.length ? (
        <div className="border-b border-admin-border px-4 py-3">
          <CrmSuggestionsPanel suggestions={suggestions} notice={reviewNotice} onAccept={acceptSuggestion} onDismiss={dismissSuggestion} />
        </div>
      ) : null}

      {tab === "accounts" ? (
        <>
          <CrmToolbar
            searchRef={searchRef}
            filters={filters}
            setFilters={setFilters}
            owners={owners}
            segments={segments}
            statusCounts={statusCounts}
            selectedCount={selectedInView.length}
            exportDisabled={visible.length === 0}
            onExport={exportCsv}
            newDisabledReason={newDisabledReason}
            onNew={() => setNewOpen(true)}
          />
          <div className="relative flex max-h-[calc(100vh-15rem)] min-h-[320px] flex-col">
            <CrmAccountsTable
              accounts={visible}
              loading={customersQuery.isLoading && !!companyId}
              selected={selection}
              activeId={selectedId}
              onToggle={toggleOne}
              onToggleAll={toggleAll}
              onOpen={setSelectedId}
              onOwner={(owner) => setFilters((current) => ({ ...current, owner }))}
              empty={emptyAccounts}
            />
          </div>
          <footer className="flex flex-wrap items-center gap-x-6 gap-y-1 border-t border-admin-border px-4 py-2.5 text-xs text-muted-foreground">
            <span>
              <span className="font-medium text-foreground tabular-nums">{visible.length}</span> of {accounts.length} accounts in view
              {selectedInView.length ? ` · ${selectedInView.length} selected` : ""}
            </span>
            <span>
              Open pipeline <span className="font-medium text-foreground tabular-nums">{formatCrmMoney(totals.openValueCents)}</span>
            </span>
            <span>
              Open deals <span className="font-medium text-foreground tabular-nums">{totals.open}</span>
            </span>
            {atRisk ? <span className="text-destructive">{atRisk} at risk</span> : null}
          </footer>
        </>
      ) : (
        <>
          <div className="relative mt-px flex max-h-[calc(100vh-12rem)] min-h-[320px] flex-col">
            <CrmDealsTable
              rows={dealRows}
              loading={dealsQuery.isLoading && !!companyId}
              onOpenAccount={setSelectedId}
              empty={
                dealsQuery.error
                  ? `Deals could not load: ${dealsQuery.error.message}`
                  : "No confirmed deals yet. Accepted email suggestions and synced CRM deals show up here."
              }
            />
          </div>
          <footer className="border-t border-admin-border px-4 py-2.5 text-xs text-muted-foreground">
            {openDealCount} open of {dealRows.length} confirmed deals. Unreviewed email suggestions stay out of this list until accepted.
          </footer>
        </>
      )}

      <CrmAccountSheet
        account={selected}
        onOpenChange={(open) => {
          if (!open) setSelectedId(null);
        }}
      />
      <CrmNewAccountDialog open={newOpen} onOpenChange={setNewAccountOpen} accounts={accounts} onCreate={createAccount} />
      <CrmCommandMenu
        open={paletteOpen}
        onOpenChange={setPaletteOpen}
        accounts={accounts}
        deals={dealRows}
        onOpenAccount={setSelectedId}
        onNew={newDisabledReason ? null : () => setNewOpen(true)}
        onExport={visible.length ? exportCsv : null}
        onTab={setTab}
      />
    </section>
  );
}

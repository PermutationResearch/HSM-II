"use client";

import { ArrowDownWideNarrow, ChevronDown, Download, Plus, Search, SlidersHorizontal, UserRound } from "lucide-react";

import { Button } from "@/app/components/ui/button";
import {
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
} from "@/app/components/ui/command";
import { Input } from "@/app/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/app/components/ui/dropdown-menu";
import { CrmMonogram } from "@/app/components/workspace/crm/CrmTable";
import {
  CRM_ACTIVITY_WINDOWS,
  CRM_DEAL_STAGES,
  CRM_HEALTH_LABELS,
  CRM_HEALTH_LEVELS,
  CRM_SORTS,
  CRM_SORT_LABELS,
  CRM_STAGE_LABELS,
  CRM_STATUSES,
  isCrmDealStage,
  isCrmStatus,
  type CrmAccount,
  type CrmDealRow,
  type CrmFilters,
  type CrmHealthLevel,
  type CrmSort,
} from "@/app/lib/crm-model";

function isSort(value: string): value is CrmSort {
  return CRM_SORTS.some((sort) => sort === value);
}

function isHealth(value: string): value is CrmHealthLevel {
  return CRM_HEALTH_LEVELS.some((level) => level === value);
}

/** A toolbar dropdown that shows its current value, like "Owner: Rosa". */
function FilterMenu({
  icon,
  label,
  value,
  active,
  children,
}: {
  icon?: React.ReactNode;
  label: string;
  value: string;
  active: boolean;
  children: React.ReactNode;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button variant="outline" size="sm" className={`h-8 gap-1.5 px-2.5 text-xs font-normal ${active ? "border-primary/40 bg-primary/[0.06]" : ""}`}>
          {icon}
          <span className="text-muted-foreground">{label}</span>
          <span className="max-w-[140px] truncate font-medium">{value}</span>
          <ChevronDown className="size-3.5 text-muted-foreground" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-[200px]">
        {children}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export function CrmToolbar({
  searchRef,
  filters,
  setFilters,
  owners,
  segments,
  statusCounts,
  selectedCount,
  exportDisabled,
  onExport,
  newDisabledReason,
  onNew,
}: {
  searchRef: React.RefObject<HTMLInputElement>;
  filters: CrmFilters;
  setFilters: (update: (current: CrmFilters) => CrmFilters) => void;
  owners: string[];
  segments: string[];
  statusCounts: Record<string, number>;
  selectedCount: number;
  exportDisabled: boolean;
  onExport: () => void;
  newDisabledReason: string | undefined;
  onNew: () => void;
}) {
  const set = <K extends keyof CrmFilters>(key: K, value: CrmFilters[K]) => setFilters((current) => ({ ...current, [key]: value }));
  const moreActive = [filters.status !== "all", filters.segment !== "all", filters.health !== "all"].filter(Boolean).length;

  return (
    <div className="flex flex-wrap items-center gap-1.5 border-b border-admin-border px-4 py-2.5" data-testid="crm-toolbar">
      <div className="relative w-[200px]">
        <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          ref={searchRef}
          value={filters.query}
          onChange={(event) => set("query", event.target.value)}
          placeholder="Filter accounts…  /"
          aria-label="Filter accounts by name, organization, or email"
          className="h-8 pl-7 text-xs"
          data-testid="crm-search"
        />
      </div>
      <FilterMenu icon={<ArrowDownWideNarrow className="size-3.5" />} label="Sort by" value={CRM_SORT_LABELS[filters.sort]} active={false}>
        <DropdownMenuRadioGroup value={filters.sort} onValueChange={(value) => isSort(value) && set("sort", value)}>
          {CRM_SORTS.map((sort) => (
            <DropdownMenuRadioItem key={sort} value={sort}>
              {CRM_SORT_LABELS[sort]}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </FilterMenu>

      <FilterMenu icon={<UserRound className="size-3.5" />} label="Owner" value={filters.owner === "all" ? "All owners" : filters.owner} active={filters.owner !== "all"}>
        <DropdownMenuRadioGroup value={filters.owner} onValueChange={(value) => set("owner", value)}>
          <DropdownMenuRadioItem value="all">All owners</DropdownMenuRadioItem>
          {owners.length ? <DropdownMenuSeparator /> : null}
          {owners.map((owner) => (
            <DropdownMenuRadioItem key={owner} value={owner}>
              {owner}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        {owners.length === 0 ? <p className="px-2 py-1.5 text-xs text-muted-foreground">No deal names an owner yet.</p> : null}
      </FilterMenu>

      <FilterMenu label="Stage" value={filters.stage === "all" ? "Any" : CRM_STAGE_LABELS[filters.stage]} active={filters.stage !== "all"}>
        <DropdownMenuRadioGroup value={filters.stage} onValueChange={(value) => set("stage", isCrmDealStage(value) ? value : "all")}>
          <DropdownMenuRadioItem value="all">Any stage</DropdownMenuRadioItem>
          <DropdownMenuSeparator />
          {CRM_DEAL_STAGES.map((stage) => (
            <DropdownMenuRadioItem key={stage} value={stage}>
              {CRM_STAGE_LABELS[stage]}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </FilterMenu>

      <FilterMenu
        label="Last activity"
        value={filters.activityDays === null ? "Any time" : `${filters.activityDays} days`}
        active={filters.activityDays !== null}
      >
        <DropdownMenuRadioGroup
          value={filters.activityDays === null ? "any" : String(filters.activityDays)}
          onValueChange={(value) => set("activityDays", value === "any" ? null : Number(value))}
        >
          <DropdownMenuRadioItem value="any">Any time</DropdownMenuRadioItem>
          {CRM_ACTIVITY_WINDOWS.map((days) => (
            <DropdownMenuRadioItem key={days} value={String(days)}>
              Last {days} days
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </FilterMenu>

      <FilterMenu icon={<SlidersHorizontal className="size-3.5" />} label="More" value={moreActive ? `${moreActive} on` : "Status, segment, health"} active={moreActive > 0}>
        <DropdownMenuLabel className="text-[11px] text-muted-foreground">Status</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={filters.status} onValueChange={(value) => set("status", isCrmStatus(value) ? value : "all")}>
          {(["all", ...CRM_STATUSES] as const).map((status) => (
            <DropdownMenuRadioItem key={status} value={status} className="capitalize">
              {status}
              <span className="ml-auto pl-3 font-mono text-[10px] text-muted-foreground">{statusCounts[status] ?? 0}</span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-[11px] text-muted-foreground">Segment</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={filters.segment} onValueChange={(value) => set("segment", value)}>
          <DropdownMenuRadioItem value="all">All segments</DropdownMenuRadioItem>
          {segments.map((segment) => (
            <DropdownMenuRadioItem key={segment} value={segment}>
              {segment}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        <DropdownMenuSeparator />
        <DropdownMenuLabel className="text-[11px] text-muted-foreground">Health</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={filters.health} onValueChange={(value) => set("health", isHealth(value) ? value : "all")}>
          <DropdownMenuRadioItem value="all">Any health</DropdownMenuRadioItem>
          {CRM_HEALTH_LEVELS.map((level) => (
            <DropdownMenuRadioItem key={level} value={level}>
              {CRM_HEALTH_LABELS[level]}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </FilterMenu>

      <div className="ml-auto flex items-center gap-1.5">
        <Button variant="outline" size="sm" className="h-8 text-xs" onClick={onExport} disabled={exportDisabled} data-testid="crm-export">
          <Download className="size-3.5" />
          {selectedCount ? `Export ${selectedCount}` : "Export"}
        </Button>
        <Button size="sm" className="h-8 text-xs" onClick={onNew} disabled={!!newDisabledReason} title={newDisabledReason} data-testid="crm-new-account">
          <Plus className="size-3.5" />
          New account
        </Button>
      </div>
    </div>
  );
}

export function CrmCommandMenu({
  open,
  onOpenChange,
  accounts,
  deals,
  onOpenAccount,
  onNew,
  onExport,
  onTab,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  accounts: CrmAccount[];
  deals: CrmDealRow[];
  onOpenAccount: (id: string) => void;
  onNew: (() => void) | null;
  onExport: (() => void) | null;
  onTab: (tab: "accounts" | "deals") => void;
}) {
  const run = (action: () => void) => {
    onOpenChange(false);
    action();
  };
  return (
    <CommandDialog open={open} onOpenChange={onOpenChange} title="Search the CRM" description="Find an account or deal, or run an action.">
      <CommandInput placeholder="Search accounts, deals, owners…" />
      <CommandList>
        <CommandEmpty>No matches.</CommandEmpty>
        {accounts.length ? (
          <CommandGroup heading="Accounts">
            {accounts.slice(0, 50).map((account) => (
              <CommandItem
                key={account.customer.id}
                value={`${account.customer.name} ${account.customer.organization ?? ""} ${account.customer.email ?? ""} ${account.customer.id}`}
                onSelect={() => run(() => onOpenAccount(account.customer.id))}
              >
                <CrmMonogram name={account.customer.name} />
                <span className="truncate">{account.customer.name}</span>
                <span className="ml-auto truncate text-xs text-muted-foreground">{account.customer.organization ?? account.customer.status}</span>
              </CommandItem>
            ))}
          </CommandGroup>
        ) : null}
        {deals.length ? (
          <CommandGroup heading="Deals">
            {deals.slice(0, 50).map(({ deal, accountId, accountName }) => (
              <CommandItem
                key={deal.id}
                value={`${deal.title} ${accountName ?? deal.counterparty ?? ""} ${deal.owner ?? ""} ${deal.id}`}
                disabled={!accountId}
                onSelect={() => accountId && run(() => onOpenAccount(accountId))}
              >
                <span className="truncate">{deal.title}</span>
                <span className="ml-auto truncate text-xs text-muted-foreground">{accountName ?? deal.counterparty ?? "No account"}</span>
              </CommandItem>
            ))}
          </CommandGroup>
        ) : null}
        <CommandSeparator />
        <CommandGroup heading="Actions">
          {onNew ? <CommandItem onSelect={() => run(onNew)}>New account</CommandItem> : null}
          {onExport ? <CommandItem onSelect={() => run(onExport)}>Export accounts in view as CSV</CommandItem> : null}
          <CommandItem onSelect={() => run(() => onTab("accounts"))}>Show accounts</CommandItem>
          <CommandItem onSelect={() => run(() => onTab("deals"))}>Show deals</CommandItem>
        </CommandGroup>
      </CommandList>
    </CommandDialog>
  );
}

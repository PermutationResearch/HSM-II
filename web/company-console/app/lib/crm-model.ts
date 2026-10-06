import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

/**
 * Company OS CRM read model.
 *
 * The CRM is a projection over records Company OS already owns: customers
 * (`company_customers`), deals (external records of kind `deal`), canonical
 * orders / invoices / tickets, and customer requests. Nothing here invents a
 * metric: every number shown is a count or sum of loaded records, and account
 * health is a rule-based label that always carries the reasons behind it.
 */

export const CRM_STATUSES = ["active", "prospect", "churned", "archived"] as const;
export type CrmStatus = (typeof CRM_STATUSES)[number];

const KNOWN_CRM_STATUSES: ReadonlySet<string> = new Set(CRM_STATUSES);

export function isCrmStatus(value: string): value is CrmStatus {
  return KNOWN_CRM_STATUSES.has(value);
}

export const CRM_HEALTH_LEVELS = ["at_risk", "engaged", "quiet", "new"] as const;
export type CrmHealthLevel = (typeof CRM_HEALTH_LEVELS)[number];

export const CRM_HEALTH_LABELS = {
  at_risk: "At risk",
  engaged: "Engaged",
  quiet: "Quiet",
  new: "No history",
} satisfies Record<CrmHealthLevel, string>;

/** Months shown in the per-account activity trend, oldest first. */
export const CRM_TREND_MONTHS = 6;
const ENGAGED_WINDOW_DAYS = 30;
const QUIET_AFTER_DAYS = 90;
const DAY_MS = 86_400_000;

/**
 * Deal statuses that end a deal. Mirrors `CLOSED_STATUSES` in
 * `src/company_os/external_records.rs`; a deal with no status is open.
 */
const CLOSED_DEAL_STATUSES = new Set([
  "done",
  "closed",
  "completed",
  "complete",
  "paid",
  "cancelled",
  "canceled",
  "resolved",
  "fulfilled",
  "void",
  "archived",
  "won",
  "lost",
]);

export type CrmCustomer = {
  id: string;
  name: string;
  email: string | null;
  organization: string | null;
  segment: string | null;
  status: string;
  externalIds: string[];
  lifetimeValue: number | null;
  createdAt: string | null;
  updatedAt: string | null;
};

export type CrmDeal = {
  id: string;
  title: string;
  status: string | null;
  counterparty: string | null;
  owner: string | null;
  dueAt: string | null;
  amountCents: number | null;
  currency: string | null;
  updatedAt: string | null;
};

export type CrmActivityKind = "order" | "invoice" | "ticket" | "request";

export type CrmActivity = {
  id: string;
  kind: CrmActivityKind;
  label: string;
  status: string | null;
  at: string | null;
  customerId: string | null;
  customerExternalId: string | null;
};

export type CrmPipeline = {
  open: number;
  overdue: number;
  won: number;
  lost: number;
  /** Open deal value per currency, in cents. Currencies are never summed together. */
  openValueCents: Record<string, number>;
};

export type CrmHealth = {
  level: CrmHealthLevel;
  reasons: string[];
};

export type CrmAccount = {
  customer: CrmCustomer;
  deals: CrmDeal[];
  activity: CrmActivity[];
  pipeline: CrmPipeline;
  /** Activity count per calendar month, oldest first, `CRM_TREND_MONTHS` long. */
  trend: number[];
  lastActivityAt: string | null;
  health: CrmHealth;
};

export type CrmFilters = {
  query: string;
  status: CrmStatus | "all";
  segment: string | "all";
  health: CrmHealthLevel | "all";
};

export const EMPTY_CRM_FILTERS: CrmFilters = { query: "", status: "all", segment: "all", health: "all" };

function text(value: JsonValue | undefined): string | null {
  return isStringValue(value) && value.trim() ? value.trim() : null;
}

function finiteNumber(value: JsonValue | undefined): number | null {
  if (isNumberValue(value) && Number.isFinite(value)) return value;
  if (isStringValue(value) && value.trim() && Number.isFinite(Number(value))) return Number(value);
  return null;
}

function records(value: JsonValue | undefined): JsonObject[] {
  return Array.isArray(value) ? value.filter((item): item is JsonObject => isRecordValue(item)) : [];
}

function timestamp(value: string | null): number | null {
  if (!value) return null;
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? null : parsed;
}

/** Case-, accent-, and whitespace-insensitive key for matching names across systems. */
export function crmMatchKey(value: string | null | undefined): string {
  return (value ?? "")
    .normalize("NFKD")
    .replace(/[̀-ͯ]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

/** `GET /customers` returns `{ customers: [...] }` with full `company_customers` rows. */
export function parseCrmCustomers(payload: JsonValue): CrmCustomer[] {
  const body = isRecordValue(payload) ? payload : {};
  return records(body.customers).flatMap((row) => {
    const id = text(row.id);
    const name = text(row.name);
    if (!id || !name) return [];
    const externalIds = [text(row.external_ref), text(row.external_id)].filter((value): value is string => !!value);
    return [
      {
        id,
        name,
        email: text(row.email),
        organization: text(row.organization),
        segment: text(row.segment),
        status: text(row.status)?.toLowerCase() ?? "active",
        externalIds: [...new Set(externalIds)],
        lifetimeValue: finiteNumber(row.lifetime_value),
        createdAt: text(row.created_at),
        updatedAt: text(row.updated_at),
      },
    ];
  });
}

/** `GET /external-records?kind=deal` returns `{ records: [...], next_after_id }`. Tombstoned deals are skipped. */
export function parseCrmDeals(payload: JsonValue): CrmDeal[] {
  const body = isRecordValue(payload) ? payload : {};
  return records(body.records).flatMap((row) => {
    const id = text(row.id);
    if (!id || text(row.deleted_at)) return [];
    if ((text(row.kind) ?? "deal") !== "deal") return [];
    return [
      {
        id,
        title: text(row.title) ?? text(row.external_ref) ?? "Untitled deal",
        status: text(row.status)?.toLowerCase() ?? null,
        counterparty: text(row.counterparty),
        owner: text(row.owner),
        dueAt: text(row.due_at),
        amountCents: finiteNumber(row.amount_cents),
        currency: text(row.currency)?.toUpperCase() ?? null,
        updatedAt: text(row.updated_at),
      },
    ];
  });
}

export function nextCrmDealPage(payload: JsonValue): string | null {
  return isRecordValue(payload) ? text(payload.next_after_id) : null;
}

function entityActivityKind(entityKind: string | null): CrmActivityKind | null {
  if (entityKind === "orders") return "order";
  if (entityKind === "invoices") return "invoice";
  if (entityKind === "tickets") return "ticket";
  return null;
}

/** `GET /intelligence/business-data/entities/{orders|invoices|tickets}` returns `{ entity_kind, rows }`. */
export function parseCrmEntityActivity(payload: JsonValue): CrmActivity[] {
  const body = isRecordValue(payload) ? payload : {};
  const kind = entityActivityKind(text(body.entity_kind));
  if (!kind) return [];
  return records(body.rows).flatMap((row) => {
    const id = text(row.id);
    if (!id) return [];
    const ref = text(row.external_id);
    const label = kind === "ticket" ? (text(row.subject) ?? "Support ticket") : `${kind === "order" ? "Order" : "Invoice"}${ref ? ` ${ref}` : ""}`;
    return [
      {
        id: `${kind}:${id}`,
        kind,
        label,
        status: text(row.status)?.toLowerCase() ?? null,
        at: text(row.updated_at),
        customerId: null,
        customerExternalId: text(row.customer_external_id),
      },
    ];
  });
}

/** `GET /customer-requests` returns `{ customer_requests: [{ request, customer }] }`. */
export function parseCrmRequestActivity(payload: JsonValue): CrmActivity[] {
  const body = isRecordValue(payload) ? payload : {};
  return records(body.customer_requests).flatMap((entry) => {
    const request = isRecordValue(entry.request) ? entry.request : null;
    const id = text(request?.id);
    if (!request || !id) return [];
    return [
      {
        id: `request:${id}`,
        kind: "request",
        label: text(request.title) ?? "Customer request",
        status: text(request.status)?.toLowerCase() ?? null,
        at: text(request.created_at),
        customerId: text(request.customer_id),
        customerExternalId: null,
      },
    ];
  });
}

export function isOpenCrmDeal(deal: CrmDeal): boolean {
  return !deal.status || !CLOSED_DEAL_STATUSES.has(deal.status);
}

export function summarizeCrmPipeline(deals: CrmDeal[], now: number): CrmPipeline {
  const pipeline: CrmPipeline = { open: 0, overdue: 0, won: 0, lost: 0, openValueCents: {} };
  for (const deal of deals) {
    if (deal.status === "won") pipeline.won += 1;
    if (deal.status === "lost") pipeline.lost += 1;
    if (!isOpenCrmDeal(deal)) continue;
    pipeline.open += 1;
    const due = timestamp(deal.dueAt);
    if (due !== null && due < now) pipeline.overdue += 1;
    if (deal.amountCents !== null) {
      const currency = deal.currency ?? "—";
      pipeline.openValueCents[currency] = (pipeline.openValueCents[currency] ?? 0) + deal.amountCents;
    }
  }
  return pipeline;
}

/** Activity count per calendar month (UTC), oldest first, ending with the month containing `now`. */
export function crmActivityTrend(activity: CrmActivity[], now: number, months = CRM_TREND_MONTHS): number[] {
  const end = new Date(now);
  const endIndex = end.getUTCFullYear() * 12 + end.getUTCMonth();
  const buckets = Array.from({ length: months }, () => 0);
  for (const item of activity) {
    const at = timestamp(item.at);
    if (at === null || at > now) continue;
    const date = new Date(at);
    const offset = endIndex - (date.getUTCFullYear() * 12 + date.getUTCMonth());
    if (offset >= 0 && offset < months) buckets[months - 1 - offset] += 1;
  }
  return buckets;
}

function latest(values: Array<string | null>): string | null {
  let best: string | null = null;
  let bestAt = -Infinity;
  for (const value of values) {
    const at = timestamp(value);
    if (at !== null && at > bestAt) {
      best = value;
      bestAt = at;
    }
  }
  return best;
}

function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}

/**
 * Rule-based account health. The rules, in order:
 * - at risk: churned, or any open deal is past due;
 * - engaged: an open deal, or any activity in the last 30 days;
 * - quiet: history exists but nothing in the last 90 days;
 * - no history: no deals and no activity loaded for the account.
 */
export function assessCrmHealth(
  customer: CrmCustomer,
  pipeline: CrmPipeline,
  lastActivityAt: string | null,
  hasHistory: boolean,
  now: number,
): CrmHealth {
  const risks: string[] = [];
  if (customer.status === "churned") risks.push("Marked churned");
  if (pipeline.overdue > 0) risks.push(`${plural(pipeline.overdue, "open deal")} past due`);
  if (risks.length > 0) return { level: "at_risk", reasons: risks };

  const lastAt = timestamp(lastActivityAt);
  const daysSince = lastAt === null ? null : Math.floor((now - lastAt) / DAY_MS);
  const engaged: string[] = [];
  if (pipeline.open > 0) engaged.push(`${plural(pipeline.open, "open deal")}`);
  if (daysSince !== null && daysSince <= ENGAGED_WINDOW_DAYS) {
    engaged.push(daysSince === 0 ? "Activity today" : `Activity ${daysSince}d ago`);
  }
  if (engaged.length > 0) return { level: "engaged", reasons: engaged };

  if (!hasHistory) return { level: "new", reasons: ["No deals, orders, invoices, tickets, or requests linked yet"] };
  if (daysSince === null) return { level: "quiet", reasons: ["Linked records carry no dates"] };
  if (daysSince > QUIET_AFTER_DAYS) return { level: "quiet", reasons: [`No activity for ${daysSince} days`] };
  return { level: "quiet", reasons: [`Last activity ${daysSince}d ago, no open deals`] };
}

/**
 * Join loaded records onto customers. Matching is exact and explainable:
 * deals by counterparty = customer name or organization (normalized);
 * orders, invoices, and tickets by `customer_external_id`; requests by customer id.
 */
export function buildCrmAccounts(
  customers: CrmCustomer[],
  deals: CrmDeal[],
  activity: CrmActivity[],
  now: number,
): CrmAccount[] {
  const dealsByKey = new Map<string, CrmDeal[]>();
  for (const deal of deals) {
    const key = crmMatchKey(deal.counterparty);
    if (!key) continue;
    dealsByKey.set(key, [...(dealsByKey.get(key) ?? []), deal]);
  }
  const activityByExternal = new Map<string, CrmActivity[]>();
  const activityByCustomer = new Map<string, CrmActivity[]>();
  for (const item of activity) {
    if (item.customerId) activityByCustomer.set(item.customerId, [...(activityByCustomer.get(item.customerId) ?? []), item]);
    if (item.customerExternalId) {
      activityByExternal.set(item.customerExternalId, [...(activityByExternal.get(item.customerExternalId) ?? []), item]);
    }
  }

  return customers.map((customer) => {
    const keys = new Set([crmMatchKey(customer.name), crmMatchKey(customer.organization)].filter(Boolean));
    const accountDeals = [...keys].flatMap((key) => dealsByKey.get(key) ?? []);
    const uniqueDeals = [...new Map(accountDeals.map((deal) => [deal.id, deal])).values()];
    const linked = [
      ...(activityByCustomer.get(customer.id) ?? []),
      ...customer.externalIds.flatMap((ref) => activityByExternal.get(ref) ?? []),
    ];
    const accountActivity = [...new Map(linked.map((item) => [item.id, item])).values()].sort(
      (a, b) => (timestamp(b.at) ?? 0) - (timestamp(a.at) ?? 0),
    );
    const pipeline = summarizeCrmPipeline(uniqueDeals, now);
    const lastActivityAt = latest([...accountActivity.map((item) => item.at), ...uniqueDeals.map((deal) => deal.updatedAt)]);
    const hasHistory = uniqueDeals.length > 0 || accountActivity.length > 0;
    return {
      customer,
      deals: uniqueDeals,
      activity: accountActivity,
      pipeline,
      trend: crmActivityTrend(accountActivity, now),
      lastActivityAt,
      health: assessCrmHealth(customer, pipeline, lastActivityAt, hasHistory, now),
    };
  });
}

export function crmSegments(accounts: CrmAccount[]): string[] {
  return [...new Set(accounts.map((account) => account.customer.segment).filter((segment): segment is string => !!segment))].sort(
    (a, b) => a.localeCompare(b),
  );
}

export function filterCrmAccounts(accounts: CrmAccount[], filters: CrmFilters): CrmAccount[] {
  const needle = crmMatchKey(filters.query);
  return accounts.filter(({ customer, health }) => {
    if (filters.status !== "all" && customer.status !== filters.status) return false;
    if (filters.segment !== "all" && customer.segment !== filters.segment) return false;
    if (filters.health !== "all" && health.level !== filters.health) return false;
    if (!needle) return true;
    const haystack = crmMatchKey([customer.name, customer.organization, customer.email, customer.segment].filter(Boolean).join(" "));
    return haystack.includes(needle);
  });
}

export function countCrmStatuses(accounts: CrmAccount[]) {
  const counts = { all: accounts.length, active: 0, prospect: 0, churned: 0, archived: 0 };
  for (const { customer } of accounts) {
    if (isCrmStatus(customer.status)) counts[customer.status] += 1;
  }
  return counts;
}

export function formatCrmMoney(valueCents: Record<string, number>): string {
  const entries = Object.entries(valueCents);
  if (entries.length === 0) return "—";
  return entries
    .map(([currency, cents]) => {
      const amount = cents / 100;
      if (currency === "—") return amount.toLocaleString("en-US", { maximumFractionDigits: 2 });
      try {
        return amount.toLocaleString("en-US", { style: "currency", currency, maximumFractionDigits: 0 });
      } catch {
        return `${amount.toLocaleString("en-US", { maximumFractionDigits: 2 })} ${currency}`;
      }
    })
    .join(" + ");
}

/** Neutralize spreadsheet formula injection, then quote per RFC 4180. */
function csvCell(value: string | number | null): string {
  let cell = value === null ? "" : String(value);
  if (/^[=+\-@\t\r]/.test(cell)) cell = `'${cell}`;
  return /[",\n\r]/.test(cell) ? `"${cell.replace(/"/g, '""')}"` : cell;
}

export const CRM_CSV_COLUMNS = [
  "name",
  "organization",
  "email",
  "status",
  "segment",
  "health",
  "open_deals",
  "overdue_deals",
  "open_value",
  "last_activity_at",
  "customer_id",
] as const;

export function crmAccountsToCsv(accounts: CrmAccount[]): string {
  const rows = accounts.map(({ customer, pipeline, health, lastActivityAt }) =>
    [
      customer.name,
      customer.organization,
      customer.email,
      customer.status,
      customer.segment,
      CRM_HEALTH_LABELS[health.level],
      pipeline.open,
      pipeline.overdue,
      Object.keys(pipeline.openValueCents).length ? formatCrmMoney(pipeline.openValueCents) : null,
      lastActivityAt,
      customer.id,
    ]
      .map(csvCell)
      .join(","),
  );
  return [CRM_CSV_COLUMNS.join(","), ...rows].join("\r\n") + "\r\n";
}

export type CrmNewAccountForm = {
  name: string;
  email: string;
  organization: string;
  segment: string;
  status: string;
};

export type CrmNewAccountPayload = {
  name: string;
  email?: string;
  organization?: string;
  segment?: string;
  status: CrmStatus;
  properties: { created_from: "company-os-crm" };
};

export type CrmValidation = { ok: true; payload: CrmNewAccountPayload } | { ok: false; message: string };

const EMAIL_ADDRESS_PATTERN = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

/** Body for the governed `POST /api/company/companies/:id/customers` route. */
export function buildCrmNewAccountPayload(form: CrmNewAccountForm): CrmValidation {
  const name = form.name.trim();
  if (!name) return { ok: false, message: "Account name is required." };
  if (name.length > 200) return { ok: false, message: "Account name must be 200 characters or fewer." };
  const email = form.email.trim();
  if (email && !EMAIL_ADDRESS_PATTERN.test(email)) return { ok: false, message: "Email must look like name@example.com." };
  const status = form.status.trim().toLowerCase();
  if (!isCrmStatus(status)) {
    return { ok: false, message: `Status must be one of ${CRM_STATUSES.join(", ")}.` };
  }
  const payload: CrmNewAccountPayload = {
    name,
    status,
    properties: { created_from: "company-os-crm" },
  };
  if (email) payload.email = email;
  if (form.organization.trim()) payload.organization = form.organization.trim();
  if (form.segment.trim()) payload.segment = form.segment.trim();
  return { ok: true, payload };
}

/** Existing accounts that look like the one being created (same name or email). */
export function findCrmDuplicates(accounts: CrmAccount[], form: CrmNewAccountForm): CrmCustomer[] {
  const name = crmMatchKey(form.name);
  const email = form.email.trim().toLowerCase();
  if (!name && !email) return [];
  return accounts
    .map((account) => account.customer)
    .filter((customer) => (name && crmMatchKey(customer.name) === name) || (email && customer.email?.toLowerCase() === email));
}

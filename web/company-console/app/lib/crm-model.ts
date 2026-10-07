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

/** Deals written by the email capture worker; suggestions until a person reviews them. */
export const CRM_CAPTURE_SOURCE = "email-capture";
/** Deals written by people through this CRM (accepted, edited, or dismissed captures). */
export const CRM_REVIEW_SOURCE = "crm";

export const CRM_DEAL_STAGES = ["lead", "in_discussion", "proposal_sent", "contract_sent", "contract_returned"] as const;
export type CrmDealStage = (typeof CRM_DEAL_STAGES)[number];

export const CRM_STAGE_LABELS = {
  lead: "Lead",
  in_discussion: "In discussion",
  proposal_sent: "Proposal sent",
  contract_sent: "Contract sent",
  contract_returned: "Contract returned",
} satisfies Record<CrmDealStage, string>;

export function isCrmDealStage(value: string | null): value is CrmDealStage {
  return CRM_DEAL_STAGES.some((stage) => stage === value);
}

export function crmStageRank(stage: string | null): number {
  return CRM_DEAL_STAGES.findIndex((candidate) => candidate === stage);
}

export function crmStageLabel(stage: string | null): string {
  return isCrmDealStage(stage) ? CRM_STAGE_LABELS[stage] : (stage ?? "—");
}

export type CrmCaptureEvent = {
  messageId: string;
  at: string | null;
  direction: "inbound" | "outbound" | null;
  event: string;
  reason: string;
  subject: string;
};

export type CrmCaptureInfo = {
  partyAddress: string | null;
  contactName: string | null;
  firstAt: string | null;
  lastAt: string | null;
  lastDirection: "inbound" | "outbound" | null;
  events: CrmCaptureEvent[];
  latestEmailLink: string | null;
};

export type CrmDeal = {
  id: string;
  externalRef: string;
  sourceSystem: string;
  sourceVersion: number;
  title: string;
  status: string | null;
  counterparty: string | null;
  owner: string | null;
  dueAt: string | null;
  amountCents: number | null;
  currency: string | null;
  updatedAt: string | null;
  stage: string | null;
  stageReason: string | null;
  nextAction: string | null;
  units: number | null;
  acknowledgedCaptureVersion: number | null;
  capture: CrmCaptureInfo | null;
  payload: JsonObject;
};

export type CrmActivityKind = "order" | "invoice" | "ticket" | "request" | "email";

export type CrmActivity = {
  id: string;
  kind: CrmActivityKind;
  label: string;
  status: string | null;
  at: string | null;
  customerId: string | null;
  customerExternalId: string | null;
  /** Email activity joins by the prospect's address or by name. */
  partyAddress: string | null;
  counterpartyKey: string | null;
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

export const CRM_SORTS = ["pipeline", "stage", "open_deals", "last_activity", "name"] as const;
export type CrmSort = (typeof CRM_SORTS)[number];

export const CRM_SORT_LABELS = {
  pipeline: "Pipeline value",
  stage: "Stage progress",
  open_deals: "Open deals",
  last_activity: "Last activity",
  name: "Account name",
} satisfies Record<CrmSort, string>;

/** Last-activity windows offered by the toolbar, in days. */
export const CRM_ACTIVITY_WINDOWS = [7, 30, 60, 90] as const;

export type CrmFilters = {
  query: string;
  status: CrmStatus | "all";
  segment: string | "all";
  health: CrmHealthLevel | "all";
  /** Owner of the account's most recent open deal. */
  owner: string | "all";
  /** Stage of any open deal on the account. */
  stage: CrmDealStage | "all";
  /** Keep accounts with activity in the last N days; null keeps everyone. */
  activityDays: number | null;
  sort: CrmSort;
};

export const EMPTY_CRM_FILTERS: CrmFilters = {
  query: "",
  status: "all",
  segment: "all",
  health: "all",
  owner: "all",
  stage: "all",
  activityDays: null,
  sort: "pipeline",
};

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
    const payload = isRecordValue(row.payload) ? row.payload : {};
    return [
      {
        id,
        externalRef: text(row.external_ref) ?? id,
        sourceSystem: text(row.source_system) ?? "unknown",
        sourceVersion: finiteNumber(row.source_version) ?? 0,
        title: text(row.title) ?? text(row.external_ref) ?? "Untitled deal",
        status: text(row.status)?.toLowerCase() ?? null,
        counterparty: text(row.counterparty),
        owner: text(row.owner),
        dueAt: text(row.due_at),
        amountCents: finiteNumber(row.amount_cents),
        currency: text(row.currency)?.toUpperCase() ?? null,
        updatedAt: text(row.updated_at),
        stage: text(payload.stage),
        stageReason: text(payload.stage_reason),
        nextAction: text(payload.next_action),
        units: finiteNumber(payload.units),
        acknowledgedCaptureVersion: finiteNumber(payload.acknowledged_capture_version),
        capture: parseCaptureInfo(payload),
        payload,
      },
    ];
  });
}

function direction(value: JsonValue | undefined): "inbound" | "outbound" | null {
  const raw = text(value);
  return raw === "inbound" || raw === "outbound" ? raw : null;
}

function parseCaptureInfo(payload: JsonObject): CrmCaptureInfo | null {
  const capture = isRecordValue(payload.capture) ? payload.capture : null;
  if (!capture) return null;
  const events = records(capture.events).flatMap((event): CrmCaptureEvent[] => {
    const messageId = text(event.message_id);
    if (!messageId) return [];
    return [
      {
        messageId,
        at: text(event.at),
        direction: direction(event.direction),
        event: text(event.event) ?? "email",
        reason: text(event.reason) ?? "",
        subject: text(event.subject) ?? "",
      },
    ];
  });
  const evidence = records(payload.evidence);
  const latest = evidence.length ? evidence[evidence.length - 1] : null;
  return {
    partyAddress: text(capture.party_address)?.toLowerCase() ?? null,
    contactName: text(capture.contact_name),
    firstAt: text(capture.first_at),
    lastAt: text(capture.last_at),
    lastDirection: direction(capture.last_direction),
    events,
    latestEmailLink: latest ? text(latest.web_link) : null,
  };
}

export function isCaptureDeal(deal: CrmDeal): boolean {
  return deal.sourceSystem === CRM_CAPTURE_SOURCE;
}

/** Deals a person stands behind: everything except unreviewed captures and dismissals. */
export function confirmedCrmDeals(deals: CrmDeal[]): CrmDeal[] {
  return deals.filter((deal) => !isCaptureDeal(deal) && deal.status !== "dismissed");
}

export function nextCrmDealPage(payload: JsonValue): string | null {
  return isRecordValue(payload) ? text(payload.next_after_id) : null;
}

/** `GET /external-records` serves at most 200 rows per page, ordered by id (random UUIDs), keyset-paged by `after_id`. */
export const CRM_DEAL_PAGE_SIZE = 200;
/** Safety bound on paging (20,000 deals). Review records are not filterable server-side, so decisions need every page. */
export const CRM_DEAL_MAX_PAGES = 100;

export type CrmDealLoad = { deals: CrmDeal[]; truncated: boolean };

/**
 * Page every deal record. Review decisions (dismissed or accepted prospects) live
 * among the deals in no useful order, so a partial read can miss them. `truncated`
 * is true only when paging stopped before the server said it was exhausted
 * (page bound reached, or a repeated cursor).
 */
export async function loadAllCrmDeals(
  fetchPage: (afterId: string | null) => Promise<JsonValue>,
  maxPages: number = CRM_DEAL_MAX_PAGES,
): Promise<CrmDealLoad> {
  const deals: CrmDeal[] = [];
  const seen = new Set<string>();
  let after: string | null = null;
  for (let page = 0; page < maxPages; page += 1) {
    const body = await fetchPage(after);
    deals.push(...parseCrmDeals(body));
    after = nextCrmDealPage(body);
    if (!after) return { deals, truncated: false };
    if (seen.has(after)) return { deals, truncated: true };
    seen.add(after);
  }
  return { deals, truncated: true };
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
        partyAddress: null,
        counterpartyKey: null,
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
        partyAddress: null,
        counterpartyKey: null,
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

/** Emails captured for a prospect become account activity once the account exists. */
export function crmCaptureActivity(deals: CrmDeal[]): CrmActivity[] {
  return deals.filter(isCaptureDeal).flatMap((deal) =>
    (deal.capture?.events ?? []).map((event) => ({
      id: `email:${event.messageId}`,
      kind: "email" as const,
      label: event.subject || event.reason,
      status: event.direction,
      at: event.at,
      customerId: null,
      customerExternalId: null,
      partyAddress: deal.capture?.partyAddress ?? null,
      counterpartyKey: crmMatchKey(deal.counterparty) || null,
    })),
  );
}

/**
 * Join loaded records onto customers. Matching is exact and explainable:
 * deals by counterparty = customer name or organization (normalized);
 * orders, invoices, and tickets by `customer_external_id`; requests by customer id;
 * captured emails by the prospect's address or name. Unreviewed captures never
 * count toward the pipeline.
 */
export function buildCrmAccounts(
  customers: CrmCustomer[],
  deals: CrmDeal[],
  activity: CrmActivity[],
  now: number,
): CrmAccount[] {
  const dealsByKey = new Map<string, CrmDeal[]>();
  for (const deal of confirmedCrmDeals(deals)) {
    const key = crmMatchKey(deal.counterparty);
    if (!key) continue;
    dealsByKey.set(key, [...(dealsByKey.get(key) ?? []), deal]);
  }
  const push = (map: Map<string, CrmActivity[]>, key: string | null, item: CrmActivity) => {
    if (key) map.set(key, [...(map.get(key) ?? []), item]);
  };
  const activityByExternal = new Map<string, CrmActivity[]>();
  const activityByCustomer = new Map<string, CrmActivity[]>();
  const activityByAddress = new Map<string, CrmActivity[]>();
  const activityByName = new Map<string, CrmActivity[]>();
  for (const item of [...activity, ...crmCaptureActivity(deals)]) {
    push(activityByCustomer, item.customerId, item);
    push(activityByExternal, item.customerExternalId, item);
    push(activityByAddress, item.partyAddress, item);
    push(activityByName, item.counterpartyKey, item);
  }

  return customers.map((customer) => {
    const keys = new Set([crmMatchKey(customer.name), crmMatchKey(customer.organization)].filter(Boolean));
    const accountDeals = [...keys].flatMap((key) => dealsByKey.get(key) ?? []);
    const uniqueDeals = [...new Map(accountDeals.map((deal) => [deal.id, deal])).values()];
    const linked = [
      ...(activityByCustomer.get(customer.id) ?? []),
      ...customer.externalIds.flatMap((ref) => activityByExternal.get(ref) ?? []),
      ...(customer.email ? (activityByAddress.get(customer.email.toLowerCase()) ?? []) : []),
      ...[...keys].flatMap((key) => activityByName.get(key) ?? []),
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

export function filterCrmAccounts(accounts: CrmAccount[], filters: CrmFilters, now: number = Date.now()): CrmAccount[] {
  const needle = crmMatchKey(filters.query);
  return accounts.filter((account) => {
    const { customer, health } = account;
    if (filters.status !== "all" && customer.status !== filters.status) return false;
    if (filters.segment !== "all" && customer.segment !== filters.segment) return false;
    if (filters.health !== "all" && health.level !== filters.health) return false;
    if (filters.owner !== "all" && crmAccountOwner(account) !== filters.owner) return false;
    if (filters.stage !== "all" && !account.deals.some((deal) => isOpenCrmDeal(deal) && deal.stage === filters.stage)) return false;
    if (filters.activityDays !== null) {
      const lastAt = timestamp(account.lastActivityAt);
      if (lastAt === null || now - lastAt > filters.activityDays * DAY_MS) return false;
    }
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
  properties: { created_from: "company-os-crm" | "email-capture"; capture_ref?: string };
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

// ── Review of email captures ────────────────────────────────────────────────

const DAY = 86_400_000;

export type CrmSuggestion = {
  capture: CrmDeal;
  /** The person-owned record for the same prospect, if one exists. */
  existing: CrmDeal | null;
  kind: "new" | "stage_change";
  /** Days since our last email when the prospect has not answered. */
  daysWaiting: number | null;
};

/**
 * Captures that need a person. A capture is suggested when nobody has reviewed
 * that prospect yet, or when its stage moved past the reviewed stage. New mail
 * that does not change the stage updates the capture quietly, and a dismissed
 * prospect stays dismissed until its stage advances past the dismissed stage.
 * A declined stage change (`dismissed_stage`) is not suggested again until the
 * stage advances past it. Deals in any closed status (won, lost, paid,
 * cancelled, ...) are never re-opened by capture.
 */
export function crmSuggestions(deals: CrmDeal[], now: number, options: { reviewComplete?: boolean } = {}): CrmSuggestion[] {
  const reviewComplete = options.reviewComplete ?? true;
  const reviewed = new Map(deals.filter((deal) => deal.sourceSystem === CRM_REVIEW_SOURCE).map((deal) => [deal.externalRef, deal]));
  return deals
    .filter(isCaptureDeal)
    .flatMap((capture): CrmSuggestion[] => {
      const existing = reviewed.get(capture.externalRef) ?? null;
      // Fail safe: when the review records may be incomplete, no review record found
      // does not mean "never reviewed", so the prospect is withheld, not suggested.
      if (!existing && !reviewComplete) return [];
      const lastAt = timestamp(capture.capture?.lastAt ?? null);
      const daysWaiting =
        capture.capture?.lastDirection === "outbound" && lastAt !== null ? Math.max(0, Math.floor((now - lastAt) / DAY)) : null;
      if (!existing) return [{ capture, existing, kind: "new", daysWaiting }];
      if (!isOpenCrmDeal(existing)) return [];
      // The reviewer already answered this capture version, possibly at a lower stage.
      if (existing.acknowledgedCaptureVersion !== null && capture.sourceVersion <= existing.acknowledgedCaptureVersion) return [];
      if (crmStageRank(capture.stage) <= crmStageRank(existing.stage)) return [];
      const declined = text(existing.payload.dismissed_stage);
      if (declined !== null && crmStageRank(capture.stage) <= crmStageRank(declined)) return [];
      return [{ capture, existing, kind: existing.status === "dismissed" ? "new" : "stage_change", daysWaiting }];
    })
    .sort((a, b) => (timestamp(b.capture.capture?.lastAt ?? null) ?? 0) - (timestamp(a.capture.capture?.lastAt ?? null) ?? 0));
}

/** Captures withheld by `crmSuggestions` because their review state could not be checked. */
export function crmUnverifiedCaptureCount(deals: CrmDeal[], reviewComplete: boolean): number {
  if (reviewComplete) return 0;
  const reviewed = new Set(deals.filter((deal) => deal.sourceSystem === CRM_REVIEW_SOURCE).map((deal) => deal.externalRef));
  return deals.filter((deal) => isCaptureDeal(deal) && !reviewed.has(deal.externalRef)).length;
}

/** Plain-language warning shown with the suggestions when the deal load was cut short; null when complete. */
export function crmDealLoadNotice(load: CrmDealLoad, unverifiedCaptures: number): string | null {
  if (!load.truncated) return null;
  const withheld =
    unverifiedCaptures > 0
      ? `${unverifiedCaptures} captured prospect${unverifiedCaptures === 1 ? " is" : "s are"} not shown because earlier accept or dismiss decisions could not be checked.`
      : "Prospects not shown here may already have been accepted or dismissed.";
  return `Only the first ${load.deals.length} deal records loaded, so this review list is incomplete. ${withheld} Reload to retry.`;
}

export type CrmDealEdits = {
  title: string;
  stage: CrmDealStage;
  amountCents: number | null;
  nextAction: string;
};

export function crmSuggestionDefaults(suggestion: CrmSuggestion): CrmDealEdits {
  const base = suggestion.kind === "stage_change" && suggestion.existing ? suggestion.existing : suggestion.capture;
  const stage = isCrmDealStage(suggestion.capture.stage) ? suggestion.capture.stage : "lead";
  return {
    title: base.title,
    stage,
    amountCents: base.amountCents ?? suggestion.capture.amountCents,
    nextAction: suggestion.capture.nextAction ?? "",
  };
}

/** One governed write to `PUT /external-records/deal/:external_ref`. */
export type CrmRecordWrite = {
  externalRef: string;
  body: { source_system: string; source_version: number; payload: JsonObject };
};

function reviewPayload(suggestion: CrmSuggestion, fields: JsonObject): CrmRecordWrite {
  const previous = suggestion.existing?.payload ?? {};
  return {
    externalRef: suggestion.capture.externalRef,
    body: {
      source_system: CRM_REVIEW_SOURCE,
      source_version: (suggestion.existing?.sourceVersion ?? 0) + 1,
      payload: {
        ...previous,
        ...fields,
        capture_ref: suggestion.capture.externalRef,
        acknowledged_capture_version: suggestion.capture.sourceVersion,
      },
    },
  };
}

/**
 * Accepting writes a person-owned deal. `counterparty` must be the account's
 * exact name so the deal joins the account.
 */
export function buildCrmAcceptWrite(suggestion: CrmSuggestion, edits: CrmDealEdits, counterparty: string): CrmRecordWrite {
  const fields: JsonObject = {
    title: edits.title.trim() || suggestion.capture.title,
    counterparty,
    status: "open",
    stage: edits.stage,
    stage_label: CRM_STAGE_LABELS[edits.stage],
    next_action: edits.nextAction.trim(),
    accepted_from: CRM_CAPTURE_SOURCE,
  };
  if (edits.amountCents !== null) {
    fields.amount_cents = edits.amountCents;
    fields.currency = suggestion.capture.currency ?? suggestion.existing?.currency ?? "CAD";
  }
  if (suggestion.capture.units !== null) fields.units = suggestion.capture.units;
  return reviewPayload(suggestion, fields);
}

/**
 * Dismissing records the decision so the same capture is not suggested again.
 * Declining a stage change on a deal a person already accepted must not touch
 * the deal: it keeps its status and stage, and only the declined stage is noted.
 */
export function buildCrmDismissWrite(suggestion: CrmSuggestion): CrmRecordWrite {
  const { existing } = suggestion;
  if (suggestion.kind === "stage_change" && existing) {
    const fields: JsonObject = { dismissed_stage: suggestion.capture.stage ?? "lead", title: existing.title };
    if (existing.counterparty !== null) fields.counterparty = existing.counterparty;
    if (existing.status !== null) fields.status = existing.status;
    if (existing.stage !== null) fields.stage = existing.stage;
    return reviewPayload(suggestion, fields);
  }
  return reviewPayload(suggestion, {
    title: suggestion.existing?.title ?? suggestion.capture.title,
    counterparty: suggestion.existing?.counterparty ?? suggestion.capture.counterparty ?? suggestion.capture.title,
    status: "dismissed",
    stage: suggestion.capture.stage ?? "lead",
  });
}

/** `GET /customers` returns at most this many rows per request (server clamp). */
export const CRM_CUSTOMER_LOOKUP_LIMIT = 500;

/**
 * Server `q` searches for the customers a capture could belong to: its address,
 * its name, and the longest word of its normalized name (so "Acme, Corp." still
 * surfaces "Acme Corp"). Each search is a substring match; the exact matching
 * stays in `findCrmAccountForCapture`.
 */
export function crmCaptureLookupQueries(capture: CrmDeal, accountName?: string): string[] {
  const address = capture.capture?.partyAddress ?? null;
  const name = (capture.counterparty ?? capture.title ?? "").trim();
  const longestWord = crmMatchKey(name)
    .split(" ")
    .reduce((best, word) => (word.length > best.length ? word : best), "");
  // The reviewer may accept under a different account name than the capture's.
  const queries = [address, name, longestWord, accountName].map((query) => query?.trim() ?? "").filter(Boolean);
  return [...new Set(queries.map((query) => query.toLowerCase()))];
}

export type CrmCaptureAccountLookup =
  | { status: "found"; account: CrmCustomer }
  | { status: "none" }
  | { status: "unverified"; message: string };

/**
 * Decide the account for a capture from targeted customer searches (one result
 * list per `crmCaptureLookupQueries` entry). "none" is only reported when every
 * search returned fewer rows than the server limit; a full result may hide the
 * match, and creating a prospect then could duplicate an existing account.
 */
export function resolveCrmCaptureAccount(
  capture: CrmDeal,
  results: CrmCustomer[][],
  limit: number = CRM_CUSTOMER_LOOKUP_LIMIT,
  accountName?: string,
): CrmCaptureAccountLookup {
  const account = findCrmAccountForCapture(results.flat(), capture, accountName);
  if (account) return { status: "found", account };
  if (results.some((rows) => rows.length >= limit)) {
    return {
      status: "unverified",
      message: `Too many accounts match "${capture.counterparty ?? capture.title}" to rule out an existing one. Nothing was created. Add the account under New account, then accept again.`,
    };
  }
  return { status: "none" };
}

/** The existing account a capture belongs to: same email, same name, or the name the reviewer accepted under. */
export function findCrmAccountForCapture(customers: CrmCustomer[], capture: CrmDeal, accountName?: string): CrmCustomer | null {
  const address = capture.capture?.partyAddress ?? null;
  const byName = (name: string | null | undefined) => {
    const key = crmMatchKey(name);
    return key
      ? customers.find((customer) => crmMatchKey(customer.name) === key || crmMatchKey(customer.organization) === key) ?? null
      : null;
  };
  return (
    customers.find((customer) => !!address && customer.email?.toLowerCase() === address) ??
    byName(capture.counterparty ?? capture.title) ??
    byName(accountName) ??
    null
  );
}

/** A new prospect account for a capture with no matching account. */
export function buildCrmCaptureAccountPayload(capture: CrmDeal, name: string): CrmValidation {
  const address = capture.capture?.partyAddress ?? "";
  const validation = buildCrmNewAccountPayload({
    name,
    email: EMAIL_ADDRESS_PATTERN.test(address) ? address : "",
    organization: "",
    segment: "",
    status: "prospect",
  });
  if (!validation.ok) return validation;
  return {
    ok: true,
    payload: { ...validation.payload, properties: { created_from: "email-capture", capture_ref: capture.externalRef } },
  };
}

// ── Table view: owner, stage, sparkline, sort ────────────────────────────────

export const CRM_ACTIVITY_KIND_LABELS = {
  order: "Order",
  invoice: "Invoice",
  ticket: "Ticket",
  request: "Request",
  email: "Email",
} satisfies Record<CrmActivityKind, string>;

/** Weeks shown in the table sparkline, oldest first. */
export const CRM_SPARK_WEEKS = 14;

function byNewest(a: string | null, b: string | null): number {
  return (timestamp(b) ?? -Infinity) - (timestamp(a) ?? -Infinity);
}

/** Owner of the most recently updated open deal, falling back to any deal with an owner. */
export function crmAccountOwner(account: Pick<CrmAccount, "deals">): string | null {
  const withOwner = account.deals.filter((deal) => deal.owner).sort((a, b) => byNewest(a.updatedAt, b.updatedAt));
  return (withOwner.find(isOpenCrmDeal) ?? withOwner[0])?.owner ?? null;
}

/** The furthest stage reached by any open deal on the account. */
export function crmAccountStage(account: Pick<CrmAccount, "deals">): CrmDealStage | null {
  let best: CrmDealStage | null = null;
  for (const deal of account.deals) {
    if (!isOpenCrmDeal(deal) || !isCrmDealStage(deal.stage)) continue;
    if (best === null || crmStageRank(deal.stage) > crmStageRank(best)) best = deal.stage;
  }
  return best;
}

/** Stage position as steps reached out of all stages; null when no open deal carries a stage. */
export function crmStageProgress(stage: CrmDealStage | null): { step: number; of: number } | null {
  return stage === null ? null : { step: crmStageRank(stage) + 1, of: CRM_DEAL_STAGES.length };
}

/** Activity count per 7-day window ending at `now`, oldest first. */
export function crmWeeklyActivity(activity: Array<Pick<CrmActivity, "at">>, now: number, weeks = CRM_SPARK_WEEKS): number[] {
  const buckets = Array.from({ length: weeks }, () => 0);
  for (const item of activity) {
    const at = timestamp(item.at);
    if (at === null || at > now) continue;
    const offset = Math.floor((now - at) / (7 * DAY_MS));
    if (offset < weeks) buckets[weeks - 1 - offset] += 1;
  }
  return buckets;
}

export type CrmInteraction = { at: string; label: string };

/** The latest linked record or deal update, with what kind it was. */
export function crmLastInteraction(account: Pick<CrmAccount, "deals" | "activity">): CrmInteraction | null {
  const candidates: CrmInteraction[] = [
    ...account.activity.flatMap((item) => (item.at ? [{ at: item.at, label: CRM_ACTIVITY_KIND_LABELS[item.kind] }] : [])),
    ...account.deals.flatMap((deal) => (deal.updatedAt ? [{ at: deal.updatedAt, label: "Deal update" }] : [])),
  ].filter((candidate) => timestamp(candidate.at) !== null);
  candidates.sort((a, b) => byNewest(a.at, b.at));
  return candidates[0] ?? null;
}

export function crmOwners(accounts: CrmAccount[]): string[] {
  return [...new Set(accounts.map(crmAccountOwner).filter((owner): owner is string => !!owner))].sort((a, b) => a.localeCompare(b));
}

/** Largest single-currency open value; used only to order rows, never displayed as a sum. */
function sortableValue(account: CrmAccount): number {
  return Math.max(0, ...Object.values(account.pipeline.openValueCents));
}

/** Numbers sort descending, names ascending; ties fall back to name. */
export function sortCrmAccounts(accounts: CrmAccount[], sort: CrmSort): CrmAccount[] {
  const byName = (a: CrmAccount, b: CrmAccount) => a.customer.name.localeCompare(b.customer.name);
  const key = {
    pipeline: sortableValue,
    stage: (account) => crmStageRank(crmAccountStage(account)),
    open_deals: (account) => account.pipeline.open,
    last_activity: (account) => timestamp(account.lastActivityAt) ?? -Infinity,
    name: () => 0,
  } satisfies Record<CrmSort, (account: CrmAccount) => number>;
  return [...accounts].sort((a, b) => (sort === "name" ? 0 : key[sort](b) - key[sort](a)) || byName(a, b));
}

export type CrmActivityBreakdown = { total: number; byKind: Record<CrmActivityKind, number> };

/** Linked records in the last `days` days, by kind. */
export function crmActivityBreakdown(activity: CrmActivity[], now: number, days: number): CrmActivityBreakdown {
  const byKind = { order: 0, invoice: 0, ticket: 0, request: 0, email: 0 } satisfies Record<CrmActivityKind, number>;
  let total = 0;
  for (const item of activity) {
    const at = timestamp(item.at);
    if (at === null || at > now || now - at > days * DAY_MS) continue;
    byKind[item.kind] += 1;
    total += 1;
  }
  return { total, byKind };
}

/** Open deals per stage; deals without a known stage count as `unstaged`. */
export type CrmStageCounts = { byStage: Record<CrmDealStage, number>; unstaged: number };

export function crmOpenStageCounts(deals: CrmDeal[]): CrmStageCounts {
  const byStage = { lead: 0, in_discussion: 0, proposal_sent: 0, contract_sent: 0, contract_returned: 0 } satisfies Record<CrmDealStage, number>;
  let unstaged = 0;
  for (const deal of deals) {
    if (!isOpenCrmDeal(deal)) continue;
    if (isCrmDealStage(deal.stage)) byStage[deal.stage] += 1;
    else unstaged += 1;
  }
  return { byStage, unstaged };
}

/** Open deals and open value per currency across the given accounts. */
export type CrmPipelineTotals = { open: number; openValueCents: Record<string, number> };

export function crmPipelineTotals(accounts: CrmAccount[]): CrmPipelineTotals {
  const openValueCents: Record<string, number> = {};
  let open = 0;
  for (const { pipeline } of accounts) {
    open += pipeline.open;
    for (const [currency, cents] of Object.entries(pipeline.openValueCents)) {
      openValueCents[currency] = (openValueCents[currency] ?? 0) + cents;
    }
  }
  return { open, openValueCents };
}

export type CrmDealRow = { deal: CrmDeal; accountId: string | null; accountName: string | null };

/** Confirmed deals with the account they joined, open first, furthest stage first, then newest. */
export function crmDealRows(deals: CrmDeal[], accounts: CrmAccount[]): CrmDealRow[] {
  const owners = new Map<string, CrmAccount>();
  for (const account of accounts) for (const deal of account.deals) owners.set(deal.id, account);
  return confirmedCrmDeals(deals)
    .map((deal) => {
      const account = owners.get(deal.id) ?? null;
      return { deal, accountId: account?.customer.id ?? null, accountName: account?.customer.name ?? null };
    })
    .sort(
      (a, b) =>
        Number(isOpenCrmDeal(b.deal)) - Number(isOpenCrmDeal(a.deal)) ||
        crmStageRank(b.deal.stage) - crmStageRank(a.deal.stage) ||
        byNewest(a.deal.updatedAt, b.deal.updatedAt),
    );
}

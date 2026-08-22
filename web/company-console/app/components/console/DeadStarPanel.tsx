"use client";

/**
 * DeadStarPanel — Dead Star Protocol UI.
 *
 * Manage preserved contributors (departed teammates whose judgment is preserved
 * as permanent reviewers) and view the local royalty ledger.
 *
 * Backed by Rust `src/company_os/dead_star.rs` — settlement happens externally
 * (Solana / Base / payroll); this UI is the ledger of record.
 */

import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  CheckCircle2,
  Clock,
  Loader2,
  Plus,
  RefreshCw,
  Star,
  X,
} from "lucide-react";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import { getConsoleApiBase } from "@/app/lib/console-api-base";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Textarea } from "@/app/components/ui/textarea";
import { cn } from "@/app/lib/utils";
import { readKnownValue } from "@/app/lib/known-value";
import { isNumberValue, isRecordValue, isStringValue } from "@/app/lib/json-value";
import type { JsonObject, JsonValue } from "@/app/lib/json-value";

type Contributor = {
  id: string;
  contributor_name: string;
  role: string | null;
  departed_at: string | null;
  judgment_corpus: string;
  beneficiary_meta: JsonObject;
  royalty_rate_bps: number;
  royalty_rate_pct: number;
  status: "active" | "paused" | "retired";
  created_at: string;
  updated_at: string;
};

type LedgerEvent = {
  id: string;
  contributor_id: string;
  contributor_name: string;
  task_id: string | null;
  event_kind: "review" | "reference" | "manual";
  verdict: string | null;
  amount_usd: string;
  settlement_status: "pending" | "settled" | "cancelled";
  settlement_meta: JsonObject;
  created_at: string;
  settled_at: string | null;
};

type ContributorsResponse = { contributors: Contributor[]; total: number };
type LedgerResponse = {
  events: LedgerEvent[];
  total_events: number;
  totals_usd: { pending: string; settled: string };
};

// ── Hooks ─────────────────────────────────────────────────────────────────────

function readJsonValue(response: Response): Promise<JsonValue | null> {
  return response.json().catch(() => null);
}

function responseObject(value: JsonValue | null): JsonObject {
  return isRecordValue(value) ? value : {};
}

function finiteNumber(value: JsonValue | undefined, fallback: number): number {
  return isNumberValue(value) && Number.isFinite(value) ? value : fallback;
}

function optionalString(value: JsonValue | undefined): string | null {
  return value === null || isStringValue(value) ? value : null;
}

function contributorStatus(value: JsonValue | undefined): Contributor["status"] {
  if (value === "paused") return "paused";
  if (value === "retired") return "retired";
  return "active";
}

function eventKind(value: JsonValue | undefined): LedgerEvent["event_kind"] {
  if (value === "reference") return "reference";
  if (value === "manual") return "manual";
  return "review";
}

function settlementStatus(value: JsonValue | undefined): LedgerEvent["settlement_status"] {
  if (value === "settled") return "settled";
  if (value === "cancelled") return "cancelled";
  return "pending";
}

function parseContributor(value: JsonValue): Contributor {
  if (!isRecordValue(value) || !isStringValue(value.id) || !isStringValue(value.contributor_name)) {
    throw new Error("dead-star contributor response was malformed");
  }
  const royaltyRateBps = finiteNumber(value.royalty_rate_bps, 0);
  return {
    id: value.id,
    contributor_name: value.contributor_name,
    role: optionalString(value.role),
    departed_at: optionalString(value.departed_at),
    judgment_corpus: isStringValue(value.judgment_corpus) ? value.judgment_corpus : "",
    beneficiary_meta: isRecordValue(value.beneficiary_meta) ? value.beneficiary_meta : {},
    royalty_rate_bps: royaltyRateBps,
    royalty_rate_pct: finiteNumber(value.royalty_rate_pct, royaltyRateBps / 100),
    status: contributorStatus(value.status),
    created_at: isStringValue(value.created_at) ? value.created_at : "",
    updated_at: isStringValue(value.updated_at) ? value.updated_at : "",
  };
}

function parseLedgerEvent(value: JsonValue): LedgerEvent {
  if (
    !isRecordValue(value) ||
    !isStringValue(value.id) ||
    !isStringValue(value.contributor_id) ||
    !isStringValue(value.contributor_name) ||
    !isStringValue(value.amount_usd)
  ) {
    throw new Error("dead-star ledger response was malformed");
  }
  return {
    id: value.id,
    contributor_id: value.contributor_id,
    contributor_name: value.contributor_name,
    task_id: optionalString(value.task_id),
    event_kind: eventKind(value.event_kind),
    verdict: optionalString(value.verdict),
    amount_usd: value.amount_usd,
    settlement_status: settlementStatus(value.settlement_status),
    settlement_meta: isRecordValue(value.settlement_meta) ? value.settlement_meta : {},
    created_at: isStringValue(value.created_at) ? value.created_at : "",
    settled_at: optionalString(value.settled_at),
  };
}

function parseContributorsResponse(value: JsonValue | null): ContributorsResponse {
  const body = responseObject(value);
  if (!Array.isArray(body.contributors)) throw new Error("dead-star contributors response was malformed");
  const contributors = body.contributors.map(parseContributor);
  return { contributors, total: finiteNumber(body.total, contributors.length) };
}

function parseLedgerResponse(value: JsonValue | null): LedgerResponse {
  const body = responseObject(value);
  if (!Array.isArray(body.events)) throw new Error("dead-star ledger response was malformed");
  const totals = isRecordValue(body.totals_usd) ? body.totals_usd : {};
  return {
    events: body.events.map(parseLedgerEvent),
    total_events: finiteNumber(body.total_events, body.events.length),
    totals_usd: {
      pending: isStringValue(totals.pending) ? totals.pending : "0",
      settled: isStringValue(totals.settled) ? totals.settled : "0",
    },
  };
}

function useContributors(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["dead-star", "contributors", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/dead-star/contributors`,
      );
      if (!r.ok) throw new Error(`contributors ${r.status}`);
      return parseContributorsResponse(await readJsonValue(r));
    },
    enabled: !!companyId,
  });
}

function useLedger(apiBase: string, companyId: string | null) {
  return useQuery({
    queryKey: ["dead-star", "ledger", apiBase, companyId],
    queryFn: async () => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/dead-star/royalty-ledger`,
      );
      if (!r.ok) throw new Error(`ledger ${r.status}`);
      return parseLedgerResponse(await readJsonValue(r));
    },
    enabled: !!companyId,
  });
}

function useCreateContributor(apiBase: string, companyId: string | null) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (body: {
      contributor_name: string;
      role?: string;
      judgment_corpus?: string;
      royalty_rate_bps?: number;
      beneficiary_meta?: JsonObject;
    }) => {
      const r = await fetch(
        `${apiBase}/api/company/companies/${companyId}/dead-star/contributors`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const j = responseObject(await readJsonValue(r));
      if (!r.ok) throw new Error(isStringValue(j.error) ? j.error : `${r.status}`);
      return j;
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["dead-star", "contributors"] });
    },
  });
}

function useSettleEvent(apiBase: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ eventId, meta }: { eventId: string; meta?: JsonObject }) => {
      const r = await fetch(`${apiBase}/api/company/dead-star/royalty-events/${eventId}/settle`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ settlement_meta: meta ?? {} }),
      });
      if (!r.ok) {
        const j = responseObject(await readJsonValue(r));
        throw new Error(isStringValue(j.error) ? j.error : `${r.status}`);
      }
    },
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["dead-star", "ledger"] });
    },
  });
}

// ── Helpers ───────────────────────────────────────────────────────────────────

function formatDate(s: string | null): string {
  if (!s) return "—";
  const millis = Date.parse(s);
  if (!Number.isFinite(millis)) return s;
  return new Date(millis).toISOString().slice(0, 10);
}

function fmtUsd(s: string): string {
  const n = Number(s);
  if (!Number.isFinite(n)) return s;
  return `$${n.toFixed(2)}`;
}

function VerdictBadge({ verdict }: { verdict: string | null }) {
  if (!verdict) return null;
  const cfg = {
    approve: { label: "Approve", cls: "bg-emerald-500/10 text-emerald-400 border-emerald-500/20" },
    approve_with_notes: {
      label: "Approve w/ notes",
      cls: "bg-blue-500/10 text-blue-400 border-blue-500/20",
    },
    request_changes: {
      label: "Request changes",
      cls: "bg-amber-500/10 text-amber-400 border-amber-500/20",
    },
    veto: { label: "Veto", cls: "bg-red-500/10 text-red-400 border-red-500/20" },
  } satisfies Record<string, { label: string; cls: string }>;
  const c = readKnownValue(cfg, verdict) ?? { label: verdict, cls: "bg-gray-500/10 text-gray-400 border-gray-500/20" };
  return (
    <Badge variant="secondary" className={cn("text-[10px] border", c.cls)}>
      {c.label}
    </Badge>
  );
}

// ── New contributor dialog ────────────────────────────────────────────────────

function NewContributorForm({
  onClose,
  onSubmit,
  pending,
}: {
  onClose: () => void;
  onSubmit: (body: {
    contributor_name: string;
    role?: string;
    judgment_corpus?: string;
    royalty_rate_bps?: number;
    beneficiary_meta?: JsonObject;
  }) => void;
  pending: boolean;
}) {
  const [name, setName] = useState("");
  const [role, setRole] = useState("");
  const [corpus, setCorpus] = useState(
    "# Lines starting with + are positive signals\n# Lines starting with ! are red flags (veto on match)\n# Plain lines are weighted keyword patterns\n\n",
  );
  const [ratePct, setRatePct] = useState("0");
  const [beneficiary, setBeneficiary] = useState("");

  const submit = () => {
    if (!name.trim()) return;
    const bps = Math.round(Math.max(0, Math.min(100, Number(ratePct))) * 100);
    let beneficiary_meta: JsonObject | undefined;
    if (beneficiary.trim()) {
      try {
        const parsed: JsonValue = JSON.parse(beneficiary);
        beneficiary_meta = isRecordValue(parsed) ? parsed : { raw: beneficiary };
      } catch {
        beneficiary_meta = { raw: beneficiary };
      }
    }
    onSubmit({
      contributor_name: name.trim(),
      role: role.trim() || undefined,
      judgment_corpus: corpus,
      royalty_rate_bps: bps,
      beneficiary_meta,
    });
  };

  return (
    <div className="bg-[#141414] border border-[#2a2a2a] rounded-xl p-4 space-y-3">
      <div className="flex items-center justify-between">
        <h3 className="text-[13px] font-semibold text-gray-200">Preserve a contributor</h3>
        <button onClick={onClose} className="text-gray-500 hover:text-gray-300">
          <X className="w-4 h-4" />
        </button>
      </div>
      <div className="grid grid-cols-2 gap-2">
        <Input
          placeholder="Contributor name"
          value={name}
          onChange={(e) => setName(e.target.value)}
        />
        <Input
          placeholder="Role (optional)"
          value={role}
          onChange={(e) => setRole(e.target.value)}
        />
      </div>
      <Textarea
        placeholder="Judgment corpus — what they cared about"
        value={corpus}
        onChange={(e) => setCorpus(e.target.value)}
        rows={6}
        className="font-mono text-[12px]"
      />
      <div className="grid grid-cols-2 gap-2">
        <div>
          <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-1">Royalty rate (%)</p>
          <Input
            type="number"
            min={0}
            max={100}
            step={0.5}
            value={ratePct}
            onChange={(e) => setRatePct(e.target.value)}
          />
        </div>
        <div>
          <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-1">
            Beneficiary (JSON, optional)
          </p>
          <Input
            placeholder='{"type":"solana","address":"…"}'
            value={beneficiary}
            onChange={(e) => setBeneficiary(e.target.value)}
            className="font-mono text-[11px]"
          />
        </div>
      </div>
      <div className="flex justify-end gap-2 pt-2">
        <Button variant="ghost" size="sm" onClick={onClose}>
          Cancel
        </Button>
        <Button size="sm" onClick={submit} disabled={pending || !name.trim()}>
          {pending ? <Loader2 className="w-3 h-3 animate-spin mr-1" /> : null}
          Preserve
        </Button>
      </div>
    </div>
  );
}

// ── Main panel ────────────────────────────────────────────────────────────────

export function DeadStarPanel() {
  const { companyId } = useWorkspace();
  const apiBase = getConsoleApiBase();
  const [showNew, setShowNew] = useState(false);

  const contributorsQ = useContributors(apiBase, companyId);
  const ledgerQ = useLedger(apiBase, companyId);
  const create = useCreateContributor(apiBase, companyId);
  const settle = useSettleEvent(apiBase);

  const totalPending = ledgerQ.data?.totals_usd.pending ?? "0";
  const totalSettled = ledgerQ.data?.totals_usd.settled ?? "0";

  const activeContributors = useMemo(
    () => (contributorsQ.data?.contributors ?? []).filter((c) => c.status === "active"),
    [contributorsQ.data],
  );

  return (
    <div className="space-y-5">
      {/* Header */}
      <div className="flex items-start justify-between">
        <div>
          <div className="flex items-center gap-2">
            <Star className="w-4 h-4 text-amber-400" />
            <h2 className="text-[15px] font-semibold text-gray-100">Dead Star Protocol</h2>
          </div>
          <p className="text-[12px] text-gray-500 mt-1">
            Preserve departed contributors' judgment as permanent reviewers — with a local royalty
            ledger feeding any external settlement channel.
          </p>
        </div>
        <Button
          size="sm"
          variant="ghost"
          onClick={() => setShowNew((v) => !v)}
          className="text-[12px]"
        >
          <Plus className="w-3.5 h-3.5 mr-1" />
          Preserve
        </Button>
      </div>

      {/* Summary cards */}
      <div className="grid grid-cols-3 gap-3">
        <SummaryCard
          label="Active contributors"
          value={String(activeContributors.length)}
          tone="default"
        />
        <SummaryCard label="Pending royalties" value={fmtUsd(totalPending)} tone="amber" />
        <SummaryCard label="Settled to date" value={fmtUsd(totalSettled)} tone="emerald" />
      </div>

      {/* New contributor form */}
      {showNew && (
        <NewContributorForm
          onClose={() => setShowNew(false)}
          onSubmit={(body) => {
            create.mutate(body, { onSuccess: () => setShowNew(false) });
          }}
          pending={create.isPending}
        />
      )}

      {/* Contributors */}
      <section>
        <h3 className="text-[12px] font-semibold text-gray-300 uppercase tracking-wide mb-2">
          Preserved contributors
        </h3>
        {contributorsQ.isLoading ? (
          <Loading />
        ) : (contributorsQ.data?.contributors ?? []).length === 0 ? (
          <EmptyState text="No contributors preserved yet." />
        ) : (
          <div className="space-y-2">
            {contributorsQ.data!.contributors.map((c) => (
              <ContributorRow key={c.id} c={c} />
            ))}
          </div>
        )}
      </section>

      {/* Ledger */}
      <section>
        <div className="flex items-center justify-between mb-2">
          <h3 className="text-[12px] font-semibold text-gray-300 uppercase tracking-wide">
            Royalty ledger
          </h3>
          <button
            onClick={() => ledgerQ.refetch()}
            className="text-gray-500 hover:text-gray-300"
            title="Refresh"
          >
            <RefreshCw className={cn("w-3 h-3", ledgerQ.isFetching && "animate-spin")} />
          </button>
        </div>
        {ledgerQ.isLoading ? (
          <Loading />
        ) : (ledgerQ.data?.events ?? []).length === 0 ? (
          <EmptyState text="No ledger events yet. Reviews and accruals will appear here." />
        ) : (
          <div className="bg-[#0e0e0e] border border-[#1e1e1e] rounded-xl overflow-hidden">
            <table className="w-full text-[12px]">
              <thead className="border-b border-[#1e1e1e]">
                <tr className="text-left text-[10px] text-gray-500 uppercase tracking-wide">
                  <th className="px-3 py-2 font-medium">When</th>
                  <th className="px-3 py-2 font-medium">Contributor</th>
                  <th className="px-3 py-2 font-medium">Kind</th>
                  <th className="px-3 py-2 font-medium">Verdict</th>
                  <th className="px-3 py-2 font-medium text-right">Amount</th>
                  <th className="px-3 py-2 font-medium">Status</th>
                  <th className="px-3 py-2"></th>
                </tr>
              </thead>
              <tbody>
                {ledgerQ.data!.events.map((e) => (
                  <tr key={e.id} className="border-b border-[#161616] last:border-b-0">
                    <td className="px-3 py-2 text-gray-500 text-[11px]">{formatDate(e.created_at)}</td>
                    <td className="px-3 py-2 text-gray-300">{e.contributor_name}</td>
                    <td className="px-3 py-2 text-gray-400 text-[11px] capitalize">{e.event_kind}</td>
                    <td className="px-3 py-2">
                      <VerdictBadge verdict={e.verdict} />
                    </td>
                    <td className="px-3 py-2 text-right text-gray-300 font-mono text-[11px]">
                      {fmtUsd(e.amount_usd)}
                    </td>
                    <td className="px-3 py-2">
                      {e.settlement_status === "settled" ? (
                        <span className="inline-flex items-center gap-1 text-emerald-400 text-[10px]">
                          <CheckCircle2 className="w-3 h-3" />
                          Settled
                        </span>
                      ) : e.settlement_status === "pending" ? (
                        <span className="inline-flex items-center gap-1 text-amber-400 text-[10px]">
                          <Clock className="w-3 h-3" />
                          Pending
                        </span>
                      ) : (
                        <span className="text-gray-500 text-[10px]">{e.settlement_status}</span>
                      )}
                    </td>
                    <td className="px-3 py-2 text-right">
                      {e.settlement_status === "pending" && Number(e.amount_usd) > 0 ? (
                        <button
                          onClick={() => settle.mutate({ eventId: e.id })}
                          className="text-[10px] text-blue-400 hover:text-blue-300"
                        >
                          Mark settled
                        </button>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}

function SummaryCard({
  label,
  value,
  tone,
}: {
  label: string;
  value: string;
  tone: "default" | "amber" | "emerald";
}) {
  const toneCls = {
    default: "text-gray-200",
    amber: "text-amber-400",
    emerald: "text-emerald-400",
  }[tone];
  return (
    <div className="bg-[#141414] border border-[#222] rounded-xl p-3">
      <p className="text-[10px] text-gray-500 uppercase tracking-wide mb-1">{label}</p>
      <p className={cn("text-[18px] font-semibold tabular-nums", toneCls)}>{value}</p>
    </div>
  );
}

function ContributorRow({ c }: { c: Contributor }) {
  return (
    <div className="bg-[#141414] border border-[#222] rounded-xl p-3 flex items-start justify-between gap-3">
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2 mb-1">
          <p className="text-[13px] font-semibold text-gray-200">{c.contributor_name}</p>
          {c.role && <span className="text-[11px] text-gray-500">— {c.role}</span>}
          <Badge variant="secondary" className="text-[10px] bg-[#1c1c1c] text-gray-400 border-0">
            {c.status}
          </Badge>
        </div>
        <p className="text-[11px] text-gray-500">
          Royalty {c.royalty_rate_pct.toFixed(2)}% · Departed {formatDate(c.departed_at)}
        </p>
        {c.judgment_corpus && (
          <p className="text-[11px] text-gray-400 mt-1.5 line-clamp-2 font-mono">
            {c.judgment_corpus.split("\n").filter((l) => l.trim() && !l.startsWith("#")).slice(0, 2).join(" · ") ||
              "(empty corpus)"}
          </p>
        )}
      </div>
    </div>
  );
}

function Loading() {
  return (
    <div className="flex items-center justify-center py-8 text-gray-500">
      <Loader2 className="w-4 h-4 animate-spin mr-2" />
      <span className="text-sm">Loading…</span>
    </div>
  );
}

function EmptyState({ text }: { text: string }) {
  return (
    <div className="flex flex-col items-center justify-center py-8 text-center bg-[#0e0e0e] border border-dashed border-[#222] rounded-xl">
      <AlertCircle className="w-4 h-4 text-gray-600 mb-2" />
      <p className="text-[12px] text-gray-500">{text}</p>
    </div>
  );
}

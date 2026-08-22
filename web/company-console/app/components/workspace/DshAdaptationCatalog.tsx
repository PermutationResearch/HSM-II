"use client";

import { useEffect, useMemo, useState } from "react";
import { CheckCircle2, ExternalLink, Search, ShieldCheck } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { companyOsUrl } from "@/app/lib/company-api-url";
import { decisionAuthenticationStartBody, getPasskey, type WebAuthnJson } from "@/app/lib/webauthn-client";
import { DshNativePortSurface, type DshNativePort } from "@/app/components/workspace/DshNativePortSurface";
import { isRecordValue, isStringValue } from "@/app/lib/json-value";

type DshAdaptation = {
  id: string;
  name: string;
  upstream_url: string;
  category: string;
  description: string;
  adaptation_lane: string;
  effect_class: string;
  status: "native_equivalent" | "partial_equivalent" | "candidate" | "blocked";
  native_refs: string[];
  blocker?: string;
};

type DshCatalogResponse = {
  schema?: string;
  source?: { commit?: string; parsed_count?: number };
  summary?: { total?: number; by_status?: Partial<Record<DshAdaptation["status"], number>> };
  adaptations?: DshAdaptation[];
  error?: string;
};

type CapabilityAdoption = {
  adaptation_id: string;
  lifecycle: "candidate" | "validating" | "validated" | "available" | "disabled" | "blocked";
  target_resolved: boolean;
  validation_result: { verdict?: string; gates?: Record<string, boolean> };
  validation_digest?: string | null;
  approval_required: boolean;
  license_status: string;
  version: number;
};

type AdoptionResponse = {
  adaptations?: CapabilityAdoption[];
  adaptation?: CapabilityAdoption;
  error?: string;
};

type NativePortsResponse = {
  ports?: DshNativePort[];
  error?: string;
};

type ApprovalPayload = {
  webauthn_ceremony_id?: string;
  webauthn_response?: WebAuthnJson;
};

const statusLabels = {
  native_equivalent: "Native equivalent",
  partial_equivalent: "Partial equivalent",
  candidate: "Port candidate",
  blocked: "Governance blocked",
} satisfies Record<DshAdaptation["status"], string>;

const statusStyles = {
  native_equivalent: "border-emerald-500/35 bg-emerald-500/10 text-emerald-100",
  partial_equivalent: "border-sky-500/35 bg-sky-500/10 text-sky-100",
  candidate: "border-amber-500/35 bg-amber-500/10 text-amber-100",
  blocked: "border-rose-500/35 bg-rose-500/10 text-rose-100",
} satisfies Record<DshAdaptation["status"], string>;

function label(value: string) {
  return value.replaceAll("_", " ");
}

function requiredPermissions(item: DshAdaptation): string[] {
  if (item.effect_class === "pure" || item.effect_class === "read_only") return [];
  if (item.effect_class === "workspace_mutation" || item.effect_class === "local_artifact") return ["company_os:workspace_files"];
  if (item.effect_class === "communication_effect" || item.effect_class === "external_mutation") return ["company_os:connectors"];
  if (["financial_effect", "identity_or_permission_change", "destructive_effect"].includes(item.effect_class)) return ["company_os:policy"];
  if (item.adaptation_lane === "workflow") return ["work_packages:workflow"];
  return ["company_os:tools"];
}

export function DshAdaptationCatalog({ apiBase, companyId }: { apiBase: string; companyId?: string | null }) {
  const [data, setData] = useState<DshCatalogResponse | null>(null);
  const [adoptions, setAdoptions] = useState<Record<string, CapabilityAdoption>>({});
  const [nativePorts, setNativePorts] = useState<Record<string, DshNativePort>>({});
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState<"all" | DshAdaptation["status"]>("all");

  useEffect(() => {
    const controller = new AbortController();
    void fetch(companyOsUrl(apiBase, "/api/company/dsh-adaptations?limit=200"), {
      cache: "no-store",
      signal: controller.signal,
    })
      .then(async (response) => {
        // SAFETY: the DSH adaptation endpoint owns this catalog response contract.
        const body = (await response.json().catch(() => ({}))) as DshCatalogResponse;
        if (!response.ok) throw new Error(body.error ?? `Catalog HTTP ${response.status}`);
        setData(body);
        setError(null);
      })
      .catch((reason) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setError(reason instanceof Error ? reason.message : String(reason));
      });
    return () => controller.abort();
  }, [apiBase]);

  useEffect(() => {
    const controller = new AbortController();
    void fetch(companyOsUrl(apiBase, "/api/company/dsh-native-ports"), {
      cache: "no-store",
      signal: controller.signal,
    })
      .then(async (response) => {
        // SAFETY: the DSH native-port endpoint owns this response contract.
        const body = (await response.json().catch(() => ({}))) as NativePortsResponse;
        if (!response.ok) throw new Error(body.error ?? `Native ports HTTP ${response.status}`);
        setNativePorts(Object.fromEntries((body.ports ?? []).map((port) => [port.adaptation_id, port])));
      })
      .catch((reason) => {
        if (reason instanceof DOMException && reason.name === "AbortError") return;
        setError(reason instanceof Error ? reason.message : String(reason));
      });
    return () => controller.abort();
  }, [apiBase]);

  const refreshAdoptions = async () => {
    if (!companyId) {
      setAdoptions({});
      return;
    }
    const response = await fetch(
      companyOsUrl(apiBase, `/api/company/companies/${companyId}/dsh-adaptations`),
      { cache: "no-store", credentials: "include" },
    );
    // SAFETY: the company-scoped DSH adoption endpoint owns this response contract.
    const body = (await response.json().catch(() => ({}))) as AdoptionResponse;
    if (!response.ok) throw new Error(body.error ?? `Adoption HTTP ${response.status}`);
    setAdoptions(Object.fromEntries((body.adaptations ?? []).map((item) => [item.adaptation_id, item])));
  };

  useEffect(() => {
    void refreshAdoptions().catch((reason) => {
      setError(reason instanceof Error ? reason.message : String(reason));
    });
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [apiBase, companyId]);

  const mutate = async (item: DshAdaptation, action: "prepare" | "validate" | "promote" | "disable") => {
    if (!companyId) {
      setError("Select a company before adopting a capability.");
      return;
    }
    const current = adoptions[item.id];
    setBusy(`${item.id}:${action}`);
    setError(null);
    setMessage(null);
    try {
      let approval: ApprovalPayload = {};
      const reason = action === "disable" ? "Disabled by Marketplace operator" : "Validated capability promotion";
      if (action === "promote" && current?.approval_required) {
        const start = await fetch(
          companyOsUrl(apiBase, `/api/company/companies/${companyId}/hitl/webauthn/authentication/start`),
          {
            method: "POST",
            credentials: "include",
            headers: { "Content-Type": "application/json", "x-hsm-company-id": companyId },
            body: JSON.stringify(decisionAuthenticationStartBody({
              kind: "dsh_capability_promotion",
              adaptationId: item.id,
              expectedVersion: current.version,
              reason,
            })),
          },
        );
        const startedRaw = await start.json().catch(() => ({}));
        const started = isRecordValue(startedRaw) ? startedRaw : {};
        if (!start.ok) throw new Error(started.error ?? `WebAuthn approval ${start.status}`);
        const publicKey = isRecordValue(started.public_key) ? started.public_key : {};
        approval = {
          webauthn_ceremony_id: isStringValue(started.ceremony_id) ? started.ceremony_id : "",
          webauthn_response: await getPasskey(publicKey),
        };
      }
      const body = action === "prepare"
        ? {
            expected_version: current?.version ?? 0,
            requested_permissions: requiredPermissions(item),
            granted_permissions: requiredPermissions(item),
            budget_policy: { max_cost_cents: 0, max_tool_calls: 0 },
            license_status: "not_required",
            provenance: { source: "company_os", catalog_entry: item.id },
          }
        : { expected_version: current?.version ?? 0, reason, ...approval };
      const response = await fetch(
        companyOsUrl(apiBase, `/api/company/companies/${companyId}/dsh-adaptations/${encodeURIComponent(item.id.replace(/^dsh\//, ""))}/${action}`),
        {
          method: "POST",
          credentials: "include",
          headers: { "Content-Type": "application/json", "x-hsm-company-id": companyId },
          body: JSON.stringify(body),
        },
      );
      // SAFETY: the company-scoped DSH adoption endpoint owns this response contract.
      const result = (await response.json().catch(() => ({}))) as AdoptionResponse;
      if (!response.ok) throw new Error(result.error ?? `${action} failed (${response.status})`);
      await refreshAdoptions();
      setMessage(`${item.name}: ${result.adaptation?.lifecycle ?? action}.`);
    } catch (reason: unknown) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setBusy(null);
    }
  };

  const adaptations = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (data?.adaptations ?? []).filter((item) => {
      if (status !== "all" && item.status !== status) return false;
      return !needle || [item.name, item.description, item.adaptation_lane, ...item.native_refs]
        .some((value) => value.toLowerCase().includes(needle));
    });
  }, [data, query, status]);

  return (
    <section className="rounded-xl border border-admin-border bg-admin-card/70 p-4" data-testid="dsh-adaptation-catalog">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <p className="pc-page-eyebrow">Adapted ecosystem</p>
          <h2 className="text-base font-semibold text-foreground">DeepSeek Harness capabilities</h2>
          <p className="mt-1 max-w-3xl text-sm leading-relaxed text-muted-foreground">
            All {data?.summary?.total ?? 95} catalog entries translated into Company OS-native lanes. Catalog mapping is advisory; only company-scoped rows marked Available have passed target, policy, budget, provenance, license, and approval gates.
          </p>
        </div>
        <span className="rounded border border-admin-border px-2 py-1 font-mono text-[10px] uppercase text-muted-foreground">
          pinned {data?.source?.commit?.slice(0, 8) ?? "loading"}
        </span>
      </div>

      <div className="mt-4 grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
        {([
          ["native_equivalent", "Native equivalents"],
          ["partial_equivalent", "Partial equivalents"],
          ["candidate", "Candidates"],
          ["blocked", "Blocked"],
        ] as const).map(([key, title]) => (
          <button
            key={key}
            type="button"
            className={`min-h-11 rounded-lg border px-3 py-2 text-left transition ${status === key ? statusStyles[key] : "border-admin-border bg-black/10 text-muted-foreground hover:bg-white/5"}`}
            onClick={() => setStatus(status === key ? "all" : key)}
          >
            <span className="block text-lg font-semibold text-foreground">{data?.summary?.by_status?.[key] ?? "—"}</span>
            <span className="text-xs">{title}</span>
          </button>
        ))}
      </div>

      <label className="mt-4 flex min-h-11 items-center gap-2 rounded-lg border border-admin-border bg-black/10 px-3">
        <Search className="size-4 text-muted-foreground" aria-hidden />
        <span className="sr-only">Search adapted capabilities</span>
        <input
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search plugins, capabilities, or native references"
          className="min-w-0 flex-1 bg-transparent py-2 text-sm text-foreground outline-none placeholder:text-muted-foreground"
        />
        <span className="font-mono text-[10px] text-muted-foreground">{adaptations.length}</span>
      </label>

      {error ? (
        <div className="mt-4 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-sm text-destructive-foreground">
          {error}
        </div>
      ) : null}
      {message ? (
        <div className="mt-4 rounded-lg border border-emerald-500/40 bg-emerald-500/10 px-3 py-2 text-sm text-emerald-100">
          {message}
        </div>
      ) : null}

      <div className="mt-4 grid gap-3 md:grid-cols-2 xl:grid-cols-3">
        {adaptations.map((item) => {
          const adoption = adoptions[item.id];
          const nativePort = nativePorts[item.id];
          const actionBusy = busy?.startsWith(`${item.id}:`) ?? false;
          return (
          <article key={item.id} className="flex min-h-64 flex-col rounded-lg border border-admin-border bg-black/10 p-3">
            <div className="flex items-start justify-between gap-3">
              <div className="min-w-0">
                <h3 className="truncate text-sm font-semibold text-foreground">{item.name}</h3>
                <p className="mt-1 font-mono text-[10px] uppercase text-muted-foreground">
                  {label(item.adaptation_lane)} · {label(item.effect_class)}
                </p>
              </div>
              <span className={`shrink-0 rounded border px-2 py-1 text-[10px] ${statusStyles[item.status]}`}>
                {statusLabels[item.status]}
              </span>
            </div>
            <p className="mt-3 line-clamp-3 text-xs leading-relaxed text-muted-foreground">{item.description}</p>
            {item.native_refs.length > 0 ? (
              <div className="mt-3 flex flex-wrap gap-1" aria-label="Company OS capability references">
                {item.native_refs.slice(0, 5).map((reference) => (
                  <span key={reference} className="rounded bg-white/5 px-1.5 py-1 font-mono text-[9px] text-sky-100/80">
                    {reference}
                  </span>
                ))}
              </div>
            ) : null}
            {item.blocker ? <p className="mt-3 text-xs leading-relaxed text-rose-200/80">{item.blocker}</p> : null}
            {nativePort && companyId ? (
              <DshNativePortSurface
                port={nativePort}
                companyId={companyId}
                available={adoption?.lifecycle === "available"}
              />
            ) : null}
            <div className="mt-3 rounded border border-admin-border bg-black/15 p-2 text-[10px] text-muted-foreground">
              <div className="flex items-center justify-between gap-2">
                <span className="inline-flex items-center gap-1 font-mono uppercase">
                  {adoption?.lifecycle === "available" ? <CheckCircle2 className="size-3 text-emerald-300" /> : <ShieldCheck className="size-3" />}
                  {adoption?.lifecycle ?? "not adopted"}
                </span>
                {adoption ? <span>v{adoption.version}</span> : null}
              </div>
              {adoption?.validation_result?.verdict ? (
                <p className="mt-1">validation {adoption.validation_result.verdict} · target {adoption.target_resolved ? "resolved" : "missing"}</p>
              ) : null}
            </div>
            <div className="mt-auto flex items-center justify-between gap-2 pt-4">
              <span className="font-mono text-[9px] uppercase text-muted-foreground">{label(item.category)}</span>
              <Button asChild size="sm" variant="ghost">
                <a href={item.upstream_url} target="_blank" rel="noreferrer">
                  Source <ExternalLink className="ml-1 size-3" aria-hidden />
                </a>
              </Button>
            </div>
            {item.status !== "blocked" && companyId ? (
              <div className="mt-2 flex flex-wrap gap-1 border-t border-admin-border pt-2">
                {!adoption || adoption.lifecycle === "disabled" ? (
                  <Button size="sm" variant="secondary" disabled={actionBusy} onClick={() => mutate(item, "prepare")}>Prepare</Button>
                ) : null}
                {adoption?.lifecycle === "candidate" ? (
                  <Button size="sm" variant="secondary" disabled={actionBusy} onClick={() => mutate(item, "validate")}>Validate</Button>
                ) : null}
                {adoption?.lifecycle === "validated" ? (
                  <Button size="sm" variant="secondary" disabled={actionBusy} onClick={() => mutate(item, "promote")}>Promote</Button>
                ) : null}
                {adoption && adoption.lifecycle !== "disabled" ? (
                  <Button size="sm" variant="ghost" disabled={actionBusy} onClick={() => mutate(item, "disable")}>Disable</Button>
                ) : null}
              </div>
            ) : null}
          </article>
        );})}
      </div>
    </section>
  );
}

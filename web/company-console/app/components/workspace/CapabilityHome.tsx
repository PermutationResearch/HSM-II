"use client";

import { useCallback, useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  LockKeyhole,
  RefreshCw,
  Shield,
  ShieldOff,
} from "lucide-react";
import { Badge } from "@/app/components/ui/badge";
import { Button } from "@/app/components/ui/button";
import { Input } from "@/app/components/ui/input";
import { Label } from "@/app/components/ui/label";
import { useWorkspace } from "@/app/context/WorkspaceContext";
import {
  type JsonValue,
  isJsonValue,
  isNumberValue,
  isRecordValue,
  isStringValue,
} from "@/app/lib/json-value";
import { cn } from "@/app/lib/utils";

type Capability = {
  id: string;
  surface: string;
  effect: string;
  riskClass: string;
  disposition: string;
  safeModeEffect: string;
  readiness: string;
  policyDigest: string;
};

type CapabilityHomeProjection = {
  schema: string;
  safeMode: {
    enabled: boolean;
    generation: number;
    effect: string;
    reason: string | null;
    changedBy: string | null;
    changedAt: string | null;
    receiptId: string | null;
  };
  policyDigest: string;
  capabilities: Capability[];
};

function readString(value: JsonValue | undefined, fallback = "unknown") {
  return isStringValue(value) ? value : fallback;
}

function parseProjection(value: JsonValue): CapabilityHomeProjection {
  if (!isRecordValue(value)) throw new Error("Capability Home returned an invalid response.");
  const safeMode = isRecordValue(value.safe_mode) ? value.safe_mode : {};
  const policy = isRecordValue(value.policy) ? value.policy : {};
  const rows = Array.isArray(value.capabilities) ? value.capabilities : [];
  return {
    schema: readString(value.schema),
    safeMode: {
      enabled: safeMode.enabled === true,
      generation: isNumberValue(safeMode.generation) ? safeMode.generation : 0,
      effect: readString(safeMode.effect, "none"),
      reason: isStringValue(safeMode.reason) ? safeMode.reason : null,
      changedBy: isStringValue(safeMode.changed_by) ? safeMode.changed_by : null,
      changedAt: isStringValue(safeMode.changed_at) ? safeMode.changed_at : null,
      receiptId: isStringValue(safeMode.receipt_id) ? safeMode.receipt_id : null,
    },
    policyDigest: readString(policy.effective_guardrail_digest),
    capabilities: rows.flatMap((candidate): Capability[] => {
      if (!isRecordValue(candidate) || !isStringValue(candidate.id)) return [];
      const readiness = isRecordValue(candidate.readiness) ? candidate.readiness : {};
      const sourcePolicy = isRecordValue(candidate.source_policy) ? candidate.source_policy : {};
      return [{
        id: candidate.id,
        surface: readString(candidate.surface),
        effect: readString(candidate.effect, "unclassified_mutation"),
        riskClass: readString(candidate.risk_class, "critical"),
        disposition: readString(candidate.effective_disposition, "deny"),
        safeModeEffect: readString(candidate.safe_mode_effect, "unchanged"),
        readiness: readString(readiness.status, "unknown"),
        policyDigest: readString(sourcePolicy.contract_digest),
      }];
    }),
  };
}

function title(value: string) {
  return value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

function riskTone(risk: string) {
  if (risk === "critical") return "border-red-500/30 bg-red-500/10 text-red-300";
  if (risk === "high") return "border-amber-500/30 bg-amber-500/10 text-amber-300";
  if (risk === "medium") return "border-blue-500/30 bg-blue-500/10 text-blue-300";
  return "border-emerald-500/30 bg-emerald-500/10 text-emerald-300";
}

export function CapabilityHome() {
  const { apiBase, companyId } = useWorkspace();
  const [projection, setProjection] = useState<CapabilityHomeProjection | null>(null);
  const [reason, setReason] = useState("");
  const [loading, setLoading] = useState(false);
  const [mutating, setMutating] = useState(false);
  const [error, setError] = useState("");

  const endpoint = companyId
    ? `${apiBase}/api/company/companies/${encodeURIComponent(companyId)}/capability-home`
    : null;

  const refresh = useCallback(async () => {
    if (!endpoint) {
      setProjection(null);
      return;
    }
    setLoading(true);
    setError("");
    try {
      const response = await fetch(endpoint, { cache: "no-store", credentials: "include" });
      const decoded: unknown = await response.json().catch(() => null);
      const body: JsonValue = isJsonValue(decoded) ? decoded : null;
      if (!response.ok) {
        const message = isRecordValue(body) && isStringValue(body.error)
          ? body.error
          : `Capability Home failed (${response.status})`;
        throw new Error(message);
      }
      setProjection(parseProjection(body));
    } catch (caught) {
      setProjection(null);
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setLoading(false);
    }
  }, [endpoint]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const summary = useMemo(() => {
    const capabilities = projection?.capabilities ?? [];
    return {
      total: capabilities.length,
      allowed: capabilities.filter((capability) => capability.disposition === "allow").length,
      prompt: capabilities.filter((capability) => capability.disposition === "prompt").length,
      denied: capabilities.filter((capability) => capability.disposition === "deny").length,
    };
  }, [projection]);

  const capabilities = useMemo(
    () => [...(projection?.capabilities ?? [])].sort((left, right) =>
      left.surface.localeCompare(right.surface) || left.id.localeCompare(right.id)),
    [projection],
  );

  async function changeSafeMode() {
    if (!endpoint || !projection) return;
    const enabled = !projection.safeMode.enabled;
    if (enabled && !reason.trim()) return;
    setMutating(true);
    setError("");
    try {
      const response = await fetch(`${endpoint}/safe-mode`, {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ enabled, reason: reason.trim() || undefined }),
      });
      const decoded: unknown = await response.json().catch(() => null);
      const body: JsonValue = isJsonValue(decoded) ? decoded : null;
      if (!response.ok) {
        const message = isRecordValue(body) && isStringValue(body.error)
          ? body.error
          : `Safe mode update failed (${response.status})`;
        throw new Error(message);
      }
      setReason("");
      await refresh();
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setMutating(false);
    }
  }

  const safeMode = projection?.safeMode;

  return (
    <section className="space-y-5" aria-labelledby="capability-home-title">
      <header className="flex flex-col gap-4 border-b border-admin-border pb-5 lg:flex-row lg:items-end lg:justify-between">
        <div className="space-y-2">
          <p className="pc-page-eyebrow">Runtime authority</p>
          <h1 id="capability-home-title" className="pc-page-title">Capability Home</h1>
          <p className="pc-page-desc max-w-3xl">
            Effective powers from the booted tool registry and active Company OS policy. Every row shows what is registered, what policy allows, and what safe mode removes.
          </p>
        </div>
        <Button variant="outline" size="sm" onClick={() => void refresh()} disabled={!companyId || loading}>
          <RefreshCw className={cn("size-3.5", loading && "animate-spin")} />
          Refresh evidence
        </Button>
      </header>

      {!companyId ? (
        <div className="rounded-lg border border-admin-border bg-card p-4 text-sm text-muted-foreground">
          Select an authenticated company to inspect effective capabilities.
        </div>
      ) : null}

      {companyId ? (
        <div className={cn(
          "grid gap-px overflow-hidden rounded-lg border bg-admin-border lg:grid-cols-[minmax(0,1fr)_360px]",
          safeMode?.enabled ? "border-red-500/40" : "border-admin-border",
        )}>
          <div className="bg-card p-5">
            <div className="flex items-start gap-3">
              <div className={cn(
                "grid size-10 shrink-0 place-items-center rounded-md border",
                safeMode?.enabled
                  ? "border-red-500/30 bg-red-500/10 text-red-300"
                  : "border-emerald-500/30 bg-emerald-500/10 text-emerald-300",
              )}>
                {safeMode?.enabled ? <ShieldOff className="size-5" /> : <Shield className="size-5" />}
              </div>
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  <h2 className="text-sm font-semibold">Global safe mode</h2>
                  <Badge variant={safeMode?.enabled ? "destructive" : "outline"}>
                    {safeMode?.enabled ? "READ-ONLY" : "NORMAL"}
                  </Badge>
                  {safeMode ? <span className="font-mono text-[10px] text-muted-foreground">GEN {safeMode.generation}</span> : null}
                </div>
                <p className="mt-1 text-sm text-muted-foreground">
                  {safeMode?.enabled
                    ? "All new Company OS mutations are denied at admission and again under the transaction authority lock."
                    : "Existing policy decides each capability. Enter safe mode to deny every non-read-only effect immediately."}
                </p>
                {safeMode?.reason ? <p className="mt-3 text-xs text-foreground">Reason: {safeMode.reason}</p> : null}
                {safeMode?.receiptId ? (
                  <p className="mt-1 truncate font-mono text-[10px] text-muted-foreground">receipt {safeMode.receiptId}</p>
                ) : null}
              </div>
            </div>
          </div>
          <div className="space-y-3 bg-card p-5">
            {!safeMode?.enabled ? (
              <div className="space-y-1.5">
                <Label htmlFor="safe-mode-reason">Containment reason</Label>
                <Input
                  id="safe-mode-reason"
                  value={reason}
                  maxLength={500}
                  onChange={(event) => setReason(event.target.value)}
                  placeholder="Incident, audit, or maintenance window"
                />
              </div>
            ) : null}
            <Button
              className="w-full"
              variant={safeMode?.enabled ? "outline" : "destructive"}
              onClick={() => void changeSafeMode()}
              disabled={!projection || mutating || (!safeMode?.enabled && !reason.trim())}
              aria-pressed={safeMode?.enabled === true}
            >
              <LockKeyhole className="size-4" />
              {mutating ? "Applying…" : safeMode?.enabled ? "Exit safe mode" : "Enter safe mode now"}
            </Button>
          </div>
        </div>
      ) : null}

      {error ? (
        <div role="alert" className="flex items-start gap-2 rounded-lg border border-red-500/30 bg-red-500/10 p-3 text-sm text-red-300">
          <AlertTriangle className="mt-0.5 size-4 shrink-0" />
          {error}
        </div>
      ) : null}

      {projection ? (
        <>
          <div className="grid grid-cols-2 gap-px overflow-hidden rounded-lg border border-admin-border bg-admin-border lg:grid-cols-4">
            {[
              ["Registered", summary.total],
              ["Allowed", summary.allowed],
              ["Approval", summary.prompt],
              ["Denied", summary.denied],
            ].map(([label, value]) => (
              <div key={label} className="bg-card px-4 py-3">
                <p className="text-[10px] font-medium uppercase tracking-[0.16em] text-muted-foreground">{label}</p>
                <p className="mt-1 font-mono text-xl tabular-nums">{value}</p>
              </div>
            ))}
          </div>

          <div className="overflow-hidden rounded-lg border border-admin-border bg-card">
            <div className="flex flex-wrap items-center justify-between gap-3 border-b border-admin-border px-4 py-3">
              <div>
                <h2 className="text-sm font-semibold">Effective capability ledger</h2>
                <p className="mt-0.5 text-xs text-muted-foreground">Observed registry × active guardrail policy × safe-mode overlay</p>
              </div>
              <span className="max-w-[360px] truncate font-mono text-[10px] text-muted-foreground" title={projection.policyDigest}>
                policy {projection.policyDigest}
              </span>
            </div>
            <div className="overflow-x-auto">
              <table className="w-full min-w-[820px] text-left text-xs">
                <thead className="bg-muted/40 text-[10px] uppercase tracking-[0.12em] text-muted-foreground">
                  <tr>
                    <th className="px-4 py-2.5 font-medium">Capability</th>
                    <th className="px-3 py-2.5 font-medium">Surface</th>
                    <th className="px-3 py-2.5 font-medium">Effect</th>
                    <th className="px-3 py-2.5 font-medium">Risk</th>
                    <th className="px-3 py-2.5 font-medium">Observed</th>
                    <th className="px-3 py-2.5 font-medium">Effective</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-admin-border">
                  {capabilities.map((capability) => (
                    <tr key={capability.id} className="hover:bg-muted/20">
                      <td className="px-4 py-2.5 font-mono text-[11px] text-foreground">{capability.id}</td>
                      <td className="px-3 py-2.5 text-muted-foreground">{title(capability.surface)}</td>
                      <td className="px-3 py-2.5 text-muted-foreground">{title(capability.effect)}</td>
                      <td className="px-3 py-2.5">
                        <Badge variant="outline" className={cn("rounded-sm font-mono text-[9px] uppercase", riskTone(capability.riskClass))}>
                          {capability.riskClass}
                        </Badge>
                      </td>
                      <td className="px-3 py-2.5">
                        <span className="inline-flex items-center gap-1.5 text-emerald-300">
                          <CheckCircle2 className="size-3" /> {capability.readiness}
                        </span>
                      </td>
                      <td className="px-3 py-2.5">
                        <span className={cn(
                          "font-mono text-[10px] uppercase",
                          capability.disposition === "deny" ? "text-red-300" : capability.disposition === "prompt" ? "text-amber-300" : "text-emerald-300",
                        )}>
                          {capability.disposition}
                          {capability.safeModeEffect === "denied" ? " · SAFE MODE" : ""}
                        </span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </div>
        </>
      ) : loading ? (
        <div className="rounded-lg border border-admin-border bg-card p-6 text-sm text-muted-foreground">Loading effective capability evidence…</div>
      ) : null}
    </section>
  );
}

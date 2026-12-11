"use client";

import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { AlertTriangle, CheckCircle2, ShieldCheck, X } from "lucide-react";
import { useRouter } from "next/navigation";
import { claimWork, queryOperatingContext } from "@/app/lib/company-control-v2";
import {
  isRecordValue,
  isStringValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

type HandoffState =
  | { kind: "idle" }
  | { kind: "working"; label: string }
  | { kind: "success"; operationId: string; status: string }
  | { kind: "error"; message: string };

function object(value: JsonValue | undefined): JsonObject {
  return isRecordValue(value) ? value : {};
}

function errorMessage(body: JsonObject, fallback: string): string {
  const error = isStringValue(body.error) ? body.error : fallback;
  const reason = isStringValue(body.reason) ? body.reason : null;
  return reason ? `${error} · ${reason.replaceAll("_", " ")}` : error;
}

export function FlywheelClaimHandoff({
  apiBase,
  companyId,
  requestedCompanyId,
  taskId,
  beadId,
  handoffId,
}: {
  apiBase: string;
  companyId: string;
  requestedCompanyId: string;
  taskId: string;
  beadId: string;
  handoffId: string;
}) {
  const router = useRouter();
  const queryClient = useQueryClient();
  const [principalActive, setPrincipalActive] = useState<boolean | null>(null);
  const [state, setState] = useState<HandoffState>({ kind: "idle" });
  const companyMatches = companyId === requestedCompanyId;

  useEffect(() => {
    let live = true;
    void fetch("/api/governance-session", { cache: "no-store" })
      .then(async (response) => object(await response.json().catch(() => ({}))))
      .then((body) => {
        if (live) setPrincipalActive(body.active === true);
      })
      .catch(() => {
        if (live) setPrincipalActive(false);
      });
    return () => {
      live = false;
    };
  }, []);

  const dismiss = () => {
    router.replace(`/workspace/issues?focus=${encodeURIComponent(taskId)}`);
  };

  const prepare = async () => {
    if (!companyMatches || principalActive !== true || state.kind === "working") return;
    setState({ kind: "working", label: "Recording the advisory selection…" });
    try {
      const selectionResponse = await fetch(
        `${apiBase}/api/company/companies/${encodeURIComponent(companyId)}/flywheel/selection-decisions`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ task_id: taskId, idempotency_key: `${handoffId}-selection` }),
        },
      );
      const selection = object(await selectionResponse.json().catch(() => ({})));
      if (!selectionResponse.ok || !isStringValue(selection.decision_id)) {
        throw new Error(errorMessage(selection, `Selection failed (${selectionResponse.status})`));
      }

      setState({ kind: "working", label: "Reading the server-attested legal actions…" });
      const context = await queryOperatingContext(apiBase, companyId, taskId);
      const offer = context.allowed_action_offers.find(
        (candidate) => candidate.binding.operation === "claim_work",
      );
      if (!offer) throw new Error("Claim is not currently a legal control-plane action");

      setState({ kind: "working", label: "Preparing the version-bound claim receipt…" });
      const claim = await claimWork(apiBase, companyId, taskId, `${handoffId}-claim`, offer);
      const operationId = claim.operation_id ?? claim.receipt_id ?? "receipt recorded";
      const status = claim.status || "pending";
      setState({ kind: "success", operationId, status });
      await queryClient.invalidateQueries({ queryKey: ["hsm"] });
    } catch (error) {
      setState({ kind: "error", message: error instanceof Error ? error.message : String(error) });
    }
  };

  return (
    <section
      aria-labelledby="flywheel-handoff-title"
      className="relative border border-blue-400/35 bg-blue-400/[0.06] px-5 py-4"
    >
      <button
        type="button"
        onClick={dismiss}
        aria-label="Dismiss governed claim handoff"
        className="absolute right-3 top-3 rounded p-1 text-[#636366] transition-colors hover:bg-white/[0.07] hover:text-white focus-visible:outline focus-visible:outline-2 focus-visible:outline-blue-400"
      >
        <X className="size-4" />
      </button>
      <div className="flex items-start gap-3 pr-8">
        <ShieldCheck className="mt-0.5 size-5 shrink-0 text-blue-400" strokeWidth={1.7} />
        <div className="min-w-0 flex-1">
          <p className="font-mono text-[10px] font-semibold uppercase tracking-[0.14em] text-blue-300">
            Governed Flywheel handoff
          </p>
          <h2 id="flywheel-handoff-title" className="mt-1 text-[16px] font-semibold text-[#ebebf5]">
            Prepare claim for {beadId}
          </h2>
          <p className="mt-1 max-w-3xl text-[13px] leading-relaxed text-[#8e8e93]">
            This records the selection, rechecks current Beads evidence, gates, capacity, budgets,
            and canonical task admission, then creates a receipt-backed outbox intent. It does not
            directly mutate <code className="font-mono text-[#ebebf5]">br</code>.
          </p>

          {!companyMatches ? (
            <p className="mt-3 flex items-center gap-2 text-[12px] text-amber-400">
              <AlertTriangle className="size-4" /> Select the company encoded by this handoff before
              continuing.
            </p>
          ) : principalActive === false ? (
            <p className="mt-3 flex items-center gap-2 text-[12px] text-amber-400">
              <AlertTriangle className="size-4" /> Activate a principal session under Operate →
              Governance before preparing the claim.
            </p>
          ) : state.kind === "success" ? (
            <div className="mt-3 flex items-start gap-2 text-[12px] text-emerald-400" role="status">
              <CheckCircle2 className="mt-0.5 size-4 shrink-0" />
              <span>
                Claim intent {state.status}. Receipt{" "}
                <code className="font-mono">{state.operationId}</code>. The trusted executor must
                settle it.
              </span>
            </div>
          ) : state.kind === "error" ? (
            <p className="mt-3 flex items-start gap-2 text-[12px] text-red-400" role="alert">
              <AlertTriangle className="mt-0.5 size-4 shrink-0" /> {state.message}
            </p>
          ) : null}

          <div className="mt-4 flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => void prepare()}
              disabled={
                !companyMatches ||
                principalActive !== true ||
                state.kind === "working" ||
                state.kind === "success"
              }
              className="border border-blue-400 bg-blue-400 px-3 py-2 text-[12px] font-semibold text-[#0b1018] transition-colors hover:bg-blue-300 disabled:cursor-not-allowed disabled:opacity-45 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-400"
            >
              {state.kind === "working"
                ? state.label
                : state.kind === "success"
                  ? "Claim intent prepared"
                  : "Prepare governed claim"}
            </button>
            <button
              type="button"
              onClick={dismiss}
              className="px-3 py-2 text-[12px] font-medium text-[#8e8e93] transition-colors hover:text-white focus-visible:outline focus-visible:outline-2 focus-visible:outline-blue-400"
            >
              Inspect only
            </button>
          </div>
        </div>
      </div>
    </section>
  );
}

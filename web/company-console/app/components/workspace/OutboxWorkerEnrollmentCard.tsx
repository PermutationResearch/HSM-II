"use client";

import { useCallback, useEffect, useState } from "react";
import { Bot } from "lucide-react";
import { Button } from "@/app/components/ui/button";
import { isJsonObject, isJsonString, isJsonValue, type JsonValue } from "@/app/lib/json-value";

type PendingEnrollment = {
  enrollment_id: string;
  user_code: string;
  host_label: string;
  requested_at: string;
  expires_at: string;
};

type EnrolledWorker = {
  principal: string;
  host_label: string | null;
  approved_by: string | null;
  approved_at: string;
};

type EnrollmentView = { pending: PendingEnrollment[]; worker: EnrolledWorker | null };

const POLL_MS = 5_000;

async function readBody(response: Response): Promise<JsonValue> {
  const raw: unknown = await response.json().catch(() => null);
  return isJsonValue(raw) ? raw : null;
}

function text(value: JsonValue | undefined): string | null {
  return value !== undefined && isJsonString(value) ? value : null;
}

function parsePending(value: JsonValue): PendingEnrollment | null {
  if (!isJsonObject(value)) return null;
  const enrollment_id = text(value.enrollment_id);
  const user_code = text(value.user_code);
  const host_label = text(value.host_label);
  const requested_at = text(value.requested_at);
  const expires_at = text(value.expires_at);
  if (!enrollment_id || !user_code || !host_label || !requested_at || !expires_at) return null;
  return { enrollment_id, user_code, host_label, requested_at, expires_at };
}

function parseWorker(value: JsonValue | undefined): EnrolledWorker | null {
  if (value === undefined || !isJsonObject(value)) return null;
  const principal = text(value.principal);
  const approved_at = text(value.approved_at);
  if (!principal || !approved_at) return null;
  return { principal, approved_at, host_label: text(value.host_label), approved_by: text(value.approved_by) };
}

function parseView(value: JsonValue): EnrollmentView | null {
  if (!isJsonObject(value) || !Array.isArray(value.pending)) return null;
  const pending = value.pending.map(parsePending).filter((entry): entry is PendingEnrollment => entry !== null);
  return { pending, worker: parseWorker(value.worker) };
}

function errorText(value: JsonValue, fallback: string): string {
  return (isJsonObject(value) ? text(value.error) : null) ?? fallback;
}

/**
 * Beads outbox worker enrollment (hsm-r1bi). The worker prints a code when it
 * needs an identity; an owner or admin approves the matching request here. The
 * worker then collects its own credentials, so no secret is shown or pasted.
 */
export function OutboxWorkerEnrollmentCard({ companyId }: { companyId: string }) {
  const [view, setView] = useState<EnrollmentView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [approving, setApproving] = useState<string | null>(null);
  const [approvedPrincipal, setApprovedPrincipal] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const response = await fetch(`/api/outbox-worker/enrollments?company_id=${encodeURIComponent(companyId)}`, { cache: "no-store" });
      const body = await readBody(response);
      if (!response.ok) {
        setError(errorText(body, "Could not read the outbox worker status."));
        return;
      }
      setError(null);
      setView(parseView(body));
    } catch {
      setError("Company OS is unreachable.");
    }
  }, [companyId]);

  useEffect(() => {
    setView(null);
    setApprovedPrincipal(null);
    void load();
  }, [load]);

  const waiting = (view?.pending.length ?? 0) > 0;
  useEffect(() => {
    if (!waiting) return;
    const timer = setInterval(() => void load(), POLL_MS);
    return () => clearInterval(timer);
  }, [waiting, load]);

  const approve = async (enrollment: PendingEnrollment) => {
    setApproving(enrollment.enrollment_id);
    setError(null);
    try {
      const response = await fetch("/api/outbox-worker/enrollments", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ company_id: companyId, enrollment_id: enrollment.enrollment_id, user_code: enrollment.user_code }),
      });
      const body = await readBody(response);
      if (!response.ok) {
        setError(errorText(body, "Approval failed."));
      } else {
        setApprovedPrincipal(isJsonObject(body) ? text(body.principal) : null);
      }
    } catch {
      setError("Company OS is unreachable.");
    } finally {
      setApproving(null);
      void load();
    }
  };

  return (
    <section aria-labelledby="outbox-worker" className="grid gap-6 border-b border-[color:var(--apple-separator)] pb-10 lg:grid-cols-[15rem_1fr]">
      <div className="space-y-2">
        <h2 id="outbox-worker" className="flex items-center gap-2 font-medium text-foreground">
          <Bot className="h-4 w-4" aria-hidden />
          Beads outbox worker
        </h2>
        <p className="text-xs leading-5 text-muted-foreground">
          Syncs task claims and closes to Beads. It holds its own narrow identity, renewed automatically; approve it once here.
        </p>
      </div>
      <div className="space-y-4 text-sm">
        {view?.worker ? (
          <p data-testid="outbox-worker-enrolled" className="text-muted-foreground">
            Enrolled as <span className="font-mono text-foreground">{view.worker.principal}</span>
            {view.worker.host_label ? <> on <span className="text-foreground">{view.worker.host_label}</span></> : null}
            {" "}since {new Date(view.worker.approved_at).toLocaleString()}.
          </p>
        ) : view ? (
          <p className="text-muted-foreground">No worker is enrolled. Start Company OS; the worker will ask for approval here.</p>
        ) : null}
        {approvedPrincipal ? (
          <p role="status" className="text-emerald-400">Approved. The worker picks up its credentials within a few seconds.</p>
        ) : null}
        {view?.pending.map((enrollment) => (
          <div
            key={enrollment.enrollment_id}
            data-testid="outbox-worker-pending"
            className="flex flex-wrap items-center justify-between gap-4 border border-amber-500/40 bg-amber-500/[0.06] p-4"
          >
            <div className="space-y-1">
              <p className="font-medium text-amber-200">Approval needed</p>
              <p className="text-xs text-muted-foreground">
                <span className="text-foreground">{enrollment.host_label}</span> asked at {new Date(enrollment.requested_at).toLocaleTimeString()}.
                Check the code matches the worker log.
              </p>
              <p className="font-mono text-lg tracking-[0.2em] text-foreground">{enrollment.user_code}</p>
            </div>
            <Button onClick={() => void approve(enrollment)} disabled={approving !== null}>
              {approving === enrollment.enrollment_id ? "Approving…" : "Approve"}
            </Button>
          </div>
        ))}
        {error ? <p role="alert" className="text-red-400">{error}</p> : null}
      </div>
    </section>
  );
}

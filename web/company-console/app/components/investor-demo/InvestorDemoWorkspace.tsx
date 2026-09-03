"use client";

import { useCallback, useEffect, useMemo, useState } from "react";

import {
  isBooleanValue,
  isJsonObject,
  isJsonString,
  isNumberValue,
  type JsonObject,
  type JsonValue,
} from "@/app/lib/json-value";

type DemoSession = {
  active?: boolean;
  expiresAt?: string;
  remainingSeconds?: number;
  actionsRemaining?: number;
  company?: {
    displayName?: string;
    vertical?: string;
    locale?: string;
    documentStyle?: string;
    label?: string | null;
  };
  pack?: { displayName?: string; version?: string };
};

type DemoAction = {
  title?: string;
  status?: string;
  output?: JsonObject;
  downloadText?: string;
  receipt?: {
    actionNumber?: number;
    policy?: string;
    evidence?: Array<{ label?: string; verified?: boolean }>;
  };
  session?: DemoSession;
};

type DemoEvidence = { label?: string; verified?: boolean };

function optionalString(value: JsonValue | undefined): string | undefined {
  if (value === undefined) return undefined;
  return isJsonString(value) ? value : undefined;
}

function optionalNumber(value: JsonValue | undefined): number | undefined {
  if (value === undefined) return undefined;
  return isNumberValue(value) ? value : undefined;
}

function optionalBoolean(value: JsonValue | undefined): boolean | undefined {
  if (value === undefined) return undefined;
  return isBooleanValue(value) ? value : undefined;
}

function parseDemoSession(value: JsonValue | undefined): DemoSession | null {
  if (value === undefined || !isJsonObject(value)) return null;
  const company = isJsonObject(value.company)
    ? {
        displayName: optionalString(value.company.displayName),
        vertical: optionalString(value.company.vertical),
        locale: optionalString(value.company.locale),
        documentStyle: optionalString(value.company.documentStyle),
        label: optionalString(value.company.label),
      }
    : undefined;
  const pack = isJsonObject(value.pack)
    ? {
        displayName: optionalString(value.pack.displayName),
        version: optionalString(value.pack.version),
      }
    : undefined;
  return {
    active: optionalBoolean(value.active),
    expiresAt: optionalString(value.expiresAt),
    remainingSeconds: optionalNumber(value.remainingSeconds),
    actionsRemaining: optionalNumber(value.actionsRemaining),
    company,
    pack,
  };
}

function parseEvidence(value: JsonValue | undefined): DemoEvidence[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    if (!isJsonObject(item)) return [];
    return [{
      label: optionalString(item.label),
      verified: optionalBoolean(item.verified),
    }];
  });
}

function parseDemoAction(value: JsonValue): DemoAction | null {
  if (!isJsonObject(value)) return null;
  const receipt = isJsonObject(value.receipt)
    ? {
        actionNumber: optionalNumber(value.receipt.actionNumber),
        policy: optionalString(value.receipt.policy),
        evidence: parseEvidence(value.receipt.evidence),
      }
    : undefined;
  return {
    title: optionalString(value.title),
    status: optionalString(value.status),
    output: isJsonObject(value.output) ? value.output : undefined,
    downloadText: optionalString(value.downloadText),
    receipt,
    session: parseDemoSession(value.session) ?? undefined,
  };
}

const WORKFLOWS = [
  {
    id: "prepare_document",
    number: "01",
    title: "Prepare a board document",
    description: "Apply the company document profile to a procès-verbal preview.",
  },
  {
    id: "prepare_invoice",
    number: "02",
    title: "Prepare an invoice",
    description: "Show the branded invoice shape before human approval.",
  },
  {
    id: "route_maintenance_request",
    number: "03",
    title: "Route maintenance",
    description: "Classify a request, assign the next owner, and set follow-up.",
  },
  {
    id: "summarize_meeting",
    number: "04",
    title: "Remember a meeting",
    description: "Turn a meeting into decisions, commitments, and next steps.",
  },
] as const;

function errorMessage(payload: JsonValue, fallback: string): string {
  if (isJsonObject(payload) && isJsonString(payload.error)) {
    return payload.error;
  }
  return fallback;
}

function formatExpiry(value?: string): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "—";
  return new Intl.DateTimeFormat("fr-CA", {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

function displayValue(value: JsonValue): React.ReactNode {
  if (Array.isArray(value)) {
    return (
      <ul className="mt-1 space-y-1 text-[#5d5a52]">
        {value.map((item, index) => (
          <li key={index} className="flex gap-2">
            <span className="text-[#9b968b]">·</span>
            <span>{isJsonString(item) ? item : JSON.stringify(item) ?? "—"}</span>
          </li>
        ))}
      </ul>
    );
  }
  if (isJsonObject(value)) {
    return (
      <pre className="mt-1 overflow-x-auto whitespace-pre-wrap font-mono text-[11px] leading-5 text-[#5d5a52]">
        {JSON.stringify(value, null, 2)}
      </pre>
    );
  }
  return <span className="text-[#5d5a52]">{String(value ?? "—")}</span>;
}

export function InvestorDemoWorkspace() {
  const [session, setSession] = useState<DemoSession | null>(null);
  const [result, setResult] = useState<DemoAction | null>(null);
  const [loading, setLoading] = useState(true);
  const [running, setRunning] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const loadSession = useCallback(async () => {
    try {
      const response = await fetch("/api/investor-demo/session", {
        cache: "no-store",
      });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        setError(errorMessage(payload, "This demo session is no longer active."));
        setSession(null);
        return;
      }
      const parsed = parseDemoSession(payload);
      if (!parsed) {
        setError("Company OS returned an invalid demo session.");
        setSession(null);
        return;
      }
      setSession(parsed);
      setError(null);
    } catch {
      setError("The investor sandbox is temporarily unavailable.");
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadSession();
    const interval = window.setInterval(() => void loadSession(), 30_000);
    return () => window.clearInterval(interval);
  }, [loadSession]);

  async function runWorkflow(workflowId: string) {
    setRunning(workflowId);
    setError(null);
    try {
      const response = await fetch("/api/investor-demo/action", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ workflowId }),
      });
      const payload: JsonValue = await response.json().catch(() => null);
      if (!response.ok) {
        setError(errorMessage(payload, "That demo action could not be completed."));
        if (response.status === 401) setSession(null);
        return;
      }
      const parsed = parseDemoAction(payload);
      if (!parsed) {
        setError("Company OS returned an invalid demo action.");
        return;
      }
      setResult(parsed);
      await loadSession();
    } catch {
      setError("The investor sandbox is temporarily unavailable.");
    } finally {
      setRunning(null);
    }
  }

  function downloadResult() {
    const text = result?.downloadText;
    if (!text) return;
    const url = URL.createObjectURL(
      new Blob([text], { type: "text/plain;charset=utf-8" }),
    );
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = "company-os-investor-demo-output.txt";
    anchor.click();
    URL.revokeObjectURL(url);
  }

  const actionCount = useMemo(
    () => session?.actionsRemaining ?? 0,
    [session?.actionsRemaining],
  );

  if (loading) {
    return (
      <main className="min-h-screen bg-[#f6f6f3] px-5 py-8 text-[#1b1a17]">
        <div className="mx-auto max-w-6xl animate-pulse border border-[#d7d4ca] bg-[#fffdfa] p-8">
          <div className="h-3 w-40 bg-[#e2dfd7]" />
          <div className="mt-8 h-12 w-2/3 bg-[#e2dfd7]" />
          <div className="mt-4 h-4 w-1/2 bg-[#e2dfd7]" />
        </div>
      </main>
    );
  }

  if (!session) {
    return (
      <main className="flex min-h-screen items-center justify-center bg-[#f6f6f3] px-5 text-[#1b1a17]">
        <section className="max-w-md border border-[#d7d4ca] bg-[#fffdfa] p-8">
          <div className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#a33b32]">
            Sandbox unavailable
          </div>
          <h1 className="mt-4 font-serif text-3xl text-[#11100d]">
            This invite needs attention.
          </h1>
          <p className="mt-3 text-[13px] leading-6 text-[#6d6a61]">
            {error ?? "The session expired or was revoked."}
          </p>
          <a
            href="/investor-demo/accept"
            className="mt-6 inline-flex border border-[#1b1a17] bg-[#1b1a17] px-4 py-3 text-[13px] font-semibold text-white"
          >
            Return to invite
          </a>
        </section>
      </main>
    );
  }

  const company = session.company ?? {};
  const pack = session.pack ?? {};

  return (
    <main className="min-h-screen bg-[#f6f6f3] px-5 py-6 text-[#1b1a17] sm:px-8 sm:py-8">
      <div className="mx-auto max-w-6xl">
        <header className="border border-[#d7d4ca] bg-[#fffdfa]">
          <div className="flex flex-col gap-5 border-b border-[#d7d4ca] px-6 py-5 sm:flex-row sm:items-start sm:justify-between sm:px-8">
            <div>
              <div className="flex flex-wrap items-center gap-3">
                <span className="inline-flex items-center gap-2 border border-[#a7c9ad] bg-[#eff7f0] px-2.5 py-1 font-mono text-[10px] uppercase tracking-[0.12em] text-[#2f6f3a]">
                  <span className="h-1.5 w-1.5 rounded-full bg-[#4a9e5c]" />
                  Investor sandbox
                </span>
                <span className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#8a857a]">
                  Synthetic data only
                </span>
              </div>
              <h1 className="mt-5 font-serif text-4xl tracking-[-0.03em] text-[#11100d] sm:text-5xl">
                Company OS, adapted to the company.
              </h1>
              <p className="mt-3 max-w-2xl text-[14px] leading-6 text-[#666257]">
                A small, safe preview of automatic company context, document
                style, workflow routing, and governed receipts.
              </p>
            </div>
            <div className="min-w-[190px] border-l border-[#d7d4ca] pl-4 sm:text-right">
              <div className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#8a857a]">
                Access remaining
              </div>
              <div className="mt-2 font-serif text-3xl text-[#11100d]">
                {Math.max(0, Math.floor((session.remainingSeconds ?? 0) / 3600))}h
              </div>
              <div className="mt-1 text-[12px] text-[#777268]">
                Expires {formatExpiry(session.expiresAt)}
              </div>
            </div>
          </div>
          <div className="grid divide-y divide-[#d7d4ca] sm:grid-cols-4 sm:divide-x sm:divide-y-0">
            {[
              ["Company", company.displayName ?? "Synthetic company"],
              ["Vertical", company.vertical ?? "Property management"],
              ["Document style", company.documentStyle ?? "Velora Core adapted"],
              ["Actions left", String(actionCount)],
            ].map(([label, value]) => (
              <div key={label} className="px-6 py-4 sm:px-5">
                <div className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#8a857a]">
                  {label}
                </div>
                <div className="mt-1.5 truncate text-[13px] font-semibold text-[#2a2823]">
                  {value}
                </div>
              </div>
            ))}
          </div>
        </header>

        {error ? (
          <div role="alert" className="mt-5 border border-[#e2b4ae] bg-[#fff4f2] px-4 py-3 text-[13px] text-[#8f342d]">
            {error}
          </div>
        ) : null}

        <div className="mt-6 grid gap-6 lg:grid-cols-[1.05fr_0.95fr]">
          <section className="border border-[#d7d4ca] bg-[#fffdfa]">
            <div className="border-b border-[#d7d4ca] px-6 py-5 sm:px-7">
              <div className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#8a857a]">
                Try the operating layer
              </div>
              <h2 className="mt-2 font-serif text-3xl tracking-[-0.02em] text-[#11100d]">
                Four bounded workflows
              </h2>
              <p className="mt-2 text-[13px] leading-6 text-[#6d6a61]">
                Each action uses synthetic input and stops before any real
                connector, message, payment, or vendor commitment.
              </p>
            </div>
            <div className="divide-y divide-[#e2dfd7]">
              {WORKFLOWS.map((workflow) => (
                <button
                  key={workflow.id}
                  type="button"
                  onClick={() => void runWorkflow(workflow.id)}
                  disabled={running !== null || actionCount <= 0}
                  className="group flex w-full gap-4 px-6 py-5 text-left transition-colors hover:bg-[#f7f5ef] disabled:cursor-not-allowed disabled:opacity-55 sm:px-7"
                >
                  <span className="font-mono text-[10px] tracking-[0.1em] text-[#9b968b]">
                    {workflow.number}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="block text-[14px] font-semibold text-[#2a2823]">
                      {running === workflow.id ? "Running preview…" : workflow.title}
                    </span>
                    <span className="mt-1 block text-[13px] leading-5 text-[#777268]">
                      {workflow.description}
                    </span>
                  </span>
                  <span className="pt-0.5 text-[#8a857a] transition-transform group-hover:translate-x-0.5" aria-hidden="true">
                    ↗
                  </span>
                </button>
              ))}
            </div>
          </section>

          <section className="border border-[#d7d4ca] bg-[#fffdfa]">
            <div className="flex items-start justify-between gap-4 border-b border-[#d7d4ca] px-6 py-5 sm:px-7">
              <div>
                <div className="font-mono text-[10px] uppercase tracking-[0.12em] text-[#8a857a]">
                  Output and receipt
                </div>
                <h2 className="mt-2 font-serif text-3xl tracking-[-0.02em] text-[#11100d]">
                  {result?.title ?? "Choose a workflow"}
                </h2>
              </div>
              {result?.downloadText ? (
                <button
                  type="button"
                  onClick={downloadResult}
                  className="shrink-0 border border-[#c6c2b8] px-3 py-2 font-mono text-[10px] uppercase tracking-[0.08em] text-[#5d5a52] hover:border-[#777268] hover:text-[#1b1a17]"
                >
                  Download
                </button>
              ) : null}
            </div>
            {!result ? (
              <div className="px-6 py-10 sm:px-7">
                <p className="max-w-sm text-[13px] leading-6 text-[#777268]">
                  Start with the board document to see how the selected
                  company profile and document style become an actionable,
                  reviewable result.
                </p>
                <div className="mt-8 border-l-2 border-[#d7d4ca] pl-4 font-mono text-[10px] uppercase leading-5 tracking-[0.08em] text-[#9b968b]">
                  Pack: {pack.displayName ?? "Property management reference pack"}
                  <br />
                  Version: {pack.version ?? "1.0.0"}
                </div>
              </div>
            ) : (
              <div className="px-6 py-6 sm:px-7">
                <div className="border border-[#a7c9ad] bg-[#eff7f0] px-4 py-3">
                  <div className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#2f6f3a]">
                    {result.status ?? "Preview"} · action {result.receipt?.actionNumber ?? "—"}
                  </div>
                  <p className="mt-1 text-[12px] leading-5 text-[#4c6e51]">
                    {result.receipt?.policy ?? "No external effect was permitted."}
                  </p>
                </div>
                <dl className="mt-6 space-y-4">
                  {Object.entries(result.output ?? {}).map(([label, value]) => (
                    <div key={label} className="border-b border-[#eeeae1] pb-3 last:border-b-0">
                      <dt className="font-mono text-[10px] uppercase tracking-[0.08em] text-[#8a857a]">
                        {label.replace(/[A-Z]/g, (letter) => " " + letter.toLowerCase())}
                      </dt>
                      <dd className="mt-1 text-[13px] leading-5">{displayValue(value)}</dd>
                    </div>
                  ))}
                </dl>
                <div className="mt-5 border-t border-[#d7d4ca] pt-4">
                  <div className="font-mono text-[10px] uppercase tracking-[0.1em] text-[#8a857a]">
                    Evidence
                  </div>
                  <div className="mt-2 flex flex-wrap gap-2">
                    {(result.receipt?.evidence ?? []).map((item, index) => (
                      <span
                        key={index}
                        className="border border-[#d7d4ca] bg-[#f7f5ef] px-2.5 py-1.5 text-[11px] text-[#5d5a52]"
                      >
                        {item.verified ? "✓ " : ""}
                        {item.label ?? "Synthetic fixture"}
                      </span>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </section>
        </div>

        <footer className="mt-6 flex flex-col gap-3 border-t border-[#d7d4ca] py-5 font-mono text-[10px] uppercase tracking-[0.08em] text-[#8a857a] sm:flex-row sm:items-center sm:justify-between">
          <span>Company OS / isolated investor access</span>
          <span>Private data: blocked · connectors: none · sends: none</span>
        </footer>
      </div>
    </main>
  );
}
